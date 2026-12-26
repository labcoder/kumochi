//! One guard per run. Only the guard signals the CLI group, while it owns the unreaped leader.

use std::cell::Cell;
use std::fs::File;
use std::io::{self, Read as _, Write as _};
use std::net::Shutdown;
use std::os::fd::AsFd as _;
use std::os::unix::net::UnixStream;
use std::os::unix::process::ExitStatusExt as _;
use std::process::ExitStatus;
use std::time::{Duration, Instant};

use rustix::fs::Mode;
use rustix::io::{Errno, retry_on_intr};
use rustix::process::{
    Pid, Signal, WaitId, WaitIdOptions, WaitOptions, WaitStatus, getpgid, getsid, kill_process,
    kill_process_group, umask, waitid, waitpid,
};

use self::image::Image;
use super::clock::{qpc_at, qpc_left};
use super::leaf::parent_code::{code_matches, peer};
use super::parent::DecisionWatch;
use crate::platform::unix::process::claude::{Role, spawn};
use crate::platform::unix::process::{EMPTY_TIMEOUT, POLL};
use crate::platform::{Launch, claude};

mod image;
pub(in crate::platform) mod tests;

fn pause(left: Option<Duration>) -> io::Result<()> {
    std::thread::sleep(POLL.min(left.ok_or(io::ErrorKind::TimedOut)?));
    Ok(())
}

fn receive<const N: usize>(
    mut socket: &UnixStream,
    left: &dyn Fn() -> Option<Duration>,
) -> io::Result<[u8; N]> {
    let mut record = [0; N];
    let mut tail = &mut record[..];
    while !tail.is_empty() {
        let time = left().ok_or(io::ErrorKind::TimedOut)?;
        match socket.read(tail) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(n) => tail = &mut tail[n..],
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => pause(Some(time))?,
            Err(e) => return Err(e),
        }
    }
    Ok(record)
}

fn open(mut socket: &UnixStream) -> bool {
    matches!(socket.read(&mut [0]), Err(e) if e.kind() == io::ErrorKind::WouldBlock)
}

fn exited(pid: Pid) -> io::Result<bool> {
    let options = WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
    Ok(retry_on_intr(|| waitid(WaitId::Pid(pid), options))?
        .is_some_and(|s| s.exited() || s.killed() || s.dumped()))
}

fn reap(pid: Pid, by: Instant) -> io::Result<WaitStatus> {
    loop {
        if let Some((_, status)) = retry_on_intr(|| waitpid(Some(pid), WaitOptions::NOHANG))?
            && (status.exited() || status.signaled())
        {
            return Ok(status);
        }
        pause(by.checked_duration_since(Instant::now()))?;
    }
}

pub(crate) struct Guard {
    pid: Pid,
    control: UnixStream,
    status: Cell<Option<Result<ExitStatus, io::ErrorKind>>>,
}

impl Guard {
    fn prepare(
        guard: &Launch<'_>,
        lock: &claude::Lock,
        pipes: [&File; 3],
        left: &dyn Fn() -> Option<Duration>,
    ) -> io::Result<Self> {
        if guard.exe != std::env::current_exe()? || !guard.env.is_empty() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let (control, child) = UnixStream::pair()?;
        for socket in [&control, &child] {
            socket.set_nonblocking(true)?;
            rustix::net::sockopt::set_socket_nosigpipe(socket, true)?;
        }
        let null = File::options().write(true).open("/dev/null")?;
        let files = [
            child.as_fd(),
            null.as_fd(),
            null.as_fd(),
            lock.as_fd(),
            pipes[0].as_fd(),
            pipes[1].as_fd(),
            pipes[2].as_fd(),
        ];
        let pid = spawn(guard, &files, Role::Guard, left)?;
        drop(child);
        Ok(Self {
            pid,
            control,
            status: Cell::new(None),
        })
    }

    fn suspended(&self, left: &dyn Fn() -> Option<Duration>) -> io::Result<Pid> {
        let raw = i32::from_ne_bytes(receive(&self.control, left)?);
        Pid::from_raw(raw).ok_or(io::ErrorKind::InvalidData.into())
    }

    fn resume(
        &mut self,
        root: Pid,
        image: &Image,
        left: &dyn Fn() -> Option<Duration>,
    ) -> io::Result<()> {
        if !image.matches(root) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let until = left().and_then(qpc_at).ok_or(io::ErrorKind::Interrupted)?;
        self.control.write_all(&until.to_ne_bytes())?;
        if receive::<1>(&self.control, left)? != [1] {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(())
    }

    fn wait(&self, by: Instant) -> io::Result<ExitStatus> {
        if let Some(status) = self.status.get() {
            return status.map_err(Into::into);
        }
        let result = reap(self.pid, by)?;
        self.status.set(Some(Err(io::ErrorKind::BrokenPipe)));
        if result.exit_status() != Some(0) {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        // Stop may have left the PID or acknowledgement unread. The last word is always status.
        let mut reply = Vec::new();
        (&self.control).take(9).read_to_end(&mut reply)?;
        let raw = reply.last_chunk().ok_or(io::ErrorKind::UnexpectedEof)?;
        let status = ExitStatus::from_raw(i32::from_ne_bytes(*raw));
        self.status.set(Some(Ok(status)));
        Ok(status)
    }

    pub(crate) fn exits_within(&self, duration: Duration) -> io::Result<bool> {
        match self.wait(Instant::now() + duration) {
            Ok(_) => Ok(true),
            Err(e) if e.kind() == io::ErrorKind::TimedOut => Ok(false),
            Err(e) => Err(e),
        }
    }

    pub(crate) fn exit_code(&self) -> io::Result<u32> {
        self.status
            .get()
            .and_then(Result::ok)
            .and_then(|s| s.code())
            .and_then(|n| n.try_into().ok())
            .ok_or(io::ErrorKind::InvalidData.into())
    }

    pub(crate) fn end(&self) -> io::Result<ExitStatus> {
        drop(self.control.shutdown(Shutdown::Write));
        self.wait(Instant::now() + EMPTY_TIMEOUT)
            .inspect_err(|e| self.status.set(Some(Err(e.kind()))))
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        if self.status.get().is_none() && self.end().is_err() {
            tracing::warn!("could not confirm the Claude Code guard ended");
        }
    }
}

fn supervise(
    mut control: UnixStream,
    cli: &Launch<'_>,
    lock: &File,
    pipes: [File; 3],
) -> io::Result<()> {
    let (decision, lifetime) = DecisionWatch::arm().map_err(|_| io::ErrorKind::PermissionDenied)?;
    let parent = peer(&control)?;
    if parent.pid() != decision.pid() || !code_matches(&parent) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let live =
        || decision.terminal().is_ok_and(|gone| !gone) && lifetime.exited().is_ok_and(|gone| !gone);
    let by = Instant::now() + EMPTY_TIMEOUT;
    let admitting = || {
        live()
            .then(|| by.checked_duration_since(Instant::now()))
            .flatten()
    };
    umask(Mode::from_bits_truncate(0o077));
    let files = [
        pipes[0].as_fd(),
        pipes[1].as_fd(),
        pipes[2].as_fd(),
        lock.as_fd(),
    ];
    let root = spawn(cli, &files, Role::SuspendedCli, &admitting)?;
    drop(pipes);
    let grant = (|| {
        let private = getpgid(Some(root)) == Ok(root) && getsid(Some(root)) == Ok(root);
        let pid = if private { root.as_raw_pid() } else { 0 };
        control.write_all(&pid.to_ne_bytes())?;
        if !private {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let deadline = u64::from_ne_bytes(receive(&control, &admitting)?);
        if !peer(&control)?.same_execution(&parent)
            || !live()
            || !open(&control)
            || qpc_left(deadline).is_none()
        {
            return Err(io::ErrorKind::Interrupted.into());
        }
        kill_process(root, Signal::CONT)?;
        Ok::<_, io::Error>(deadline)
    })();
    if control.write_all(&[u8::from(grant.is_ok())]).is_ok()
        && let Ok(deadline) = grant
    {
        while live() && open(&control) && matches!(exited(root), Ok(false)) {
            let Some(left) = qpc_left(deadline) else {
                break;
            };
            std::thread::sleep(POLL.min(left));
        }
    }
    let status = retire(root, kill_process_group)?;
    control.write_all(&status.as_raw().to_ne_bytes())
}

fn retire(
    root: Pid,
    mut signal: impl FnMut(Pid, Signal) -> rustix::io::Result<()>,
) -> io::Result<WaitStatus> {
    let by = Instant::now() + EMPTY_TIMEOUT;
    exited(root)?;
    loop {
        match signal(root, Signal::KILL) {
            Err(Errno::PERM | Errno::SRCH) if exited(root)? => break,
            Ok(()) | Err(Errno::PERM) => pause(by.checked_duration_since(Instant::now()))?,
            Err(error) => return Err(error.into()),
        }
    }
    reap(root, by)
}
