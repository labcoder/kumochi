//! Starting the shell outside the brain.

use std::io;
use std::os::windows::process::CommandExt as _;
use std::path::Path;
use std::process::{Child, Command, Stdio};

use kumochi_protocol::constants::SETUP_UPDATE_FLAG;
use windows_sys::Win32::Foundation::ERROR_ACCESS_DENIED;
use windows_sys::Win32::System::Threading::{
    CREATE_BREAKAWAY_FROM_JOB, CREATE_NEW_PROCESS_GROUP, DETACHED_PROCESS,
};

/// Starts `exe` with no console, with `env` set over this process's environment, outside the
/// brain's process group and, where the brain's own job allows it, outside that job, so the shell
/// never dies with the brain.
///
/// # Errors
/// Fails when the process can't be created.
pub fn launch_detached(exe: &Path, args: &[&str], env: &[(&str, &str)]) -> io::Result<Child> {
    let mut command = detached_command(exe, env);
    command.args(args);
    spawn_detached(command)
}

/// Starts the installer at `setup` to update the copy this brain runs from, outside the brain
/// as [`launch_detached`] starts the shell, so it goes on once the brain has ended. The caller
/// holds `_held`, the file's open handle, until this returns: nothing can change the file
/// between its check and its start, and Windows lets no one write to a program that runs.
/// `lock` becomes the installer's input, the one handle it inherits, so the install's lock is
/// held for exactly as long as the installer lives, however it ends.
///
/// # Errors
/// Fails when this brain's folder isn't known or the process can't be created.
pub fn run_installer(setup: &Path, _held: &std::fs::File, lock: std::fs::File) -> io::Result<()> {
    let brain = std::env::current_exe()?;
    let folder = brain.parent().ok_or(io::ErrorKind::NotFound)?;
    // The installer takes its folder last and bare, spaces and all, with no quotes.
    let tail = format!("/D={}", folder.display());
    let mut command = detached_command(setup, &[]);
    command.args(["/S", SETUP_UPDATE_FLAG]).raw_arg(&tail);
    command.stdin(lock);
    spawn_detached(command).map(drop)
}

#[expect(clippy::disallowed_methods, reason = "spawns while holding spawn_lock")]
fn spawn_detached(mut command: Command) -> io::Result<Child> {
    let _spawning = crate::platform::spawn_lock();
    let base = DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP;
    let mut spawn = |flags: u32| command.creation_flags(flags).spawn();
    // A job that forbids breakaway refuses the flag; then the child stays in that job.
    match spawn(base | CREATE_BREAKAWAY_FROM_JOB) {
        Err(e) if e.raw_os_error() == Some(ERROR_ACCESS_DENIED.cast_signed()) => spawn(base),
        result => result,
    }
}

/// What [`launch_detached`] starts, before its creation flags.
#[must_use]
pub fn detached_command(exe: &Path, env: &[(&str, &str)]) -> Command {
    let mut command = Command::new(exe);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .envs(env.iter().copied());
    command
}
