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

use self::handoff::Invocation;
pub(crate) use self::image::Image;
use self::recovery::{Recovery, Token};
use super::clock::{qpc_at, qpc_left};
use super::leaf::parent_code::{AuditToken, code_matches, peer};
use super::parent::{DecisionWatch, RunWatch};
use crate::platform::claude::{Membership, StandardPipes, StartFailed};
use crate::platform::unix::process::claude::{Role, spawn};
use crate::platform::unix::process::{EMPTY_TIMEOUT, POLL};
use crate::platform::{ClientRefused, Job, Launch, Stdio, claude, spawn_lock_until};

pub(crate) mod bridge;
mod handoff;
mod image;
mod recovery;
#[cfg(test)]
pub(in crate::platform) mod tests;

const OFFER: usize = size_of::<Token>() + size_of::<i32>();
const REPLY: usize = OFFER + 1 + size_of::<i32>();
const CHANGED: u8 = 2;
type Completion = Result<Option<ExitStatus>, io::ErrorKind>;

fn authenticate(
    socket: &UnixStream,
    member: impl FnOnce(Pid) -> Result<(), ClientRefused>,
) -> Result<AuditToken, ClientRefused> {
    let token = peer(socket).map_err(|_| ClientRefused::Query)?;
    if !token.our_user() || !code_matches(&token) || !Image::same_build(&token) {
        return Err(ClientRefused::NotOurImage);
    }
    let pid = i32::try_from(token.pid())
        .ok()
        .and_then(Pid::from_raw)
        .ok_or(ClientRefused::Query)?;
    member(pid)?;
    let current = peer(socket).map_err(|_| ClientRefused::Query)?;
    if !token.same_execution(&current) || !current.our_user() || !code_matches(&current) {
        return Err(ClientRefused::Exited);
    }
    Ok(token)
}

fn pause(left: Option<Duration>) -> io::Result<()> {
    std::thread::sleep(POLL.min(left.ok_or(io::ErrorKind::TimedOut)?));
    Ok(())
}

fn receive<const N: usize>(
    socket: &UnixStream,
    left: &dyn Fn() -> Option<Duration>,
) -> io::Result<[u8; N]> {
    let mut record = [0; N];
    read(socket, &mut record, left)?;
    Ok(record)
}

fn read(
    mut socket: &UnixStream,
    mut tail: &mut [u8],
    left: &dyn Fn() -> Option<Duration>,
) -> io::Result<()> {
    while !tail.is_empty() {
        let time = left().ok_or(io::ErrorKind::TimedOut)?;
        match socket.read(tail) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(n) => tail = &mut tail[n..],
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => pause(Some(time))?,
            Err(e) => return Err(e),
        }
    }
    Ok(())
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

    /// A sign-in runs like every other call, in the guard's group.
    pub(crate) fn sign_in(lock: Arc<claude::Lock>) -> io::Result<Self> {
        Self::new(lock)
    }

    pub(crate) fn start(
        &mut self,
        parent: &claude::Parent,
        launch: &Launch<'_, Image>,
        remaining: &dyn Fn() -> Option<Duration>,
    ) -> Result<StandardPipes, StartFailed> {
        let failed = |_| StartFailed::default();
        let request = Invocation::encode(launch).map_err(failed)?;
        if !claude::intact(parent) {
            return Err(StartFailed::default());
        }
        let (guard, pipes) = Guard::spawn(launch.cwd, &self.lock, remaining).map_err(failed)?;
        let guard = self.guard.insert(guard);
        let failed = |_| StartFailed {
            needs_end: true,
            changed: !launch.exe.current(),
        };
        guard.send(&request, remaining).map_err(failed)?;
        let root = guard.suspended(remaining).map_err(failed)?;
        let watch = RunWatch::arm([guard.pid, root], remaining).map_err(failed)?;
        if !claude::intact(parent) {
            return Err(StartFailed {
                needs_end: true,
                changed: false,
            });
        }
        guard
            .resume(root, launch.exe, remaining)
            .map_err(|_| StartFailed {
                needs_end: true,
                changed: guard.reply.borrow().get(OFFER) == Some(&CHANGED) || !launch.exe.current(),
            })?;
        self.membership.admit(root, watch);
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
    sent_to: Option<AuditToken>,
    reply: RefCell<Vec<u8>>,
    status: Cell<Option<Completion>>,
}

impl Guard {
    fn spawn(
        cwd: &std::path::Path,
        lock: &claude::Lock,
        remaining: &dyn Fn() -> Option<Duration>,
    ) -> io::Result<(Self, StandardPipes)> {
        let exe = std::env::current_exe()?;
        #[cfg(not(test))]
        let args = [OsString::from(crate::CLAUDE_GUARD)];
        #[cfg(test)]
        let args = tests::GUARD.map(OsString::from);
        let start: Launch<'_> = Launch {
            exe: &exe,
            args: &args,
            cwd,
            env: &[],
            stdio: Stdio::Piped,
            jobs: &[],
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
        Ok((guard, (Some(stdin), Some(stdout), Some(stderr))))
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
            sent_to: None,
            reply: RefCell::new(Vec::with_capacity(REPLY)),
            status: Cell::new(None),
        })
    }

    fn send(&mut self, request: &[u8], left: &dyn Fn() -> Option<Duration>) -> io::Result<()> {
        let pid = self.pid.as_raw_pid().cast_unsigned();
        self.sent_to = Some(handoff::send(&self.control, pid, request, left)?);
        Ok(())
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
        let current = peer(&self.control)?;
        if self
            .sent_to
            .as_ref()
            .is_none_or(|guard| !guard.same_execution(&current))
            || !image.matches(root)
        {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let until = left().and_then(qpc_at).ok_or(io::ErrorKind::Interrupted)?;
        self.control.write_all(&until.to_ne_bytes())?;
        self.read_through(OFFER + 1, left)?;
        match self.reply.borrow()[OFFER] {
            1 => Ok(()),
            CHANGED => Err(io::ErrorKind::PermissionDenied.into()),
            _ => Err(io::ErrorKind::InvalidData.into()),
        }
    }

    fn wait(&self, by: Instant) -> io::Result<Option<ExitStatus>> {
        if let Some(status) = self.status.get() {
            return status.map_err(Into::into);
        }
        let result = reap(self.pid, by)?;
        if self.sent_to.is_none() {
            self.status.set(Some(Ok(None)));
            return Ok(None);
        }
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

/// Supervises one suspended launch for the authenticated parent on the inherited control socket.
///
/// # Errors
/// Refuses unsupported starts, failed admission and unconfirmed retirement.
pub fn serve_claude_guard(lock: &File, pipes: [File; 3]) -> io::Result<()> {
    use rustix::fs::{OFlags, fcntl_getfl};
    use rustix::net::{SocketType, sockopt};

    if !crate::platform::admits_parent_bound(kumochi_protocol::constants::ProductIdentity::ACTIVE) {
        return Err(io::ErrorKind::Unsupported.into());
    }
    let mut control = UnixStream::from(io::stdin().as_fd().try_clone_to_owned()?);
    if sockopt::socket_type(&control)? != SocketType::STREAM
        || !fcntl_getfl(&control)?.contains(OFlags::NONBLOCK)
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    control.peer_addr()?;
    sockopt::set_socket_nosigpipe(&control, true)?;
    let by = Instant::now() + EMPTY_TIMEOUT;
    let (decision, lifetime) = DecisionWatch::arm().map_err(|_| io::ErrorKind::PermissionDenied)?;
    let parent = handoff::authenticate(&control, decision.pid())?;
    let live =
        || decision.terminal().is_ok_and(|gone| !gone) && lifetime.exited().is_ok_and(|gone| !gone);
    let admitting = || {
        live()
            .then(|| by.checked_duration_since(Instant::now()))
            .flatten()
    };
    let Ok(request) = Invocation::receive(&control, &admitting) else {
        return control.write_all(&[0]);
    };
    let Ok(cwd) = std::env::current_dir() else {
        return control.write_all(&[0]);
    };
    if !peer(&control).is_ok_and(|token| token.same_execution(&parent))
        || !open(&control)
        || !request.image.current()
    {
        return control.write_all(&[0]);
    }
    let cli = request
        .data
        .launch(request.image.path(), &cwd, Stdio::Piped);
    umask(Mode::from_bits_truncate(0o077));
    let files = [
        pipes[0].as_fd(),
        pipes[1].as_fd(),
        pipes[2].as_fd(),
        lock.as_fd(),
    ];
    let Ok(root) = spawn(&cli, &files, Role::SuspendedCli, &admitting) else {
        return control.write_all(&[0]);
    };
    drop(pipes);
    let mut answer = 0;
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
        if !request.image.matches(root) {
            answer = CHANGED;
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        if !peer(&control)?.same_execution(&parent)
            || admitting().is_none()
            || !open(&control)
            || qpc_left(deadline).is_none()
        {
            return Err(io::ErrorKind::Interrupted.into());
        }
        kill_process(root, Signal::CONT)?;
        answer = 1;
        Ok::<_, io::Error>(deadline)
    })();
    if control.write_all(&[answer]).is_ok()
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
