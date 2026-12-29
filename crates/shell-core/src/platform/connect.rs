//! Finds or starts the brain and acquires both authenticated legs before link attendance. The
//! handshake, greeting and error taxonomy are shared; each launch route has its own module.

use std::io::{Read, Write};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use kumochi_protocol::BUILD_ID;
use kumochi_protocol::constants::ParentBoundStart;
use kumochi_protocol::frame::{self, FrameError, Pipe};
use kumochi_protocol::message::{
    AudioSession, ControlToBrain, ControlToShell, DataToBrain, Hello, IssueSession, ShellTuning,
    TextMetricsV1,
};

use super::PipeClient;
use crate::credential::CredentialError;
use crate::link::{AtReady, DrawingText, LinkState, Refusal};

#[cfg(not(target_os = "macos"))]
pub(super) mod detached;
#[cfg(windows)]
pub(super) mod gate;
#[cfg(target_os = "macos")]
pub(super) mod pair;

const LINK_LOG_TARGET: &str = concat!(env!("CARGO_CRATE_NAME"), "::link");

/// Pause between tries while the brain starts or rotates its capability.
pub(crate) const RETRY_DELAY: Duration = Duration::from_millis(50);
/// How long each handshake read or write may take.
pub(crate) const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);

/// A failed attempt: why, and what it knows of a child it may have started.
#[derive(Debug)]
pub(crate) struct Failed {
    pub(crate) error: LinkError,
    /// None when the attempt owns no child, as for a detached brain.
    pub(crate) child: Option<super::Unconnected>,
}

impl From<LinkError> for Failed {
    fn from(error: LinkError) -> Self {
        Self { error, child: None }
    }
}

/// Why a connection attempt failed.
#[derive(Debug, thiserror::Error)]
pub(crate) enum LinkError {
    #[cfg(not(target_os = "macos"))]
    #[error("no brain pipe")]
    NoBrain,
    #[cfg(not(target_os = "macos"))]
    #[error("the brain pipe is busy")]
    PipeBusy,
    /// The brain we started exited because another session or program holds its profile.
    #[error("the brain's profile is in use")]
    Busy,
    #[error("can't start the brain")]
    Launch(#[source] std::io::Error),
    #[cfg(not(target_os = "macos"))]
    #[error("the pipe isn't served by the brain beside the shell")]
    NotOurBrain,
    #[error("Credential Manager is full")]
    StoreFull,
    #[error("no capability yet")]
    Capability(#[from] CredentialError),
    #[error("the brain closed the connection during the handshake")]
    Rejected,
    #[error("missing or invalid shell tuning")]
    Tuning,
    #[error("the queued connection attempt expired")]
    ConnectExpired,
    #[error("the brain is from another build")]
    BuildMismatch,
    #[cfg(not(target_os = "macos"))]
    #[error("the brain beside the shell is from another build")]
    MixedPair,
    #[cfg(target_os = "macos")]
    #[error("can't read the instance item")]
    Item(#[source] kumochi_storage::ItemError),
    #[cfg(target_os = "macos")]
    #[error("can't turn off core dumps")]
    Harden,
    #[cfg(target_os = "macos")]
    #[error("the brain child's custody ended")]
    Custody,
    #[error("the brain refused its data folder as not private")]
    FolderUntrusted,
    #[error("the store is missing or empty after a purge")]
    StoreRetired,
    #[error("a profile erase may be pending")]
    EraseOwed,
    #[cfg(target_os = "macos")]
    #[error("first touch refused")]
    FirstTouch(#[source] crate::instance::FirstTouchError),
    #[error("quitting")]
    Quitting,
    #[error(transparent)]
    Frame(#[from] FrameError),
    #[error(transparent)]
    Io(std::io::Error),
}

impl LinkError {
    pub(crate) fn log_unreachable(&self) {
        let (kind, os_code) = self.diagnostic();
        tracing::error!(target: LINK_LOG_TARGET, kind, os_code, "can't reach the brain");
    }

    fn diagnostic(&self) -> (&'static str, Option<i32>) {
        match self {
            #[cfg(not(target_os = "macos"))]
            Self::NoBrain => ("no_brain", None),
            #[cfg(not(target_os = "macos"))]
            Self::PipeBusy => ("pipe_busy", None),
            Self::Busy => ("profile_busy", None),
            Self::Launch(error) => ("launch", error.raw_os_error()),
            #[cfg(not(target_os = "macos"))]
            Self::NotOurBrain => ("not_our_brain", None),
            Self::StoreFull => ("store_full", None),
            Self::Capability(_) => ("capability", None),
            Self::Rejected => ("rejected", None),
            Self::Tuning => ("tuning", None),
            Self::ConnectExpired => ("connect_expired", None),
            Self::BuildMismatch => ("build_mismatch", None),
            #[cfg(not(target_os = "macos"))]
            Self::MixedPair => ("mixed_pair", None),
            #[cfg(target_os = "macos")]
            Self::Item(kumochi_storage::ItemError::Failed(code)) => ("item", Some(*code)),
            #[cfg(target_os = "macos")]
            Self::Item(_) => ("item", None),
            #[cfg(target_os = "macos")]
            Self::Harden => ("harden", None),
            #[cfg(target_os = "macos")]
            Self::Custody => ("custody", None),
            Self::FolderUntrusted => ("folder_untrusted", None),
            Self::StoreRetired => ("store_retired", None),
            Self::EraseOwed => ("erase_owed", None),
            #[cfg(target_os = "macos")]
            Self::FirstTouch(_) => ("first_touch", None),
            Self::Quitting => ("quitting", None),
            Self::Frame(FrameError::TooLarge { .. }) => ("frame_too_large", None),
            Self::Frame(FrameError::Truncated) => ("frame_truncated", None),
            Self::Frame(FrameError::Malformed(_)) => ("frame_malformed", None),
            Self::Frame(FrameError::Io(error)) => ("frame_io", error.raw_os_error()),
            Self::Frame(FrameError::Chunks) => ("frame_chunks", None),
            Self::Io(error) => ("io", error.raw_os_error()),
        }
    }

    /// Whether this is the brain's own verdict, which a Quit doesn't make moot: a refused first
    /// touch or a brain that exited with a refusal of its own. A busy pipe is only this attempt's.
    pub(crate) fn definitive(&self) -> bool {
        match self {
            #[cfg(target_os = "macos")]
            Self::FirstTouch(_) => true,
            Self::Busy | Self::FolderUntrusted | Self::StoreRetired | Self::EraseOwed => true,
            _ => false,
        }
    }

    /// The refusal a link that doesn't relaunch ends on, by kind.
    pub(crate) fn refusal(&self) -> Refusal {
        match self {
            #[cfg(target_os = "macos")]
            Self::FirstTouch(error) => Refusal::FirstTouch(*error),
            Self::Busy => Refusal::BrainBusy,
            Self::FolderUntrusted => Refusal::FolderUntrusted,
            Self::StoreRetired => Refusal::StoreRetired,
            Self::EraseOwed => Refusal::EraseOwed,
            Self::ConnectExpired => Refusal::Expired,
            #[cfg(not(target_os = "macos"))]
            Self::MixedPair => Refusal::MixedPair,
            _ => Refusal::Connect,
        }
    }

    /// The refusal a brain we started names by its exit code, on every launch route. Each route's
    /// brain exits with only its own codes: the detached one a busy profile, a full store or an
    /// untrusted folder, the parent-bound one a busy profile, an untrusted folder, a retired store
    /// or an owed erase.
    fn exited(code: i32) -> Option<Self> {
        use kumochi_protocol::constants::{
            BRAIN_EXIT_BUSY, BRAIN_EXIT_ERASE_OWED, BRAIN_EXIT_FOLDER_UNTRUSTED,
            BRAIN_EXIT_STORE_FULL, BRAIN_EXIT_STORE_RETIRED,
        };

        match u8::try_from(code).ok()? {
            BRAIN_EXIT_BUSY => Some(Self::Busy),
            BRAIN_EXIT_STORE_FULL => Some(Self::StoreFull),
            BRAIN_EXIT_FOLDER_UNTRUSTED => Some(Self::FolderUntrusted),
            BRAIN_EXIT_STORE_RETIRED => Some(Self::StoreRetired),
            BRAIN_EXIT_ERASE_OWED => Some(Self::EraseOwed),
            _ => None,
        }
    }

    /// What a link that waits for Retry shows for this failure.
    pub(crate) fn state(&self) -> LinkState {
        match self {
            Self::StoreFull => LinkState::StoreFull,
            Self::Busy => LinkState::Busy,
            _ => LinkState::Failed,
        }
    }
}

/// An authenticated connection. Dropping it closes both pipes.
#[derive(Debug)]
pub(crate) struct Connection {
    pub(crate) control: Arc<PipeClient>,
    pub(crate) data: Arc<PipeClient>,
    pub(crate) issue_origin: IssueSession,
    pub(crate) drawing_font_family: Option<Arc<str>>,
    pub(crate) tuning: ShellTuning,
}

pub(crate) fn handshake_pair(
    control: PipeClient,
    hello: Hello,
    audio: AudioSession,
    repair_of: Option<IssueSession>,
    attempt: Option<Instant>,
    drawing: DrawingText,
    open_data: impl FnOnce() -> Result<PipeClient, LinkError>,
) -> Result<Connection, LinkError> {
    let limit = Instant::now() + HANDSHAKE_TIMEOUT;
    let deadline = Some(attempt.map_or(limit, |end| end.min(limit)));
    let mut handshake = HandshakeIo(&control, deadline);
    write_control_hello(&mut handshake, hello.clone(), audio, repair_of)?;
    let issue_origin = welcome(&mut handshake)?;
    check_attempt(deadline)?;
    let data = open_data()?;
    let mut data_handshake = HandshakeIo(&data, deadline);
    write_data_hello(&mut data_handshake, hello, audio, issue_origin)?;
    let profile = drawing.profile.filter(TextMetricsV1::valid);
    frame::write(
        &mut data_handshake,
        &DataToBrain::TextMetrics(profile),
        Pipe::Data,
    )?;
    let tuning = read_shell_tuning(&mut handshake, issue_origin)?;
    check_attempt(deadline)?;
    data.set_timeout(None);
    control.set_timeout(None);
    Ok(Connection {
        control: Arc::new(control),
        data: Arc::new(data),
        issue_origin,
        drawing_font_family: drawing.font_family,
        tuning,
    })
}

pub(crate) fn read_shell_tuning(
    control: &mut impl Read,
    origin: IssueSession,
) -> Result<ShellTuning, LinkError> {
    match frame::read(control, Pipe::Control)? {
        Some(ControlToShell::ShellTuning { session, tuning })
            if session == origin && tuning.valid() =>
        {
            Ok(tuning)
        }
        _ => Err(LinkError::Tuning),
    }
}

/// One attempt to reach the brain, by `deadline`: a detached brain over its pipes, or on macOS
/// a parent-bound child over its pair. Returns the connection and, only for a child, its owner,
/// which the link settles once the connection ends.
///
/// # Errors
/// Why the attempt failed and, for a child, how far it got; a child that started is settled
/// before the error returns.
#[expect(
    clippy::too_many_arguments,
    reason = "the link supplies the brain, its identity, deadline and existing callbacks"
)]
pub(crate) fn connect(
    brain: &Path,
    #[cfg_attr(
        target_os = "macos",
        expect(unused_variables, reason = "the pair has no names")
    )]
    session: u32,
    #[cfg_attr(
        not(any(windows, target_os = "macos")),
        expect(unused_variables, reason = "no native child on this platform")
    )]
    word: &Arc<super::SpawnWord>,
    audio: AudioSession,
    repair_of: Option<IssueSession>,
    deadline: Instant,
    #[cfg_attr(
        target_os = "macos",
        expect(unused_variables, reason = "the child's owner retires it after Quit")
    )]
    quitting: impl Fn() -> bool,
    #[cfg_attr(
        target_os = "macos",
        expect(unused_variables, reason = "the child's owner retires it after Quit")
    )]
    quit_parked: impl Fn(&PipeClient),
    text_metrics: impl FnMut(Instant) -> DrawingText,
    #[cfg_attr(
        not(target_os = "macos"),
        expect(unused_variables, reason = "only the pair has a READY")
    )]
    at_ready: Option<&AtReady>,
    #[cfg_attr(
        not(target_os = "macos"),
        expect(unused_variables, reason = "only the pair starts a child")
    )]
    start: ParentBoundStart,
) -> Result<(Connection, Option<super::ChildOwner>), Failed> {
    #[cfg(windows)]
    if kumochi_protocol::constants::SCOPED_GATE {
        return gate::connect_gate(
            brain,
            session,
            word,
            audio,
            deadline,
            quitting,
            text_metrics,
        );
    }
    #[cfg(not(target_os = "macos"))]
    {
        detached::connect_brain(
            brain,
            session,
            audio,
            repair_of,
            deadline,
            quitting,
            quit_parked,
            text_metrics,
        )
        .map(|connection| (connection, None))
        .map_err(Failed::from)
    }
    #[cfg(target_os = "macos")]
    {
        let channel =
            super::macos::channel().map_err(|error| not_spawned(LinkError::Launch(error)))?;
        pair::connect_pair(
            brain,
            Arc::clone(word),
            channel,
            audio,
            repair_of,
            deadline,
            text_metrics,
            at_ready,
            start,
        )
        .map(|(connection, owner)| (connection, Some(owner)))
    }
}

/// An attempt refused before any spawn.
#[cfg(any(windows, target_os = "macos"))]
fn not_spawned(error: LinkError) -> Failed {
    Failed {
        error,
        child: Some(super::Unconnected::NotSpawned),
    }
}

fn write_control_hello(
    writer: &mut impl Write,
    hello: Hello,
    audio: AudioSession,
    repair_of: Option<IssueSession>,
) -> Result<(), FrameError> {
    let greeting = match (audio, repair_of) {
        (AudioSession::Legacy, _) => ControlToBrain::Hello(hello),
        (AudioSession::QueuedRequired, None) => ControlToBrain::QueuedHello(hello),
        (AudioSession::QueuedRequired, Some(previous)) => {
            ControlToBrain::QueuedAudioReconnect(Box::new(hello), previous)
        }
    };
    frame::write(writer, &greeting, Pipe::Control)
}

fn write_data_hello(
    writer: &mut impl Write,
    hello: Hello,
    audio: AudioSession,
    issue_origin: IssueSession,
) -> Result<(), FrameError> {
    let greeting = match audio {
        AudioSession::Legacy => DataToBrain::Hello(hello),
        AudioSession::QueuedRequired => DataToBrain::QueuedHello(hello, issue_origin),
    };
    frame::write(writer, &greeting, Pipe::Data)
}

fn check_attempt(attempt: Option<Instant>) -> Result<(), LinkError> {
    if attempt.is_some_and(|end| Instant::now() >= end) {
        return Err(LinkError::ConnectExpired);
    }
    Ok(())
}

struct HandshakeIo<'a>(&'a PipeClient, Option<Instant>);

impl<'a> HandshakeIo<'a> {
    fn bounded(&self) -> std::io::Result<&'a PipeClient> {
        if let Some(end) = self.1 {
            let remaining = end.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(std::io::ErrorKind::TimedOut.into());
            }
            self.0.set_timeout(Some(remaining.min(HANDSHAKE_TIMEOUT)));
        }
        Ok(self.0)
    }
}

impl Read for HandshakeIo<'_> {
    fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
        self.bounded()?.read(bytes)
    }
}

impl Write for HandshakeIo<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.bounded()?.write(bytes)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// The brain's answer to Hello: its issue session, or why this brain can't be used.
pub(crate) fn welcome(control: &mut impl Read) -> Result<IssueSession, LinkError> {
    match frame::read::<ControlToShell>(control, Pipe::Control)? {
        None
        | Some(
            ControlToShell::RunState { .. }
            | ControlToShell::Ping
            | ControlToShell::Scenes { .. }
            | ControlToShell::ThreadDeleted { .. }
            | ControlToShell::MainChatCleared { .. }
            | ControlToShell::HistoryCleanupPending(_)
            | ControlToShell::ProfileErase { .. }
            | ControlToShell::VoicePreview { .. }
            | ControlToShell::TurnRefused { .. }
            | ControlToShell::TurnKept { .. }
            | ControlToShell::Settings { .. }
            | ControlToShell::SpokenRepliesDefaulted(_)
            | ControlToShell::Error(_)
            | ControlToShell::ScenesV1 { .. }
            | ControlToShell::NoVisual { .. }
            | ControlToShell::Account(_)
            | ControlToShell::ThreadsChanged
            | ControlToShell::Focus { .. }
            | ControlToShell::CaptureDone { .. }
            | ControlToShell::CaptureFailed { .. }
            | ControlToShell::ThreadModelSet { .. }
            | ControlToShell::ThreadModelRead { .. }
            | ControlToShell::TaskAttention { .. }
            | ControlToShell::TaskCounts(_)
            | ControlToShell::GitHub(_)
            | ControlToShell::GitHubError(_)
            | ControlToShell::DrawingReplacementFailed { .. }
            | ControlToShell::DrawingNotReturned { .. }
            | ControlToShell::ActionState { .. }
            | ControlToShell::IssueRefused { .. }
            | ControlToShell::IssueUnavailable { .. }
            | ControlToShell::Connections(_)
            | ControlToShell::AnthropicKeyStage { .. }
            | ControlToShell::AnthropicKeyStageDone { .. }
            | ControlToShell::AnthropicKeyRemoved { .. }
            | ControlToShell::AnthropicKeyReconciled { .. }
            | ControlToShell::AnthropicKeyCheck { .. }
            | ControlToShell::SpeechRevoked { .. }
            | ControlToShell::SpeechDecisionTaken(..)
            | ControlToShell::QueuedAudioRegistered(..)
            | ControlToShell::VoiceHoldStatus { .. }
            | ControlToShell::VoiceHoldStopAccepted { .. }
            | ControlToShell::ScreenHolds(_)
            | ControlToShell::ScreenOfferAnswered(_)
            | ControlToShell::LocalServer(_)
            | ControlToShell::LocalModels { .. }
            | ControlToShell::Ollama(_)
            | ControlToShell::Update(_)
            | ControlToShell::MovedToLocal { .. }
            | ControlToShell::LocalSlow { .. }
            | ControlToShell::FixtureEngineActive
            | ControlToShell::ShellTuning { .. }
            | ControlToShell::HoldScreen { .. }
            | ControlToShell::LinkPreview { .. }
            | ControlToShell::Voice(_),
        ) => Err(LinkError::Rejected),
        Some(ControlToShell::BuildMismatch { .. }) => {
            tracing::warn!(target: LINK_LOG_TARGET, shell_build = BUILD_ID, "brain from another build");
            Err(LinkError::BuildMismatch)
        }
        Some(ControlToShell::Welcome {
            incarnation,
            issue_epoch,
        }) => Ok(IssueSession {
            incarnation,
            epoch: issue_epoch,
        }),
    }
}

#[cfg(test)]
#[path = "connect_diagnostics_tests.rs"]
mod diagnostics_tests;

#[cfg(test)]
#[path = "connect_greeting_tests.rs"]
mod greeting_tests;

#[cfg(all(test, windows))]
#[path = "connect_tests.rs"]
mod tests;
