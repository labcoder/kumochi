use std::ffi::OsStr;
use std::fs::File;
use std::io;
use std::net::Shutdown;
use std::os::fd::OwnedFd;
use std::path::Path;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Arc, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use kumochi_process::{AppleSigner, SigningInfo, sandbox_only, spawn_lock_until};
use kumochi_protocol::constants::{AppleIds, DATA_DIR, ProductIdentity};

use super::child::Darwin;
use super::pair::{self, ShellEnds};
use crate::platform::child::{Exit, Observation, Os};
use crate::platform::{ContainedChild, ContainedWorker, Unreaped, picture_path};

mod footprint;

const SAMPLE: Duration = Duration::from_millis(1);
const REAP: Duration = Duration::from_secs(2);

pub(crate) fn picture_workers() -> bool {
    picture_identity().is_some()
}

fn picture_identity() -> Option<(AppleIds, AppleSigner)> {
    if cfg!(any(test, feature = "test-support")) || cfg!(feature = "first-light") {
        return None;
    }
    supported(ProductIdentity::ACTIVE)
}

fn supported(edition: ProductIdentity) -> Option<(AppleIds, AppleSigner)> {
    let ids = AppleIds::admitted(edition)?;
    let signer = if edition == ProductIdentity::DEV {
        AppleSigner::Development
    } else {
        AppleSigner::DeveloperIdApplication
    };
    objc2::available!(macos = 14.0).then_some((ids, signer))
}

#[derive(Debug)]
pub(crate) struct Ender {
    stop: SyncSender<()>,
    pipes: ShellEnds,
    reaped: Arc<OnceLock<bool>>,
}

impl Ender {
    pub(crate) fn end(&self) {
        let _already_ending = self.stop.try_send(());
        for (pipe, open) in [
            (&self.pipes.control, Shutdown::Write),
            (&self.pipes.data, Shutdown::Read),
        ] {
            if let Err(error) = pipe.shutdown(open)
                && error.kind() != io::ErrorKind::NotConnected
            {
                tracing::error!(kind = ?error.kind(), "picture pipe shutdown failed");
            }
        }
    }

    pub(crate) fn ended_within(&self, wait: Duration) -> bool {
        let start = Instant::now();
        while self.reaped.get().is_none() && start.elapsed() < wait {
            thread::sleep(wait.saturating_sub(start.elapsed()).min(SAMPLE));
        }
        self.reaped.get().is_some()
    }

    pub(crate) fn succeeded(&self) -> bool {
        self.reaped.get() == Some(&true)
    }
}

pub(crate) fn picture_lock() -> io::Result<File> {
    let support =
        kumochi_storage::application_support_dir().map_err(|_| io::ErrorKind::PermissionDenied)?;
    kumochi_storage::admit_support(&support)
        .and_then(|anchor| anchor.share_pictures(DATA_DIR))
        .map_err(|_| io::ErrorKind::PermissionDenied.into())
}

pub(crate) fn start(
    worker: &ContainedWorker<'_>,
    remaining: &dyn Fn() -> Option<Duration>,
) -> io::Result<ContainedChild> {
    let (ids, signer) = picture_identity().ok_or(io::ErrorKind::Unsupported)?;
    let exe = std::env::current_exe()?;
    let path = picture_path(&exe)?;
    if worker.exe != path {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let args = [OsStr::new(worker.arg)];
    start_with(
        &path,
        &args,
        worker.memory,
        remaining,
        picture_lock()?,
        |pid| {
            SigningInfo::signed_child(pid, signer, ids.shell, ids.picture)?
                .entitlements()
                .is_some_and(|grants| sandbox_only(&grants))
                .then_some(())
                .ok_or("grants")
        },
    )
}

fn start_with(
    path: &Path,
    args: &[&OsStr],
    memory: usize,
    remaining: &dyn Fn() -> Option<Duration>,
    lock: File,
    admit: impl FnOnce(libc::pid_t) -> Result<(), &'static str>,
) -> io::Result<ContainedChild> {
    let spawn = spawn_lock_until(remaining)?;
    let (pipes, ends) = pair::pairs()?;
    pipes.control.shutdown(Shutdown::Read)?;
    pipes.data.shutdown(Shutdown::Write)?;
    let stdin = OwnedFd::from(pipes.control.try_clone()?).into();
    let stdout = OwnedFd::from(pipes.data.try_clone()?).into();
    let mut child = Darwin::new(path, args, ends)?;
    remaining().ok_or(io::ErrorKind::Interrupted)?;
    let pid = child.spawn_picture(&lock)?;
    drop(lock);
    let mut owner = Owner {
        child,
        pid,
        memory,
        reaped: Arc::default(),
        detached: false,
    };
    drop(spawn);
    let live = || owner.within_budget().filter(|&n| n > 0).ok_or("footprint");
    let admitted = live().and_then(|_| admit(pid)).and_then(|()| live());
    let (stop, requested) = mpsc::sync_channel(1);
    let end = Ender {
        stop,
        pipes,
        reaped: Arc::clone(&owner.reaped),
    };
    let started = thread::Builder::new()
        .name("picture worker".into())
        .spawn(move || owner.watch(&requested, Owner::within_budget));
    if started.is_ok() && admitted.is_ok() && remaining().is_some() {
        return Ok(ContainedChild { stdin, stdout, end });
    }
    end.end();
    let reaped = end.ended_within(REAP);
    if let Err(rule) = admitted {
        tracing::warn!(rule, "picture worker refused");
    }
    if !reaped {
        return Err(io::Error::other(Unreaped(end)));
    }
    started?;
    if admitted.is_ok() {
        return Err(io::ErrorKind::Interrupted.into());
    }
    Err(io::ErrorKind::PermissionDenied.into())
}

struct Owner {
    child: Darwin,
    pid: libc::pid_t,
    memory: usize,
    reaped: Arc<OnceLock<bool>>,
    detached: bool,
}

impl Owner {
    fn within_budget(&self) -> Option<usize> {
        footprint::read(self.pid).ok().filter(|&n| n <= self.memory)
    }

    fn watch(&mut self, requested: &Receiver<()>, mut sample: impl FnMut(&Self) -> Option<usize>) {
        self.detached = true;
        let mut exiting = false;
        loop {
            match self.child.poll() {
                Observation::Reaped(exit) => {
                    self.reaped.set(exit == Exit::Code(0)).expect("sole reaper");
                    return;
                }
                Observation::Running if exiting => {}
                Observation::Running => match sample(self) {
                    Some(n) => exiting = n == 0,
                    None => return,
                },
                _ => return,
            }
            if requested.recv_timeout(SAMPLE) != Err(RecvTimeoutError::Timeout) {
                return;
            }
        }
    }
}

impl Drop for Owner {
    fn drop(&mut self) {
        if self.reaped.get().is_some() {
            return;
        }
        if !self.child.auto_reaps()
            && let Err(error) = self.child.kill()
        {
            tracing::error!(kind = ?error.kind(), "picture worker retirement failed");
        }
        let by = Instant::now() + REAP;
        loop {
            match self.child.poll() {
                Observation::Reaped(_) => {
                    self.reaped.set(false).expect("sole reaper");
                    return;
                }
                Observation::Lost => break,
                _ if Instant::now() < by => thread::sleep(SAMPLE),
                _ if self.detached => thread::sleep(Duration::from_millis(100)),
                _ => break,
            }
        }
        tracing::error!("picture worker exit unconfirmed");
    }
}

#[cfg(test)]
mod tests;
