//! A macOS leaf worker ends with the brain that started it. Darwin has no Job Object to end it,
//! so the worker watches its parent itself: armed before it serves, and `_exit` on any loss.

use std::future::{Future, pending};
use std::io;
use std::os::fd::{AsRawFd as _, BorrowedFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::thread;
use std::time::Instant;

use rustix::fs::FileType;
use rustix::net::{SocketType, sockopt};
use rustix::process::{Pid, getpgid, getpgrp, getpid, getsid};
use tokio::runtime;
use tokio::sync::{oneshot, watch};

use super::parent::DecisionWatch;
use crate::platform::unix::process::LeafRole;
use crate::shell_process::{Unconfirmed, Verdict};

pub(in crate::platform) mod channel;
pub(super) mod parent_code;

use channel::{ADMISSION_FD, ADMIT_WAIT, Channel, LOCK_FD, Nonce};
use parent_code::{AuditToken, code_matches, peer};

/// Only the authenticated bootstrap can make a seat.
#[derive(PartialEq, Eq)]
#[cfg_attr(test, derive(Debug))]
pub(in crate::platform) struct Seat {
    parent: AuditToken,
    role: LeafRole,
    launch: u64,
}

impl Seat {
    pub(super) fn parent_code(
        &self,
    ) -> Option<security_framework::os::macos::code_signing::SecCode> {
        parent_code::guest(&self.parent)
    }

    pub(super) fn speech_lock(&self) -> io::Result<BorrowedFd<'_>> {
        if self.role != LeafRole::Speech {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        // SAFETY: admission checked the inherited regular file, held until process exit.
        Ok(unsafe { BorrowedFd::borrow_raw(LOCK_FD) })
    }

    #[cfg(speech_leaf_fixture)]
    pub(super) fn speech_lock_path(&self) -> io::Result<std::path::PathBuf> {
        use std::os::unix::ffi::OsStrExt as _;

        let name = rustix::fs::getpath(self.speech_lock()?)?;
        Ok(std::ffi::OsStr::from_bytes(name.to_bytes()).into())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Refusal {
    ParentEnded,
    Unverified,
}

impl Refusal {
    const fn status(self) -> libc::c_int {
        match self {
            Self::ParentEnded => 70,
            Self::Unverified => 76,
        }
    }
}

pub(in crate::platform) fn admit(role: LeafRole, socket: OwnedFd) -> Seat {
    admit_or_exit(claim(role, socket))
}

fn admit_or_exit(result: Result<Seat, Refusal>) -> Seat {
    match result {
        Ok(seat) => seat,
        Err(refusal) => end(refusal),
    }
}

fn claim(role: LeafRole, socket: OwnedFd) -> Result<Seat, Refusal> {
    let by = Instant::now() + ADMIT_WAIT;
    let socket = inherited_socket(socket).map_err(|_| Refusal::Unverified)?;
    let (decision, lifetime) = DecisionWatch::arm().map_err(|_| Refusal::Unverified)?;
    let (completed, waiting) = oneshot::channel();
    end_on_verdict(
        lifetime.receiver(),
        expire_unless_complete(by, waiting),
        move |verdict| {
            let _held = lifetime;
            end(match verdict {
                Some(Verdict::Exited) => Refusal::ParentEnded,
                _ => Refusal::Unverified,
            });
        },
    )
    .map_err(|_| Refusal::Unverified)?;
    let parent = decision.pid();
    let terminal = || parent_ended(&decision);
    let result = (|| {
        let pid = i32::try_from(parent)
            .ok()
            .and_then(Pid::from_raw)
            .ok_or(Refusal::Unverified)?;
        let session = getsid(None).map_err(|_| Refusal::Unverified)?;
        if getsid(Some(pid)) != Ok(session) || getpgid(Some(pid)) != Ok(getpgrp()) {
            return Err(Refusal::Unverified);
        }
        let mut nonce = Nonce::default();
        getrandom::fill(&mut nonce).map_err(|_| Refusal::Unverified)?;
        exchange(
            Channel::new(socket, by),
            (parent, role),
            nonce,
            peer,
            std::env::current_exe,
            code_matches,
            terminal,
        )
    })();
    if result == Err(Refusal::Unverified) && terminal() == Ok(true) {
        return Err(Refusal::ParentEnded);
    }
    if result.is_ok() {
        completed.send(()).ok();
    }
    result
}

fn parent_ended(decision: &DecisionWatch) -> Result<bool, Refusal> {
    decision.terminal().map_err(|_| Refusal::Unverified)
}

fn exchange(
    channel: Channel,
    (parent, role): (u32, LeafRole),
    nonce: Nonce,
    mut peer: impl FnMut(&UnixStream) -> io::Result<AuditToken>,
    image: impl FnOnce() -> io::Result<std::path::PathBuf>,
    code_matches: impl FnOnce(&AuditToken) -> bool,
    terminal: impl FnOnce() -> Result<bool, Refusal>,
) -> Result<Seat, Refusal> {
    let record = channel.challenge(nonce).map_err(|_| Refusal::Unverified)?;
    let seen = peer(channel.socket()).map_err(|_| Refusal::Unverified)?;
    if seen.pid() != parent {
        return Err(Refusal::Unverified);
    }
    let signed = || code_matches(&seen);
    let verified = match role {
        LeafRole::Speech => {
            image().is_ok_and(|path| super::speech_package::parent_matches(&path, signed))
        }
        LeafRole::Screen => signed(),
    };
    if !verified {
        return Err(Refusal::Unverified);
    }
    let launch = channel::agreed(nonce, role, record).ok_or(Refusal::Unverified)?;
    let last = peer(channel.socket());
    if terminal()? {
        return Err(Refusal::ParentEnded);
    }
    if !last.is_ok_and(|last| last.same_execution(&seen)) {
        return Err(Refusal::Unverified);
    }
    channel.acknowledge().map_err(|_| Refusal::Unverified)?;
    Ok(Seat {
        parent: seen,
        role,
        launch,
    })
}

fn inherited_socket(socket: OwnedFd) -> io::Result<UnixStream> {
    if socket.as_raw_fd() != ADMISSION_FD {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let expected = [
        FileType::Fifo,
        FileType::Fifo,
        FileType::CharacterDevice,
        FileType::Socket,
        FileType::RegularFile,
    ];
    let mut entries = [libc::proc_fdinfo {
        proc_fd: -1,
        proc_fdtype: 0,
    }; 6];
    let capacity = i32::try_from(size_of_val(&entries)).map_err(|_| io::ErrorKind::InvalidData)?;
    // SAFETY: entries is writable for capacity bytes and the query is for this process.
    let bytes = unsafe {
        libc::proc_pidinfo(
            getpid().as_raw_pid(),
            libc::PROC_PIDLISTFDS,
            0,
            entries.as_mut_ptr().cast(),
            capacity,
        )
    };
    if usize::try_from(bytes).ok() != Some(size_of::<libc::proc_fdinfo>() * expected.len()) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    for (fd, kind) in (0..=LOCK_FD).zip(expected) {
        if !entries.iter().any(|entry| entry.proc_fd == fd) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut stat = std::mem::MaybeUninit::uninit();
        // SAFETY: stat is writable for one Darwin stat; a closed fd returns an error.
        if unsafe { libc::fstat(fd, stat.as_mut_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: successful fstat initialized stat.
        let stat = unsafe { stat.assume_init() };
        if FileType::from_raw_mode(stat.st_mode) != kind {
            return Err(io::ErrorKind::InvalidData.into());
        }
    }
    let socket = UnixStream::from(socket);
    if sockopt::socket_type(&socket)? != SocketType::STREAM {
        return Err(io::ErrorKind::InvalidData.into());
    }
    socket.peer_addr()?;
    sockopt::set_socket_nosigpipe(&socket, true)?;
    Ok(socket)
}

async fn expire_unless_complete(by: Instant, waiting: oneshot::Receiver<()>) {
    let by = by.into();
    match tokio::time::timeout_at(by, waiting).await {
        Ok(Ok(())) => pending().await,
        Ok(Err(_)) => tokio::time::sleep_until(by).await,
        Err(_) => {}
    }
}

/// The monitor owns the clock as well as the watch; a stalled signing check cannot keep a leaf.
fn end_on_verdict(
    mut loss: watch::Receiver<Verdict>,
    expires: impl Future<Output = ()> + Send + 'static,
    end: impl FnOnce(Option<Verdict>) + Send + 'static,
) -> Result<(), Unconfirmed> {
    let thread_error = |error: std::io::Error| Unconfirmed::Thread(error.raw_os_error());
    let waiter = runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .map_err(thread_error)?;
    thread::Builder::new()
        .name("brain-bond".into())
        .spawn(move || {
            end(waiter.block_on(async {
                tokio::select! {
                    biased;
                    verdict = Verdict::wait(&mut loss) => Some(verdict),
                    () = expires => None,
                }
            }));
        })
        .map_err(thread_error)?;
    Ok(())
}

fn end(refusal: Refusal) -> ! {
    // SAFETY: _exit only takes a status and is async-signal-safe and thread-safe; it ends every
    // thread without running exit handlers, so nothing another thread holds is torn down mid-use.
    unsafe { libc::_exit(refusal.status()) }
}

#[cfg(test)]
pub(super) mod tests;
