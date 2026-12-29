//! The shell's connection to the brain. Connecting and watching the control pipe run on the link
//! thread, because pipe reads block. Once connected, each pipe gets its own writer thread, fed by
//! channels the UI thread sends on without blocking, and the data pipe gets its own reader
//! thread, so no read waits behind a write and the UI never waits on the brain. Everything the
//! brain sends reaches the UI thread as [`LinkEvent`]s on one channel.
//!
//! The shell's platform connector finds or starts the brain, then checks each pipe's server
//! image before sending that leg's greeting. The link starts attendance after the handshake.

use std::fmt;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, Weak};
use std::thread::{self, JoinHandle, Thread};
use std::time::{Duration, Instant};

use async_channel::{Receiver, Sender, WeakSender};
use kumochi_protocol::constants::{ParentBoundStart, SCOPED_GATE, StartMode};
use kumochi_protocol::frame::{self, FrameError, Pipe};
use kumochi_protocol::message::{
    AccountView, AudioSession, ClearChatOutcome, ConnectionOp, ConnectionsView, ControlToBrain,
    ControlToShell, DataToBrain, DataToShell, Deleted, EraseState, ErrorKey, GestureId, GitHubView,
    HoldStatus, Incarnation, IssueSession, LocalModelList, LocalServerView, LoopbackAddress,
    MAX_PENDING_TURNS, MAX_VISIBLE_SCENES, ModelName, Narration, Phase, RunId, RunOrigin,
    SceneDescriptor, SceneDescriptorV1, SettingsOp, SettingsView, ShellTuning, TaskCounts,
    TextMetricsV1, ThreadId, ThreadOp, ThreadRow, UpdateView, UserError, VoicePreviewAction,
    VoicePreviewState,
};
use kumochi_protocol::preview::{PreviewFailure, PreviewText};
use kumochi_protocol::voice::VoicePart;

use kumochi_scene::deferred::Deferred;
use zeroize::{Zeroize, Zeroizing};

use crate::attach::Attachment;
use crate::instance::FirstTouchError;
use crate::platform::microphone::CollectionGate;
use crate::platform::{self, Connection, HANDSHAKE_TIMEOUT, PipeClient, RETRY_DELAY};
#[cfg(any(test, feature = "test-support"))]
use crate::speaker;

mod attached;
mod erase;
mod history;
mod key_frame;
mod microphone;
mod narrated;
mod outgoing;
pub mod output;
pub mod policy;
mod queued;
mod reader;

pub use history::PageSend;
pub use narrated::Wake as NarrationWake;
pub use outgoing::Outgoing;
use outgoing::turn_of;
use reader::read_data;
pub use reader::scene_naming;

/// How long one connection attempt may take, starting the brain included.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// How often an attempt asks again for a text profile still being probed.
const PROFILE_POLL: Duration = Duration::from_millis(5);
/// How long Quit waits for the brain to take `Quitting` and close the pipe.
pub(crate) const QUIT_TIMEOUT: Duration = Duration::from_secs(3);
/// A second brain loss within this long needs the user's Retry [guess, v1 §2.3].
const REPEAT_WINDOW: Duration = Duration::from_secs(60);

/// Whether a loss `elapsed` after the one before waits for Retry.
fn repeats(elapsed: Duration) -> bool {
    elapsed < REPEAT_WINDOW
}
/// Control messages waiting for the brain to read them before a send fails [guess]. The shell
/// sends a handful at a time: Stop, `ClearDrawing`, `Pong`, up to four deletes and `Quitting`.
const CONTROL_QUEUE: usize = 64;
const QUIT_INPUT: u64 = 1 << 32;

/// Whether the input word holds a tracked hold's gesture.
const fn tracks(input: u64) -> bool {
    input != 0 && input < QUIT_INPUT
}

/// Marks the watched recovery gesture as revoked.
const REVOKED: u64 = 1 << 32;
const DEFERRED_CANCEL: u64 = 1 << 33;
/// Marks the watched gesture's cancel as already queued by the mutation that revoked it.
const MUTATION_CANCEL_SENT: u64 = 1 << 34;
/// Data messages waiting for the brain to read them: the turns the shell may leave unanswered,
/// and room for credit.
const DATA_QUEUE: usize = MAX_PENDING_TURNS + 8;
/// What the data reader buffers, so a small frame doesn't cost a read of its own [guess].
const READ_BUFFER: usize = 64 * 1024;

/// What the UI shows about the brain.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkState {
    Connecting,
    Connected,
    Reconnecting,
    Failed,
    OutputUnavailable,
    /// The brain we started exited because Credential Manager is full; Retry starts it again.
    StoreFull,
    /// The brain we started exited because another session or program holds its profile; Retry
    /// starts it again.
    Busy,
    /// An erase this shell asked for may be recorded: the brain starts a fresh shell, and this
    /// one ends without Quit and never reconnects.
    Restarting,
}

/// What the link tells the UI thread, in the order it happened. Nothing from the brain comes
/// before `Connected`, and none of a connection's messages after its next state.
pub enum LinkEvent {
    DrawingNotice {
        generation: u64,
        key: ErrorKey,
        thread: ThreadId,
        run: RunId,
    },
    VoiceHold {
        generation: u64,
        gesture: GestureId,
        status: HoldStatus,
    },
    CaptureDone {
        generation: u64,
        capture_for: kumochi_protocol::message::CaptureFor,
    },
    CaptureFailed {
        generation: u64,
        capture_for: kumochi_protocol::message::CaptureFor,
        reason: kumochi_protocol::message::CaptureFailure,
    },
    /// Whether a hold also shows the model a window, from the control pipe.
    ScreenHolds {
        generation: u64,
        state: kumochi_protocol::message::ScreenHolds,
    },
    /// The answer to one screen offer request, never a broadcast.
    ScreenOfferAnswered {
        generation: u64,
        state: kumochi_protocol::message::ScreenHolds,
    },
    /// What a screen hold carried into its turn, from the control pipe.
    HoldScreen {
        generation: u64,
        gesture: GestureId,
        outcome: kumochi_protocol::message::HeldScreen,
    },
    /// A thread's committed model choice, read or written, from the control pipe.
    ModelChoice {
        generation: u64,
        reply: ControlToShell,
    },
    MainChatCleared {
        generation: u64,
        request: u32,
        thread: ThreadId,
        outcome: ClearChatOutcome,
    },
    /// One link's loaded preview, or why it didn't load, from the control pipe.
    LinkPreview {
        generation: u64,
        request: u32,
        result: Result<PreviewText, PreviewFailure>,
    },
    /// The model server saved on this computer and where it stands, or none.
    LocalServer {
        generation: u64,
        saved: Option<LocalServerView>,
    },
    /// Where this copy stands with updates, from a brain whose copy updates itself.
    Update {
        generation: u64,
        view: UpdateView,
    },
    /// What the server at `address` lists, or why that wasn't read.
    LocalModels {
        generation: u64,
        address: LoopbackAddress,
        result: Result<LocalModelList, UserError>,
    },
    Ollama {
        generation: u64,
        reply: kumochi_protocol::message::OllamaReply,
    },
    HistoryCleanupPending {
        generation: u64,
        pending: bool,
    },
    /// Where a Delete everything stands, from the control pipe. `maintenance`: this connection
    /// is a maintenance start's, which only its first frame after tuning can make it.
    ProfileErase {
        generation: u64,
        request: Option<u32>,
        state: EraseState,
        maintenance: bool,
    },
    KeyStage {
        generation: u64,
        reply: ControlToShell,
    },
    /// Any state but `Connected`, which comes as [`LinkEvent::Connected`].
    State(LinkState),
    /// A new connection, and the session the UI sends and grants credit through.
    Connected(Session),
    #[cfg(debug_assertions)]
    FixtureEngineActive {
        generation: u64,
    },
    /// Coalesced drawing evidence from the exact narrated pair and run.
    NarrationReady(NarrationWake),
    /// The brain acknowledged the queued pair's audio registration, so it admits turns now.
    TextReady {
        generation: u64,
    },
    Settings {
        generation: u64,
        view: SettingsView,
        answer: bool,
    },
    SpokenRepliesDefaulted {
        generation: u64,
        view: SettingsView,
    },
    Account {
        generation: u64,
        view: AccountView,
    },
    Voice {
        generation: u64,
        view: kumochi_protocol::message::VoiceView,
    },
    VoicePreview {
        generation: u64,
        request: u32,
        state: VoicePreviewState,
    },
    VoicePreviewReady {
        generation: u64,
    },
    Connections {
        generation: u64,
        view: ConnectionsView,
    },
    GitHub {
        generation: u64,
        view: GitHubView,
        // Relative device-code lifetimes must not include time in the shell's event queue.
        received_at: Instant,
    },
    GitHubError {
        generation: u64,
        error: UserError,
    },
    ActionState {
        generation: u64,
        request: Option<u64>,
        draft: kumochi_protocol::message::DraftId,
        version: kumochi_protocol::message::StateVersion,
        state: kumochi_protocol::message::ActionState,
        approval: Option<kumochi_protocol::message::ApprovalRev>,
    },
    IssueRefused {
        generation: u64,
        request: u64,
        draft: kumochi_protocol::message::DraftId,
        version: kumochi_protocol::message::StateVersion,
        approval: Option<kumochi_protocol::message::ApprovalRev>,
        reason: kumochi_protocol::message::IssueRefused,
    },
    IssueUnavailable {
        generation: u64,
        request: u64,
        draft: kumochi_protocol::message::DraftId,
        kind: kumochi_protocol::message::IssueUnavailableKind,
    },
    /// A run's phase changed, from the control pipe.
    RunState {
        generation: u64,
        run: RunId,
        thread: ThreadId,
        phase: Phase,
        error: Option<UserError>,
        origin: Option<RunOrigin>,
    },
    /// A data frame, with its size on the pipe, header included, for the credit it earns once
    /// the UI has taken it, and the generation of the connection it came on.
    Data {
        generation: u64,
        message: DataToShell,
        bytes: u32,
    },
    /// A scene/removal frame protected from intake through final disposal.
    SceneData {
        generation: u64,
        frame: Deferred<DataToShell>,
        bytes: u32,
    },
    /// The connection's visible scenes, from the control pipe.
    Scenes(Vec<SceneDescriptor>),
    ScenesV1 {
        generation: u64,
        scenes: kumochi_scene::text::Bounded<SceneDescriptorV1, MAX_VISIBLE_SCENES>,
    },
    /// A delete's answer, from the control pipe.
    ThreadDeleted {
        generation: u64,
        thread: ThreadId,
        outcome: Deleted,
        last_run: Option<RunId>,
    },
    /// The brain refused this connection's identified turn, from the control pipe.
    TurnRefused {
        generation: u64,
        turn: u32,
        thread: Option<ThreadId>,
        /// Why, when the brain said: a repeat the store refused.
        reason: Option<UserError>,
    },
    /// Whether the brain kept this run's turn, from the control pipe. One it never kept fails next.
    TurnKept {
        generation: u64,
        run: RunId,
        kept: bool,
    },
    /// The brain changed a listed thread, from the control pipe.
    ThreadsChanged,
    /// The current pair's committed notice, not a run phase or a list read.
    TaskAttention {
        generation: u64,
        task: Option<Box<ThreadRow>>,
        completed: Option<Box<ThreadRow>>,
    },
    /// The current pair's task counts for the Tasks tab.
    TaskCounts {
        generation: u64,
        counts: TaskCounts,
    },
    /// The model on this computer now answers `run`, from connection `generation`'s control pipe.
    MovedToLocal {
        generation: u64,
        run: RunId,
        model: ModelName,
    },
    /// `run` still waits for its first word from the model on this computer.
    LocalSlow {
        generation: u64,
        run: RunId,
    },
    /// A run asked to move the typed input, from connection `generation`'s control pipe.
    Focus {
        generation: u64,
        run: RunId,
        thread: ThreadId,
    },
    /// Something the user should be told, from the control pipe.
    Error {
        generation: u64,
        error: UserError,
    },
}

impl fmt::Debug for LinkEvent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "LinkEvent({:?})", std::mem::discriminant(self))
    }
}

/// Why [`LinkHandle::send_data`] didn't take a frame: the pair is up but closed to it, or gone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SendDenied {
    /// The pair is up but closed to this input now: a hold, a turn in flight, a full writer, an
    /// erase, or a screen turn a queued pair doesn't take. Try again.
    Busy,
    /// The session, its outbox or its pipe is gone: nothing more goes on it.
    Offline,
}

/// Link events applied in one update at most [guess]: a fast stream is applied in batches
/// rather than one UI update per frame.
const EVENT_BATCH: usize = 256;

pub enum Batch {
    Plain(Vec<LinkEvent>),
    Scene(Deferred<Vec<LinkEvent>>),
}

impl fmt::Debug for Batch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Batch")
            .field("events", &self.len())
            .finish_non_exhaustive()
    }
}

impl std::ops::Deref for Batch {
    type Target = Vec<LinkEvent>;

    fn deref(&self) -> &Self::Target {
        match self {
            Self::Plain(events) => events,
            Self::Scene(events) => events,
        }
    }
}

impl std::ops::DerefMut for Batch {
    fn deref_mut(&mut self) -> &mut Self::Target {
        match self {
            Self::Plain(events) => events,
            Self::Scene(events) => events,
        }
    }
}

impl Batch {
    pub fn attribute(&mut self, bytes: usize) {
        if let Self::Scene(events) = self {
            events.attribute(bytes);
        }
    }
}

/// Protects scene batches through lost delivery; ordinary batches free in place.
pub fn batch(first: LinkEvent, rest: &Receiver<LinkEvent>) -> Batch {
    let mut events = vec![first];
    while events.len() < EVENT_BATCH
        && let Ok(event) = rest.try_recv()
    {
        events.push(event);
    }
    if !events
        .iter()
        .any(|event| matches!(event, LinkEvent::SceneData { .. }))
    {
        return Batch::Plain(events);
    }
    let payload = events
        .iter()
        .map(|event| match event {
            LinkEvent::Data { bytes, .. } | LinkEvent::SceneData { bytes, .. } => {
                usize::try_from(*bytes).unwrap_or(usize::MAX)
            }
            _ => 0,
        })
        .fold(0, usize::saturating_add);
    let bytes = (events.capacity() * size_of::<LinkEvent>()).saturating_add(payload);
    Batch::Scene(Deferred::new(events, bytes))
}

/// One connection as the UI sees it, from its `Connected` on. Sends and grants through the
/// session of a connection that has ended do nothing, so nothing meant for one connection
/// reaches the next.
#[derive(Clone, Debug)]
pub struct Session {
    alive: Arc<AtomicBool>,
    /// Set once its end is under way elsewhere: nothing more is sent on it.
    closing: Arc<AtomicBool>,
    /// Counts connections in this shell; the brain's incarnation can't, since the same brain may
    /// be reconnected to.
    generation: u64,
    io: Arc<SessionIo>,
    /// The brain and authenticated connection it reached.
    issue_origin: IssueSession,
}

impl Session {
    pub(crate) fn key_sealer(&self) -> Option<&platform::key_sealer::KeySealer> {
        self.io.key_sealer.as_ref()
    }

    /// The snapshot authenticated for this connection, never a later connection's values.
    pub fn shell_tuning(&self) -> ShellTuning {
        self.io.tuning
    }

    pub fn alive(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.alive)
    }

    /// Refuses every later send on this connection at once, without waiting, while its end runs
    /// elsewhere.
    pub fn close(&self) {
        if !self.io.queued
            && let Some(shared) = self.io.link.upgrade()
        {
            shared.close_legacy_voice(self.generation);
        }
        self.closing.store(true, Ordering::Release);
    }

    /// Signals the matching queued worker without waiting on the output owner.
    pub fn stop_playback(&self, run: RunId) {
        if let Some((_, stop)) = self
            .io
            .playback_stop
            .load()
            .as_deref()
            .filter(|(id, _)| *id == run)
        {
            stop.request();
        }
    }

    /// The run whose audio this pair presents now, from its worker's own evidence and without
    /// waiting on the output owner. None before the first presented frame and after a stop.
    pub fn speaking(&self) -> Option<RunId> {
        presented(&self.io.speaking)
    }

    /// How far playback of the run this pair speaks has got; None before it binds a run.
    pub fn frontier(&self) -> Option<crate::speaker::Frontier> {
        self.io
            .speaking
            .load()
            .as_deref()
            .map(|(run, speech)| speech.frontier(*run))
    }

    /// The first missed playback for this answer, not a mute or a requested stop.
    pub fn playback_failure(&self, run: RunId) -> Option<crate::speaker::PlaybackFailure> {
        let active = self.io.speaking.load();
        let (_, speech) = active.as_deref().filter(|(id, _)| *id == run)?;
        speech.failure()
    }

    /// A read-only handle on the same evidence, for code that holds no session.
    pub fn presentation(&self) -> Presentation {
        Presentation {
            generation: self.generation,
            speaking: Arc::clone(&self.io.speaking),
        }
    }

    #[cfg(all(windows, debug_assertions))]
    #[cfg(any(test, feature = "test-support"))]
    pub fn playback_stop_requested(&self, run: RunId) -> Option<bool> {
        self.io
            .playback_stop
            .load()
            .as_deref()
            .filter(|(id, _)| *id == run)
            .map(|(_, stop)| stop.requested())
    }

    /// Alive and not closing: what sends and capture admission require.
    pub fn open(&self) -> bool {
        self.alive.load(Ordering::Acquire) && !self.closing.load(Ordering::Acquire)
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn incarnation(&self) -> Incarnation {
        self.issue_origin.incarnation
    }

    pub fn issue_session(&self) -> IssueSession {
        self.issue_origin
    }

    /// The local drawing font selected with this pair's metrics, even if sampling failed.
    pub fn drawing_font_family(&self) -> Option<&Arc<str>> {
        self.io.drawing_font_family.as_ref()
    }

    #[inline]
    pub fn has_narration(&self) -> bool {
        self.io.narrated.is_some()
    }

    pub fn attach_narration(&self, presenter: &mut crate::presenter::Presenter) {
        if let Some(bridge) = &self.io.narrated {
            bridge.attach(presenter);
        }
    }

    #[must_use]
    pub fn accepts_narration(&self, wake: NarrationWake) -> bool {
        self.open() && wake.take(&self.io)
    }

    /// Reconciles current evidence without waiting for either the reader or speaker.
    #[must_use]
    pub fn update_narration(
        &self,
        link: &LinkHandle,
        presenter: &mut crate::presenter::Presenter,
        now: Instant,
    ) -> bool {
        self.io.narrated.as_ref().is_none_or(|bridge| {
            if !self.open() || bridge.update(link, self, presenter, now).is_err() {
                return false;
            }
            bridge.handoff(self, presenter);
            true
        })
    }

    pub fn retry_narration(&self) -> Option<impl FnOnce() + Send + use<>> {
        self.io.narrated.as_ref()?.retry(self)
    }

    /// Resumes an interrupted scene pass only on the same pair, not by generation alone.
    #[must_use]
    pub fn resumes_narration(&self, waiting: &Self) -> bool {
        self.open()
            && Arc::ptr_eq(&self.io, &waiting.io)
            && self
                .io
                .narrated
                .as_ref()
                .is_some_and(|bridge| bridge.resume())
    }

    /// Grants this connection's brain `bytes` more of data frames, once the UI has taken a frame
    /// that size. Grants add up until the data writer sends them. Never blocks or locks.
    pub fn grant(&self, bytes: u32) {
        if self.open() {
            self.io.grant(bytes);
        }
    }
}

impl SessionIo {
    fn grant(&self, bytes: u32) {
        // The writer sends whatever has added up after each message, so only the first grant
        // since the last send needs to wake it; a full queue wakes it anyway.
        if self.bytes.fetch_add(bytes, Ordering::SeqCst) == 0
            && let Some(wake) = self.wake.upgrade()
        {
            let _woken = wake.try_send(DataOut::Credit);
        }
    }
}

/// One connection's send endpoints, weak so a session the UI holds keeps no writer alive.
#[derive(Debug)]
struct SessionIo {
    key_sealer: Option<platform::key_sealer::KeySealer>,
    link: Weak<Shared>,
    tuning: ShellTuning,
    queued: bool,
    narrated: Option<Arc<narrated::Narrated>>,
    control: Option<WeakSender<ControlToBrain>>,
    playback_stop: Arc<output::PlaybackStop>,
    speaking: Arc<output::Speaking>,
    bytes: AtomicU32,
    wake: WeakSender<DataOut>,
    drawing_font_family: Option<Arc<str>>,
}

#[derive(Clone)]
struct EndSession {
    alive: Arc<AtomicBool>,
    shared: Arc<Shared>,
    generation: u64,
    queued: bool,
}

impl Drop for EndSession {
    fn drop(&mut self) {
        if self.queued {
            self.shared.output.end(self.generation);
        }
        self.shared.lose(self.generation, &self.alive);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Attendance {
    Ended,
    Lost,
    Retry,
    TalkBackChanged,
    /// A maintenance start ended its connection after Complete, so its loss isn't a crash.
    Handover,
}

/// What the data writer sends.
enum DataOut {
    Submit(DataToBrain),
    /// The name of the app a new task is linked to, then the turn that starts it.
    Linked(Box<[DataToBrain; 2]>),
    /// An attached turn, until [`LinkHandle::send_attached`] takes a refused one back.
    Attached(Option<Box<attached::Attached>>),
    /// Credit is waiting in the connection's [`SessionIo`].
    Credit,
}

impl Drop for DataOut {
    fn drop(&mut self) {
        if let Self::Submit(DataToBrain::MicPcm(packet)) = self {
            packet.samples.zeroize();
        }
    }
}

impl fmt::Debug for DataOut {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "DataOut({:?})", std::mem::discriminant(self))
    }
}

/// Where the UI's messages go while connected.
#[derive(Debug)]
struct Outbox {
    generation: u64,
    control: Sender<ControlToBrain>,
    data: Sender<DataOut>,
    /// The control pipe, so the UI can end a connection that broke the protocol.
    pipe: Arc<PipeClient>,
    /// The `TextSubmit`s queued on this connection, which a delete's `after_turns` counts.
    submits: AtomicU32,
    queued_input: QueuedInput,
    /// Its session's [`Session::close`].
    closing: Arc<AtomicBool>,
}

#[derive(Debug, Default)]
struct QueuedInput {
    key: Option<key_frame::Pending>,
    hold: Option<QueuedHold>,
    settings_answers: u32,
    consent_answers: u32,
}

fn changes_hold_route(message: &ControlToBrain) -> bool {
    match message {
        ControlToBrain::AccountOp(op) => op.changes_hold_route(),
        ControlToBrain::Connection(op) => op.changes_hold_route(),
        _ => false,
    }
}

/// Whether `message` could change which account a model's requests go to. A model or settings write
/// can't: who it sends to is read again from the brain's answer. Nor can a key check, which only
/// reads: the brain's answer names the key it found.
fn changes_account(message: &ControlToBrain) -> bool {
    changes_hold_route(message)
        && !matches!(
            message,
            ControlToBrain::Connection(
                ConnectionOp::CheckAnthropicKey | ConnectionOp::ReconcileAnthropicKey { .. }
            )
        )
}

impl Session {
    // shortcut: a SetModel revokes held input and bumps `choice_revision`, which stands in for
    // the chat's committed `ChoiceRev` because this shell is its only writer; a second writer
    // (a brain tool, another shell) must add that revision to `voice::Offer`.
    fn revokes_input(&self, message: &ControlToBrain) -> bool {
        matches!(
            message,
            ControlToBrain::ThreadOp(ThreadOp::SetModel { .. })
                | ControlToBrain::Settings(
                    SettingsOp::SetDefaultModel(_)
                        | SettingsOp::SetHoldToTalk(false)
                        | SettingsOp::RemoveVoice(VoicePart::SpeechInput)
                )
        ) || changes_hold_route(message)
            || self.io.queued
                && matches!(message, ControlToBrain::Settings(op) if op.changes_hold_consent())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum QueuedHold {
    Recognized(GestureId),
    Listening(GestureId),
    Released(GestureId),
    Cancelled(GestureId),
}

impl QueuedHold {
    fn cancelled(self, gesture: GestureId) -> Option<Self> {
        matches!(self, Self::Recognized(id) | Self::Listening(id) if id == gesture)
            .then_some(Self::Cancelled(gesture))
    }

    fn gesture(self) -> GestureId {
        match self {
            Self::Recognized(id)
            | Self::Listening(id)
            | Self::Released(id)
            | Self::Cancelled(id) => id,
        }
    }
}

/// A delete the user confirmed, until the brain answers it.
#[derive(Debug)]
struct Held {
    thread: ThreadId,
    /// The connection it was last queued on.
    sent_on: Option<u64>,
    /// It reached an earlier connection, whose brain may already have answered it.
    resend: bool,
}

/// Queues every held delete not yet queued on `outbox`'s connection, in order, each with the
/// turns queued before it. False when the control queue is full.
fn queue_deletes(outbox: &Outbox, deletes: &mut [Held]) -> bool {
    let after_turns = outbox.submits.load(Ordering::SeqCst);
    queue_on(&outbox.control, outbox.generation, after_turns, deletes)
}

/// [`queue_deletes`] on connection `generation`'s control queue. A delete that reached an
/// earlier connection stays a resend through every retry.
fn queue_on(
    control: &Sender<ControlToBrain>,
    generation: u64,
    after_turns: u32,
    deletes: &mut [Held],
) -> bool {
    for held in deletes
        .iter_mut()
        .filter(|held| held.sent_on != Some(generation))
    {
        held.resend |= held.sent_on.is_some();
        let delete = ControlToBrain::DeleteThread {
            thread: held.thread,
            after_turns,
            resend: held.resend,
        };
        if control.try_send(delete).is_err() {
            return false;
        }
        held.sent_on = Some(generation);
    }
    true
}

/// What the UI thread and the link thread share.
#[derive(Debug, Default)]
struct Shared {
    microphone: CollectionGate,
    microphone_stop: Mutex<Option<microphone::Stop>>,
    input: AtomicU64,
    // Only the UI thread reads or writes this stamp, so Relaxed is enough.
    input_generation: AtomicU64,
    /// The newest hold a Stop has ended. Hold numbers never restart, so later holds are above it.
    stopped: AtomicU64,
    /// The gesture whose held words the UI keeps, with `REVOKED` once its input was revoked.
    recovery: AtomicU64,
    recovery_generation: AtomicU64,
    choice: AtomicU64,
    /// Counts the erases and the operations [`changes_account`] names.
    account: AtomicU64,
    unnamed: attached::Unnamed,
    quit_sent: AtomicBool,
    gate_quit_by: OnceLock<Instant>,
    /// The control pipe while connected, so Quit can bound its writes.
    control: Mutex<Option<Arc<PipeClient>>>,
    outbox: Mutex<Option<Outbox>>,
    audio: OnceLock<AudioSession>,
    /// The last connection's generation.
    generations: AtomicU64,
    /// The live Legacy pair whose tuning was accepted, or zero.
    legacy_voice: AtomicU64,
    /// Native clock at the accepted tuning (Legacy) or registration acknowledgement (Queued).
    voice_ready_at: AtomicU64,
    output: output::OutputOwner,
    narrated: bool,
    #[cfg(any(test, feature = "test-support"))]
    hold_control_writer: std::sync::atomic::AtomicU8,
    #[cfg(any(test, feature = "test-support"))]
    hold_pcm_writer: std::sync::atomic::AtomicU8,
    #[cfg(any(test, feature = "test-support"))]
    hold_text_writer: std::sync::atomic::AtomicU8,
    #[cfg(any(test, feature = "test-support"))]
    fake_playback: OnceLock<std::sync::mpsc::SyncSender<speaker::queued::FixturePlayback>>,
    #[cfg(any(test, feature = "test-support"))]
    prime_fake_playback: AtomicBool,
    #[cfg(any(test, feature = "test-support"))]
    #[cfg(windows)]
    refused_retirement: Mutex<Option<kumochi_protocol::message::SpeechRetirement>>,
    /// Locked only after `outbox`, so a delete and a turn are counted in the order they're
    /// queued.
    deletes: Mutex<Vec<Held>>,
    /// Orders Quit against an owned brain child's spawn.
    spawn: Arc<platform::SpawnWord>,
    /// How Quit ended for the attempt it ended, once the link has settled that attempt's child.
    quit_end: OnceLock<QuitEnd>,
    /// The latest attempt's reason, and the folder to name for it when one refused: replaced by
    /// each failure, kept through the attempts after it, cleared by a connect. Only the link
    /// worker writes it.
    reason: Mutex<Option<(Refusal, Option<RefusedFolder>)>>,
    /// A maintenance start's connection, or zero: it takes only `Quitting` and `EraseProfile`.
    erase_fence: AtomicU64,
    /// The erase a connection sent and its brain hasn't settled: that connection takes only
    /// `Quitting` until the answer to that request is Busy, Failed, `TooOld` or `SettingsUnreadable`.
    erase_owed: erase::OwedErase,
    /// An erase ended an ordinary link: the shell exits with `SHELL_EXIT_RESTART`.
    restart: AtomicBool,
    /// The terminal erase attempt's own child was reaped; only then can its shell relaunch itself.
    restart_reaped: AtomicBool,
}

/// Why a link's latest attempt failed. First-touch and profile recovery refusals survive Quit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// First touch at the child's READY refused.
    FirstTouch(FirstTouchError),
    /// The brain exited as another session's brain holds this user's instance.
    BrainBusy,
    /// The brain exited as custody refused this edition's data folder as not private.
    FolderUntrusted,
    /// The store is missing or empty and an old copy may remain after a purge.
    StoreRetired,
    /// The brain couldn't rule out a pending erase.
    EraseOwed,
    /// The attempt's deadline passed.
    Expired,
    /// The brain beside this shell is another build: an install stopped between the two.
    MixedPair,
    /// Any other connection failure.
    Connect,
    /// The connection was lost once connected.
    Lost,
}

/// The folder the brain's data folder chain stops at, for the peek to name. A path names the
/// person's account, so it's shown on screen and goes nowhere else: no log, panic note or report.
#[derive(Clone, PartialEq, Eq)]
pub struct RefusedFolder {
    pub path: String,
    /// It's a link or a junction; otherwise someone else may change it.
    pub link: bool,
}

impl RefusedFolder {
    /// The line that names it: the link that can't be used, or the folder to fix.
    #[must_use]
    pub const fn text(&self) -> crate::strings::Text {
        if self.link {
            crate::strings::Text::PeekFailedFolderLink
        } else {
            crate::strings::Text::PeekFailedFolderRights
        }
    }
}

/// Without the path.
impl std::fmt::Debug for RefusedFolder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RefusedFolder")
            .field("link", &self.link)
            .finish_non_exhaustive()
    }
}

/// Whether a link starts the brain again on its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Relaunch {
    /// The first loss relaunches; a failure or a repeated loss waits for Retry.
    Ordinary,
    /// The first failure or loss ends the link, keeping its [`Refusal`].
    Never,
}

/// First touch at READY: the shell's own step once its brain child is ready and the shell is
/// hardened, before the instance item is read. A refusal ends the attempt with nothing read.
pub struct AtReady(Box<dyn Fn() -> Result<ReadyAccess, FirstTouchError> + Send + Sync>);

/// The kind of authenticated first frame first touch can admit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadyAccess {
    Ordinary,
    MaintenanceOnly,
}

impl AtReady {
    #[must_use]
    pub fn new(touch: impl Fn() -> Result<(), FirstTouchError> + Send + Sync + 'static) -> Self {
        Self::with_access(move || touch().map(|()| ReadyAccess::Ordinary))
    }

    #[must_use]
    pub fn with_access(
        touch: impl Fn() -> Result<ReadyAccess, FirstTouchError> + Send + Sync + 'static,
    ) -> Self {
        Self(Box::new(touch))
    }

    /// Runs the step.
    ///
    /// # Errors
    /// Why first touch refused.
    pub fn run(&self) -> Result<ReadyAccess, FirstTouchError> {
        (self.0)()
    }
}

impl fmt::Debug for AtReady {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AtReady")
    }
}

/// One attempt's own receipts: its generation once Connected went out, and whether `Quitting`
/// was written whole to its pair.
#[derive(Debug, Default)]
struct Attempt {
    generation: OnceLock<u64>,
    quit_written: AtomicBool,
    control_eof: AtomicBool,
    fault: AtomicBool,
}

impl Attempt {
    fn data_ended(&self, end: reader::DataEnd, shared: &Shared) {
        let normal = match end {
            reader::DataEnd::Drained => true,
            reader::DataEnd::Eof => shared.quitting(),
            reader::DataEnd::Cancelled => self.control_eof.load(Ordering::Acquire),
            reader::DataEnd::Failed | reader::DataEnd::Partial => false,
        };
        if !normal {
            self.fault.store(true, Ordering::Release);
        }
    }

    fn outcome<const SCOPED: bool>(&self, settled: platform::Settled) -> QuitOutcome {
        let orderly = !SCOPED
            || (self.control_eof.load(Ordering::Acquire) && !self.fault.load(Ordering::Acquire));
        QuitOutcome::of(orderly.then_some(self), settled)
    }
}

/// What [`LinkHandle::quit_end`] knows of how Quit ended the link.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum QuitEnding {
    /// The link thread hasn't returned, so its attempt's end isn't known yet: a native item read
    /// can outlast Quit's wait, and its settlement is read once the thread returns.
    Pending,
    /// The link thread has returned. None when the attempt Quit ended owned no child, as for a
    /// detached brain, or when Quit came between attempts.
    Ended(Option<QuitEnd>),
}

impl QuitEnding {
    fn delivered(self, generation: u64, observed: Instant, deadline: Instant) -> bool {
        observed < deadline
            && matches!(self, Self::Ended(Some(QuitEnd {
                generation: Some(connected),
                outcome: QuitOutcome::Clean,
            })) if connected == generation)
    }
}

/// How Quit ended the attempt it ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct QuitEnd {
    /// The attempt's link generation, or None when Quit ended it before Connected.
    pub(crate) generation: Option<u64>,
    pub(crate) outcome: QuitOutcome,
}

/// How Quit ended for the brain child of the attempt it ended, joined from that attempt's own
/// `Quitting` write receipt and that child's own settlement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum QuitOutcome {
    /// `Quitting` was written whole to this child's pair, and the child was reaped with exit code 0.
    Clean,
    /// Reaped, but not cleanly: a nonzero code, a signal, or code 0 with no `Quitting` written.
    Reaped(platform::Exit),
    /// Custody of the child was lost.
    Lost,
    /// Retirement was refused or its exit wasn't confirmed in time.
    Unsettled,
    /// Proven: the attempt Quit ended started no child.
    NotSpawned,
    /// The attempt's spawn hadn't reported, so a child may still exist.
    SpawnPending,
}

impl QuitOutcome {
    /// `settled` joined to the receipt of `connected`, the attempt when it reached Connected.
    fn of(connected: Option<&Attempt>, settled: platform::Settled) -> Self {
        let written = connected.is_some_and(|attempt| attempt.quit_written.load(Ordering::Acquire));
        match settled {
            settled if written && settled.is_clean() => Self::Clean,
            platform::Settled::Reaped(exit) => Self::Reaped(exit),
            platform::Settled::Lost => Self::Lost,
            platform::Settled::Unsettled => Self::Unsettled,
        }
    }

    fn unconnected(child: platform::Unconnected) -> Self {
        match child {
            platform::Unconnected::NotSpawned => Self::NotSpawned,
            platform::Unconnected::Pending => Self::SpawnPending,
            platform::Unconnected::Settled(settled) => Self::of(None, settled),
        }
    }
}

impl Shared {
    /// A prepared link's state, ordering its spawns against the process's one spawn word.
    fn prepared(narration: Narration) -> Self {
        Self {
            narrated: narration == Narration::Conducted,
            spawn: platform::SpawnWord::process(),
            ..Self::default()
        }
    }

    fn set_reason(&self, reason: Option<Refusal>) {
        self.set_failure(reason.map(|reason| (reason, None)));
    }

    fn set_failure(&self, failure: Option<(Refusal, Option<RefusedFolder>)>) {
        *self.reason.lock().unwrap_or_else(PoisonError::into_inner) = failure;
    }

    fn close_legacy_voice(&self, generation: u64) {
        let _previous =
            self.legacy_voice
                .compare_exchange(generation, 0, Ordering::AcqRel, Ordering::Acquire);
    }

    fn abort_connection(&self, generation: u64, control: &PipeClient) {
        self.close_legacy_voice(generation);
        control.abort();
    }

    /// Ends a session's permit; the output owner sees it before any later acceptance.
    fn lose(&self, generation: u64, alive: &AtomicBool) {
        self.close_legacy_voice(generation);
        alive.store(false, Ordering::Release);
        self.output.cancelled();
    }

    fn revoke_input(&self) -> Option<GestureId> {
        self.revoke_input_if(|_| true)
    }

    /// Revokes the tracked input if `tracked` accepts it, marking a watched one revoked.
    fn revoke_input_if(&self, tracked: impl Fn(u64) -> bool) -> Option<GestureId> {
        let gesture = self
            .input
            .try_update(Ordering::AcqRel, Ordering::Acquire, |input| {
                (tracks(input) && tracked(input)).then_some(0)
            })
            .ok()?;
        let _marked = self.recovery.compare_exchange(
            gesture,
            gesture | REVOKED,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
        let gesture = GestureId(u32::try_from(gesture).expect("gesture fits in the input word"));
        self.microphone.cancel(gesture);
        Some(gesture)
    }

    /// Marks the watched `gesture`'s revoke with `mark` while it is watched on `generation`.
    fn mark_input_cancel(&self, gesture: GestureId, generation: u64, mark: u64) {
        if self.recovery_generation.load(Ordering::Relaxed) == generation {
            let revoked = u64::from(gesture.0) | REVOKED;
            let _marked = self.recovery.compare_exchange(
                revoked,
                revoked | mark,
                Ordering::AcqRel,
                Ordering::Acquire,
            );
        }
    }

    /// Whether the mutation that revoked `gesture` on `generation` already queued its cancel.
    fn mutation_cancelled(&self, gesture: GestureId, generation: u64) -> bool {
        self.recovery.load(Ordering::Acquire)
            == u64::from(gesture.0) | REVOKED | MUTATION_CANCEL_SENT
            && self.recovery_generation.load(Ordering::Relaxed) == generation
    }

    fn quitting(&self) -> bool {
        self.input.load(Ordering::SeqCst) & QUIT_INPUT != 0
    }

    fn take_quit_input(&self) -> Option<GestureId> {
        let gesture = self.input.fetch_and(QUIT_INPUT, Ordering::SeqCst) & !QUIT_INPUT;
        (gesture != 0)
            .then(|| GestureId(u32::try_from(gesture).expect("gesture fits in the input word")))
    }

    fn input_is(&self, gesture: GestureId) -> bool {
        gesture.0 != 0 && self.input.load(Ordering::Acquire) == u64::from(gesture.0)
    }

    fn clear_input(&self, gesture: GestureId) {
        let _cleared = self.input.compare_exchange(
            u64::from(gesture.0),
            0,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
    }

    /// Uses the outbox to send on `session`, only while it is open (alive and not closing).
    fn outbox<T>(&self, session: &Session, use_it: impl FnOnce(&mut Outbox) -> T) -> Option<T> {
        if !session.open() {
            return None;
        }
        self.connection(session, use_it)
    }

    /// Uses the outbox if it's still `session`'s connection's, closing or not.
    fn connection<T>(&self, session: &Session, use_it: impl FnOnce(&mut Outbox) -> T) -> Option<T> {
        self.outbox
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_mut()
            .filter(|outbox| {
                !outbox.pipe.is_aborted()
                    && outbox.generation == session.generation
                    && session.alive.load(Ordering::Acquire)
            })
            .map(use_it)
    }

    fn with_queued_input<T>(
        &self,
        generation: u64,
        update: impl FnOnce(&mut QueuedInput) -> T,
    ) -> Option<T> {
        self.outbox
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_mut()
            .filter(|outbox| outbox.generation == generation)
            .map(|outbox| update(&mut outbox.queued_input))
    }

    fn queue_control(
        &self,
        session: &Session,
        out: &Sender<ControlToBrain>,
        input: &mut QueuedInput,
        message: ControlToBrain,
    ) -> bool {
        if matches!(
            message,
            ControlToBrain::Connection(ConnectionOp::SubmitAnthropicKey { .. })
        ) {
            return false;
        }
        if !session.io.queued {
            return !matches!(&message, ControlToBrain::VoicePreview { .. })
                && self.queue_voice_control(out, message);
        }
        let generation = session.generation;
        if let ControlToBrain::VoicePreview { request, action } = message {
            return (action == VoicePreviewAction::Stop
                || input.hold.is_none() && input.consent_answers == 0)
                && self.output.queued_preview(generation, request, action, || {
                    out.try_send(ControlToBrain::VoicePreview { request, action })
                        .is_ok()
                });
        }
        if let ControlToBrain::Settings(op) = &message {
            let Some(answers) = input.settings_answers.checked_add(1) else {
                return false;
            };
            let consent = op.changes_hold_consent();
            if out.try_send(message).is_err() {
                return false;
            }
            input.settings_answers = answers;
            if consent {
                input.consent_answers = answers;
            }
            return true;
        }
        let hold = &mut input.hold;
        let replacement = match &message {
            ControlToBrain::KeyDown { .. } => {
                return input.consent_answers == 0
                    && self.output.queued_hold_ready(generation)
                    && out.try_send(message).is_ok();
            }
            ControlToBrain::VoiceHoldRecognized { gesture, .. }
            | ControlToBrain::TaskHoldRecognized { gesture, .. }
            | ControlToBrain::ScreenHoldRecognized { gesture, .. } => {
                if hold.is_some()
                    || input.consent_answers != 0
                    || !self.input_is(*gesture)
                    || !self.output.can_reserve_hold(generation)
                {
                    return false;
                }
                Some(QueuedHold::Recognized(*gesture))
            }
            ControlToBrain::KeyUp { gesture, .. }
            | ControlToBrain::ScreenRelease { gesture, .. }
            | ControlToBrain::ScreenReleaseVisible { gesture, .. } => {
                if *hold != Some(QueuedHold::Listening(*gesture)) || !self.input_is(*gesture) {
                    return false;
                }
                matches!(message, ControlToBrain::KeyUp { .. })
                    .then_some(QueuedHold::Released(*gesture))
            }
            ControlToBrain::GestureCancel { gesture } => {
                hold.and_then(|hold| hold.cancelled(*gesture))
            }
            _ => None,
        };
        // Published before KeyUp can reach the Brain, whose early promise reads it.
        let released = matches!(replacement, Some(QueuedHold::Released(_)));
        if released {
            self.output.hold_released.store(true, Ordering::Release);
        }
        if !self.queue_voice_control(out, message) {
            if released {
                self.output.hold_released.store(false, Ordering::Release);
            }
            return false;
        }
        if let Some(replacement) = replacement {
            *hold = Some(replacement);
        }
        true
    }

    fn erase_fenced(&self, generation: u64) -> bool {
        generation != 0
            && (self.erase_owed.on(generation)
                || self.erase_fence.load(Ordering::SeqCst) == generation)
    }

    fn deletes(&self) -> std::sync::MutexGuard<'_, Vec<Held>> {
        self.deletes.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Queues the held deletes and then `Quitting` on the current connection, so a delete the
    /// user confirmed reaches the brain before Quit. False when there's no connection or its
    /// control queue is full.
    fn tell_quit(&self) -> bool {
        // The one send that skips the closed check: a brain never told Quit relaunches the shell.
        let outbox = self.outbox.lock().unwrap_or_else(PoisonError::into_inner);
        if self.quit_sent.load(Ordering::Acquire) {
            return true;
        }
        let Some(outbox) = outbox.as_ref().filter(|outbox| !outbox.pipe.is_aborted()) else {
            return false;
        };
        if let Some(gesture) = self.take_quit_input()
            && outbox
                .control
                .try_send(ControlToBrain::GestureCancel { gesture })
                .is_err()
        {
            self.abort_connection(outbox.generation, &outbox.pipe);
            return false;
        }
        if !(self.erase_fenced(outbox.generation) || queue_deletes(outbox, &mut self.deletes()))
            || outbox.control.try_send(ControlToBrain::Quitting).is_err()
            || outbox.pipe.is_aborted()
        {
            return false;
        }
        self.quit_sent.store(true, Ordering::Release);
        true
    }
}

/// A locally revoked gesture whose wire cancellation belongs to one link generation.
#[derive(Debug)]
pub struct InputCancel {
    generation: u64,
    gesture: GestureId,
}

impl InputCancel {
    /// The revoked gesture and the link generation that tracked it.
    pub fn target(&self) -> (GestureId, u64) {
        (self.gesture, self.generation)
    }
}

/// A pair's presented run for code that holds no [`Session`], read from the same publication
/// as [`Session::speaking`].
#[derive(Clone, Debug)]
pub struct Presentation {
    generation: u64,
    speaking: Arc<output::Speaking>,
}

impl Presentation {
    /// The run whose audio pair `generation` presents now; None for any other pair.
    pub fn speaking(&self, generation: u64) -> Option<RunId> {
        (generation == self.generation)
            .then(|| presented(&self.speaking))
            .flatten()
    }
}

fn presented(speaking: &output::Speaking) -> Option<RunId> {
    speaking
        .load()
        .as_deref()
        .filter(|(_, speech)| speech.until().is_some())
        .map(|(run, _)| *run)
}

/// Ends holds from the view, before the pump hears the Stop that asked it. It sends nothing: a
/// hold's cancel stays its owner's.
#[derive(Clone, Debug)]
pub struct InputFence(Arc<Shared>);

impl InputFence {
    /// A Stop shown for connection `pair` ends every hold recognized by now, even one the pump
    /// hasn't heard of. On a newer connection it ends none. The newest hold is read first, so one
    /// recognized on a newer connection means the check sees that connection.
    pub fn stop_holds(&self, pair: u64) {
        let newest = self.0.microphone.latest();
        if self.0.generations.load(Ordering::Acquire) == pair {
            self.0.stopped.fetch_max(newest, Ordering::AcqRel);
            self.0.revoke_input_if(|input| input <= newest);
        }
    }
}

/// The UI's handle on the link.
#[derive(Clone, Debug)]
pub struct LinkHandle {
    shared: Arc<Shared>,
    worker: Option<LinkWorker>,
    #[cfg(any(test, feature = "test-support"))]
    recording: Option<Sender<DataToBrain>>,
    #[cfg(any(test, feature = "test-support"))]
    control_recording: Option<Sender<ControlToBrain>>,
}

#[derive(Clone, Debug)]
struct LinkWorker {
    /// Asks another attempt after `Failed`; none on a link that ends on its first failure.
    retry: Option<Sender<()>>,
    /// Closes when the link thread ends.
    done: Receiver<()>,
}

impl LinkHandle {
    pub fn audio_session(&self) -> AudioSession {
        self.shared
            .audio
            .get()
            .copied()
            .unwrap_or(AudioSession::Legacy)
    }

    pub fn admits_text(&self, session: Option<&Session>) -> bool {
        if self.worker.is_none() {
            return false;
        }
        // A scripted pair that some other block keeps turns out of; speech is `text_block`'s read,
        // except on a queued session, whose pair keeps turns out while it speaks too.
        #[cfg(any(test, feature = "test-support"))]
        if let Some(session) = session
            && let Some(pair) = self.shared.output.pair_for_tests(session.generation)
            && (session.io.queued || matches!(pair.block, output::TurnBlock::Other))
        {
            return pair.turns;
        }
        self.audio_session() == AudioSession::Legacy
            || session.is_some_and(|session| {
                self.shared
                    .outbox(session, |outbox| {
                        outbox.queued_input.hold.is_none()
                            && self
                                .shared
                                .output
                                .queued_turn(session.generation, None, || {
                                    if session.open() {
                                        Ok(())
                                    } else {
                                        Err(SendDenied::Offline)
                                    }
                                })
                                .is_ok()
                    })
                    .unwrap_or(false)
            })
    }

    /// [`Self::admits_text`] without waiting: a busy outbox or output owner answers false.
    pub fn try_admits_text(&self, session: &Session) -> bool {
        if self.worker.is_none() {
            return false;
        }
        #[cfg(any(test, feature = "test-support"))]
        if let Some(pair) = self.shared.output.pair_for_tests(session.generation) {
            return pair.turns;
        }
        self.audio_session() == AudioSession::Legacy
            || session.open()
                && self.shared.outbox.try_lock().is_ok_and(|outbox| {
                    outbox.as_ref().is_some_and(|outbox| {
                        !outbox.pipe.is_aborted()
                            && outbox.generation == session.generation
                            && session.alive.load(Ordering::Acquire)
                            && outbox.queued_input.hold.is_none()
                            && self.shared.output.try_queued_turn_ready(session.generation)
                    })
                })
    }

    /// A queued pair the brain hasn't acknowledged the audio registration of: its turns wait for
    /// [`LinkEvent::TextReady`], which comes by the pair's startup deadline or the pair ends.
    pub fn awaits_text_ready(&self, session: &Session) -> bool {
        self.worker.is_some()
            && session.open()
            && self.shared.output.awaiting_registration(session.generation)
    }

    pub fn can_start_voice_gesture(&self, generation: u64) -> bool {
        if self.worker.is_none() || self.is_quitting() {
            return false;
        }
        #[cfg(any(test, feature = "test-support"))]
        if let Some(pair) = self.shared.output.pair_for_tests(generation) {
            return pair.ready;
        }
        if self.audio_session() == AudioSession::Legacy {
            return generation != 0
                && self.shared.legacy_voice.load(Ordering::Acquire) == generation;
        }
        self.shared.outbox.try_lock().is_ok_and(|outbox| {
            outbox.as_ref().is_some_and(|outbox| {
                outbox.generation == generation
                    && !outbox.closing.load(Ordering::Acquire)
                    && !outbox.pipe.is_aborted()
                    && outbox.queued_input.consent_answers == 0
                    && self.shared.output.try_queued_hold_ready(generation)
            })
        })
    }

    /// What keeps a typed turn out of `session`'s queued pair now, in one read of its blockers:
    /// `Speech` only when `run`'s owed quiet receipt is all. Never waits.
    ///
    /// # Errors
    /// `Busy` when the outbox or the output owner is contended: ask again, about the same run.
    pub fn text_block(
        &self,
        session: &Session,
        run: RunId,
    ) -> Result<output::TurnBlock, output::Denied> {
        if !session.open() {
            return Ok(output::TurnBlock::Other);
        }
        self.cut_block(session.generation, run, false)
    }

    /// What keeps a hold out of pair `generation` now, in one read of its blockers: `Speech`
    /// only when `run`'s speech is all. Never waits.
    ///
    /// # Errors
    /// `Busy` when the outbox or the output owner is contended: ask again, about the same run.
    pub fn hold_block(
        &self,
        generation: u64,
        run: RunId,
    ) -> Result<output::TurnBlock, output::Denied> {
        self.cut_block(generation, run, true)
    }

    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "whether the input is a hold or a turn"
    )]
    fn cut_block(
        &self,
        generation: u64,
        run: RunId,
        hold: bool,
    ) -> Result<output::TurnBlock, output::Denied> {
        #[cfg(any(test, feature = "test-support"))]
        if let Some(pair) = self.shared.output.pair_for_tests(generation) {
            return Ok(pair.block);
        }
        if self.worker.is_none()
            || self.is_quitting()
            || self.audio_session() == AudioSession::Legacy
        {
            return Ok(output::TurnBlock::Other);
        }
        let outbox = match self.shared.outbox.try_lock() {
            Ok(outbox) => outbox,
            Err(std::sync::TryLockError::WouldBlock) => return Err(output::Denied::Busy),
            Err(std::sync::TryLockError::Poisoned(_)) => return Ok(output::TurnBlock::Other),
        };
        if !outbox.as_ref().is_some_and(|outbox| {
            outbox.generation == generation
                && !outbox.pipe.is_aborted()
                && outbox.queued_input.hold.is_none()
                && (!hold
                    || !outbox.closing.load(Ordering::Acquire)
                        && outbox.queued_input.consent_answers == 0)
        }) {
            return Ok(output::TurnBlock::Other);
        }
        if hold {
            self.shared.output.try_hold_block(generation, run)
        } else {
            self.shared.output.try_turn_block(generation, run)
        }
    }

    /// A queued key-down needs a strictly older readiness stamp; equal ticks are ambiguous.
    pub fn voice_ready_before(&self, press: u64) -> bool {
        let ready = self.shared.voice_ready_at.load(Ordering::Acquire);
        ready != 0 && press > ready
    }

    /// Checks the exact pair before presence changes voice panels or attempts the offer.
    pub fn admits_voice(&self, generation: u64) -> bool {
        if self.worker.is_none() {
            return false;
        }
        self.audio_session() == AudioSession::Legacy
            || self
                .shared
                .outbox
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .as_ref()
                .is_some_and(|outbox| {
                    // A hold the pair still holds refuses another's recognition, so it's
                    // refused here, before the pending hold is touched.
                    outbox.generation == generation
                        && !outbox.pipe.is_aborted()
                        && outbox.queued_input.hold.is_none()
                        && outbox.queued_input.consent_answers == 0
                        && self.shared.output.queued_hold_ready(generation)
                })
    }

    pub fn output(&self) -> &output::OutputOwner {
        &self.shared.output
    }
    pub fn microphone_gate(&self) -> CollectionGate {
        self.shared.microphone.clone()
    }
    pub fn choice_revision(&self) -> u64 {
        self.shared.choice.load(Ordering::Acquire)
    }
    /// Moves with an erase and every operation that could change which account a model's requests
    /// go to, and with no model or settings write, unlike [`Self::choice_revision`].
    pub fn account_revision(&self) -> u64 {
        self.shared.account.load(Ordering::Acquire)
    }
    pub fn link_generation(&self) -> u64 {
        self.shared.generations.load(Ordering::Acquire)
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn track_input(&self, gesture: GestureId) {
        self.track_input_on(gesture, self.link_generation());
    }

    /// Tracks a gesture with the link generation sampled during recognition.
    pub fn track_input_on(&self, gesture: GestureId, generation: u64) {
        self.shared
            .input_generation
            .store(generation, Ordering::Relaxed);
        let _tracked = self
            .shared
            .input
            .try_update(Ordering::AcqRel, Ordering::Acquire, |input| {
                (input < QUIT_INPUT).then_some(u64::from(gesture.0))
            });
    }
    pub fn input_is(&self, gesture: GestureId) -> bool {
        self.shared.input_is(gesture)
    }
    /// Whether a hold's input is tracked, from its recognition until its owner clears or revokes it.
    pub fn tracks_input(&self) -> bool {
        tracks(self.shared.input.load(Ordering::Acquire))
    }
    pub fn clear_input(&self, gesture: GestureId) {
        self.shared.clear_input(gesture);
    }
    /// Watches `gesture`, whose held words the UI keeps, for a revoke of its input.
    pub fn watch_revoke(&self, gesture: GestureId, generation: u64) {
        self.shared
            .recovery_generation
            .store(generation, Ordering::Relaxed);
        self.shared
            .recovery
            .store(u64::from(gesture.0), Ordering::Release);
    }
    /// Whether the watched `gesture`'s input was revoked since it was watched.
    pub fn was_revoked(&self, gesture: GestureId) -> bool {
        self.shared.recovery.load(Ordering::Acquire) & !(DEFERRED_CANCEL | MUTATION_CANCEL_SENT)
            == u64::from(gesture.0) | REVOKED
    }
    /// Whether a Stop ended `gesture`, so it must not start or go on.
    pub fn hold_stopped(&self, gesture: GestureId) -> bool {
        u64::from(gesture.0) <= self.shared.stopped.load(Ordering::Acquire)
    }
    /// The view's fence on held input.
    pub fn input_fence(&self) -> InputFence {
        InputFence(Arc::clone(&self.shared))
    }
    /// Revokes `gesture`'s input if it is the tracked one, so none of its queued PCM is written;
    /// its wire cancel stays the owner's.
    pub fn revoke_input_of(&self, gesture: GestureId) -> bool {
        self.shared
            .revoke_input_if(|input| input == u64::from(gesture.0))
            .is_some()
    }
    /// Revokes the tracked hold's input, as a reset or a loss must: that hold may be older than
    /// the one the keys last armed, as a released hold's tail is.
    pub fn revoke_tracked_input(&self) -> Option<GestureId> {
        self.shared.revoke_input()
    }
    pub fn cancel_input(&self) -> bool {
        self.cancel_input_gesture().is_some()
    }
    pub fn cancel_input_gesture(&self) -> Option<GestureId> {
        let gesture = self.shared.revoke_input()?;
        self.send_input_cancel(gesture, None);
        Some(gesture)
    }

    /// Revokes local input without touching the outbox. The caller owns dispatch even if the
    /// UI ends the same hold first.
    pub fn revoke_input_for_dispatch(&self) -> Option<InputCancel> {
        let cancel = self.revoke_input_cancel()?;
        self.shared
            .mark_input_cancel(cancel.gesture, cancel.generation, DEFERRED_CANCEL);
        Some(cancel)
    }

    /// The matching cancel is owned by deferred dispatch, even before its outbox send.
    pub fn deferred_input_cancel(
        &self,
        gesture: GestureId,
        generation: u64,
    ) -> Option<InputCancel> {
        let watched = self.shared.recovery.load(Ordering::Acquire);
        (watched == u64::from(gesture.0) | REVOKED | DEFERRED_CANCEL
            && self.shared.recovery_generation.load(Ordering::Relaxed) == generation)
            .then_some(InputCancel {
                generation,
                gesture,
            })
    }

    pub(crate) fn revoke_input_cancel(&self) -> Option<InputCancel> {
        let generation = self.shared.input_generation.load(Ordering::Relaxed);
        let gesture = self.shared.revoke_input()?;
        Some(InputCancel {
            generation,
            gesture,
        })
    }

    /// Sends the revoked gesture's cancel on its original outbox, before any replacement offer.
    pub fn dispatch_input_cancel(&self, cancel: &InputCancel) -> bool {
        self.send_input_cancel(cancel.gesture, Some(cancel.generation))
    }

    fn send_input_cancel(&self, gesture: GestureId, generation: Option<u64>) -> bool {
        let cancel = ControlToBrain::GestureCancel { gesture };
        #[cfg(any(test, feature = "test-support"))]
        if let Some(recording) = &self.control_recording {
            return generation.is_none_or(|generation| generation == self.link_generation())
                && recording.try_send(cancel).is_ok();
        }
        let mut outbox = self
            .shared
            .outbox
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let Some(outbox) = outbox.as_mut().filter(|outbox| {
            generation.is_none_or(|generation| {
                generation == outbox.generation && !outbox.pipe.is_aborted()
            })
        }) else {
            return false;
        };
        if outbox.control.try_send(cancel).is_ok() {
            if generation.is_some()
                && let Some(cancelled) = outbox
                    .queued_input
                    .hold
                    .and_then(|hold| hold.cancelled(gesture))
            {
                outbox.queued_input.hold = Some(cancelled);
            }
            true
        } else {
            self.shared
                .abort_connection(outbox.generation, &outbox.pipe);
            false
        }
    }

    /// Marks Quit, so the link starts no brain from here on. Does not wait on the output owner,
    /// outbox or pipe.
    /// Returns false when Quit was already under way.
    pub fn begin_quit(&self) -> bool {
        let first = self.shared.input.fetch_or(QUIT_INPUT, Ordering::SeqCst) & QUIT_INPUT == 0;
        self.shared.spawn.quit();
        self.shared.microphone.cancel_current();
        // Wakes a link waiting for Retry, so it sees Quit and ends.
        if let Some(retry) = self.retry_sender() {
            let _woken = retry.try_send(());
        }
        first
    }

    /// Whether Quit has revoked input and reserved its last tracked gesture for shutdown.
    pub fn is_quitting(&self) -> bool {
        self.shared.quitting()
    }

    /// Tells a connected brain the user quit, after every delete the user confirmed that it
    /// hasn't been sent, so it ends its helpers and exits instead of relaunching the shell; then
    /// waits for the link to end. A link that's still connecting tells it once connected, and
    /// a full control queue is tried again. Blocks for up to [`CONNECT_TIMEOUT`] plus
    /// [`QUIT_TIMEOUT`], so call it off the UI thread; if the brain never takes them, the
    /// deletes and Quit aren't sent.
    pub fn finish_quit(&self) {
        self.finish_quit_by(Instant::now() + CONNECT_TIMEOUT + QUIT_TIMEOUT);
    }

    /// Finishes a scoped request off the UI thread. Only the tray's connected generation that
    /// delivered it and observed its child exit in time can supply the shell's half of the proof.
    pub fn finish_gate_quit(&self, tray: Option<u64>, asked: Instant, limit: Instant) {
        let deadline = (asked + CONNECT_TIMEOUT + QUIT_TIMEOUT).min(limit);
        self.finish_quit_by(deadline);
        if SCOPED_GATE
            && let Some(generation) = tray
            && !self.restarting()
            && self
                .quit_end()
                .delivered(generation, Instant::now(), deadline)
        {
            tracing::info!("scoped gate tray quit delivered and child exited");
        }
    }

    /// [`Self::finish_quit`], waiting for the link to end only until `deadline`.
    pub(crate) fn finish_quit_by(&self, deadline: Instant) {
        let Some(worker) = &self.worker else {
            return;
        };
        if SCOPED_GATE {
            let _first = self.shared.gate_quit_by.set(deadline);
        }
        let mut told = false;
        // shortcut: polls for the link's end; a joinable handle would avoid it, once Quit
        // needs more than this one wait.
        while !worker.done.is_closed() && Instant::now() < deadline {
            if !told {
                if !SCOPED_GATE {
                    let control = self
                        .shared
                        .control
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .clone();
                    // A stalled brain can't hold the shell open.
                    if let Some(control) = control {
                        control.set_timeout(Some(QUIT_TIMEOUT));
                    }
                }
                told = self.shared.tell_quit();
            }
            let poll = Duration::from_millis(10);
            thread::sleep(if SCOPED_GATE {
                poll.min(deadline.saturating_duration_since(Instant::now()))
            } else {
                poll
            });
        }
        if !told && !self.shared.quit_sent.load(Ordering::Acquire) {
            tracing::warn!("couldn't tell the brain about Quit");
        }
        if !worker.done.is_closed() {
            if SCOPED_GATE {
                self.shared
                    .output
                    .end(self.shared.generations.load(Ordering::Acquire));
            }
            tracing::warn!("the brain didn't close the pipe after Quit");
        }
    }

    /// How the last Quit ended the attempt it ended, with that attempt's generation once it was
    /// Connected. Read it after [`Self::finish_quit`]; it's Pending while the link thread runs.
    pub(crate) fn quit_end(&self) -> QuitEnding {
        if self
            .worker
            .as_ref()
            .is_some_and(|worker| !worker.done.is_closed())
        {
            return QuitEnding::Pending;
        }
        QuitEnding::Ended(self.shared.quit_end.get().copied())
    }

    /// Whether an erase ended the link, so the shell exits for a fresh one.
    #[must_use]
    pub fn restarting(&self) -> bool {
        self.shared.restart.load(Ordering::SeqCst)
    }

    /// Whether a restarting link has reaped its own brain child.
    #[must_use]
    pub fn restart_reaped(&self) -> bool {
        self.shared.restart_reaped.load(Ordering::Acquire)
    }

    /// Why the latest attempt failed, until an attempt connects.
    #[must_use]
    pub fn reason(&self) -> Option<Refusal> {
        self.failure().map(|(reason, _)| reason)
    }

    /// [`Self::reason`] with the folder to name for it, when a folder refused and is known.
    #[must_use]
    pub fn failure(&self) -> Option<(Refusal, Option<RefusedFolder>)> {
        self.shared
            .reason
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// The control writer's test hold: set 1 and the writer parks unwritten at its next
    /// message, showing 2.
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn control_writer_hold(&self) -> &std::sync::atomic::AtomicU8 {
        &self.shared.hold_control_writer
    }

    /// Holds a delete the user confirmed until [`LinkHandle::settle_delete`]; it's sent by
    /// [`LinkHandle::send_deletes`], and by Quit.
    pub fn delete(&self, thread: ThreadId) {
        self.cancel_input();
        self.hold_delete(thread);
    }

    /// Holds `thread`'s delete, as [`Self::delete`] does, leaving a live hold's input to the
    /// owner that decides whether the delete ends it.
    pub fn hold_delete(&self, thread: ThreadId) {
        self.shared.deletes().push(Held {
            thread,
            sent_on: None,
            resend: false,
        });
    }

    /// Queues the held deletes `session`'s connection hasn't been sent. False when some
    /// couldn't be: that connection has ended or its control queue is full. Never blocks.
    pub fn send_deletes(&self, session: &Session) -> bool {
        #[cfg(any(test, feature = "test-support"))]
        if let Some(recording) = &self.control_recording {
            return session.open()
                && queue_on(recording, session.generation, 0, &mut self.shared.deletes());
        }
        self.shared
            .outbox(session, |outbox| {
                !self.shared.erase_fenced(outbox.generation)
                    && queue_deletes(outbox, &mut self.shared.deletes())
            })
            .unwrap_or(false)
    }

    /// The brain answered `thread`'s delete, so it's no longer sent.
    pub fn settle_delete(&self, thread: ThreadId) {
        self.shared.deletes().retain(|held| held.thread != thread);
    }

    /// Whether [`LinkHandle::retry`] can start another attempt after `Failed`: false for a link
    /// with no worker, a drawing replay or an owned launch with a live request cap.
    #[must_use]
    pub fn retries(&self) -> bool {
        self.retry_sender().is_some()
    }

    fn retry_sender(&self) -> Option<&Sender<()>> {
        self.worker.as_ref()?.retry.as_ref()
    }

    /// Requests another attempt after `Failed`, or returns false if there is no retry listener.
    pub fn retry(&self) -> bool {
        let Some(retry) = self.retry_sender() else {
            return false;
        };
        match retry.try_send(()) {
            Ok(()) => true,
            Err(error) => {
                tracing::debug!("a retry is already pending");
                error.is_full()
            }
        }
    }

    /// Queues a control message for `session`'s brain. False when the connection ended or the
    /// mailbox refused. Stop, drawing clears, dismissals and scene refusals don't take the outbox
    /// lock. Once an erase is sent or reported, the connection takes only `Quitting` and
    /// `EraseProfile`, and no `EraseProfile` while the one it sent is unsettled.
    /// shortcut: control Debug prints physical points for assertions; use only redacted kinds if adding diagnostics here.
    #[expect(
        clippy::too_many_lines,
        reason = "each message kind's gate stays beside the send it guards"
    )]
    pub fn send_control(&self, session: &Session, mut message: ControlToBrain) -> bool {
        let erase = matches!(message, ControlToBrain::EraseProfile { .. });
        if self.worker.is_none()
            || self.shared.erase_fenced(session.generation)
                && !erase
                && message != ControlToBrain::Quitting
            || session.io.queued
                && matches!(
                    &message,
                    ControlToBrain::HoldRecognized { .. }
                        | ControlToBrain::Warm { .. }
                        | ControlToBrain::Settings(SettingsOp::SetTalkBack(_))
                )
        {
            return false;
        }
        if let ControlToBrain::VoiceHoldStopped { gesture } = &message {
            if let Some(retained) = self.retain_microphone_stop(session, *gesture) {
                return retained;
            }
            if session.io.queued {
                return true;
            }
        }
        if !session.open() {
            return false;
        }
        if matches!(
            &message,
            ControlToBrain::Stop { .. }
                | ControlToBrain::StopSpeech { .. }
                | ControlToBrain::StopScenes { .. }
                | ControlToBrain::ClearDrawing { .. }
                | ControlToBrain::ClearScenes { .. }
                | ControlToBrain::DismissDrawing { .. }
                | ControlToBrain::SceneFailed { .. }
        ) {
            #[cfg(any(test, feature = "test-support"))]
            if let Some(recording) = &self.control_recording {
                return recording.try_send(message).is_ok();
            }
            return session
                .io
                .control
                .as_ref()
                .and_then(WeakSender::upgrade)
                .is_some_and(|out| session.open() && out.try_send(message).is_ok());
        }
        let shared = &self.shared;
        let mutation = session.revokes_input(&message);
        if session.io.queued
            && session.generation == self.link_generation()
            && let ControlToBrain::GestureCancel { gesture } = &message
        {
            shared.clear_input(*gesture);
            shared.microphone.cancel(*gesture);
        }
        let send = |out: &Sender<ControlToBrain>, input: &mut QueuedInput, message| {
            // The mutation that revoked this hold queued its cancel already: the brain hears it once.
            if let ControlToBrain::GestureCancel { gesture } = &message
                && shared.mutation_cancelled(*gesture, session.generation)
            {
                return true;
            }
            // An attached turn goes to the sign-in it was sent for. The brain pins that only when it
            // takes the turn up, so one still on its way is taken back before the change is told.
            if (erase || changes_hold_route(&message))
                && let Some(turn) = shared.unnamed.on(session.generation)
                && !shared.queue_control(
                    session,
                    out,
                    input,
                    ControlToBrain::WithdrawAttached { turn },
                )
            {
                return false;
            }
            if erase || changes_account(&message) {
                shared.account.fetch_add(1, Ordering::AcqRel);
            }
            if mutation {
                let cancelled = shared.revoke_input();
                let choice = &shared.choice;
                let revision = choice.try_update(Ordering::AcqRel, Ordering::Acquire, |old| {
                    old.checked_add(1)
                });
                if revision.is_err() {
                    return false;
                }
                if let Some(gesture) = cancelled {
                    let cancel = ControlToBrain::GestureCancel { gesture };
                    if !shared.queue_control(session, out, input, cancel) {
                        return false;
                    }
                    shared.mark_input_cancel(gesture, session.generation, MUTATION_CANCEL_SENT);
                }
            }
            shared.queue_control(session, out, input, message)
        };
        #[cfg(any(test, feature = "test-support"))]
        if let Some(recording) = &self.control_recording {
            let queued = send(recording, &mut QueuedInput::default(), message);
            if !queued && mutation {
                shared.lose(session.generation, &session.alive);
            }
            return queued;
        }
        let generation = session.generation;
        // The fence, the erase's debt and the queue change together under the outbox, so no
        // write passes an erase queued meanwhile and an erase that isn't queued owes nothing.
        shared
            .outbox(session, |outbox| {
                if shared.erase_fenced(generation) && !erase && message != ControlToBrain::Quitting
                {
                    return false;
                }
                let owed = match &message {
                    ControlToBrain::EraseProfile { request, .. } => {
                        let Some(replaced) = shared.erase_owed.owe(generation, *request) else {
                            return false;
                        };
                        Some((*request, replaced))
                    }
                    _ => None,
                };
                if let ControlToBrain::ClearMainChat { after_turns, .. } = &mut message {
                    *after_turns = outbox.submits.load(Ordering::SeqCst);
                }
                let queued = send(&outbox.control, &mut outbox.queued_input, message);
                if !queued {
                    if mutation {
                        shared.lose(generation, &session.alive);
                        shared.abort_connection(generation, &outbox.pipe);
                    }
                    if let Some((request, replaced)) = owed {
                        shared.erase_owed.unsend(generation, request, replaced);
                    }
                }
                queued
            })
            .unwrap_or(false)
    }

    /// Queues a read-only control message for `session` without waiting: false when the outbox is
    /// contended, the pair is closed or fenced, or its queue is full. Reads only; a message that
    /// revokes input or changes the erase debt goes through `send_control`.
    pub fn try_send_read(&self, session: &Session, message: ControlToBrain) -> bool {
        if self.worker.is_none()
            || !session.open()
            || self.shared.erase_fenced(session.generation)
            || session.revokes_input(&message)
        {
            return false;
        }
        #[cfg(any(test, feature = "test-support"))]
        if let Some(recording) = &self.control_recording {
            return self.shared.queue_control(
                session,
                recording,
                &mut QueuedInput::default(),
                message,
            );
        }
        let Ok(mut outbox) = self.shared.outbox.try_lock() else {
            return false;
        };
        let Some(outbox) = outbox.as_mut().filter(|outbox| {
            outbox.generation == session.generation
                && !outbox.pipe.is_aborted()
                && session.alive.load(Ordering::Acquire)
        }) else {
            return false;
        };
        self.shared
            .queue_control(session, &outbox.control, &mut outbox.queued_input, message)
    }

    /// Whether the ordinary queued output can admit a Settings audition without cutting other work.
    ///
    /// # Errors
    /// `Busy` while another owner holds the snapshot lock.
    pub fn voice_preview_available(&self, session: &Session) -> Result<bool, output::Denied> {
        if !session.open() {
            return Ok(false);
        }
        self.shared.output.try_preview_ready(session.generation)
    }

    /// Offers the preference without interrupting a queued pair's work.
    ///
    /// # Errors
    /// Busy if the pair is not idle; otherwise Stale or Lost if it cannot take the offer.
    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "the wire preference is a boolean"
    )]
    pub fn send_talk_back(&self, session: &Session, on: bool) -> Result<(), output::Denied> {
        use output::Denied;

        let message = ControlToBrain::Settings(SettingsOp::SetTalkBack(on));
        if !session.io.queued {
            return self
                .send_control(session, message)
                .then_some(())
                .ok_or(Denied::Lost);
        }
        let shared = &self.shared;
        shared
            .outbox(session, |outbox| {
                if shared.erase_fenced(session.generation) {
                    return Err(Denied::Stale);
                }
                let input = &mut outbox.queued_input;
                if input.hold.is_some() || input.settings_answers != 0 || self.voice_stop_pending()
                {
                    return Err(Denied::Busy);
                }
                shared.output.switch_talk_back(session.generation, on, || {
                    session.open()
                        && !shared.quitting()
                        && shared.queue_control(session, &outbox.control, input, message)
                })
            })
            .unwrap_or(Err(Denied::Stale))
    }

    /// Ends `session`'s connection, as a malformed frame does, so the link reconnects. Nothing
    /// happens once that connection has ended. It waits on no I/O or join, only briefly on the
    /// output owner's mutex. On return the output owner holds no command sender for that
    /// generation's speaker, however late the link thread's teardown is.
    pub fn end(&self, session: &Session) {
        if self.worker.is_none() {
            return;
        }
        #[cfg(any(test, feature = "test-support"))]
        if let Some(recording) = &self.control_recording
            && recording.capacity().is_some()
        {
            recording.close();
        }
        session.close();
        if session.io.queued {
            session.alive.store(false, Ordering::Release);
        } else {
            self.shared.connection(session, |outbox| {
                self.shared
                    .abort_connection(session.generation, &outbox.pipe);
            });
            self.shared.lose(session.generation, &session.alive);
        }
        self.shared.output.end(session.generation);
    }

    /// Queues a typed turn or a page request for `session`'s brain, like
    /// [`LinkHandle::send_control`]. A turn is counted once queued; one past the count ends the
    /// connection instead.
    ///
    /// # Errors
    /// [`SendDenied::Busy`] when the pair is up but closed to this input now; [`SendDenied::Offline`]
    /// when the session, its outbox or its pipe is gone.
    pub fn send_data(
        &self,
        session: &Session,
        message: impl Into<Outgoing>,
    ) -> Result<(), SendDenied> {
        use kumochi_protocol::constants::TYPED_SCREEN;
        use kumochi_protocol::message::ScreenChoice;
        let Outgoing { message, app } = message.into();
        let mic = if let DataToBrain::MicPcm(packet) = &message {
            Some(packet.gesture)
        } else {
            None
        };
        let queued_turn = match &message {
            // It goes only with its images, through [`Self::send_attached`].
            DataToBrain::TextSubmit {
                screen: ScreenChoice::Attached(_) | ScreenChoice::AttachedSentOn(_),
                ..
            } => return Err(SendDenied::Busy),
            DataToBrain::TextSubmit {
                screen: ScreenChoice::Include { .. },
                ..
            } if session.io.queued => return Err(SendDenied::Busy),
            DataToBrain::TextSubmit {
                screen: ScreenChoice::Screen(_) | ScreenChoice::ScreenSentOn(..),
                ..
            } if !TYPED_SCREEN => {
                if session.io.queued {
                    return Err(SendDenied::Busy);
                }
                None
            }
            message => turn_of(message),
        };
        let out = match app.zip(turn_of(&message)) {
            Some((app, turn)) => {
                DataOut::Linked(Box::new([DataToBrain::TaskApp { turn, app }, message]))
            }
            None => DataOut::Submit(message),
        };
        self.queue_data(session, &mut Some(out), queued_turn, mic)
    }

    /// Queues `submit` with the images it names, as [`Self::send_data`] queues a typed turn: one
    /// item, all of it or none.
    ///
    /// # Errors
    /// Why it wasn't queued, as [`Self::send_data`] says it, with the images back.
    pub fn send_attached(
        &self,
        session: &Session,
        submit: impl Into<Outgoing>,
        images: Vec<Attachment>,
    ) -> Result<(), (SendDenied, Vec<Attachment>)> {
        let attached = attached::Attached::new(submit.into(), images)
            .map_err(|images| (SendDenied::Busy, images))?;
        let turn = attached.turn();
        let mut out = Some(DataOut::Attached(Some(Box::new(attached))));
        // Before it's queued, so no answer or account change can come between.
        let unnamed = &self.shared.unnamed;
        let before = unnamed.replace(Some((session.generation, turn)));
        self.queue_data(session, &mut out, Some(turn), None)
            .map_err(|denied| {
                unnamed.replace(before);
                let Some(DataOut::Attached(kept)) = &mut out else {
                    unreachable!("a refused item is given back")
                };
                let kept = kept.take().expect("only the writer sends it");
                (denied, kept.into_images())
            })
    }

    /// Queues what `out` holds, which stays there when it's refused.
    fn queue_data(
        &self,
        session: &Session,
        out: &mut Option<DataOut>,
        queued_turn: Option<u32>,
        mic: Option<GestureId>,
    ) -> Result<(), SendDenied> {
        if !session.open() || (mic.is_some() && self.is_quitting()) {
            return Err(SendDenied::Offline);
        }
        #[cfg(any(test, feature = "test-support"))]
        if let Some(sent) = self.record(session, out, queued_turn) {
            return sent;
        }
        self.shared
            .outbox(session, |outbox| {
                // Under the outbox, so a microphone packet can't follow an erase queued meanwhile.
                if self.shared.erase_fenced(session.generation)
                    || mic.is_some() && self.is_quitting()
                {
                    return Err(SendDenied::Offline);
                }
                let turn = match &out {
                    Some(DataOut::Attached(_) | DataOut::Linked(_)) => true,
                    Some(DataOut::Submit(message)) => turn_of(message).is_some(),
                    Some(DataOut::Credit) | None => false,
                };
                if turn && outbox.submits.load(Ordering::SeqCst) == u32::MAX {
                    self.shared.lose(session.generation, &session.alive);
                    self.shared
                        .abort_connection(session.generation, &outbox.pipe);
                    return Err(SendDenied::Offline);
                }
                let mut enqueue = || {
                    let sending = out.take().expect("an item is queued once");
                    let (denied, refused) = match outbox.data.try_send(sending) {
                        Ok(()) => return Ok(()),
                        Err(async_channel::TrySendError::Full(out)) => (SendDenied::Busy, out),
                        Err(async_channel::TrySendError::Closed(out)) => (SendDenied::Offline, out),
                    };
                    *out = Some(refused);
                    Err(denied)
                };
                let queued = if session.io.queued && queued_turn.is_some() {
                    if outbox.queued_input.hold.is_some() {
                        return Err(SendDenied::Busy);
                    }
                    self.shared
                        .output
                        .queued_turn(session.generation, queued_turn, || {
                            if session.open() {
                                enqueue()
                            } else {
                                Err(SendDenied::Offline)
                            }
                        })
                } else if let Some(gesture) = mic.filter(|_| session.io.queued) {
                    if outbox.queued_input.hold == Some(QueuedHold::Listening(gesture))
                        && self.input_is(gesture)
                    {
                        enqueue()
                    } else {
                        Err(SendDenied::Busy)
                    }
                } else {
                    enqueue()
                };
                if queued.is_ok() && turn {
                    outbox.submits.fetch_add(1, Ordering::SeqCst);
                }
                queued
            })
            .unwrap_or(Err(SendDenied::Offline))
    }
}

#[cfg(any(test, feature = "test-support"))]
impl LinkHandle {
    /// Hands `out` to this handle's recording, if it has one, frame by frame: what the send did,
    /// or `None` when no recording stands in for a real pair.
    fn record(
        &self,
        session: &Session,
        out: &mut Option<DataOut>,
        queued_turn: Option<u32>,
    ) -> Option<Result<(), SendDenied>> {
        let recording = self.recording.as_ref()?;
        if self.shared.erase_fenced(session.generation) {
            return Some(Err(SendDenied::Offline));
        }
        // A queued session's scripted pair refuses a turn while it keeps turns out, as the
        // output owner does until the speaking run's quiet receipt.
        if session.io.queued
            && queued_turn.is_some()
            && (self.shared.output.pair_for_tests(session.generation)).is_some_and(|p| !p.turns)
        {
            return Some(Err(SendDenied::Busy));
        }
        let keep = |message| match recording.try_send(message) {
            Ok(()) => Ok(()),
            Err(async_channel::TrySendError::Full(_)) => Err(SendDenied::Busy),
            Err(async_channel::TrySendError::Closed(_)) => Err(SendDenied::Offline),
        };
        Some(match out {
            Some(DataOut::Submit(message)) => {
                keep(std::mem::replace(message, DataToBrain::Credit { bytes: 0 }))
            }
            Some(DataOut::Linked(frames)) => {
                frames.iter().try_for_each(|frame| keep(frame.clone()))
            }
            Some(DataOut::Attached(Some(attached))) => {
                attached.frames(|message| keep(message.clone()))
            }
            Some(DataOut::Attached(None) | DataOut::Credit) | None => Err(SendDenied::Offline),
        })
    }

    /// A handle with no link thread, pipe or outbox, so every send reports the connection gone.
    pub fn detached() -> Self {
        let (retry, _retries) = async_channel::bounded(1);
        let (_alive, done) = async_channel::bounded(1);
        Self {
            shared: Arc::new(Shared::default()),
            worker: Some(LinkWorker {
                retry: Some(retry),
                done,
            }),
            recording: None,
            control_recording: None,
        }
    }

    /// [`LinkHandle::detached`] on a link that ends on its first failure, as the drawing replay's.
    pub fn detached_without_retry() -> Self {
        let mut link = Self::detached();
        if let Some(worker) = &mut link.worker {
            worker.retry = None;
        }
        link
    }

    /// Sets the latest attempt's reason, as the link thread does before it reports Failed.
    pub fn set_reason(&self, reason: Option<Refusal>) {
        self.shared.set_reason(reason);
    }

    /// [`Self::set_reason`] for a refused data folder whose chain stops at `folder`.
    pub fn set_refused_folder(&self, folder: RefusedFolder) {
        self.shared
            .set_failure(Some((Refusal::FolderUntrusted, Some(folder))));
    }

    /// Marks the restart an erase decides, as the link thread does before it reports one.
    pub fn mark_restarting(&self) {
        self.shared.restart.store(true, Ordering::SeqCst);
    }

    pub fn recording() -> (Self, Receiver<DataToBrain>) {
        let (recording, requests) = async_channel::unbounded();
        let mut link = Self::detached();
        link.recording = Some(recording);
        link.shared.generations.store(1, Ordering::Release);
        link.shared.voice_ready_at.store(1, Ordering::Release);
        link.shared.legacy_voice.store(1, Ordering::Release);
        // Session 1's output, as a normal launch has it: none, so a hold's claim can be granted.
        link.shared.output.begin_quiet(1);
        (link, requests)
    }

    pub fn set_recorded_generation(&self, generation: u64) {
        assert!(
            self.control_recording.is_some(),
            "only a recording can simulate link generations"
        );
        self.shared.generations.store(generation, Ordering::Release);
        self.shared
            .legacy_voice
            .store(generation, Ordering::Release);
    }

    pub fn record_controls(&mut self) -> Receiver<ControlToBrain> {
        let (sender, receiver) = async_channel::unbounded();
        self.control_recording = Some(sender);
        receiver
    }

    pub fn record_controls_bounded(&mut self) -> Receiver<ControlToBrain> {
        let (sender, receiver) = async_channel::bounded(CONTROL_QUEUE);
        self.control_recording = Some(sender);
        receiver
    }
}

#[cfg(any(test, feature = "test-support"))]
impl Session {
    /// A session with no connection behind it: its grants only add up here.
    pub fn detached(generation: u64, incarnation: Incarnation) -> Self {
        Self::detached_with_sealer(
            generation,
            incarnation,
            Some(platform::key_sealer::KeySealer::Detached(Ok(()))),
        )
    }

    pub(crate) fn detached_with_sealer(
        generation: u64,
        incarnation: Incarnation,
        key_sealer: Option<platform::key_sealer::KeySealer>,
    ) -> Self {
        let (wake, _sleeping) = async_channel::bounded::<DataOut>(1);
        Self {
            alive: Arc::new(AtomicBool::new(true)),
            closing: Arc::default(),
            generation,
            io: Arc::new(SessionIo {
                key_sealer,
                link: Weak::new(),
                tuning: ShellTuning::default(),
                queued: false,
                narrated: None,
                control: None,
                playback_stop: Arc::default(),
                speaking: Arc::default(),
                bytes: AtomicU32::new(0),
                wake: wake.downgrade(),
                drawing_font_family: None,
            }),
            issue_origin: IssueSession {
                incarnation,
                epoch: generation,
            },
        }
    }

    /// [`Self::detached`] on a queued audio pair, whose turns its output owner admits.
    pub fn detached_queued(generation: u64, incarnation: Incarnation) -> Self {
        let mut session = Self::detached(generation, incarnation);
        Arc::get_mut(&mut session.io)
            .expect("a new session's io is its own")
            .queued = true;
        session
    }

    /// Presents `run`'s speech, with evidence for an hour, or none.
    #[cfg(any(test, feature = "test-support"))]
    pub fn present_for_tests(&self, run: Option<RunId>) {
        let (changed, _woken) = async_channel::bounded(1);
        let speech = run.map(|run| {
            let speech =
                crate::speaker::queued::Speech::presented_for(changed, Duration::from_secs(3600));
            Arc::new((run, speech))
        });
        self.io.speaking.store(speech);
    }

    /// Binds `run`'s speech to this pair; the returned hook publishes its frontier as its worker
    /// would.
    #[cfg(any(test, feature = "test-support"))]
    pub fn speak_for_tests(&self, run: RunId) -> impl Fn(crate::speaker::Frontier) + use<> {
        let (changed, _woken) = async_channel::bounded(1);
        let speech = crate::speaker::queued::Speech::new(
            changed,
            crate::voice::level::VoiceLevel::default(),
        );
        self.io
            .speaking
            .store(Some(Arc::new((run, speech.clone()))));
        move |level| speech.reached(level)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn fail_playback_for_tests(&self, reason: crate::speaker::PlaybackFailure) {
        self.io
            .speaking
            .load()
            .as_ref()
            .expect("bound speech")
            .1
            .failed(reason);
    }

    /// The credit granted and not yet sent.
    pub fn granted(&self) -> u32 {
        self.io.bytes.load(Ordering::SeqCst)
    }

    /// Its queued worker plays `run`, so that run's playback stop reaches it.
    pub fn playing_for_tests(&self, run: RunId) {
        let stop = crate::speaker::queued::StopSignal::for_tests();
        self.io.playback_stop.store(Some(Arc::new((run, stop))));
    }
}

/// Where to find the brain.
#[derive(Debug)]
struct Link {
    brain: PathBuf,
    session: u32,
    audio: AudioSession,
    shared: Arc<Shared>,
    relaunch: Relaunch,
    at_ready: Option<AtReady>,
    start: ParentBoundStart,
}

/// A link that hasn't started connecting, so the UI can arm the keyboard first. Dropping it
/// unstarted ends the link, and Quit then waits for nothing.
#[derive(Debug)]
pub struct LinkStart {
    link: Link,
    events: Sender<LinkEvent>,
    retries: Receiver<()>,
    alive: Sender<()>,
}

/// One attempt's drawing snapshot. Only the numeric profile goes over the pipe.
#[derive(Clone, Default)]
pub struct DrawingText {
    pub profile: Option<TextMetricsV1>,
    pub font_family: Option<Arc<str>>,
    /// A probe for the profile is still out within its budget, so asking again may find it.
    pub probing: bool,
}

/// Prepares the link. It reports on `events` once started, and ends when the UI drops the
/// receiver or the user quits. Only queued pairs use the selected narration mode.
///
/// # Errors
/// Fails when the shell can't find its own path or session, or when a conducted queued link is
/// given a bounded sender.
pub fn prepare(
    events: Sender<LinkEvent>,
    audio: AudioSession,
    narration: Narration,
) -> std::io::Result<(LinkHandle, LinkStart)> {
    let route = Route {
        relaunch: Relaunch::Ordinary,
        at_ready: None,
        start: StartMode::Normal.into(),
    };
    let link = linked(
        &events,
        audio,
        narration,
        route,
        Shared::prepared(narration),
        located,
    )?;
    Ok(start(link, events))
}

/// The policy an owned Normal start runs under. Production passes only this.
pub(crate) const NORMAL_OWNED: Relaunch = Relaunch::Ordinary;

/// Prepares a link that owns its brain as a child in the caller's `audio` session: `at_ready`
/// runs at each child's READY, before the instance item is read. Replay and capped starts never
/// restart, so a fresh brain cannot reset a session's cap.
///
/// # Errors
/// `Unsupported`, before any worker, unless this host may own a brain child as this edition;
/// otherwise as [`prepare`].
pub fn prepare_owned(
    events: Sender<LinkEvent>,
    audio: AudioSession,
    narration: Narration,
    at_ready: AtReady,
    launch: ParentBoundStart,
) -> std::io::Result<(LinkHandle, LinkStart)> {
    let route = owned(
        at_ready,
        launch,
        kumochi_protocol::constants::ProductIdentity::ACTIVE,
        NORMAL_OWNED,
    )?;
    let link = linked(
        &events,
        audio,
        narration,
        route,
        Shared::prepared(narration),
        located,
    )?;
    Ok(start(link, events))
}

/// What a link runs: its relaunch policy, its step at READY and what its brain serves.
#[derive(Debug)]
pub(crate) struct Route {
    relaunch: Relaunch,
    at_ready: Option<AtReady>,
    start: ParentBoundStart,
}

/// An owned link's route. The host's admission comes first, whatever the policy, so no policy
/// lets a host that can't own a brain child reach one. Only an uncapped Normal runs `normal`.
pub(crate) fn owned(
    at_ready: AtReady,
    start: ParentBoundStart,
    identity: kumochi_protocol::constants::ProductIdentity,
    normal: Relaunch,
) -> std::io::Result<Route> {
    if !platform::admits_owned(identity) {
        return Err(std::io::ErrorKind::Unsupported.into());
    }
    let relaunch = match start {
        ParentBoundStart {
            mode: StartMode::Normal,
            live_budget: None,
        } => normal,
        _ => Relaunch::Never,
    };
    Ok(Route {
        relaunch,
        at_ready: Some(at_ready),
        start,
    })
}

/// The shell's brain path and session.
fn located() -> std::io::Result<(PathBuf, u32)> {
    let exe = std::env::current_exe()?;
    // Before the bundle check, so a platform with no transport refuses as unsupported.
    let session = platform::session_id()?;
    Ok((platform::brain_path(&exe)?, session))
}

/// Every prepared link's one builder: a conducted queued link refuses a bounded sender before
/// anything is located, and the scoped Gate never relaunches.
fn linked(
    events: &Sender<LinkEvent>,
    audio: AudioSession,
    narration: Narration,
    route: Route,
    shared: Shared,
    locate: impl FnOnce() -> std::io::Result<(PathBuf, u32)>,
) -> std::io::Result<Link> {
    // The narration bridge refuses a bounded sender at attendance, which would end it silently.
    if audio == AudioSession::QueuedRequired
        && narration == Narration::Conducted
        && events.capacity().is_some()
    {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    let (brain, session) = locate()?;
    Ok(Link {
        brain,
        session,
        audio,
        shared: Arc::new(shared),
        relaunch: if SCOPED_GATE {
            Relaunch::Never
        } else {
            route.relaunch
        },
        at_ready: route.at_ready,
        start: route.start,
    })
}

/// Prepares the shell's link when the platform has no admitted brain transport.
/// Reports `Failed` immediately and leaves Retry unavailable. There is no worker or session.
/// # Errors
/// Returns `BrokenPipe` if the event receiver is closed or `WouldBlock` if its queue is full.
pub fn prepare_disconnected(events: &Sender<LinkEvent>) -> std::io::Result<LinkHandle> {
    events
        .try_send(LinkEvent::State(LinkState::Failed))
        .map_err(|error| match error {
            async_channel::TrySendError::Closed(_) => std::io::ErrorKind::BrokenPipe,
            async_channel::TrySendError::Full(_) => std::io::ErrorKind::WouldBlock,
        })?;
    Ok(LinkHandle {
        shared: Arc::new(Shared::default()),
        worker: None,
        #[cfg(any(test, feature = "test-support"))]
        recording: None,
        #[cfg(any(test, feature = "test-support"))]
        control_recording: None,
    })
}

/// Starts a link whose attempts `connect` makes with the link's spawn word, for tests that script
/// the brain and its child.
#[cfg(any(test, feature = "test-support"))]
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "only the core's own tests script a link")
)]
pub(crate) fn start_scripted(
    events: Sender<LinkEvent>,
    audio: AudioSession,
    connect: impl FnMut(
        &Arc<platform::SpawnWord>,
        Option<IssueSession>,
        Instant,
    ) -> Result<(Connection, Option<platform::ChildOwner>), platform::Failed>
    + Send
    + 'static,
) -> LinkHandle {
    start_scripted_with(events, audio, Relaunch::Ordinary, connect)
}

/// [`start_scripted`] with its relaunch policy supplied.
#[cfg(any(test, feature = "test-support"))]
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "only the core's own tests script a link")
)]
pub(crate) fn start_scripted_with(
    events: Sender<LinkEvent>,
    audio: AudioSession,
    relaunch: Relaunch,
    mut connect: impl FnMut(
        &Arc<platform::SpawnWord>,
        Option<IssueSession>,
        Instant,
    ) -> Result<(Connection, Option<platform::ChildOwner>), platform::Failed>
    + Send
    + 'static,
) -> LinkHandle {
    let link = Link {
        brain: PathBuf::new(),
        session: 0,
        audio,
        shared: Arc::new(Shared::default()),
        relaunch,
        at_ready: None,
        start: StartMode::Normal.into(),
    };
    let (handle, start) = start(link, events);
    let word = Arc::clone(&start.link.shared.spawn);
    thread::spawn(move || {
        start
            .link
            .run_with(&start.events, &start.retries, |repair_of, by| {
                connect(&word, repair_of, by)
            });
        drop(start.alive);
    });
    handle
}

/// Starts an owned link built from `route` by the builder production uses, with a spawn word of
/// its own and no bundle; `connect` gets the link's own step at READY.
#[cfg(any(test, feature = "test-support"))]
#[cfg_attr(
    not(all(test, target_os = "macos")),
    expect(dead_code, reason = "only the Mac's own tests script an owned link")
)]
pub(crate) fn start_scripted_owned(
    events: Sender<LinkEvent>,
    audio: AudioSession,
    route: Route,
    mut connect: impl FnMut(
        &Arc<platform::SpawnWord>,
        Option<&AtReady>,
        Instant,
    ) -> Result<(Connection, Option<platform::ChildOwner>), platform::Failed>
    + Send
    + 'static,
) -> std::io::Result<LinkHandle> {
    let link = linked(
        &events,
        audio,
        Narration::Plain,
        route,
        Shared::default(),
        || Ok((PathBuf::new(), 0)),
    )?;
    let (handle, start) = start(link, events);
    thread::spawn(move || {
        let LinkStart {
            link,
            events,
            retries,
            alive,
        } = start;
        let word = Arc::clone(&link.shared.spawn);
        link.run_with(&events, &retries, |_, by| {
            connect(&word, link.at_ready.as_ref(), by)
        });
        drop(alive);
    });
    Ok(handle)
}

fn start(link: Link, events: Sender<LinkEvent>) -> (LinkHandle, LinkStart) {
    let (retry, retries) = async_channel::bounded(1);
    let (alive, done) = async_channel::bounded::<()>(1);
    link.shared.audio.get_or_init(|| link.audio);
    let handle = LinkHandle {
        shared: Arc::clone(&link.shared),
        worker: Some(LinkWorker {
            // Only a link that relaunches waits for Retry.
            retry: (link.relaunch == Relaunch::Ordinary).then_some(retry),
            done,
        }),
        #[cfg(any(test, feature = "test-support"))]
        recording: None,
        #[cfg(any(test, feature = "test-support"))]
        control_recording: None,
    };
    let start = LinkStart {
        link,
        events,
        retries,
        alive,
    };
    (handle, start)
}

impl LinkStart {
    /// Starts connecting on the link thread, which may start the brain.
    /// The host selects its drawing font and samples it on each attempt, before any pipe opens;
    /// the attempt asks again while the sample says a probe is out. Each attempt passes its own
    /// fresh deadline, so the host may key per-attempt state on it.
    ///
    /// # Errors
    /// Fails when the thread can't start.
    pub fn spawn(
        self,
        text_metrics: impl FnMut(Instant) -> DrawingText + Send + 'static,
    ) -> std::io::Result<()> {
        let Self {
            link,
            events,
            retries,
            alive,
        } = self;
        thread::Builder::new()
            .name("link".to_owned())
            .spawn(move || {
                link.run(&events, &retries, text_metrics);
                drop(alive);
            })?;
        Ok(())
    }
}

impl Link {
    /// Connects, attends, and reconnects after a loss. The first loss relaunches the brain on
    /// its own; another within [`REPEAT_WINDOW`], or a failed connect, waits for Retry.
    fn run(
        &self,
        events: &Sender<LinkEvent>,
        retries: &Receiver<()>,
        mut text_metrics: impl FnMut(Instant) -> DrawingText,
    ) {
        self.run_with(events, retries, |repair_of, reconnect_by| {
            let drawing = settled_text(&mut text_metrics, reconnect_by, &self.shared, events)
                .ok_or(platform::LinkError::Quitting)?;
            platform::connect(
                &self.brain,
                self.session,
                &self.shared.spawn,
                self.audio,
                repair_of,
                reconnect_by,
                || self.quitting(),
                |control| {
                    self.quit_parked(control);
                },
                |_| drawing.clone(),
                self.at_ready.as_ref(),
                self.start,
            )
        });
    }

    /// [`Self::run`] with its connection attempt supplied. A child's custody is settled once its
    /// connection ends, before any other attempt, so a replacement starts only after a reap.
    fn run_with(
        &self,
        events: &Sender<LinkEvent>,
        retries: &Receiver<()>,
        mut connect: impl FnMut(
            Option<IssueSession>,
            Instant,
        )
            -> Result<(Connection, Option<platform::ChildOwner>), platform::Failed>,
    ) {
        let mut state = LinkState::Connecting;
        let mut last_loss: Option<Instant> = None;
        let mut repair_of = None;
        loop {
            if self.quitting() || events.send_blocking(LinkEvent::State(state)).is_err() {
                return;
            }
            let reconnect_by = Instant::now() + CONNECT_TIMEOUT;
            let (connection, child) = match connect(repair_of, reconnect_by) {
                Ok(connected) => {
                    self.shared.set_reason(None);
                    connected
                }
                // Only a definitive refusal outlives the Quit; its teardown names nothing.
                Err(failed) if self.quitting() => {
                    if failed.error.definitive() {
                        failed.error.log_unreachable();
                        self.shared.set_reason(Some(failed.error.refusal()));
                    }
                    if let Some(child) = failed.child {
                        let _first = self.shared.quit_end.set(QuitEnd {
                            generation: None,
                            outcome: QuitOutcome::unconnected(child),
                        });
                    }
                    return;
                }
                // Quitting without Quit is the drawing wait's: the UI dropped the link.
                Err(platform::Failed {
                    error: platform::LinkError::Quitting,
                    child: None,
                }) if events.is_closed() => return,
                Err(platform::Failed { error, child }) => {
                    if SCOPED_GATE && let Some(child) = child {
                        let _first = self.shared.quit_end.set(QuitEnd {
                            generation: None,
                            outcome: QuitOutcome::unconnected(child),
                        });
                    }
                    error.log_unreachable();
                    let failure = platform::named_refusal(error.refusal());
                    if self.relaunch == Relaunch::Never {
                        self.refuse(events, failure);
                        return;
                    }
                    self.shared.set_failure(Some(failure));
                    if !wait_for_retry(events, retries, error.state()) {
                        return;
                    }
                    (state, last_loss, repair_of) = (LinkState::Connecting, None, None);
                    continue;
                }
            };
            tracing::info!(incarnation = ?connection.issue_origin.incarnation, "connected to the brain");
            let previous = connection.issue_origin;
            let attempt = Arc::<Attempt>::default();
            let attended =
                self.attend_until(connection, child.as_ref(), events, reconnect_by, &attempt);
            // A loss seen before any Quit is kept, even if a Quit lands during settlement.
            if matches!(attended, Attendance::Lost | Attendance::Retry) && !self.quitting() {
                self.shared.set_reason(Some(Refusal::Lost));
            }
            let settled = child.map(platform::ChildOwner::settle);
            let restart = self.relaunch == Relaunch::Ordinary
                && attempt.generation.get().is_some_and(|&generation| {
                    self.shared.erase_owed.on(generation)
                        && self.shared.erase_fence.load(Ordering::SeqCst) != generation
                });
            if restart && matches!(settled, Some(platform::Settled::Reaped(_))) {
                self.shared.restart_reaped.store(true, Ordering::Release);
            }
            if self.quitting() {
                if let Some(settled) = settled {
                    let _first = self.shared.quit_end.set(QuitEnd {
                        generation: attempt.generation.get().copied(),
                        outcome: attempt.outcome::<SCOPED_GATE>(settled),
                    });
                }
                return;
            }
            // An erase unanswered on an ordinary connection outranks every reason it ended.
            if restart {
                self.shared.restart.store(true, Ordering::SeqCst);
                let _notified = events.send_blocking(LinkEvent::State(LinkState::Restarting));
                return;
            }
            if attended == Attendance::Ended {
                return;
            }
            if !matches!(attended, Attendance::TalkBackChanged | Attendance::Handover) {
                tracing::warn!("lost the brain");
            }
            if self.relaunch == Relaunch::Never {
                self.refuse(events, (Refusal::Lost, None));
                return;
            }
            let Some(next) = self.after_loss(events, retries, attended, last_loss, previous) else {
                return;
            };
            (state, last_loss, repair_of) = next;
        }
    }

    fn after_loss(
        &self,
        events: &Sender<LinkEvent>,
        retries: &Receiver<()>,
        attended: Attendance,
        last_loss: Option<Instant>,
        previous: IssueSession,
    ) -> Option<(LinkState, Option<Instant>, Option<IssueSession>)> {
        let refused_tail = if self.audio == AudioSession::QueuedRequired {
            self.shared.output.wait_for_refused_tail()
        } else {
            None
        };
        if self.quitting() {
            return None;
        }
        if refused_tail == Some(output::RefusedTail::Unavailable) {
            let _notified = events.send_blocking(LinkEvent::State(LinkState::OutputUnavailable));
            return None;
        }
        if attended == Attendance::TalkBackChanged && refused_tail.is_none() {
            return Some((LinkState::Reconnecting, last_loss, Some(previous)));
        }
        if attended == Attendance::Handover && refused_tail.is_none() {
            return Some((LinkState::Reconnecting, last_loss, None));
        }
        let now = Instant::now();
        if attended == Attendance::Retry
            || refused_tail == Some(output::RefusedTail::Quiet)
            || last_loss.is_some_and(|at| repeats(now.duration_since(at)))
        {
            return wait_for_retry(events, retries, LinkState::Failed).then_some((
                LinkState::Connecting,
                None,
                None,
            ));
        }
        Some((LinkState::Reconnecting, Some(now), None))
    }

    /// Ends a link that doesn't relaunch on `refusal`. Failed is offered without waiting: the
    /// refusal is already kept, and a full or unread channel can't hold the thread.
    fn refuse(&self, events: &Sender<LinkEvent>, failure: (Refusal, Option<RefusedFolder>)) {
        self.shared.set_failure(Some(failure));
        let _offered = events.try_send(LinkEvent::State(LinkState::Failed));
    }

    fn quitting(&self) -> bool {
        self.shared.quitting()
    }

    /// Writes the held deletes and then `Quitting` on a pair no session runs on. True once
    /// `Quitting` was written whole.
    fn quit_parked(&self, control: &PipeClient) -> bool {
        self.shared.take_quit_input();
        let generation = 0;
        let (sender, pending) = async_channel::bounded(CONTROL_QUEUE);
        if !queue_on(&sender, generation, 0, &mut self.shared.deletes())
            || sender.try_send(ControlToBrain::Quitting).is_err()
        {
            return false;
        }
        drop(sender);
        let deadline = Instant::now() + QUIT_TIMEOUT;
        let deadline = if SCOPED_GATE {
            let Some(&limit) = self.shared.gate_quit_by.get() else {
                return false;
            };
            deadline.min(limit)
        } else {
            deadline
        };
        while let Ok(message) = pending.try_recv() {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            control.set_timeout(Some(left));
            if let Err(error) = frame::write(&mut &*control, &message, Pipe::Control) {
                tracing::debug!(%error, "parked control pipe shutdown write failed");
                return false;
            }
        }
        self.shared.quit_sent.store(true, Ordering::Release);
        true
    }

    fn queued_start_refusal(
        &self,
        control: &PipeClient,
        events: &Sender<LinkEvent>,
        reconnect_by: Instant,
        attempt: &Attempt,
    ) -> Option<Attendance> {
        if self.quitting() {
            attempt
                .quit_written
                .store(self.quit_parked(control), Ordering::Release);
            Some(Attendance::Ended)
        } else if events.is_closed() {
            Some(Attendance::Ended)
        } else {
            (Instant::now() >= reconnect_by).then_some(Attendance::Retry)
        }
    }

    #[cfg(windows)]
    #[cfg(any(test, feature = "test-support"))]
    fn attend(&self, connection: Connection, events: &Sender<LinkEvent>) -> Attendance {
        self.attend_until(
            connection,
            None,
            events,
            Instant::now() + CONNECT_TIMEOUT,
            &Arc::default(),
        )
    }

    /// Serves one connection until it ends: starts the writers, says Connected, then reads data
    /// on its own thread and control here. A refused output needs explicit retry, and so does a
    /// `child` whose custody ended before Connected went out.
    #[expect(
        clippy::too_many_lines,
        reason = "one connection keeps its scoped readers and writers together"
    )]
    fn attend_until(
        &self,
        connection: Connection,
        child: Option<&platform::ChildOwner>,
        events: &Sender<LinkEvent>,
        reconnect_by: Instant,
        attempt: &Arc<Attempt>,
    ) -> Attendance {
        let Connection {
            control,
            data,
            issue_origin,
            drawing_font_family,
            tuning,
        } = connection;
        let queued = self.audio == AudioSession::QueuedRequired;
        if queued
            && let Some(refused) =
                self.queued_start_refusal(&control, events, reconnect_by, attempt)
        {
            return refused;
        }
        let (control_out, control_queue) = async_channel::bounded(CONTROL_QUEUE);
        let (data_out, data_queue) = async_channel::bounded(DATA_QUEUE);
        self.shared.voice_ready_at.store(0, Ordering::Release);
        let Ok(previous) =
            self.shared
                .generations
                .try_update(Ordering::SeqCst, Ordering::SeqCst, |value| {
                    value.checked_add(1)
                })
        else {
            let _notified = events.send_blocking(LinkEvent::State(LinkState::Failed));
            return Attendance::Ended;
        };
        let generation = previous + 1;
        let ended = EndSession {
            alive: Arc::new(AtomicBool::new(true)),
            shared: Arc::clone(&self.shared),
            generation,
            queued,
        };
        let narrated =
            (queued && self.shared.narrated).then(|| Arc::new(narrated::Narrated::new()));
        let credit = Arc::new(SessionIo {
            key_sealer: platform::key_sealer::KeySealer::admitted(&control),
            link: Arc::downgrade(&self.shared),
            tuning,
            queued,
            narrated,
            control: Some(control_out.downgrade()),
            playback_stop: Arc::default(),
            speaking: Arc::default(),
            bytes: AtomicU32::new(0),
            wake: data_out.downgrade(),
            drawing_font_family,
        });
        let mut helpers = Vec::new();
        let closing = Arc::<AtomicBool>::default();
        let reader = queued.then(Arc::<OnceLock<Thread>>::default);
        let custody_ended = || child.is_some_and(platform::ChildOwner::has_ended);
        let cancelled = || self.quitting() || events.is_closed() || custody_ended();
        // Connected never follows an ended custody: both are decided under custody's lock. The
        // send's error, None once sent; the outer None is an ended custody.
        let admit = |event| match child {
            Some(child) => child.while_open(|| events.try_send(event).err()),
            None => Some(events.try_send(event).err()),
        };
        let registration = if let Some(reader) = &reader {
            let (ack, started) = std::sync::mpsc::sync_channel(1);
            let pipes = [Arc::downgrade(&control), Arc::downgrade(&data)];
            let (close, c, d) = (
                Arc::clone(&closing),
                control_queue.clone(),
                data_queue.clone(),
            );
            let wake = Arc::clone(reader);
            let abort: output::Abort = Arc::new(move || {
                close.store(true, Ordering::Release);
                c.close();
                d.close();
                for pipe in pipes.iter().filter_map(std::sync::Weak::upgrade) {
                    pipe.abort();
                }
                if let Some(reader) = wake.get() {
                    reader.unpark();
                }
            });
            if let Some(mode) = &credit.narrated
                && !mode.register_pair(&credit, &self.shared, &closing, reader, events)
            {
                return Attendance::Ended;
            }
            let Some(deadline) = self.shared.output.begin_queued(
                generation,
                abort,
                reconnect_by,
                cancelled,
                |deadline| {
                    output::Queued::new(
                        deadline,
                        ack,
                        Arc::clone(reader),
                        (
                            Arc::clone(&closing),
                            Arc::clone(&credit.playback_stop),
                            Arc::clone(&credit.speaking),
                        ),
                        credit.narrated.clone(),
                    )
                },
            ) else {
                return self
                    .queued_start_refusal(&control, events, reconnect_by, attempt)
                    .unwrap_or(Attendance::Retry);
            };
            Some((started, deadline))
        } else {
            None
        };
        let connected = LinkEvent::Connected(Session {
            alive: Arc::clone(&ended.alive),
            closing: Arc::clone(&closing),
            generation,
            io: Arc::clone(&credit),
            issue_origin,
        });
        let mut control_slot = self
            .shared
            .control
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let mut outbox = self
            .shared
            .outbox
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let legacy_connected = if !queued {
            Some(connected)
        } else if Instant::now() >= reconnect_by
            || cancelled()
            || !matches!(admit(connected), Some(None))
        {
            drop(outbox);
            drop(control_slot);
            return self
                .queued_start_refusal(&control, events, reconnect_by, attempt)
                .unwrap_or(Attendance::Retry);
        } else {
            None
        };
        *control_slot = Some(Arc::clone(&control));
        *outbox = Some(Outbox {
            generation,
            control: control_out.clone(),
            data: data_out,
            pipe: Arc::clone(&control),
            submits: AtomicU32::new(0),
            queued_input: QueuedInput::default(),
            closing: Arc::clone(&closing),
        });
        drop(outbox);
        drop(control_slot);
        self.shared.replay_microphone_stop();
        // Quit may have come while connecting, when there was no pipe to send it on; held
        // deletes go first. A full queue is retried by Quit's wait.
        if !queued {
            self.shared.output.begin_quiet(generation);
        }
        if self.quitting() && !SCOPED_GATE {
            control.set_timeout(Some(QUIT_TIMEOUT));
            let _told = self.shared.tell_quit();
        } else if !queued {
            let _outbox = self
                .shared
                .outbox
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if !control.is_aborted() {
                self.shared
                    .voice_ready_at
                    .store(platform::keyboard_ticks(), Ordering::Release);
                self.shared
                    .legacy_voice
                    .store(generation, Ordering::Release);
            }
        }
        let spawned = (|| {
            if let Some((started, deadline)) = registration {
                let shared = Arc::clone(&self.shared);
                let events = events.clone();
                spawn_helper("queued-start-deadline", &mut helpers, move || {
                    if started
                        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                        .is_err()
                    {
                        shared.output.end(generation);
                    } else {
                        shared
                            .output
                            .watch_preview_end(generation, |notice| match notice {
                                output::PreviewNotice::Completed(request, state) => events
                                    .try_send(LinkEvent::VoicePreview {
                                        generation,
                                        request,
                                        state,
                                    })
                                    .is_ok(),
                                output::PreviewNotice::Ready => !matches!(
                                    events.try_send(LinkEvent::VoicePreviewReady { generation }),
                                    Err(async_channel::TrySendError::Closed(_))
                                ),
                            });
                    }
                })?;
            }
            let (notify, drain) = SCOPED_GATE.then(|| GateDrain::new(&data_queue)).unzip();
            spawn_helper("link-control-writer", &mut helpers, {
                let (control, attempt) = (Arc::clone(&control), Arc::clone(attempt));
                let mut ended = ended.clone();
                move || {
                    write_control::<SCOPED_GATE>(
                        &control,
                        &control_queue,
                        &attempt,
                        &ended.shared,
                        drain,
                    );
                    if SCOPED_GATE && attempt.quit_written.load(Ordering::Acquire) {
                        ended.queued = false;
                    }
                    drop(ended);
                }
            })?;
            spawn_helper("link-data-writer", &mut helpers, {
                let (data, credit) = (Arc::clone(&data), Arc::clone(&credit));
                let mut ended = ended.clone();
                let receipt = notify.map(|notify| (Arc::clone(attempt), notify));
                let closing = Arc::clone(&closing);
                move || {
                    let sent = write_data::<SCOPED_GATE>(
                        &*data,
                        &data_queue,
                        &credit,
                        &ended.shared,
                        || ended.alive.load(Ordering::Acquire) && !closing.load(Ordering::Acquire),
                    );
                    if sent == reader::DataEnd::Partial {
                        data.abort();
                    }
                    if let Some((attempt, notify)) = receipt {
                        attempt.data_ended(sent, &ended.shared);
                        if sent == reader::DataEnd::Drained && ended.shared.quitting() {
                            ended.queued = false;
                            let _waiting = notify.send(());
                        }
                    }
                    drop(ended);
                }
            })
        })();
        let mut custody_ended_first = false;
        let open = legacy_connected.is_none_or(|mut connected| {
            loop {
                match admit(connected) {
                    Some(None) => break true,
                    Some(Some(async_channel::TrySendError::Full(unsent))) => connected = unsent,
                    Some(Some(async_channel::TrySendError::Closed(_))) => break false,
                    None => {
                        custody_ended_first = true;
                        break false;
                    }
                }
                // shortcut: polls for room, as the channel can't wait for capacity without sending;
                // a capacity wake would avoid it if a full UI queue ever holds Connected for long.
                thread::sleep(Duration::from_millis(10));
            }
        });
        if open {
            let _first = attempt.generation.set(generation);
        }
        let read = spawned.and_then(|()| {
            if !open {
                return Ok(());
            }
            // Only now, so nothing from the brain reaches the UI before Connected.
            spawn_helper("link-data-reader", &mut helpers, {
                let (data, control, events) =
                    (Arc::clone(&data), Arc::clone(&control), events.clone());
                let (mut ended, credit) = (ended.clone(), Arc::clone(&credit));
                let receipt = SCOPED_GATE.then(|| Arc::clone(attempt));
                let reader = reader.clone();
                move || {
                    if let Some(reader) = &reader {
                        let _first = reader.set(thread::current());
                    }
                    let end = read_data(
                        data.as_ref(),
                        || {
                            if !queued {
                                ended.shared.abort_connection(generation, &control);
                            }
                        },
                        &events,
                        generation,
                        &credit,
                        queued.then_some((&ended.shared.output, credit.narrated.as_deref())),
                    );
                    if let Some(attempt) = receipt {
                        attempt.data_ended(end, &ended.shared);
                        if end == reader::DataEnd::Eof && ended.shared.quitting() {
                            ended.queued = false;
                        }
                    }
                    drop(ended);
                }
            })
        });
        let mut attendance = Attendance::Lost;
        match read {
            Ok(()) if open => watch::<SCOPED_GATE>(
                &control,
                &control_out,
                events,
                generation,
                &self.shared,
                queued.then_some(&credit),
                self.relaunch,
                &mut attendance,
                attempt,
            ),
            Ok(()) => {}
            Err(error) => tracing::error!(%error, "can't start the link's threads"),
        }
        self.shared.close_legacy_voice(generation);
        self.shared.output.end(generation);
        drop(ended);
        *self
            .shared
            .outbox
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
        *self
            .shared
            .control
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
        let _closed = control_out.close();
        drop(control_out);
        // The writers and the reader return once their pipes fail.
        if !queued {
            control.abort();
            data.abort();
        }
        for helper in helpers {
            if helper.join().is_err() {
                attempt.fault.store(true, Ordering::Release);
                tracing::error!("a link thread panicked");
            }
        }
        if open {
            attendance
        } else if custody_ended_first {
            Attendance::Retry
        } else {
            Attendance::Ended
        }
    }
}

fn spawn_helper(
    name: &str,
    helpers: &mut Vec<JoinHandle<()>>,
    run: impl FnOnce() + Send + 'static,
) -> std::io::Result<()> {
    helpers.push(thread::Builder::new().name(name.to_owned()).spawn(run)?);
    Ok(())
}

/// An attempt's drawing snapshot, asked again every [`PROFILE_POLL`] while a probe is out, until
/// `by` or Quit; the handshake then takes it as a value, and Quit's own rule decides whether it
/// runs. `None` once the UI drops `events`, checked before each ask.
fn settled_text(
    text_metrics: &mut impl FnMut(Instant) -> DrawingText,
    by: Instant,
    shared: &Shared,
    events: &Sender<LinkEvent>,
) -> Option<DrawingText> {
    loop {
        if events.is_closed() {
            return None;
        }
        let text = text_metrics(by);
        let left = by.saturating_duration_since(Instant::now());
        if !text.probing || left.is_zero() || shared.quitting() {
            return Some(text);
        }
        thread::sleep(PROFILE_POLL.min(left));
    }
}

/// Shows `state`, `Failed`, `StoreFull` or `Busy`, and waits for the user's Retry; false when the UI has
/// gone.
fn wait_for_retry(events: &Sender<LinkEvent>, retries: &Receiver<()>, state: LinkState) -> bool {
    events.send_blocking(LinkEvent::State(state)).is_ok() && retries.recv_blocking().is_ok()
}

/// Reads the control pipe until the connection ends: answers pings and passes run states and
/// scenes on. A repeated handshake ends the connection, as the brain treats a protocol violation.
#[expect(clippy::too_many_lines, reason = "one arm per control message")]
#[expect(
    clippy::too_many_arguments,
    reason = "the connection's pipes, ids and the link's policy, all read per message"
)]
fn watch<const SCOPED: bool>(
    control: &PipeClient,
    out: &Sender<ControlToBrain>,
    events: &Sender<LinkEvent>,
    generation: u64,
    shared: &Arc<Shared>,
    queued: Option<&Arc<SessionIo>>,
    relaunch: Relaunch,
    attendance: &mut Attendance,
    attempt: &Attempt,
) {
    let mut named = (RunId(0), ThreadId(0));
    let mut opening = true;
    loop {
        let read = frame::read::<ControlToShell>(&mut &*control, Pipe::Control);
        let first = std::mem::take(&mut opening);
        match read {
            Ok(None) => {
                if SCOPED && shared.quitting() && !control.is_aborted() {
                    attempt.control_eof.store(true, Ordering::Release);
                }
                return;
            }
            Ok(Some(ControlToShell::SpeechDecisionTaken(key))) => {
                if !queued
                    .and_then(|io| io.narrated.as_ref())
                    .is_some_and(|mode| mode.taken(generation, key))
                {
                    return;
                }
            }
            Ok(Some(ControlToShell::QueuedAudioRegistered(output))) => {
                if queued.is_none() || !shared.output.acknowledge_queued(generation, output) {
                    return;
                }
                shared
                    .voice_ready_at
                    .store(platform::keyboard_ticks(), Ordering::Release);
                if events
                    .send_blocking(LinkEvent::TextReady { generation })
                    .is_err()
                {
                    return;
                }
            }
            Ok(Some(ControlToShell::Ping)) => {
                if queued.is_some() && shared.output.run_end_overdue(generation, Instant::now()) {
                    return;
                }
                if out.try_send(ControlToBrain::Pong).is_err() {
                    tracing::warn!("the control queue is full; the brain isn't reading");
                }
            }
            Ok(Some(ControlToShell::Settings { view, answer })) => {
                if queued.is_some() {
                    if shared.output.show_screen_changes(generation, &view) {
                        let _revoked = shared.revoke_input();
                    }
                    if let Err(reason) = shared
                        .output
                        .register_queued(generation, &view, answer, out)
                    {
                        tracing::debug!(?reason, "the queued pair's settings ended its connection");
                        *attendance = reason;
                        return;
                    }
                    if answer {
                        shared.with_queued_input(generation, |input| {
                            input.settings_answers = input.settings_answers.saturating_sub(1);
                            input.consent_answers = input.consent_answers.saturating_sub(1);
                        });
                    }
                }
                if events
                    .send_blocking(LinkEvent::Settings {
                        generation,
                        view,
                        answer,
                    })
                    .is_err()
                {
                    return;
                }
            }
            Ok(Some(ControlToShell::SpokenRepliesDefaulted(view))) => {
                if queued.is_none() || !shared.output.defer_spoken_replies(generation, &view) {
                    return;
                }
                if events
                    .send_blocking(LinkEvent::SpokenRepliesDefaulted { generation, view })
                    .is_err()
                {
                    return;
                }
            }
            Ok(Some(ControlToShell::Voice(view))) => {
                if events
                    .send_blocking(LinkEvent::Voice { generation, view })
                    .is_err()
                {
                    return;
                }
            }
            Ok(Some(ControlToShell::VoicePreview { request, state })) => {
                let Some(credit) = queued else {
                    return;
                };
                match state {
                    VoicePreviewState::Started(run) => {
                        let credit = Arc::clone(credit);
                        if run.0 == 0
                            || !shared.output.bind_queued(
                                generation,
                                run,
                                output::BindingOrigin::Preview(request),
                                out,
                                move |bytes| credit.grant(bytes),
                                Arc::downgrade(shared),
                            )
                            || events
                                .send_blocking(LinkEvent::VoicePreview {
                                    generation,
                                    request,
                                    state,
                                })
                                .is_err()
                        {
                            return;
                        }
                    }
                    VoicePreviewState::Finished | VoicePreviewState::Unavailable => {
                        if !shared.output.preview_finished(generation, request, state) {
                            return;
                        }
                    }
                }
            }
            Ok(Some(ControlToShell::RunState {
                run,
                thread,
                phase,
                error,
                origin,
            })) => {
                if let Some(RunOrigin::Typed { turn }) = origin {
                    shared.unnamed.answered(generation, turn);
                }
                // The speaker plays a run's frames only once control has named it.
                if run > named.0 {
                    named = (run, thread);
                    if let Some(credit) = queued {
                        let Some(origin) = origin else {
                            return;
                        };
                        if let RunOrigin::Hold { gesture } = origin
                            && shared.with_queued_input(generation, |input| {
                                input.hold == Some(QueuedHold::Released(gesture))
                            }) != Some(true)
                        {
                            return;
                        }
                        let credit = Arc::clone(credit);
                        if !shared.output.bind_queued(
                            generation,
                            run,
                            origin,
                            out,
                            move |bytes| credit.grant(bytes),
                            Arc::downgrade(shared),
                        ) {
                            return;
                        }
                        if matches!(origin, RunOrigin::Hold { .. }) {
                            shared.with_queued_input(generation, |input| input.hold = None);
                        }
                    }
                }
                if queued.is_some()
                    && matches!(phase, Phase::Done | Phase::Interrupted | Phase::Failed)
                {
                    shared.output.queued_terminal(generation, run);
                }
                if queued.is_some()
                    && matches!(phase, Phase::Done | Phase::Interrupted | Phase::Failed)
                {
                    shared.output.queued_run_ended(generation, run);
                }
                if events
                    .send_blocking(LinkEvent::RunState {
                        generation,
                        run,
                        thread,
                        phase,
                        error,
                        origin,
                    })
                    .is_err()
                {
                    return;
                }
            }
            Ok(Some(ControlToShell::Scenes { scenes })) => {
                if events.send_blocking(LinkEvent::Scenes(scenes)).is_err() {
                    return;
                }
            }
            Ok(Some(ControlToShell::ScenesV1 { scenes })) => {
                if events
                    .send_blocking(LinkEvent::ScenesV1 { generation, scenes })
                    .is_err()
                {
                    return;
                }
            }
            Ok(Some(ControlToShell::ThreadDeleted {
                thread,
                outcome,
                last_run,
            })) => {
                if queued.is_some()
                    && matches!(outcome, Deleted::Hidden | Deleted::Removed)
                    && let Some(run) = last_run
                    && named == (run, thread)
                {
                    shared.output.queued_terminal(generation, run);
                }
                let deleted = LinkEvent::ThreadDeleted {
                    generation,
                    thread,
                    outcome,
                    last_run,
                };
                if events.send_blocking(deleted).is_err() {
                    return;
                }
            }
            Ok(Some(ControlToShell::MainChatCleared {
                request,
                thread,
                outcome,
            })) => {
                if events
                    .send_blocking(LinkEvent::MainChatCleared {
                        generation,
                        request,
                        thread,
                        outcome,
                    })
                    .is_err()
                {
                    return;
                }
            }
            Ok(Some(ControlToShell::HistoryCleanupPending(pending))) => {
                if events
                    .send_blocking(LinkEvent::HistoryCleanupPending {
                        generation,
                        pending,
                    })
                    .is_err()
                {
                    return;
                }
            }
            Ok(Some(ControlToShell::ProfileErase { request, state })) => {
                // A maintenance connection is one whose brain's first frame told it the erase
                // unasked; only there do the retry's states mean anything. Only the answer to the
                // request this connection owes lets it go, and maintenance's Incomplete lets the
                // next Try again.
                let maintenance = shared.erase_fence.load(Ordering::SeqCst) == generation;
                match state {
                    EraseState::Erasing | EraseState::Incomplete { .. }
                        if first && request.is_none() =>
                    {
                        shared.erase_fence.store(generation, Ordering::SeqCst);
                        if queued.is_some() {
                            shared.output.excuse_registration(generation);
                        }
                    }
                    _ => {}
                }
                if let Some(request) = request
                    && match state {
                        EraseState::Busy
                        | EraseState::Failed
                        | EraseState::TooOld
                        | EraseState::SettingsUnreadable => true,
                        EraseState::Incomplete { .. } => maintenance,
                        EraseState::Erasing
                        | EraseState::Restarting
                        | EraseState::Complete { .. } => false,
                    }
                {
                    shared.erase_owed.settle(generation, request);
                }
                // Read again: the first frame may have just made this connection maintenance's.
                let maintenance = shared.erase_fence.load(Ordering::SeqCst) == generation;
                // The restart is decided on the owed answer itself, before anything hears it, so a
                // quit asked from here on ends as the restart.
                if state == EraseState::Restarting
                    && relaunch == Relaunch::Ordinary
                    && !maintenance
                    && request.is_some_and(|request| shared.erase_owed.owes(generation, request))
                {
                    shared.restart.store(true, Ordering::SeqCst);
                }
                // Deliver the receipt before closing the pair; the maintenance child waits for
                // this close so its data EOF or reap cannot cut off the control reader first.
                if events
                    .send_blocking(LinkEvent::ProfileErase {
                        generation,
                        request,
                        state,
                        maintenance,
                    })
                    .is_err()
                {
                    return;
                }
                if maintenance && matches!(state, EraseState::Complete { .. }) {
                    *attendance = Attendance::Handover;
                    return;
                }
                if state == EraseState::Restarting {
                    return;
                }
            }
            Ok(Some(ControlToShell::TurnRefused {
                turn,
                thread,
                reason,
            })) => {
                shared.unnamed.answered(generation, turn);
                if queued.is_some() {
                    shared.output.queued_refused(generation, turn);
                }
                if events
                    .send_blocking(LinkEvent::TurnRefused {
                        generation,
                        turn,
                        thread,
                        reason,
                    })
                    .is_err()
                {
                    return;
                }
            }
            Ok(Some(ControlToShell::TurnKept { run, kept })) => {
                if events
                    .send_blocking(LinkEvent::TurnKept {
                        generation,
                        run,
                        kept,
                    })
                    .is_err()
                {
                    return;
                }
            }
            Ok(Some(ControlToShell::ThreadsChanged)) => {
                if events.send_blocking(LinkEvent::ThreadsChanged).is_err() {
                    return;
                }
            }
            Ok(Some(ControlToShell::TaskAttention { task, completed })) => {
                if events
                    .send_blocking(LinkEvent::TaskAttention {
                        generation,
                        task,
                        completed,
                    })
                    .is_err()
                {
                    return;
                }
            }
            Ok(Some(ControlToShell::TaskCounts(counts))) => {
                if events
                    .send_blocking(LinkEvent::TaskCounts { generation, counts })
                    .is_err()
                {
                    return;
                }
            }
            Ok(Some(ControlToShell::Focus { run, thread })) => {
                let focus = LinkEvent::Focus {
                    generation,
                    run,
                    thread,
                };
                if events.send_blocking(focus).is_err() {
                    return;
                }
            }
            Ok(Some(ControlToShell::Error(error))) => {
                if queued.is_some()
                    && matches!(
                        error.key(),
                        ErrorKey::SettingsRefused | ErrorKey::ConfigUnreadable
                    )
                {
                    shared.output.refuse_talk_back(generation);
                }
                if events
                    .send_blocking(LinkEvent::Error { generation, error })
                    .is_err()
                {
                    return;
                }
            }
            Ok(Some(ControlToShell::DrawingReplacementFailed { thread, run })) => {
                if events
                    .send_blocking(LinkEvent::DrawingNotice {
                        generation,
                        key: ErrorKey::DrawingReplacementFailed,
                        thread,
                        run,
                    })
                    .is_err()
                {
                    return;
                }
            }
            Ok(Some(ControlToShell::MovedToLocal { run, model })) => {
                if events
                    .send_blocking(LinkEvent::MovedToLocal {
                        generation,
                        run,
                        model,
                    })
                    .is_err()
                {
                    return;
                }
            }
            Ok(Some(ControlToShell::LocalSlow { run })) => {
                if events
                    .send_blocking(LinkEvent::LocalSlow { generation, run })
                    .is_err()
                {
                    return;
                }
            }
            Ok(Some(ControlToShell::DrawingNotReturned { thread, run })) => {
                if events
                    .send_blocking(LinkEvent::DrawingNotice {
                        generation,
                        key: ErrorKey::DrawingNotReturned,
                        thread,
                        run,
                    })
                    .is_err()
                {
                    return;
                }
            }
            Ok(Some(ControlToShell::Account(view))) => {
                if events
                    .send_blocking(LinkEvent::Account { generation, view })
                    .is_err()
                {
                    return;
                }
            }
            Ok(Some(ControlToShell::GitHub(view))) => {
                if events
                    .send_blocking(LinkEvent::GitHub {
                        generation,
                        view,
                        received_at: Instant::now(),
                    })
                    .is_err()
                {
                    return;
                }
            }
            Ok(Some(ControlToShell::GitHubError(error))) => {
                if events
                    .send_blocking(LinkEvent::GitHubError { generation, error })
                    .is_err()
                {
                    return;
                }
            }
            Ok(Some(ControlToShell::VoiceHoldStatus { gesture, status })) => {
                if generation == shared.generations.load(Ordering::Acquire)
                    && matches!(
                        status,
                        HoldStatus::Empty | HoldStatus::Cancelled | HoldStatus::Failed(_)
                    )
                {
                    shared.microphone.cancel(gesture);
                    shared.clear_input(gesture);
                    if queued.is_some()
                        && shared.with_queued_input(generation, |input| {
                            input
                                .hold
                                .take_if(|hold| hold.gesture() == gesture)
                                .is_some()
                        }) == Some(true)
                    {
                        shared.output.hold_released.store(false, Ordering::Release);
                    }
                }
                if queued.is_some() && status == HoldStatus::Admitted {
                    shared.with_queued_input(generation, |input| {
                        if input.hold == Some(QueuedHold::Recognized(gesture)) {
                            input.hold = Some(QueuedHold::Listening(gesture));
                        }
                    });
                }
                let event = LinkEvent::VoiceHold {
                    generation,
                    gesture,
                    status,
                };
                if events.send_blocking(event).is_err() {
                    return;
                }
            }
            Ok(Some(ControlToShell::VoiceHoldStopAccepted { gesture })) => {
                shared.accept_microphone_stop(generation, gesture);
            }
            Ok(Some(
                reply @ (ControlToShell::AnthropicKeyCheck { .. }
                | ControlToShell::AnthropicKeyStage { .. }
                | ControlToShell::AnthropicKeyStageDone { .. }
                | ControlToShell::AnthropicKeyRemoved { .. }
                | ControlToShell::AnthropicKeyReconciled { .. }),
            )) => {
                if events
                    .send_blocking(LinkEvent::KeyStage { generation, reply })
                    .is_err()
                {
                    return;
                }
            }
            Ok(Some(ControlToShell::Connections(view))) => {
                if events
                    .send_blocking(LinkEvent::Connections { generation, view })
                    .is_err()
                {
                    return;
                }
            }
            Ok(Some(ControlToShell::ActionState {
                request,
                draft,
                version,
                state,
                approval,
            })) => {
                if events
                    .send_blocking(LinkEvent::ActionState {
                        generation,
                        request,
                        draft,
                        version,
                        state,
                        approval,
                    })
                    .is_err()
                {
                    return;
                }
            }
            Ok(Some(ControlToShell::CaptureDone { capture_for })) => {
                if events
                    .send_blocking(LinkEvent::CaptureDone {
                        generation,
                        capture_for,
                    })
                    .is_err()
                {
                    return;
                }
            }
            Ok(Some(ControlToShell::CaptureFailed {
                capture_for,
                reason,
            })) => {
                if events
                    .send_blocking(LinkEvent::CaptureFailed {
                        generation,
                        capture_for,
                        reason,
                    })
                    .is_err()
                {
                    return;
                }
            }
            Ok(Some(ControlToShell::IssueRefused {
                request,
                draft,
                version,
                approval,
                reason,
            })) => {
                if events
                    .send_blocking(LinkEvent::IssueRefused {
                        generation,
                        request,
                        draft,
                        version,
                        approval,
                        reason,
                    })
                    .is_err()
                {
                    return;
                }
            }
            Ok(Some(ControlToShell::IssueUnavailable {
                request,
                draft,
                kind,
            })) => {
                if events
                    .send_blocking(LinkEvent::IssueUnavailable {
                        generation,
                        request,
                        draft,
                        kind,
                    })
                    .is_err()
                {
                    return;
                }
            }
            Ok(Some(ControlToShell::ScreenHolds(state))) => {
                if events
                    .send_blocking(LinkEvent::ScreenHolds { generation, state })
                    .is_err()
                {
                    return;
                }
            }
            Ok(Some(ControlToShell::ScreenOfferAnswered(state))) => {
                if events
                    .send_blocking(LinkEvent::ScreenOfferAnswered { generation, state })
                    .is_err()
                {
                    return;
                }
            }
            Ok(Some(ControlToShell::HoldScreen { gesture, outcome })) => {
                if events
                    .send_blocking(LinkEvent::HoldScreen {
                        generation,
                        gesture,
                        outcome,
                    })
                    .is_err()
                {
                    return;
                }
            }
            // Without a speaker nothing was announced, so nothing plays.
            Ok(Some(ControlToShell::SpeechRevoked { run })) => {
                if queued.is_some() && !shared.output.revoke_queued(generation, run) {
                    return;
                }
            }
            Ok(Some(ControlToShell::LinkPreview { request, result })) => {
                if events
                    .send_blocking(LinkEvent::LinkPreview {
                        generation,
                        request,
                        result,
                    })
                    .is_err()
                {
                    return;
                }
            }
            Ok(Some(
                reply @ (ControlToShell::ThreadModelSet { .. }
                | ControlToShell::ThreadModelRead { .. }),
            )) => {
                if events
                    .send_blocking(LinkEvent::ModelChoice { generation, reply })
                    .is_err()
                {
                    return;
                }
            }
            Ok(Some(ControlToShell::LocalServer(saved))) => {
                if events
                    .send_blocking(LinkEvent::LocalServer { generation, saved })
                    .is_err()
                {
                    return;
                }
            }
            Ok(Some(ControlToShell::Update(view))) => {
                if events
                    .send_blocking(LinkEvent::Update { generation, view })
                    .is_err()
                {
                    return;
                }
            }
            Ok(Some(ControlToShell::LocalModels { address, result })) => {
                if events
                    .send_blocking(LinkEvent::LocalModels {
                        generation,
                        address,
                        result,
                    })
                    .is_err()
                {
                    return;
                }
            }
            Ok(Some(ControlToShell::Ollama(reply))) => {
                if events
                    .send_blocking(LinkEvent::Ollama { generation, reply })
                    .is_err()
                {
                    return;
                }
            }
            Ok(Some(ControlToShell::NoVisual { .. })) => {}
            Ok(Some(ControlToShell::FixtureEngineActive)) => {
                #[cfg(debug_assertions)]
                if events
                    .send_blocking(LinkEvent::FixtureEngineActive { generation })
                    .is_err()
                {
                    return;
                }
            }
            Ok(Some(
                ControlToShell::Welcome { .. }
                | ControlToShell::BuildMismatch { .. }
                | ControlToShell::ShellTuning { .. },
            )) => {
                tracing::warn!("the brain repeated its handshake; ending the connection");
                return;
            }
            Err(error) => {
                tracing::warn!(%error, "control pipe failed");
                return;
            }
        }
    }
}

#[cfg(test)]
#[doc(hidden)]
pub mod credit_fixture {
    use std::io::Read;

    use super::*;

    /// Runs the production legacy data receiver on input bounded by the test.
    pub fn counted_legacy_fixture(data: impl Read) -> Vec<LinkEvent> {
        let (events, received) = async_channel::unbounded();
        let credit = SessionIo {
            key_sealer: None,
            link: Weak::new(),
            tuning: ShellTuning::default(),
            queued: false,
            narrated: None,
            control: None,
            playback_stop: Arc::default(),
            speaking: Arc::default(),
            bytes: AtomicU32::new(0),
            wake: async_channel::bounded(1).0.downgrade(),
            drawing_font_family: None,
        };
        read_data(data, || {}, &events, 1, &credit, None);
        std::iter::from_fn(|| received.try_recv().ok()).collect()
    }
}

struct GateDrain {
    data: Receiver<DataOut>,
    drained: std::sync::mpsc::Receiver<()>,
}

impl GateDrain {
    fn new(data: &Receiver<DataOut>) -> (std::sync::mpsc::SyncSender<()>, Self) {
        let (notify, drained) = std::sync::mpsc::sync_channel(1);
        (
            notify,
            Self {
                data: data.clone(),
                drained,
            },
        )
    }

    fn quit(&self, mut control: &PipeClient, shared: &Shared) -> Result<(), FrameError> {
        use std::io::{Error, ErrorKind};
        use std::sync::mpsc::RecvTimeoutError;

        let by = shared
            .gate_quit_by
            .get()
            .copied()
            .ok_or_else(|| Error::from(ErrorKind::InvalidInput))?
            .min(Instant::now() + QUIT_TIMEOUT);
        self.data.close();
        let frame = frame::encode(&ControlToBrain::Quitting, Pipe::Control)?;
        self.drained
            .recv_timeout(by.saturating_duration_since(Instant::now()))
            .map_err(|error| {
                Error::from(match error {
                    RecvTimeoutError::Timeout => ErrorKind::TimedOut,
                    RecvTimeoutError::Disconnected => ErrorKind::BrokenPipe,
                })
            })?;
        let left = by.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(Error::from(ErrorKind::TimedOut).into());
        }
        control.set_timeout(Some(left));
        if control.write(&frame)? != frame.len() {
            return Err(Error::from(ErrorKind::WriteZero).into());
        }
        if Instant::now() >= by {
            return Err(Error::from(ErrorKind::TimedOut).into());
        }
        Ok(())
    }
}

/// Writes queued control messages in order until the queue closes or the pipe fails. Marks
/// the attempt once `Quitting` was written whole, the receipt a clean Quit needs.
fn write_control<const SCOPED: bool>(
    control: &PipeClient,
    queue: &Receiver<ControlToBrain>,
    attempt: &Attempt,
    shared: &Shared,
    mut drain: Option<GateDrain>,
) {
    #[cfg(any(test, feature = "test-support"))]
    let hold = &shared.hold_control_writer;
    while let Ok(message) = queue.recv_blocking() {
        #[cfg(any(test, feature = "test-support"))]
        if hold.load(Ordering::Acquire) != 0 {
            hold.store(2, Ordering::Release);
            while !queue.is_closed() {
                thread::park_timeout(Duration::from_millis(2));
            }
            return;
        }
        if let ControlToBrain::Connection(ConnectionOp::SubmitAnthropicKey { request }) = message {
            if SCOPED || !shared.write_key(control, request, &message) {
                attempt.fault.store(true, Ordering::Release);
                control.abort();
                return;
            }
            continue;
        }
        let terminal = message == ControlToBrain::Quitting;
        let result = if SCOPED && terminal {
            drain
                .take()
                .expect("scoped writers have a drain")
                .quit(control, shared)
        } else {
            frame::write(&mut &*control, &message, Pipe::Control)
        };
        if let Err(error) = result {
            if SCOPED {
                attempt.fault.store(true, Ordering::Release);
                control.abort();
            }
            tracing::debug!(%error, "control pipe write failed");
            return;
        }
        if terminal {
            attempt.quit_written.store(true, Ordering::Release);
            if SCOPED {
                return;
            }
        }
    }
}

/// Writes queued turns in order, and after each wake-up any credit that has added up, until the
/// queue closes or the pipe fails.
fn write_data<const SCOPED: bool>(
    mut writer: impl Write,
    queue: &Receiver<DataOut>,
    credit: &SessionIo,
    shared: &Shared,
    open: impl Fn() -> bool,
) -> reader::DataEnd {
    let mut encoded = Zeroizing::new(Vec::new());
    while let Ok(out) = queue.recv_blocking() {
        if SCOPED && shared.quitting() {
            continue;
        }
        let submitted = match &out {
            DataOut::Submit(DataToBrain::MicPcm(_)) if shared.quitting() => Ok(()),
            DataOut::Submit(message) => {
                write_data_frame(&mut writer, message, &mut encoded, || {
                    let DataToBrain::MicPcm(packet) = message else {
                        #[cfg(any(test, feature = "test-support"))]
                        if matches!(
                            message,
                            DataToBrain::TextSubmit { .. }
                                | DataToBrain::ReplaceTask { .. }
                                | DataToBrain::LocalText { .. }
                        ) && shared.hold_text_writer.load(Ordering::Acquire) != 0
                        {
                            shared.hold_text_writer.store(2, Ordering::Release);
                            while shared.hold_text_writer.load(Ordering::Acquire) != 0
                                && open()
                                && !queue.is_closed()
                            {
                                thread::park_timeout(Duration::from_millis(1));
                            }
                            return open() && !queue.is_closed();
                        }
                        return true;
                    };
                    #[cfg(any(test, feature = "test-support"))]
                    if shared.hold_pcm_writer.load(Ordering::Acquire) != 0 {
                        shared.hold_pcm_writer.store(2, Ordering::Release);
                        while shared.hold_pcm_writer.load(Ordering::Acquire) != 0
                            && !queue.is_closed()
                        {
                            thread::park_timeout(Duration::from_millis(1));
                        }
                    }
                    !shared.quitting()
                        && (!credit.queued || (open() && shared.input_is(packet.gesture)))
                })
            }
            DataOut::Linked(frames) => (frames.iter())
                .try_for_each(|frame| write_data_frame(&mut writer, frame, &mut encoded, || true)),
            DataOut::Attached(attached) => attached.iter().try_for_each(|attached| {
                let mut image = attached::Guarded::for_frames();
                attached.frames(|message| {
                    let encoded = match message {
                        DataToBrain::ImageChunk { .. } => &mut image.bytes,
                        _ => &mut encoded,
                    };
                    write_data_frame(&mut writer, message, encoded, || true)
                })
            }),
            DataOut::Credit => Ok(()),
        };
        // The brain ends a pair that begins another upload over one left open, and keeps an app's
        // name for the next turn of its number, so nothing follows part of either turn.
        if let (DataOut::Attached(_) | DataOut::Linked(_), Err(error)) = (&out, &submitted) {
            tracing::warn!(%error, "an attached or linked turn wasn't written whole");
            return match error {
                FrameError::Io(error) => reader::DataEnd::from_io(error),
                _ => reader::DataEnd::Partial,
            };
        }
        drop(out);
        let bytes = credit.bytes.swap(0, Ordering::SeqCst);
        let credited = if bytes > 0 && (!SCOPED || !shared.quitting()) {
            frame::write(&mut writer, &DataToBrain::Credit { bytes }, Pipe::Data)
        } else {
            Ok(())
        };
        match submitted.and(credited) {
            Ok(()) => {}
            Err(FrameError::Io(error)) => {
                tracing::debug!(%error, "data pipe write failed");
                return reader::DataEnd::from_io(&error);
            }
            // Never one the shell sends: turns are checked against the cap before they're queued.
            Err(error) => {
                tracing::error!(%error, "a data message couldn't be encoded");
                if SCOPED {
                    return reader::DataEnd::Failed;
                }
            }
        }
    }
    reader::DataEnd::Drained
}

fn write_data_frame(
    writer: &mut impl Write,
    message: &DataToBrain,
    encoded: &mut Zeroizing<Vec<u8>>,
    admitted: impl FnOnce() -> bool,
) -> Result<(), FrameError> {
    let result = frame::encode_into(message, Pipe::Data, encoded).and_then(|()| {
        if admitted() {
            writer.write_all(encoded).map_err(FrameError::from)
        } else {
            Ok(())
        }
    });
    encoded.as_mut_slice().zeroize();
    encoded.clear();
    result
}

#[cfg(windows)]
#[cfg(any(test, feature = "test-support"))]
#[path = "link_fixture.rs"]
pub mod fixture;

#[cfg(all(test, windows))]
#[path = "link_tests.rs"]
mod tests;

#[cfg(test)]
mod attached_tests;
#[cfg(test)]
mod disconnected_tests;

#[cfg(test)]
#[path = "link_text_tests.rs"]
mod text_tests;

#[cfg(all(test, windows))]
mod task_attention_tests;

#[cfg(test)]
#[path = "link_delete_tests.rs"]
mod delete_tests;

#[cfg(all(test, windows))]
#[path = "link_erase_tests.rs"]
mod erase_tests;

#[cfg(all(test, windows))]
#[path = "link_measure_tests.rs"]
mod measure_tests;

#[cfg(windows)]
#[cfg(debug_assertions)]
#[cfg(any(test, feature = "test-support"))]
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "the shell's tests use only the two-step scenario")
)]
#[expect(
    clippy::missing_assert_message,
    reason = "the fixture's asserts are test assertions, built outside cfg(test) for the shell's tests"
)]
#[path = "link_conduct_fixture.rs"]
pub mod conduct_fixture;

#[cfg(test)]
#[cfg(all(windows, debug_assertions))]
#[path = "link_conduct_tests.rs"]
mod conduct_tests;
