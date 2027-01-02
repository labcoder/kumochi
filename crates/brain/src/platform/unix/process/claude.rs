use std::ffi::{CString, OsStr, OsString};
use std::io;
use std::os::fd::{AsRawFd as _, BorrowedFd};
use std::os::unix::ffi::OsStrExt as _;
use std::ptr;
use std::time::Duration;

use rustix::process::Pid;

use super::{Attributes, FileActions, auto_reaps, check};
use crate::platform::{Launch, Stdio, spawn_lock_until};

const SETSID: libc::c_int = 0x0400;

/// The one system value a Claude Code launch gets: the system's own search path, fixed and never
/// the brain's. Claude Code finds `security`, for its keychain entry, and `open` through it.
///
/// # Errors
/// None; the Windows adapter reads its values from the OS and can fail.
pub fn system_env() -> io::Result<Vec<(OsString, OsString)>> {
    Ok(vec![(
        "PATH".into(),
        "/usr/bin:/bin:/usr/sbin:/sbin".into(),
    )])
}

#[derive(Clone, Copy)]
pub(in crate::platform) enum Role {
    Guard,
    SuspendedCli,
}

fn pointers(words: &[CString]) -> Vec<*mut libc::c_char> {
    words
        .iter()
        .map(|word| word.as_ptr().cast_mut())
        .chain([ptr::null_mut()])
        .collect()
}

pub(in crate::platform) fn spawn(
    launch: &Launch<'_>,
    files: &[BorrowedFd<'_>],
    role: Role,
    remaining: &dyn Fn() -> Option<Duration>,
) -> io::Result<Pid> {
    if !launch.exe.is_absolute()
        || !launch.cwd.is_absolute()
        || launch.stdio != Stdio::Piped
        || !launch.jobs.is_empty()
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let string = |value: &OsStr| CString::new(value.as_bytes());
    let cwd = string(launch.cwd.as_os_str())?;
    let words = std::iter::once(launch.exe.as_os_str())
        .chain(launch.args.iter().map(AsRef::as_ref))
        .map(string)
        .collect::<Result<Vec<_>, _>>()?;
    let mut env = Vec::new();
    for (key, value) in launch.env {
        if key.is_empty() || key.as_bytes().contains(&b'=') {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut pair = key.clone();
        pair.push("=");
        pair.push(value);
        env.push(string(&pair)?);
    }
    let argv = pointers(&words);
    let envp = pointers(&env);
    let _lock = spawn_lock_until(remaining)?;
    if auto_reaps() {
        return Err(io::ErrorKind::Unsupported.into());
    }
    let mut actions = FileActions::new()?;
    let raw = &raw mut actions.0;
    // SAFETY: the actions are initialized and cwd lives through spawn.
    check(unsafe { libc::posix_spawn_file_actions_addchdir_np(raw, cwd.as_ptr()) })?;
    let count = i32::try_from(files.len()).map_err(|_| io::ErrorKind::InvalidInput)?;
    let held = files
        .iter()
        .map(|file| rustix::io::fcntl_dupfd_cloexec(file, count))
        .collect::<Result<Vec<_>, _>>()?;
    for (target, file) in (0..).zip(&held) {
        // SAFETY: each source stays open above all the destinations until spawn returns.
        check(unsafe { libc::posix_spawn_file_actions_adddup2(raw, file.as_raw_fd(), target) })?;
    }
    let mut attrs = Attributes::new()?;
    let mut flags = SETSID | libc::POSIX_SPAWN_CLOEXEC_DEFAULT;
    if matches!(role, Role::SuspendedCli) {
        flags |= libc::POSIX_SPAWN_START_SUSPENDED;
    }
    let flags = i16::try_from(flags).map_err(|_| io::ErrorKind::InvalidInput)?;
    // SAFETY: attrs was initialized by Attributes::new.
    check(unsafe { libc::posix_spawnattr_setflags(&raw mut attrs.0, flags) })?;
    let mut pid = 0;
    remaining().ok_or(io::ErrorKind::Interrupted)?;
    // SAFETY: initialized actions and attributes, writable pid and live, terminated strings and arrays.
    check(unsafe {
        libc::posix_spawn(
            &raw mut pid,
            words[0].as_ptr(),
            &raw const actions.0,
            &raw const attrs.0,
            argv.as_ptr(),
            envp.as_ptr(),
        )
    })?;
    Pid::from_raw(pid).ok_or(io::ErrorKind::InvalidData.into())
}
