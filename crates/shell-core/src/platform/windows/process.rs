//! Starting the brain.

use std::io;
use std::os::windows::io::{AsHandle as _, AsRawHandle as _, FromRawHandle as _, OwnedHandle};
use std::os::windows::process::CommandExt as _;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, OnceLock, Weak};
use std::time::Instant;

use kumochi_protocol::constants::{GATE_SHELL_ARG, PARENT_BOUND};
use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, HANDLE};
use windows::Win32::System::Threading::{
    CREATE_BREAKAWAY_FROM_JOB, CREATE_NEW_PROCESS_GROUP, CreateEventW, DETACHED_PROCESS, INFINITE,
    SetEvent, WaitForMultipleObjects,
};
use windows::core::PCWSTR;

use crate::platform::child::{ChildOwner, Exit, ExitWatch, Observation, Os, Report, SpawnWord};
use crate::platform::{Failed, LinkError, Unconnected};

struct GateChild {
    command: Command,
    pid: Arc<OnceLock<u32>>,
    process: Option<Child>,
    deadline: Instant,
    stop_watch: Weak<OwnedHandle>,
}

fn spawn_before(deadline: Instant, spawn: impl FnOnce() -> io::Result<Child>) -> io::Result<Child> {
    if Instant::now() >= deadline {
        return Err(io::ErrorKind::TimedOut.into());
    }
    spawn()
}

impl Os for GateChild {
    fn auto_reaps(&self) -> bool {
        false
    }

    fn spawn(&mut self) -> io::Result<()> {
        let child = spawn_before(self.deadline, || spawn_locked(&mut self.command))?;
        self.pid
            .set(child.id())
            .expect("the owner spawns just once");
        self.process = Some(child);
        Ok(())
    }

    fn poll(&mut self) -> Observation {
        match self.process.as_mut().expect("spawned").try_wait() {
            Ok(None) => Observation::Running,
            Ok(Some(status)) => status.code().map_or(Observation::Lost, |code| {
                Observation::Reaped(Exit::Code(code))
            }),
            Err(_) => Observation::Lost,
        }
    }

    fn exit_watch(&mut self) -> Option<ExitWatch> {
        // Its own handle, so the owner's reap can close the child's while this one waits.
        let process = self
            .process
            .as_ref()?
            .as_handle()
            .try_clone_to_owned()
            .ok()?;
        // SAFETY: an unnamed, initially unsignalled manual-reset event.
        let stop = unsafe { CreateEventW(None, true, false, PCWSTR::null()) }.ok()?;
        // SAFETY: CreateEventW returned a valid handle that we own.
        let stop = Arc::new(unsafe { OwnedHandle::from_raw_handle(stop.0) });
        self.stop_watch = Arc::downgrade(&stop);
        Some(Box::new(move || {
            let handles = [
                HANDLE(process.as_raw_handle()),
                HANDLE(stop.as_raw_handle()),
            ];
            // SAFETY: both distinct handles stay open for the wait.
            let _signalled = unsafe { WaitForMultipleObjects(&handles, false, INFINITE) };
        }))
    }

    fn kill(&mut self) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

impl Drop for GateChild {
    fn drop(&mut self) {
        if let Some(stop) = self.stop_watch.upgrade() {
            // SAFETY: this is our manual-reset event, which stays open while borrowed.
            if let Err(error) = unsafe { SetEvent(HANDLE(stop.as_raw_handle())) } {
                tracing::error!(code = %error.code(), "couldn't stop the brain child exit watch");
            }
        }
    }
}

pub(crate) fn launch_gate(
    exe: &Path,
    word: &Arc<SpawnWord>,
    deadline: Instant,
) -> Result<(ChildOwner, u32), Failed> {
    let mut command = command(exe);
    command
        .creation_flags(DETACHED_PROCESS.0 | CREATE_NEW_PROCESS_GROUP.0)
        .arg(PARENT_BOUND)
        .arg(format!("{GATE_SHELL_ARG}{}", std::process::id()));
    let pid = Arc::new(OnceLock::new());
    let os = GateChild {
        command,
        pid: Arc::clone(&pid),
        process: None,
        deadline,
        stop_watch: Weak::new(),
    };
    let not_started = |error| Failed {
        error: LinkError::Launch(error),
        child: Some(Unconnected::NotSpawned),
    };
    let owner =
        ChildOwner::start(os, Arc::clone(word), crate::link::QUIT_TIMEOUT).map_err(not_started)?;
    match owner.spawned(deadline) {
        Ok(Report::Spawned) => Ok((owner, *pid.get().expect("reported spawn"))),
        Ok(Report::NotSpawned(error)) => Err(not_started(io::Error::other(error))),
        _ => Err(Failed {
            error: LinkError::ConnectExpired,
            child: Some(Unconnected::Pending),
        }),
    }
}

/// Starts `exe` with no console, outside the shell's process group, and outside any job the
/// shell is in where that job allows it, so the brain outlives whatever started the shell.
/// Returns the child, whose handle only reads how it exited; dropping it leaves the brain running.
///
/// # Errors
/// Fails when the process can't be created.
pub(crate) fn launch_detached(exe: &Path) -> io::Result<Child> {
    let base = DETACHED_PROCESS.0 | CREATE_NEW_PROCESS_GROUP.0;
    let spawn = |flags: u32| spawn_locked(command(exe).creation_flags(flags));
    // A job that forbids breakaway refuses the flag; then the brain stays in that job.
    let child = match spawn(base | CREATE_BREAKAWAY_FROM_JOB.0) {
        Err(e) if e.raw_os_error() == Some(win32_code(ERROR_ACCESS_DENIED.0)) => spawn(base),
        result => result,
    }?;
    tracing::info!(pid = child.id(), "started the brain");
    Ok(child)
}

/// Runs the brain beside this shell with `args`, with no console, and waits at most `within`
/// for its exit code: none once it was ended at that limit. For the brain's one-shot modes,
/// which end by themselves; it blocks, so only a start may ask.
///
/// # Errors
/// Fails when the brain can't be found, started or waited for.
pub fn run_brain(args: &[&str], within: std::time::Duration) -> io::Result<Option<i32>> {
    let brain = crate::platform::brain_path(&std::env::current_exe()?)?;
    let mut command = command(&brain);
    command.args(args).creation_flags(DETACHED_PROCESS.0);
    kumochi_process::ended_within(spawn_locked(&mut command)?, within)
}

/// What [`launch_detached`] starts, before its creation flags: this shell's environment, unchanged.
fn command(exe: &Path) -> Command {
    let mut command = Command::new(exe);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    command
}

/// Starts `command` holding [`kumochi_process::spawn_lock`], so it inherits no handle another
/// start, such as the sealing worker's, has made inheritable.
#[expect(
    clippy::disallowed_methods,
    reason = "the one std start in the shell, under the lock"
)]
pub(super) fn spawn_locked(command: &mut Command) -> io::Result<Child> {
    let _spawning = kumochi_process::spawn_lock();
    command.spawn()
}

fn win32_code(code: u32) -> i32 {
    i32::try_from(code).expect("Win32 error codes fit in i32")
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::ffi::{OsStr, OsString};

    use kumochi_brain::connections::model::budget::handed_on;
    use kumochi_brain::platform::detached_command;
    use kumochi_protocol::constants::{
        LIVE_BUDGET_ENV, LIVE_KEY_CATALOG_BUDGET_ENV, LIVE_KEY_MESSAGES_BUDGET_ENV,
    };

    use super::*;

    type Env = BTreeMap<OsString, OsString>;

    #[test]
    fn scoped_gate_does_not_start_a_child_after_the_owner_wakes_late() {
        let deadline = Instant::now();
        let error =
            spawn_before(deadline, || Err(io::ErrorKind::PermissionDenied.into())).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        let early = Instant::now() + crate::link::QUIT_TIMEOUT;
        let error =
            spawn_before(early, || Err(io::ErrorKind::PermissionDenied.into())).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    }

    /// The environment of the process `command` starts from a parent whose environment is `env`.
    fn started(mut env: Env, command: &Command) -> Env {
        for (name, value) in command.get_envs() {
            match value {
                Some(value) => env.insert(name.to_owned(), value.to_owned()),
                None => env.remove(name),
            };
        }
        env
    }

    /// A brain with `env`, the shell it relaunches and the brain that shell starts.
    fn chain(env: &[(&str, &str)]) -> Env {
        let brain: Env = env
            .iter()
            .map(|&(name, value)| (name.into(), value.into()))
            .collect();
        let budgets = handed_on(|name| brain.contains_key(OsStr::new(name)));
        let shell = started(
            brain.clone(),
            &detached_command(Path::new("kumochi.exe"), budgets),
        );
        started(shell, &command(Path::new("kumochid.exe")))
    }

    fn value<'a>(env: &'a Env, name: &str) -> Option<&'a str> {
        env.get(OsStr::new(name)).and_then(|value| value.to_str())
    }

    #[test]
    fn a_brain_started_by_a_shell_a_key_slice_brain_relaunched_gets_no_key_slice() {
        let replacement = chain(&[
            (LIVE_KEY_CATALOG_BUDGET_ENV, "2"),
            (LIVE_KEY_MESSAGES_BUDGET_ENV, "3"),
            (LIVE_BUDGET_ENV, "4"),
        ]);
        assert_eq!(value(&replacement, LIVE_KEY_CATALOG_BUDGET_ENV), Some("0"));
        assert_eq!(value(&replacement, LIVE_KEY_MESSAGES_BUDGET_ENV), Some("0"));
        assert_eq!(value(&replacement, LIVE_BUDGET_ENV), Some("4"));
        let replacement = chain(&[(LIVE_KEY_MESSAGES_BUDGET_ENV, "3")]);
        assert_eq!(value(&replacement, LIVE_KEY_CATALOG_BUDGET_ENV), Some("0"));
        assert_eq!(value(&replacement, LIVE_KEY_MESSAGES_BUDGET_ENV), Some("0"));

        let replacement = chain(&[(LIVE_BUDGET_ENV, "4")]);
        assert_eq!(
            replacement,
            Env::from([(LIVE_BUDGET_ENV.into(), "4".into())])
        );
    }
}
