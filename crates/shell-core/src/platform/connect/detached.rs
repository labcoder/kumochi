//! The detached route: finds the brain's named pipes, or starts the brain once and retries until
//! the deadline. Windows serves it; other non-macOS systems reach the unsupported pipe.

use std::cell::LazyCell;
use std::path::Path;
use std::thread;
use std::time::Instant;

use kumochi_protocol::BUILD_ID;
use kumochi_protocol::frame::Pipe;
use kumochi_protocol::message::{AudioSession, Hello, IssueSession};

use super::{
    Connection, HANDSHAKE_TIMEOUT, HandshakeIo, LINK_LOG_TARGET, LinkError, RETRY_DELAY,
    check_attempt, handshake_pair, welcome, write_control_hello,
};
use crate::credential;
use crate::link::{DrawingText, TextWait};
use crate::platform::{PipeClient, launch_detached};

/// `ERROR_PIPE_BUSY`: the pipe exists but another client holds it.
const PIPE_BUSY: i32 = 231;

/// Connects, starting the brain once if none answers. Legacy uses the deadline for retries;
/// `QueuedRequired` uses it as a hard deadline for the whole attempt.
#[expect(
    clippy::too_many_arguments,
    reason = "the link supplies the pair identity, deadline and existing callbacks"
)]
pub(crate) fn connect_brain(
    brain: &Path,
    session: u32,
    audio: AudioSession,
    repair_of: Option<IssueSession>,
    deadline: Instant,
    quitting: impl Fn() -> bool,
    quit_parked: impl Fn(&PipeClient),
    text: TextWait<'_>,
) -> Result<Connection, LinkError> {
    let mut missing =
        text.sample.pending.is_some() && PipeClient::missing(&Pipe::Control.name(session));
    let drawing = LazyCell::new(|| text.settle());
    connect_with(
        deadline,
        quitting,
        quit_parked,
        |attempt| {
            if std::mem::take(&mut missing) {
                return Err(LinkError::NoBrain);
            }
            let drawing = drawing.as_ref().ok_or(LinkError::Quitting)?;
            handshake(brain, session, audio, repair_of, attempt, drawing)
        },
        || {
            launch_detached(brain).map(|mut child| {
                move || {
                    child
                        .try_wait()
                        .ok()
                        .flatten()
                        .and_then(|status| status.code())
                }
            })
        },
    )
}

/// [`connect_brain`] with its handshake and launch supplied. `launch` returns a poll of the
/// started brain's exit code, `None` while it runs; after any failed handshake an exit code the
/// brain refuses with, such as a busy profile or a full store, ends the attempt with
/// its refusal, and any other keeps retrying until the deadline.
pub(crate) fn connect_with<Exit: FnMut() -> Option<i32>>(
    deadline: Instant,
    quitting: impl Fn() -> bool,
    quit_parked: impl Fn(&PipeClient),
    mut handshake: impl FnMut(Option<Instant>) -> Result<Connection, LinkError>,
    mut launch: impl FnMut() -> std::io::Result<Exit>,
) -> Result<Connection, LinkError> {
    let attempt = Some(deadline);
    let mut launched: Option<Exit> = None;
    let mut exited = false;
    let mut mixed = false;
    loop {
        check_attempt(attempt)?;
        let error = match handshake(attempt) {
            Ok(connection) if check_attempt(attempt).is_err() => {
                if quitting() {
                    quit_parked(&connection.control);
                }
                return Err(LinkError::ConnectExpired);
            }
            Ok(connection) => return Ok(connection),
            Err(LinkError::NoBrain) if quitting() && launched.is_none() => {
                return Err(LinkError::Quitting);
            }
            Err(LinkError::NoBrain) if launched.is_none() => {
                check_attempt(attempt)?;
                launched = Some(launch().map_err(LinkError::Launch)?);
                exited = false;
                continue;
            }
            // That brain exits by itself; start ours once its pipe is gone. The first to say so
            // after a start can be an older one still leaving. The second is the one beside this
            // shell, which no retry changes.
            Err(LinkError::BuildMismatch) => {
                if launched.take().is_some() && std::mem::replace(&mut mixed, true) {
                    return Err(LinkError::MixedPair);
                }
                LinkError::BuildMismatch
            }
            Err(error @ (LinkError::NotOurBrain | LinkError::Quitting)) => {
                return Err(error);
            }
            Err(error) => error,
        };
        // Our brain refused by its exit code, such as a busy profile or a full store; no retry
        // changes that.
        if !exited && let Some(code) = launched.as_mut().and_then(|exit| exit()) {
            exited = true;
            tracing::info!(target: LINK_LOG_TARGET, code = format_args!("{code:#010x}"), "brain exited during startup");
            if let Some(refused) = LinkError::exited(code) {
                return Err(refused);
            }
        }
        // A brain we started is kept so it can be told to quit; otherwise nothing waits on us.
        if quitting() && launched.is_none() {
            return Err(LinkError::Quitting);
        }
        if Instant::now() >= deadline {
            return Err(error);
        }
        let (kind, os_code) = error.diagnostic();
        tracing::debug!(target: LINK_LOG_TARGET, kind, os_code, "retrying");
        thread::sleep(attempt.map_or(RETRY_DELAY, |end| {
            RETRY_DELAY.min(end.saturating_duration_since(Instant::now()))
        }));
    }
}

fn handshake(
    brain: &Path,
    session: u32,
    audio: AudioSession,
    repair_of: Option<IssueSession>,
    attempt: Option<Instant>,
    drawing: &DrawingText,
) -> Result<Connection, LinkError> {
    let open_control = || {
        let control = open_for(
            &Pipe::Control.name(session),
            brain,
            attempt,
            Server::Control,
        )?;
        // A brain that hangs mid-handshake must not hang the shell with it.
        control.set_timeout(Some(HANDSHAKE_TIMEOUT));
        Ok(control)
    };
    let control = open_control()?;
    let hello = Hello {
        build_id: BUILD_ID.to_owned(),
        capability: credential::read(session)?,
    };
    handshake_or_probe(
        control,
        hello,
        audio,
        repair_of,
        attempt,
        drawing.clone(),
        || open(&Pipe::Data.name(session), brain, attempt),
        open_control,
    )
}

/// A brain built before the queued greeting can't decode it, so it closes without saying it is
/// from another build. After a queued greeting goes unanswered, the Legacy Hello every build reads
/// asks again on a fresh control leg, so such a brain answers `BuildMismatch` and exits. Any
/// other answer stays a refusal: the probe never opens a data leg or starts a Legacy session.
#[expect(
    clippy::too_many_arguments,
    reason = "the handshake's own arguments plus the leg the probe reopens"
)]
pub(super) fn handshake_or_probe(
    control: PipeClient,
    hello: Hello,
    audio: AudioSession,
    repair_of: Option<IssueSession>,
    attempt: Option<Instant>,
    drawing: DrawingText,
    open_data: impl FnOnce() -> Result<PipeClient, LinkError>,
    reopen_control: impl FnOnce() -> Result<PipeClient, LinkError>,
) -> Result<Connection, LinkError> {
    match handshake_pair(
        control,
        hello.clone(),
        audio,
        repair_of,
        attempt,
        drawing,
        open_data,
    ) {
        Err(LinkError::Rejected) if audio == AudioSession::QueuedRequired => {
            let control = reopen_control()?;
            let limit = Instant::now() + HANDSHAKE_TIMEOUT;
            let mut probe =
                HandshakeIo(&control, Some(attempt.map_or(limit, |end| end.min(limit))));
            write_control_hello(&mut probe, hello, AudioSession::Legacy, None)?;
            match welcome(&mut probe) {
                Err(LinkError::BuildMismatch) => Err(LinkError::BuildMismatch),
                _ => Err(LinkError::Rejected),
            }
        }
        result => result,
    }
}

/// Opens a pipe and checks that the brain beside the shell serves it.
pub(crate) fn open(
    name: &str,
    brain: &Path,
    attempt: Option<Instant>,
) -> Result<PipeClient, LinkError> {
    open_for(name, brain, attempt, Server::Ordinary)
}

#[derive(Clone, Copy)]
pub(super) enum Server {
    Ordinary,
    Control,
    #[cfg(windows)]
    Gate(u32),
}

pub(super) fn open_for(
    name: &str,
    brain: &Path,
    attempt: Option<Instant>,
    server: Server,
) -> Result<PipeClient, LinkError> {
    check_attempt(attempt)?;
    let pipe = PipeClient::open(name).map_err(|error| match error.raw_os_error() {
        _ if error.kind() == std::io::ErrorKind::NotFound => LinkError::NoBrain,
        Some(PIPE_BUSY) => LinkError::PipeBusy,
        _ => LinkError::Io(error),
    })?;
    check_attempt(attempt)?;
    #[cfg(windows)]
    let mut pipe = pipe;
    let image = match server {
        #[cfg(windows)]
        Server::Gate(pid) => {
            super::gate::gate_server(&pipe, pid)?;
            pipe.server_image()
        }
        #[cfg(windows)]
        Server::Control if crate::platform::key_sealer::KeySealer::ENABLED => {
            pipe.key_server_image()
        }
        Server::Ordinary | Server::Control => pipe.server_image(),
    }
    .map_err(LinkError::Io)?;
    if !image.as_os_str().eq_ignore_ascii_case(brain.as_os_str()) {
        return Err(LinkError::NotOurBrain);
    }
    check_attempt(attempt)?;
    Ok(pipe)
}
