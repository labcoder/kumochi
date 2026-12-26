//! A headless test's private process group, pinned by its unreaped leader.

use std::io;
use std::os::unix::process::CommandExt as _;
use std::process::{Child, ChildStderr, ChildStdout, Command, ExitStatus};
use std::time::{Duration, Instant};

use rustix::io::Errno;
use rustix::process::{
    Pid, Signal, WaitId, WaitIdOptions, WaitIdStatus, kill_process_group, waitid,
};

const GRACE: Duration = Duration::from_secs(2);
const POLL: Duration = Duration::from_millis(10);

pub(crate) struct Group {
    child: Child,
    owned: bool,
}

impl Group {
    #[expect(
        clippy::disallowed_methods,
        reason = "the test owns the leader and its private process group"
    )]
    pub(crate) fn spawn(
        command: &mut Command,
    ) -> io::Result<(Self, Option<ChildStdout>, Option<ChildStderr>)> {
        let mut child = command.process_group(0).spawn()?;
        let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
        Ok((Self { child, owned: true }, stdout, stderr))
    }

    pub(crate) fn id(&self) -> Pid {
        Pid::from_child(&self.child)
    }

    pub(crate) fn observe_exit(&self, by: Instant) -> io::Result<WaitIdStatus> {
        if !self.owned {
            return Err(io::ErrorKind::NotFound.into());
        }
        before(by, || self.peek())
    }

    /// A timely zero and a valid receipt permit reaping without a group signal. On failure,
    /// keep the leader reserved until the group has been stopped.
    pub(crate) fn finish<T>(
        &mut self,
        by: Instant,
        receipt: impl FnOnce() -> io::Result<T>,
    ) -> io::Result<T> {
        let observed = match self.observe_exit(by) {
            Err(error) if error.raw_os_error() == Some(libc::ECHILD) => {
                self.owned = false;
                return Err(error);
            }
            observed => observed,
        };
        let checked = observed.and_then(|status| {
            if status.exit_status() != Some(0) {
                return Err(io::Error::other("the fixture driver did not exit zero"));
            }
            let receipt = receipt()?;
            if Instant::now() >= by {
                return Err(io::ErrorKind::TimedOut.into());
            }
            Ok(receipt)
        });
        match checked {
            Ok(receipt) => self.reap(Instant::now() + GRACE).map(|_| receipt),
            Err(error) => match self.stop() {
                Ok(_) => Err(error),
                Err(cleanup) => Err(io::Error::new(
                    error.kind(),
                    format!("{error}; owned-group cleanup unconfirmed: {cleanup}"),
                )),
            },
        }
    }

    fn peek(&self) -> io::Result<Option<WaitIdStatus>> {
        Ok(waitid(
            WaitId::Pid(self.id()),
            WaitIdOptions::EXITED | WaitIdOptions::NOWAIT | WaitIdOptions::NOHANG,
        )?)
    }

    /// Stop the group again once an initially live leader can no longer add a member, but
    /// before its reap can release the group ID.
    fn stop(&mut self) -> io::Result<ExitStatus> {
        if !std::mem::replace(&mut self.owned, false) {
            return Err(io::ErrorKind::NotFound.into());
        }
        let by = Instant::now() + GRACE;
        let leader = before(by, || self.peek().map(Some))?;
        let stopped = if leader.is_some() {
            Ok(())
        } else {
            let stopped = self.signal();
            before(by, || self.peek())?;
            stopped
        };
        let killed = self.signal();
        let reaped = self.reap(by);
        stopped.and(killed).and(reaped)
    }

    fn reap(&mut self, by: Instant) -> io::Result<ExitStatus> {
        before(by, || {
            let waited = self.child.try_wait();
            if matches!(waited, Ok(Some(_)))
                || waited
                    .as_ref()
                    .is_err_and(|error| error.raw_os_error() == Some(libc::ECHILD))
            {
                self.owned = false;
            }
            waited
        })
    }

    fn signal(&self) -> io::Result<()> {
        match kill_process_group(self.id(), Signal::KILL) {
            Ok(()) | Err(Errno::SRCH) => Ok(()),
            Err(error) => Err(error.into()),
        }
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        if self.owned {
            self.stop().ok();
        }
    }
}

pub(crate) fn before<T>(
    by: Instant,
    mut poll: impl FnMut() -> io::Result<Option<T>>,
) -> io::Result<T> {
    while Instant::now() < by {
        match poll() {
            Ok(Some(value)) if Instant::now() < by => return Ok(value),
            Ok(Some(_)) => break,
            Ok(None) => {}
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
        std::thread::sleep(by.saturating_duration_since(Instant::now()).min(POLL));
    }
    Err(io::ErrorKind::TimedOut.into())
}
