//! One guard per run. Only the guard signals the CLI group, while it owns the unreaped leader.

use std::cell::{Cell, RefCell};
use std::ffi::OsString;
use std::fs::File;
use std::io::{self, Read as _, Write as _};
use std::net::Shutdown;
use std::os::fd::{AsFd as _, OwnedFd};
use std::os::unix::net::UnixStream;
use std::os::unix::process::ExitStatusExt as _;
use std::process::ExitStatus;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rustix::fs::Mode;
use rustix::io::{Errno, retry_on_intr};
use rustix::process::{
    Pid, Signal, WaitId, WaitIdOptions, WaitOptions, WaitStatus, getpgid, getsid, kill_process,
    kill_process_group, umask, waitid, waitpid,
};

use self::image::Image;
use self::recovery::{Recovery, Token};
use super::clock::{qpc_at, qpc_left};
use super::leaf::parent_code::{code_matches, peer};
use super::parent::{DecisionWatch, RunWatch};
use crate::platform::claude::{Membership, StandardPipes, StartFailed};
use crate::platform::unix::process::claude::{Role, spawn};
use crate::platform::unix::process::{EMPTY_TIMEOUT, POLL};
use crate::platform::{Job, Launch, Stdio, claude, spawn_lock_until};

pub(crate) mod bridge;
mod image;
mod recovery;
pub(in crate::platform) mod tests;

const OFFER: usize = size_of::<Token>() + size_of::<i32>();
const REPLY: usize = OFFER + 1 + size_of::<i32>();
type Completion = Result<Option<ExitStatus>, io::ErrorKind>;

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

pub(crate) struct Run {
    pub(crate) membership: Arc<Membership>,
    guard: Option<Guard>,
    lock: Arc<claude::Lock>,
}

impl Run {
    #[expect(
        clippy::unnecessary_wraps,
        reason = "the Windows run needs a fallible job"
    )]
    pub(crate) fn new(lock: Arc<claude::Lock>) -> io::Result<Self> {
        Ok(Self {
            membership: Arc::new(Membership::new()),
            guard: None,
            lock,
        })
    }

    /// No sign-in runs here yet: `user_folders` refuses it first.
    pub(crate) fn sign_in(lock: Arc<claude::Lock>) -> io::Result<Self> {
        Self::new(lock)
    }

    pub(crate) fn start(
        &mut self,
        _: &Job,
        launch: &Launch<'_>,
        remaining: &dyn Fn() -> Option<Duration>,
    ) -> Result<StandardPipes, StartFailed> {
        let (guard, image, pipes) = Guard::stand_in(launch, &self.lock, remaining)
            .map_err(|_| StartFailed { needs_end: false })?;
        let guard = self.guard.insert(guard);
        guard
            .suspended(remaining)
            .and_then(|root| {
                let watch = RunWatch::arm([guard.pid, root], remaining)?;
                guard.resume(root, &image, remaining)?;
                self.membership.admit(root, watch);
                Ok(())
            })
            .map_err(|_| StartFailed { needs_end: true })?;
        Ok(pipes)
    }

    pub(crate) fn exits_within(&self, wait: Duration) -> io::Result<bool> {
        self.guard
            .as_ref()
            .map_or(Ok(true), |guard| guard.exits_within(wait))
    }

    pub(crate) fn exit_code(&self) -> Option<u32> {
        self.guard.as_ref()?.exit_code().ok()
    }

    pub(crate) fn end(&self, _: fn(&Job) -> io::Result<()>, _: Duration) -> io::Result<()> {
        self.membership.end();
        self.guard
            .as_ref()
            .map_or(Ok(()), |guard| guard.end().map(drop))
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        self.membership.end();
    }
}

struct Guard {
    pid: Pid,
    control: UnixStream,
    reply: RefCell<Vec<u8>>,
    status: Cell<Option<Completion>>,
}

impl Guard {
    fn stand_in(
        launch: &Launch<'_>,
        lock: &claude::Lock,
        remaining: &dyn Fn() -> Option<Duration>,
    ) -> io::Result<(Self, Image, StandardPipes)> {
        let exe = std::env::current_exe()?;
        if launch.exe != exe
            || !launch.args.is_empty()
            || !launch.env.is_empty()
            || !launch.jobs.is_empty()
            || launch.stdio != Stdio::Piped
        {
            return Err(io::ErrorKind::Unsupported.into());
        }
        let image = Image::verify(&exe, "always").ok_or(io::ErrorKind::PermissionDenied)?;
        let args = tests::GUARD.map(OsString::from);
        let start = Launch {
            args: &args,
            ..*launch
        };
        let [(input, stdin), (stdout, output), (stderr, error)] = {
            let _spawn = spawn_lock_until(remaining)?;
            [io::pipe()?, io::pipe()?, io::pipe()?]
        };
        let files = [
            OwnedFd::from(input),
            OwnedFd::from(output),
            OwnedFd::from(error),
        ]
        .map(File::from);
        let guard = Self::prepare(&start, lock, files.each_ref(), remaining)?;
        Ok((guard, image, (Some(stdin), Some(stdout), Some(stderr))))
    }

    fn prepare(
        guard: &Launch<'_>,
        lock: &claude::Lock,
        pipes: [&File; 3],
        left: &dyn Fn() -> Option<Duration>,
    ) -> io::Result<Self> {
        if guard.exe != std::env::current_exe()? || !guard.env.is_empty() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let (control, child) = {
            let _spawn = spawn_lock_until(left)?;
            UnixStream::pair()?
        };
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
            reply: RefCell::new(Vec::with_capacity(REPLY)),
            status: Cell::new(None),
        })
    }

    fn read_through(&self, count: usize, left: &dyn Fn() -> Option<Duration>) -> io::Result<()> {
        let mut reply = self.reply.borrow_mut();
        while reply.len() < count {
            let time = left().ok_or(io::ErrorKind::TimedOut)?;
            let remaining = u64::try_from(count - reply.len()).expect("bounded guard reply");
            match (&self.control).take(remaining).read_to_end(&mut reply) {
                Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => pause(Some(time))?,
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    fn suspended(&self, left: &dyn Fn() -> Option<Duration>) -> io::Result<Pid> {
        self.read_through(OFFER, left)?;
        let reply = self.reply.borrow();
        let raw = i32::from_ne_bytes(*reply[..OFFER].last_chunk().expect("leader PID"));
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
        self.read_through(OFFER + 1, left)?;
        if self.reply.borrow()[OFFER] != 1 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(())
    }

    fn wait(&self, by: Instant) -> io::Result<Option<ExitStatus>> {
        if let Some(status) = self.status.get() {
            return status.map_err(Into::into);
        }
        let result = reap(self.pid, by)?;
        self.status.set(Some(Err(io::ErrorKind::BrokenPipe)));
        // Stop can leave part of the offer or the resume acknowledgement unread.
        let mut reply = self.reply.borrow_mut();
        let tail = u64::try_from(REPLY - reply.len()).expect("bounded guard reply");
        let read = (&self.control).take(tail).read_to_end(&mut reply);
        if result.exit_status() != Some(0) {
            if reply.get(OFFER) != Some(&1)
                && let Some(bytes) = reply.first_chunk()
                && *bytes != [0; 32]
                && Token(*bytes).recover(Recovery::lookup().as_ref()).is_err()
            {
                tracing::warn!("could not end the suspended Claude Code process");
            }
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        read?;
        let status = match reply.as_slice() {
            [0] => None,
            bytes if bytes.len() == REPLY => {
                let raw = bytes.last_chunk().expect("leader status");
                Some(ExitStatus::from_raw(i32::from_ne_bytes(*raw)))
            }
            _ => return Err(io::ErrorKind::UnexpectedEof.into()),
        };
        self.status.set(Some(Ok(status)));
        Ok(status)
    }

    fn exits_within(&self, duration: Duration) -> io::Result<bool> {
        match self.wait(Instant::now() + duration) {
            Ok(_) => Ok(true),
            Err(e) if e.kind() == io::ErrorKind::TimedOut => Ok(false),
            Err(e) => Err(e),
        }
    }

    fn exit_code(&self) -> io::Result<u32> {
        self.status
            .get()
            .and_then(Result::ok)
            .flatten()
            .and_then(|s| s.code())
            .and_then(|n| n.try_into().ok())
            .ok_or(io::ErrorKind::InvalidData.into())
    }

    fn end(&self) -> io::Result<Option<ExitStatus>> {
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
    let Ok(root) = spawn(cli, &files, Role::SuspendedCli, &admitting) else {
        return control.write_all(&[0]);
    };
    drop(pipes);
    let grant = (|| {
        let token = Token::suspended(root);
        let private = getpgid(Some(root)) == Ok(root)
            && getsid(Some(root)) == Ok(root)
            && (token.is_ok() || Recovery::lookup().is_none());
        let pid = if private { root.as_raw_pid() } else { 0 };
        control.write_all(&token.unwrap_or(Token([0; 32])).0)?;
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
