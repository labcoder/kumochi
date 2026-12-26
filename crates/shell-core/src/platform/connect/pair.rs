//! The macOS pair route: starts a parent-bound brain as the shell's child and connects over its
//! socket pair, under the child's custody.

use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use kumochi_protocol::BUILD_ID;
use kumochi_protocol::constants::ParentBoundStart;
use kumochi_protocol::frame::FrameError;
use kumochi_protocol::message::{AudioSession, ControlToShell, Hello, IssueSession};
use kumochi_storage::{InstanceItem, Role};

use super::{
    Connection, Failed, HANDSHAKE_TIMEOUT, LinkError, check_attempt, handshake_pair, not_spawned,
};
use crate::instance::FirstTouchError;
use crate::link::{AtReady, DrawingText, ReadyAccess};

impl LinkError {
    pub(super) fn after_settlement(self, settled: crate::platform::child::Settled) -> Self {
        use crate::platform::child::{Exit, Settled};

        let Settled::Reaped(Exit::Code(code)) = settled else {
            return self;
        };
        if matches!(self, Self::FirstTouch(_)) {
            return self;
        }
        Self::exited(code).unwrap_or(self)
    }
}

/// Admits this process to the instance item as the shell, then starts a parent-bound brain as its
/// child and connects over its pair, all by `deadline`: READY, then `at_ready` when there is one,
/// then the item from the Keychain, then the initiator. Returns the connection and the child's
/// owner, which retires the child when dropped.
///
/// # Errors
/// `Item`, with no child started, when this shell isn't entitled to the item, `Quitting` when Quit
/// came first, `Launch` when no child started, `Busy` when the child exited as another session's
/// brain holds this user's instance, or why the pair failed.
#[expect(
    clippy::too_many_arguments,
    reason = "the pair attempt's brain, identity, deadline, metrics, first touch and replay"
)]
pub(crate) fn connect_pair(
    brain: &Path,
    word: Arc<crate::platform::SpawnWord>,
    channel: kumochi_session::Channel,
    audio: AudioSession,
    repair_of: Option<IssueSession>,
    deadline: Instant,
    text_metrics: impl FnOnce(Instant) -> DrawingText,
    at_ready: Option<&AtReady>,
    start: ParentBoundStart,
) -> Result<(Connection, crate::platform::child::ChildOwner), Failed> {
    check_attempt(Some(deadline)).map_err(not_spawned)?;
    let item =
        InstanceItem::admit(Role::Shell).map_err(|error| not_spawned(LinkError::Item(error)))?;
    check_attempt(Some(deadline)).map_err(not_spawned)?;
    connect_pair_with(
        |by| crate::platform::unix::child::start_brain(brain, word, start, by),
        crate::platform::unix::core_dumps::limit_core_dumps,
        || at_ready.map_or(Ok(ReadyAccess::Ordinary), AtReady::run),
        |into| item.read(into),
        channel,
        audio,
        repair_of,
        deadline,
        text_metrics,
    )
}

/// [`connect_pair`] with its spawn, its core-dump limit, its first touch and its item read
/// supplied. A failure after the spawn settles the child before it returns, so no later attempt
/// starts beside it. A reaped startup exit names the refusal unless first touch refused first,
/// and a transport timeout past the deadline is `ConnectExpired`. From the spawn on, custody
/// ending shuts the ends down so every wait returns, and once connected it aborts both legs: a
/// peer that keeps its ends open can't hold either. No connection is handed over once custody has
/// ended, and a failed attempt shuts its ends down before it settles.
#[expect(
    clippy::too_many_arguments,
    reason = "the pair attempt's identity, deadline and its four injected platform calls"
)]
pub(in crate::platform) fn connect_pair_with(
    start: impl FnOnce(
        Instant,
    ) -> Result<
        (
            crate::platform::child::ChildOwner,
            crate::platform::unix::pair::ShellEnds,
        ),
        crate::platform::unix::child::NotStarted,
    >,
    harden: impl FnOnce() -> std::io::Result<()>,
    at_ready: impl FnOnce() -> Result<ReadyAccess, FirstTouchError>,
    read_item: impl FnOnce(
        &mut [u8; kumochi_session::SECRET_LEN],
    ) -> Result<(), kumochi_storage::ItemError>,
    channel: kumochi_session::Channel,
    audio: AudioSession,
    repair_of: Option<IssueSession>,
    deadline: Instant,
    text_metrics: impl FnOnce(Instant) -> DrawingText,
) -> Result<(Connection, crate::platform::child::ChildOwner), Failed> {
    use crate::platform::child::Unconnected;
    let (owner, ends) = start(deadline).map_err(|error| {
        let child = if matches!(error, crate::platform::unix::child::NotStarted::Pending) {
            Unconnected::Pending
        } else {
            Unconnected::NotSpawned
        };
        Failed {
            error: not_started(error, deadline),
            child: Some(child),
        }
    })?;
    let mut held = None;
    let connected = ends
        .control
        .try_clone()
        .and_then(|control| Ok([control, ends.data.try_clone()?]))
        .map_err(LinkError::Io)
        .and_then(|duplicates| {
            // Weak, so a failed attempt's ends close with it, not when custody ends.
            let shut = Arc::downgrade(held.insert(Arc::new(duplicates)));
            owner.on_settled(move || {
                if let Some(ends) = shut.upgrade() {
                    shut_down(&ends);
                }
            });
            check_attempt(Some(deadline))?;
            after_ready(
                ends,
                channel,
                audio,
                repair_of,
                deadline,
                text_metrics,
                harden,
                at_ready,
                read_item,
                || owner.has_ended(),
            )
        })
        .and_then(|connection| {
            let legs = [&connection.control, &connection.data].map(Arc::downgrade);
            // In place of the shutdown, which has run already if custody has ended.
            owner.on_settled(move || {
                for leg in legs.iter().filter_map(std::sync::Weak::upgrade) {
                    leg.abort();
                }
            });
            if owner.has_ended() {
                return Err(LinkError::Custody);
            }
            Ok(connection)
        });
    match connected {
        Ok(connection) => Ok((connection, owner)),
        Err(error) => {
            let error = match error {
                LinkError::Io(error) | LinkError::Frame(FrameError::Io(error))
                    if error.kind() == std::io::ErrorKind::TimedOut
                        && Instant::now() >= deadline =>
                {
                    LinkError::ConnectExpired
                }
                error => error,
            };
            // The brain sees EOF now, so a child that exits on it is reaped, not killed.
            if let Some(ends) = &held {
                shut_down(ends);
            }
            let settled = owner.settle();
            Err(Failed {
                error: error.after_settlement(settled),
                child: Some(Unconnected::Settled(settled)),
            })
        }
    }
}

/// Shuts down both of the shell's ends, so every wait on them returns and the brain sees EOF.
fn shut_down(ends: &[std::os::unix::net::UnixStream; 2]) {
    for end in ends {
        // An end that's already shut down has nothing left to wake.
        let _shut = end.shutdown(std::net::Shutdown::Both);
    }
}

/// Waits for the brain's READY byte, then turns off core dumps with `harden`, then runs first
/// touch with `at_ready`, then reads the instance capability with `read_item`, then runs
/// [`over_pair`]. Nothing is written and the item isn't read until READY arrives, and a wrong byte
/// or the stream ending is `Rejected`. A failed `harden` is `Harden` and a refused `at_ready` is
/// `FirstTouch`; neither reads the item. The deadline and custody are checked on each side of
/// first touch and of the item read, so an answer from either past them doesn't count.
#[expect(
    clippy::too_many_arguments,
    reason = "the pair attempt's ends, identity, deadline, custody and its three platform calls"
)]
pub(in crate::platform) fn after_ready(
    ends: crate::platform::unix::pair::ShellEnds,
    channel: kumochi_session::Channel,
    audio: AudioSession,
    repair_of: Option<IssueSession>,
    deadline: Instant,
    text_metrics: impl FnOnce(Instant) -> DrawingText,
    harden: impl FnOnce() -> std::io::Result<()>,
    at_ready: impl FnOnce() -> Result<ReadyAccess, FirstTouchError>,
    read_item: impl FnOnce(
        &mut [u8; kumochi_session::SECRET_LEN],
    ) -> Result<(), kumochi_storage::ItemError>,
    ended: impl Fn() -> bool,
) -> Result<Connection, LinkError> {
    use kumochi_protocol::constants::SESSION_READY;
    let in_custody = || {
        if ended() {
            return Err(LinkError::Custody);
        }
        Ok(())
    };
    match crate::platform::unix::leg::read_ready(&ends, deadline) {
        Ok(Some(SESSION_READY)) => {}
        Ok(_) => return Err(LinkError::Rejected),
        Err(error) if error.kind() == std::io::ErrorKind::TimedOut => {
            return Err(LinkError::ConnectExpired);
        }
        Err(error) => return Err(LinkError::Io(error)),
    }
    // Before the secret exists, so no core dump of this process can hold it.
    harden().map_err(|_| LinkError::Harden)?;
    check_attempt(Some(deadline))?;
    in_custody()?;
    // The shell's lock comes before the item, so a refused first touch reads nothing.
    let touched = at_ready();
    // Before the fences, so an allocation that stalls past either can't start the read.
    let mut secret = crate::platform::unix::leg::Secret::zeroed();
    // First touch can outlast the attempt too, so its answer counts only within the fences.
    check_attempt(Some(deadline))?;
    in_custody()?;
    let access = touched.map_err(LinkError::FirstTouch)?;
    let read = read_item(secret.bytes_mut());
    // The Keychain call can outlast the attempt, so its answer counts only within the deadline.
    check_attempt(Some(deadline))?;
    in_custody()?;
    read.map_err(LinkError::Item)?;
    over_pair(
        ends,
        secret,
        channel,
        audio,
        repair_of,
        deadline,
        text_metrics(deadline),
        access,
    )
}

/// Why the attempt ends when no child started: a spawn report still pending at the attempt's
/// deadline is that deadline, not a launch failure.
pub(in crate::platform) fn not_started(
    error: crate::platform::unix::child::NotStarted,
    deadline: Instant,
) -> LinkError {
    use crate::platform::child::Refusal;
    use crate::platform::unix::child::NotStarted;
    match error {
        NotStarted::Refused(Refusal::Quitting) => LinkError::Quitting,
        NotStarted::Refused(Refusal::Spawn(error)) => LinkError::Launch(error),
        NotStarted::Refused(Refusal::Claimed | Refusal::AutoReap) => {
            LinkError::Launch(std::io::ErrorKind::ResourceBusy.into())
        }
        NotStarted::Pending if Instant::now() >= deadline => LinkError::ConnectExpired,
        NotStarted::Pending => LinkError::Launch(std::io::ErrorKind::TimedOut.into()),
    }
}

/// The session path's attempt: the initiator, both greetings with the zero placeholder and the
/// brain's `ShellTuning`, and then the next control frame, which must be Settings, or a
/// maintenance start's `ProfileErase`. The runtime sends Settings first once it has committed, so
/// it's the attempt's completion point. It stays in the control leg, so the link reads it first
/// and in order.
#[expect(
    clippy::too_many_arguments,
    reason = "the attempt carries the first touch verdict"
)]
pub(in crate::platform) fn over_pair(
    ends: crate::platform::unix::pair::ShellEnds,
    secret: crate::platform::unix::leg::Secret,
    channel: kumochi_session::Channel,
    audio: AudioSession,
    repair_of: Option<IssueSession>,
    deadline: Instant,
    drawing: DrawingText,
    access: ReadyAccess,
) -> Result<Connection, LinkError> {
    let (control, data) = crate::platform::unix::leg::initiate(ends, secret, channel, deadline)
        .map_err(LinkError::Io)?;
    let hello = Hello::session(BUILD_ID.to_owned());
    let connection = handshake_pair(
        control,
        hello,
        audio,
        repair_of,
        Some(deadline),
        drawing,
        || Ok(data),
    )?;
    let phase = deadline.min(Instant::now() + HANDSHAKE_TIMEOUT);
    let settings = connection.control.peek_control(phase);
    connection.control.set_timeout(None);
    check_attempt(Some(deadline))?;
    if Instant::now() >= phase {
        return Err(LinkError::Io(std::io::ErrorKind::TimedOut.into()));
    }
    match (access, settings?) {
        (
            ReadyAccess::Ordinary,
            Some(
                ControlToShell::Settings { .. }
                | ControlToShell::ProfileErase { request: None, .. },
            ),
        )
        | (
            ReadyAccess::MaintenanceOnly,
            Some(ControlToShell::ProfileErase {
                request: None,
                state: kumochi_protocol::message::EraseState::Erasing,
            }),
        ) => Ok(connection),
        (ReadyAccess::MaintenanceOnly, _) => Err(LinkError::FirstTouch(FirstTouchError::Log)),
        _ => Err(LinkError::Rejected),
    }
}
