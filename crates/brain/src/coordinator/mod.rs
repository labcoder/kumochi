//! The coordinator: the brain's core loop, sans I/O (architecture v1 §5.1).
//!
//! It takes inputs (a typed turn, engine events, `Stop`, store acknowledgements, shell loss,
//! stalls, deadlines) and returns effects (store operations, frames for the shell, engine start
//! and cancel). It owns run ids, the one current run and its budgets, and the runs still ending,
//! and nothing else; the systems around it do the I/O and report back. An engine input or a
//! timer that names a run other than the current one is [`Stale`] and changes nothing, which is
//! how a late completion after `Stop` is refused. A run that ended stays accountable to the
//! store until its outcome is written, so a failed write is still reported. The streaming half,
//! which turns an engine round's events into text frames, steps and the run's end, is in `run`.

mod activity;
mod admission;
mod ask;
mod attached;
mod availability;
mod calls;
mod cards;
mod delete;
mod drawing;
mod fallback;
mod gate;
mod history_failure;
mod hold;
mod inline;
mod job;
mod lease;
mod model_choice;
#[cfg(all(debug_assertions, feature = "test-support"))]
mod narrated_run;
mod owner;
mod preview;
mod provider_draw;
mod reply_mood;
mod run;
mod scenes;
mod speech;
mod store_op;
#[cfg(test)]
mod tests;
#[cfg(test)]
pub(crate) use tests::mcp::draft::draft_launch;
#[cfg(all(test, windows))]
pub(crate) use tests::routes::{built_for, pictured_run};
#[cfg(test)]
pub(crate) use tests::routes::{pictured_claude_run, sent_on_built};
#[cfg(test)]
pub(crate) use tests::speech::speaking;
mod thread_op;
mod tools;
mod typed;

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use kumochi_protocol::message::{
    AppName, ConnectionKind, Content, ControlToShell, Cursor, DataToShell, Deleted, Effort,
    HeldScreen, Narration, OutputGeneration, PageOf, Phase, RunId, RunOrigin, SceneId, SegmentId,
    SpeechDecision, SpeechDispatch, SpeechRetirement, SpokenLanguage, Step, ThreadId, ThreadOp,
    UserError, WorkingTask,
};

use crate::config::DefaultIntent;
use crate::context::ConnectionTag;
use crate::engines::{RunRequest, TurnEvent};
use crate::recall::control::Control as ReadControl;
use crate::store::{Failure, Interruption, RunEnd, SceneState, UnsentScreen};
use crate::voice::reply::ReportMode;

pub use admission::{BuildContext, BuildKey, ContextBuilt, Unbuilt};
pub use attached::{AttachedTurn, ImageFrame, NoImage};
pub(crate) use availability::PictureRoutes;
pub(crate) use availability::{Arrived, model_unavailable};
pub use availability::{Availability, Ready, RefusedKey};
pub use cards::{CardRead, Cards};
pub use delete::{ClearMainKey, EraseKey};
pub(crate) use hold::PictureOrigin;
pub use hold::{CaptureKey, HoldKey, HoldRead, HoldSnapshot, TypedKey};
pub use inline::{CompactBuilt, CompactContext};
pub(crate) use job::JobAsk;
pub use job::{JobBuilt, JobKey, JobKind, JobOutput, ReadJob};
pub use lease::{LeaseId, MAX_HOLD, SEND_DEADLINE, ScreenGrantRefusal, SendKey};
pub(crate) use lease::{PictureGrant, PictureWrite};
pub use model_choice::ModelRead;
#[cfg(all(debug_assertions, feature = "test-support"))]
pub use narrated_run::NarratedRun;
pub use speech::{DRAIN_STALL, QUIET_TIMEOUT, Synthesized};
pub use store_op::{Audience, LocalArrival, ReplyText, Served, StoreOp, SummaryText};
pub use tools::{MAX_CALLS, MAX_ROUNDS, RoundItems};
pub use typed::{Picked, TypedPicture, TypedRead, TypedSnapshot, TypedTurn};
mod page;
pub use page::PageKey;

/// A run's whole wall-clock budget [S3's total cap]; `[tuning.runs]` may change it.
pub const WALL_CLOCK: Duration = Duration::from_secs(120);
/// How long a typed turn's first build waits for Claude Code's next report while it's being found
/// (OSC-753) [guess]; `[tuning.runs]` may change it.
pub(crate) const FINDING_WAIT: Duration = Duration::from_secs(30);
/// The most visible text one run may stream [S3].
pub const MAX_TEXT: usize = 1024 * 1024;
/// The largest piece of text one `AssistantText` frame carries, well under the data pipe's cap.
pub const MAX_DELTA: usize = 64 * 1024;
/// How many characters of a new thread's first turn become its title [guess].
const TITLE_CHARS: usize = 80;

/// What the ordered store writer's Clear came to: the wire outcome without the two terminal
/// disk answers, which only the later purge sends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MainChatStored {
    /// Work still owns the chat; nothing was erased.
    Busy,
    /// The transaction did not commit.
    Failed,
    /// The rows are gone. Disk cleanup is still owed.
    Committed {
        /// Newest removed run, so late frames from its generation can be discarded.
        last_run: Option<RunId>,
    },
}

/// Something that happened, for the coordinator to act on.
#[derive(Clone, Debug, PartialEq)]
pub enum Input {
    /// A recognition-time snapshot; intercepted by the runtime's hold owner.
    HoldPrepared {
        /// The exact pending gesture.
        key: HoldKey,
        /// Pinned admission data, or a content-free read failure.
        result: Result<HoldSnapshot, ()>,
    },
    /// The store answered an operation owned and routed by the runtime issue system.
    IssueWritten {
        /// The issue owner's outstanding operation identity.
        serial: u64,
        /// The durable action or a content-free store failure.
        reply: Result<crate::issues::Answer, ()>,
    },
    /// One authoritative snapshot from the ordered store writer.
    TaskAttentionRead {
        /// The pair whose watch was active at the read.
        session: u64,
        /// The saved task that needs attention, if any.
        task: Option<Box<kumochi_protocol::message::ThreadRow>>,
        /// A newly committed Done run, never replayed as history.
        completed: Option<Box<kumochi_protocol::message::ThreadRow>>,
    },
    /// The tasks tab's counts from the ordered store writer, sent when they change.
    TaskCountsRead {
        /// The pair whose watch was active at the read.
        session: u64,
        /// Every live task's counts at the read.
        counts: kumochi_protocol::message::TaskCounts,
    },
    /// A live task's exact Done run was acknowledged in the store.
    TaskDoneAcknowledged {
        /// The pair that requested the acknowledgement.
        session: u64,
    },
    /// Fence a run immediately and apply scene-wide activated cuts in control-pipe order.
    StopScenes {
        /// The locally fenced run.
        run: RunId,
        /// Cuts independent of whichever run last appended to each scene.
        cuts: kumochi_protocol::message::SceneCuts,
    },
    /// Direct v1 records and observations; the fixture producer switches in B3.
    Drawing(crate::drawing::Input),
    /// The store answered the drawing reducer's one outstanding operation.
    DrawingWritten {
        /// The outstanding operation identity.
        serial: u64,
        /// A typed result, or a content-free failure.
        reply: Result<crate::drawing::Reply, ()>,
    },
    /// Read a page for one shell connection, without changing any run.
    ReadPage {
        /// The admitted read.
        key: PageKey,
        /// The page to read.
        page: PageOf,
    },
    /// Read one settled scene of `thread` for history, without changing any run.
    ReadScenePreview {
        /// The admitted preview.
        key: PageKey,
        /// The thread whose history names the scene.
        thread: ThreadId,
        /// The scene.
        scene: SceneId,
    },
    /// A history scene read finished.
    ScenePreviewRead {
        /// The admitted preview.
        key: PageKey,
        /// The thread it was read for.
        thread: ThreadId,
        /// The scene's chunks in order, or a fixed refusal.
        chunks: Result<Vec<kumochi_protocol::message::ScenePreviewChunk>, ()>,
    },
    /// Read one admitted batch without changing a run.
    ReadCards {
        /// The admitted batch and bounded source identities.
        cards: std::sync::Arc<Cards>,
    },
    /// A card read finished, before output capacity or deletion checks.
    CardsRead {
        /// The original admission.
        cards: std::sync::Arc<Cards>,
        /// At most sixteen cards, or a fixed read failure.
        reply: Result<Vec<CardRead>, ()>,
    },
    /// A page read finished.
    PageRead {
        /// The admitted read.
        key: PageKey,
        /// The page, or `PageFailed` when the read failed.
        reply: DataToShell,
    },
    /// The user typed a turn, in `thread` or in a new thread.
    Turn {
        /// The submit's connection-local number.
        turn: u32,
        /// The thread to continue, or `None` for a new one.
        thread: Option<ThreadId>,
        /// What the user typed.
        text: Content,
    },
    /// A typed turn that asked for the screen with a covered release; intercepted by the
    /// runtime's typed screen owner.
    TypedScreen(TypedTurn),
    /// A typed turn naming its attached image; intercepted by the runtime's upload owner.
    Attached(AttachedTurn),
    /// A typed screen turn's read; intercepted by the runtime's typed screen owner.
    TypedPrepared {
        /// The turn.
        key: TypedKey,
        /// What its thread answers on, or a content-free read failure.
        result: Result<TypedSnapshot, ()>,
    },
    /// A typed turn that asked for the screen: refused in order, with its capture answered.
    ScreenTurn {
        /// The submit's connection-local number.
        turn: u32,
        /// The thread to continue, or `None` for a new one.
        thread: Option<ThreadId>,
        /// Why, when the shell can say more than that the screen wasn't included.
        reason: Option<kumochi_protocol::message::ErrorKey>,
    },
    /// A typed screen turn refused after the worker's held frame answered its capture.
    TypedRefused {
        /// The submit's connection-local number.
        turn: u32,
        /// The thread to continue, or `None` for a new one.
        thread: Option<ThreadId>,
        /// Why, when the shell can say something about it.
        reason: Option<kumochi_protocol::message::ErrorKey>,
    },
    /// A typed screen turn with its sealed picture, for the recipient its read pinned.
    TypedPicture(Box<TypedPicture>),
    /// Typed input authorized to replace one exact working task.
    ReplaceTask {
        /// The submit's connection-local number.
        turn: u32,
        /// The original destination, or New when absent.
        target: Option<ThreadId>,
        /// The working task identified in the confirmation.
        working: WorkingTask,
        /// What the user typed.
        text: Content,
    },
    /// The user typed a turn for the model on this computer: refused unless that model answers it,
    /// or the cloud one they sent it on to.
    LocalTurn {
        /// The submit's connection-local number.
        turn: u32,
        /// The thread to continue, or `None` for a new one.
        thread: Option<ThreadId>,
        /// The working task its confirmation named, if it replaces one.
        working: Option<WorkingTask>,
        /// The cloud model they sent it on to.
        sent_on: Option<kumochi_protocol::message::ScreenRecipient>,
        /// What the user typed.
        text: Content,
    },
    /// The user sent a stored message again: a turn of its words, in its thread.
    Repeat {
        /// The repeat's connection-local number, shared with typed turns.
        turn: u32,
        /// The thread holding `event`.
        thread: ThreadId,
        /// The user turn it repeats.
        event: kumochi_protocol::message::EventId,
        /// How its failure lets it be repeated.
        how: kumochi_protocol::message::RepeatHow,
        /// The one task it may replace.
        working: Option<WorkingTask>,
        /// The cloud model the user sent its words on to.
        sent_on: Option<kumochi_protocol::message::ScreenRecipient>,
    },
    /// The user clicked a labelled 3D part: a turn about it, in its drawing's thread.
    Ask {
        /// The ask's connection-local number, shared with typed turns.
        turn: u32,
        /// The visible scene.
        scene: SceneId,
        /// The solid's host identity.
        element: kumochi_scene::Handle,
    },
    /// The shell stopped `run` locally; `revealed` are the steps that stayed on screen.
    Stop {
        /// The stopped run.
        run: RunId,
        /// Indices of the steps whose entrance had finished.
        revealed: Vec<u32>,
    },
    /// The shell stopped only the voice of `run`: the run and its drawing go on without it.
    StopSpeech {
        /// The run whose speech stopped.
        run: RunId,
    },
    /// The engine answering an admitted build produced something.
    Engine {
        /// The exact run, round and attempt that started this engine.
        key: BuildKey,
        /// What it produced.
        event: TurnEvent,
    },
    /// A round's context was built, or failed to be.
    ContextBuilt(ContextBuilt),
    /// The answer to [`Effect::SizeLocal`].
    LocalSized {
        /// The build that waits for it.
        key: BuildKey,
        /// What it said, or why the run can't go on.
        served: Result<Served, UserError>,
    },
    /// The transport is about to send this build's or job's body and waits for `Grant` or
    /// `Rebuild`.
    SendReady {
        /// The build or job.
        key: SendKey,
        /// How long its lease may go unsettled, for a send that can go out again until a process
        /// tree ends; capped at `MAX_HOLD`. `None` is `SEND_DEADLINE`.
        hold: Option<Duration>,
    },
    /// The ordered store writer answered a picture authorization.
    ScreenGrantStored {
        /// The exact authorization the build is waiting on.
        lease: LeaseId,
        /// The committed authorization or a content-free refusal.
        result: Result<(), ScreenGrantRefusal>,
    },
    /// A deferred picture correction committed a change to a live thread.
    ScreenRepaired {
        /// The thread whose history changed.
        thread: ThreadId,
    },
    /// An inline compaction's read finished.
    CompactBuilt(CompactBuilt),
    /// A background job's read finished.
    JobBuilt(JobBuilt),
    /// A background job's request ended: the cleaned title or summary, or `None` when it failed.
    JobDone {
        /// The job.
        key: JobKey,
        /// What it came to.
        output: Option<JobOutput>,
    },
    /// A `SetTitle` finished.
    TitleSet {
        /// The job that wrote it; `None` for the user's rename.
        job: Option<JobKey>,
        /// It changed the title.
        applied: bool,
    },
    /// A thread's model write finished.
    ModelSet {
        /// The session that asked.
        session: u64,
        /// The shell's number for the write.
        request: u32,
        /// The requested thread.
        thread: ThreadId,
        /// What the store committed.
        result: kumochi_protocol::message::ChoiceRead,
    },
    /// `thread`'s page changed: a new line, such as the default model's or a stopped task's in
    /// Kumo's conversation or that older turns were left out, or an ended turn's words that a cloud
    /// model turned out to have had.
    LineNoted {
        /// The conversation it landed in.
        thread: ThreadId,
    },
    /// A committed turn set this task to the local default it followed.
    TaskSet {
        /// The task.
        thread: ThreadId,
    },
    /// The shell asked for a thread's committed model choice.
    ReadModel {
        /// The shell's number for the read.
        request: u32,
        /// The thread.
        thread: ThreadId,
    },
    /// The page reader answered a `ReadModel`.
    ModelRead {
        /// The read.
        read: ModelRead,
        /// What the store holds.
        result: kumochi_protocol::message::ChoiceRead,
    },
    /// A parked model read's deadline may have passed.
    ModelReadsDue,
    /// A `StoreSummary` finished.
    SummaryStored {
        /// The job or build that wrote it.
        owner: SendKey,
        /// It was stored.
        applied: bool,
    },
    /// An account can send model requests, as account generation `generation`.
    SignedIn {
        /// The account generation.
        generation: u64,
    },
    /// The account signed in as `generation` can't send any more.
    SignedOut {
        /// The account generation.
        generation: u64,
    },
    /// A granted send that carries words sent on to its model is about to write.
    SendWrote {
        /// Its lease.
        lease: LeaseId,
    },
    /// A granted send stopped: it finished, failed, or was dropped.
    SendSettled {
        /// Its lease.
        lease: LeaseId,
    },
    /// A granted send stopped before any write of its request was attempted.
    SendUnsent {
        /// Its lease.
        lease: LeaseId,
    },
    /// A granted send's deadline passed.
    SendDeadline {
        /// Its lease.
        lease: LeaseId,
    },
    /// The store committed a turn.
    TurnStored {
        /// The run the turn started.
        run: RunId,
    },
    /// The store committed a step.
    StepStored {
        /// The run it belongs to.
        run: RunId,
        /// Its index.
        index: u32,
        /// The step.
        step: Step,
        /// Its scene; a run's first step learns its new scene's id here.
        scene: SceneId,
    },
    /// The store committed a round's items and results.
    RoundStored {
        /// The run.
        run: RunId,
        /// The round.
        round: u32,
    },
    /// The store committed a run's outcome.
    RunStored {
        /// The run.
        run: RunId,
    },
    /// The oldest unanswered store operation for `run` failed.
    StoreFailed {
        /// The run it belonged to.
        run: RunId,
    },
    /// The store refused `run`'s turn before keeping any of it.
    TurnRefused {
        /// The run.
        run: RunId,
        /// What the shell says about it.
        reason: UserError,
    },
    /// The store answered [`StoreOp::FallBack`].
    FellBack {
        /// The run's conversation.
        thread: ThreadId,
        /// The run.
        run: RunId,
        /// Whether it's the local server's now; nothing changed otherwise.
        stored: bool,
    },
    /// The shell went away.
    ShellLost,
    /// The shell took no data for too long while `run` streamed.
    Stalled {
        /// The streaming run.
        run: RunId,
    },
    /// `run`'s wall-clock budget ran out.
    Deadline {
        /// The run.
        run: RunId,
    },
    /// The user cleared these scenes, and draw calls that have stored no step end with them.
    Clear {
        /// The scenes, at most four.
        scenes: Vec<SceneId>,
    },
    /// The shell cleared exactly these scenes on its own.
    ClearScenes {
        /// The scenes, at most four.
        scenes: Vec<SceneId>,
    },
    /// A `ClearScenes` write finished.
    ScenesCleared {
        /// The scenes it named.
        scenes: Vec<SceneId>,
        /// Whether it committed.
        ok: bool,
    },
    /// The shell quit: every visible scene is cleared, so only a crash brings drawings back.
    ClearVisible,
    /// A `KeepScene` write finished.
    SceneKept {
        /// The scene it named.
        scene: SceneId,
        /// Whether it committed.
        ok: bool,
    },
    /// The timer for owed clears and selections fired.
    Retry,
    /// The drawing readiness wait expired while a call waited for the shell.
    ReadyWait,
    /// [`Coordinator::local_slow_at`] came.
    LocalSlow,
    /// The user confirmed deleting `thread`.
    Delete {
        /// The thread.
        thread: ThreadId,
        /// The submits the shell sent on this connection before it.
        after_turns: u32,
        /// A resend of a delete the shell sent on an earlier connection.
        resend: bool,
    },
    /// A `Delete` op finished.
    Deleted {
        /// The thread.
        thread: ThreadId,
        /// What it came to.
        outcome: Deleted,
        /// The thread's newest stored run, read before its rows went.
        last_run: Option<RunId>,
    },
    /// The shell confirmed clearing the pinned chat.
    ClearMainChat {
        /// The connection-local request.
        request: u32,
        /// The submits sent before confirmation.
        after_turns: u32,
    },
    /// The shell confirmed Delete everything; the runtime answers it on this connection.
    EraseProfile {
        /// The connection-local request.
        request: u32,
        /// Whether to also delete the downloaded speech models.
        models: crate::erase::Models,
    },
    /// The store's check of an erase: whether no thread has an active run or a filing send, or
    /// `None` when it couldn't tell.
    EraseChecked {
        /// The fenced erase it answers.
        key: EraseKey,
        /// Nothing still owns the profile.
        admitted: Option<bool>,
    },
    /// The writer settled the logical clear.
    MainChatStored {
        /// The originating connection and request.
        key: ClearMainKey,
        /// Busy, failed, or committed with cleanup pending.
        outcome: MainChatStored,
    },
    /// The clean copy is installed and no disk copies remain.
    MainChatPurged {
        /// The originating connection and request.
        key: ClearMainKey,
        /// The cleared chat.
        thread: ThreadId,
    },
    /// This host can't purge, so the clear's disk cleanup stays owed.
    MainChatUnsupported {
        /// The originating connection and request.
        key: ClearMainKey,
        /// The cleared chat.
        thread: ThreadId,
    },
    /// The shell renamed a task or set a thread's model.
    ThreadOp(ThreadOp),
    /// Whether runs on a connection kind can be answered changed.
    Engines(kumochi_protocol::message::ConnectionKind, Availability),
    /// A Messages post or a Check found the Anthropic key under this tag refused; its route change
    /// follows.
    KeyRefused(RefusedKey),
    /// A `CommitCall` finished.
    CallCommitted {
        /// The call.
        key: crate::dispatch::LedgerKey,
        /// How the store settled it.
        outcome: crate::dispatch::Committed,
        /// The call's follow-up, as the dispatcher built it.
        then: Option<crate::dispatch::Then>,
    },
    /// A stamped history read finished without retaining its source text.
    ReadFinished(crate::dispatch::ReadFinished),
    /// The shell's output device: its rate and generation.
    AudioOutput {
        /// The rate in Hz, already checked.
        rate: u32,
        /// The device's generation.
        generation: OutputGeneration,
    },
    /// The shell withdrew its output device of `generation`.
    AudioOutputUnavailable {
        /// The generation withdrawn.
        generation: OutputGeneration,
    },
    /// The voice `run` speaks with is being removed: the run stops speaking, and its text goes on.
    VoiceRemoved {
        /// The run.
        run: RunId,
    },
    /// Whether spoken replies are loaded, and their language, changed; a run admitted while
    /// they're loaded, with an output device, speaks its whole answer in that language.
    SpokenReplies {
        /// The language they're loaded for.
        language: Option<SpokenLanguage>,
    },
    /// The user turned showing the screen off: every run's screen picture is withdrawn.
    ShowScreenOff,
    /// The pump forwarded what TTS made of `run`'s segment.
    Tts {
        /// The run.
        run: RunId,
        /// The segment.
        segment: SegmentId,
        /// What TTS made.
        made: Synthesized,
    },
    /// The shell played `sample` samples of `run`'s playing segment.
    SpeechProgress {
        /// The run.
        run: RunId,
        /// The segment.
        segment: SegmentId,
        /// Samples of it played.
        sample: u32,
    },
    /// The last of a segment's `samples` played.
    SegmentPlayed {
        /// The run.
        run: RunId,
        /// The segment.
        segment: SegmentId,
        /// Its total samples.
        samples: u32,
    },
    /// Queued output retired source, reporting hearing independently.
    SpeechRetired(SpeechRetirement),
    /// The queued output resolved an announced speech segment.
    SpeechDecision(SpeechDispatch, SpeechDecision),
    /// The shell's output for `run` went quiet after a Stop or a revoke.
    SpeechStopped {
        /// The run.
        run: RunId,
        /// Where playback stopped; none when none of the run's audio played.
        cursor: Option<Cursor>,
    },
    /// `run`'s drain stall timer armed with `epoch` fired.
    DrainTimeout {
        /// The run.
        run: RunId,
        /// The timer's epoch; only the latest counts.
        epoch: u32,
    },
    /// `run`'s speech was revoked [`QUIET_TIMEOUT`] ago.
    QuietTimeout {
        /// The run.
        run: RunId,
    },
}

/// Something for the systems around the coordinator to do, in order.
#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    /// Run a store operation in order, with one acknowledgement for every read or write.
    Store(StoreOp),
    /// Send on the control pipe.
    Control(ControlToShell),
    /// Send on the data pipe.
    Data(DataToShell),
    /// Reply text ordered behind an in-flight drawing operation, handled by the coordinator.
    DrawingReplyText {
        /// The originating model attempt.
        key: BuildKey,
        /// Text to release.
        text: Content,
        /// Whether the provider closed its text after it.
        end: crate::drawing::TextEnd,
    },
    /// Work ordered behind an in-flight drawing operation, handled by the coordinator.
    DrawingWork {
        /// The originating attempt.
        key: BuildKey,
        /// Work to release.
        work: kumochi_protocol::message::Work,
    },
    /// Tell the shell a held recognition's turn is stored, only on the hold's own connection.
    HoldStored(HoldKey),
    /// Tell the shell `thread`'s stored events changed, only on the hold's own connection.
    EventsChanged {
        /// The hold whose picture's settlement changed them.
        hold: HoldKey,
        /// The held turn's thread.
        thread: ThreadId,
    },
    /// Tell the shell what a hold's screen carried into its turn, only on the hold's own
    /// connection.
    HoldScreen {
        /// The hold.
        hold: HoldKey,
        /// What its turn carried.
        outcome: kumochi_protocol::message::HeldScreen,
    },
    /// Deliver an admitted page without losing terminal ownership.
    Page {
        /// The admitted read.
        key: PageKey,
        /// Its terminal reply.
        reply: DataToShell,
    },
    /// Stream a history scene, or its refusal, under its original admission.
    ScenePreview {
        /// The admitted preview.
        key: PageKey,
        /// The scene's chunks in order, or a fixed refusal.
        chunks: Result<Vec<kumochi_protocol::message::ScenePreviewChunk>, ()>,
    },
    /// Deliver a bounded card result under its original admission.
    Cards {
        /// The original admission.
        cards: std::sync::Arc<Cards>,
        /// A bounded result, checked again before queueing.
        reply: Result<Vec<CardRead>, ()>,
    },
    /// Stop offering screenshots until the saved server confirms support again.
    LocalVisionLost,
    /// Ask a local server whether its model runs on this computer and how large its context is; it
    /// reports `LocalSized`. `CancelEngine` ends it.
    SizeLocal {
        /// The build that waits for it.
        key: BuildKey,
        /// The server its run arrived under.
        local: LocalArrival,
    },
    /// Start the engine's round with an admitted build.
    StartEngine {
        /// What the engine answers.
        request: RunRequest,
    },
    /// Let the transport send this lease's body; its guard reports `SendSettled` when dropped.
    Grant(LeaseId),
    /// Tell the transport to drop this build's or job's body unsent.
    Rebuild(SendKey),
    /// Start a background job's request; it reports `JobDone`.
    StartJob {
        /// The job.
        job: JobKey,
        /// What it does, which decides how its output is cleaned.
        kind: JobKind,
        /// What it sends.
        request: RunRequest,
    },
    /// Drop a background job's request and whatever it still produces.
    CancelJob(JobKey),
    /// Report `SendDeadline` for `lease` after `after`.
    ArmSendDeadline {
        /// The lease.
        lease: LeaseId,
        /// How long from now.
        after: Duration,
    },
    /// The held sender's original deadline, which a store wait never extends.
    ArmSendDeadlineAt {
        /// The authorization or transport lease.
        lease: LeaseId,
        /// Its absolute deadline.
        at: tokio::time::Instant,
    },
    /// Stop the engine for `run` and drop whatever it still produces.
    CancelEngine {
        /// The run.
        run: RunId,
    },
    /// Drop `run`'s data not yet sent to the shell, which no longer shows it.
    Revoke {
        /// The run.
        run: RunId,
    },
    /// Lay a drawing step out off this thread; the job's answer is a drawing input.
    PrepareDrawing(crate::drawing::PrepareJob),
    /// Look for the named words in this run's screen image before admission.
    LocateMarks(crate::drawing::LocateJob),
    /// Drop the snapshots of `scenes` not yet sent to the shell, which cleared them.
    RevokeScenes {
        /// The scenes.
        scenes: Vec<SceneId>,
    },
    /// End every unfinished history preview of `thread`, or of every thread, with its one
    /// refusal: a Clear or an erase was asked, and owns that history from now.
    RetirePreviews {
        /// The thread, or none for all.
        thread: Option<ThreadId>,
    },
    /// Retire reads for the cleared chat before reporting its commit.
    RevokeMainReads {
        /// The cleared chat.
        thread: ThreadId,
    },
    /// Publish the v1 drawing reducer's single ordered retirement, preserving narration debt.
    RetireScenes {
        /// The victims.
        scenes: Vec<SceneId>,
        /// Only an installed replacement retains the old paint until this successor handoff.
        successor: Option<SceneId>,
    },
    /// Report `Retry` after `after`, replacing any earlier `ArmRetry`.
    ArmRetry {
        /// How long from now.
        after: Duration,
    },
    /// Forget the armed `ArmRetry`: nothing owed is left unwritten.
    CancelRetry,
    /// Arm the drawing readiness timer, replacing any earlier one.
    ArmReadyWait,
    /// Forget the armed `ArmReadyWait`: no draw call waits for the shell.
    CancelReadyWait,
    /// Report `Deadline` for `run` after `after`.
    ArmDeadline {
        /// The run.
        run: RunId,
        /// How long from now.
        after: Duration,
    },
    /// Report `ModelReadsDue` at `at`, replacing any earlier one.
    ArmModelReads {
        /// The earliest parked read's deadline.
        at: tokio::time::Instant,
    },
    /// Resume a run with the same absolute deadline as its store-read control.
    ArmDeadlineAt {
        /// The run.
        run: RunId,
        /// The end of its resumed run budget.
        at: tokio::time::Instant,
    },
    /// The shell broke the protocol: end its connection.
    Broken(&'static str),
    /// Hand TTS `run`'s segment, to be resampled to `rate`; the pump forwards its events as
    /// [`Input::Tts`].
    Speak {
        /// The run.
        run: RunId,
        /// The segment.
        segment: SegmentId,
        /// The output rate.
        rate: u32,
        /// What to say.
        text: Content,
        /// The language the run was admitted to speak.
        language: SpokenLanguage,
    },
    /// Make the next committed sentence, without forwarding its samples.
    PrepareSpeech(SpeechDispatch, u32, Content),
    /// Let the pump forward that sentence on credit.
    ReleaseSpeech(SpeechDispatch),
    /// Let the pump forward `samples` more of `run`'s audio.
    Credit {
        /// The run.
        run: RunId,
        /// How many samples.
        samples: u64,
    },
    /// Stop `run`'s current Speak; its speech goes on.
    CancelSpeech {
        /// The run.
        run: RunId,
    },
    /// Stop `run`'s speech for good.
    RevokeSpeech {
        /// The run.
        run: RunId,
    },
    /// Report `DrainTimeout` for `run` and `epoch` after `after`, replacing an earlier one.
    ArmDrain {
        /// The run.
        run: RunId,
        /// The timer's epoch.
        epoch: u32,
        /// How long from now.
        after: Duration,
    },
    /// Report `QuietTimeout` for `run` after `after`.
    ArmQuiet {
        /// The run.
        run: RunId,
        /// How long from now.
        after: Duration,
    },
}

/// The input named a run that isn't current, or an acknowledgement nothing is waiting for, so
/// it changed nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stale;

/// Whether ending a run tells the shell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Notify {
    Shell,
    Nobody,
}

/// Why a run's picture was lost for good, after the hold sealed it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Lost {
    /// Its recipient stopped taking pictures.
    Fact,
    /// Claude Code's account generation moved.
    Generation,
}

/// What a run starts from besides its words.
#[derive(Default)]
struct Start {
    /// The screen hold's read it answers.
    hold: Option<HoldSnapshot>,
    /// The picture it carries.
    screen: Option<hold::RunScreen>,
    /// A typed screen turn's read: the sign-ins it saw, and its thread's generation then.
    typed: Option<(availability::Arrived, Option<crate::store::Generation>)>,
    /// The model it was read for when it was sent.
    choice: Option<kumochi_protocol::message::ModelChoice>,
    /// Who may answer it.
    audience: Audience,
}

/// What a new turn's user event holds: words the person just typed or spoke, words Kumochi composed
/// for them, or a stored message's words again.
enum Words {
    Typed(Content),
    Composed(Content),
    Repeat(
        kumochi_protocol::message::EventId,
        kumochi_protocol::message::RepeatHow,
    ),
}

/// The run in flight, or one that ended and is waiting on the store.
#[derive(Debug)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each flag is its own fact about the run, not one state spread over flags"
)]
struct Run {
    control: crate::recall::control::CancelOnDrop,
    id: RunId,
    thread: ThreadId,
    cancelled_summary: bool,
    turn_stored: bool,
    /// The turn's write, held until every older run's outcome is queued.
    begin: Option<StoreOp>,
    /// The default it was sent under; `None` only until the input that started it is applied.
    default: Option<DefaultIntent>,
    answering: bool,
    /// Streamed text not yet stored; it's stored with the next step or the outcome.
    unstored: ReplyText,
    gate: gate::ReplyGate,
    progress: TurnProgress,
    /// Steps the run produced, and how many the store acknowledged, in order.
    steps: u32,
    acked: u32,
    /// The run's scene, once its first step is committed.
    scene: Option<SceneId>,
    /// The scene the first step's write evicts, until it's acknowledged.
    evict: Option<SceneId>,
    /// Steps after the first, with the text streamed before each, until the scene has its id.
    waiting: VecDeque<(Option<ReplyText>, u32, Step)>,
    /// One entry per pending step: the frames the engine produced after it, sent once it's
    /// acknowledged, so the shell sees the engine's order.
    held: VecDeque<Vec<DataToShell>>,
    /// What the run read when its first build began, reused by every later build.
    snapshot: Option<crate::context::RunSnapshot>,
    /// Resolved once before the first send; the raw snapshot still fences held input.
    effective_effort: Option<Effort>,
    hold: Option<HoldSnapshot>,
    /// The run's picture, or why it has none, which every request of the run carries.
    screen: Option<hold::RunScreen>,
    /// The run took up a picture, a capture's or an attached image's, so while marks are on every
    /// round stores its native items without boxes, even after the picture is withdrawn or can't
    /// be drawn on.
    pictured: bool,
    /// Why the hold's picture may never go again, the first cause kept. Every later build reads it.
    screen_lost: Option<Lost>,
    /// The latest send whose picture grant closed, and why it first closed: what that send ends
    /// with if its lease stopped it.
    grant_closed: Option<(BuildKey, kumochi_protocol::message::UserError)>,
    /// The round's current build; the engine starts once it's admitted.
    build: Option<admission::Build>,
    /// The sign-in each kind had ready when the run's turn arrived; a kind's entry goes when that
    /// kind changes before the first build, except the local one, kept so that build can refuse a
    /// moved task.
    arrived: availability::Arrived,
    /// What the run answers on, from its first admitted build on.
    route: Option<crate::context::Route>,
    /// The cloud model the user sent its words on to, until that model has them.
    sent_on: Option<kumochi_protocol::message::ScreenRecipient>,
    /// The sources of the builds admitted since its first round's, which a key round carries on.
    sent: Vec<ThreadId>,
    key_granted: bool,
    /// Includes inline compaction, which pins `ChatGPT` but proves nothing about delivery.
    chatgpt_granted: bool,
    /// The recipient of the protected material, a picture or a protected digest, an admitted
    /// request of this run carried: everything the run authors is that recipient's.
    picture_recipient: Option<crate::context::PictureRecipient>,
    /// The protected digest a Key run's first request carried, which later true continuations
    /// resend verbatim in their held prefix.
    key_digest: Option<lease::KeyDigest>,
    /// A typed turn that arrived while Claude Code was being found, until it binds or is released.
    finding: Option<availability::Finding>,
    /// Whether the local server may still be loading its model: until the run's first output, its
    /// deadline holds [`FIRST_OUTPUT`](crate::connections::local::FIRST_OUTPUT) more.
    loading: bool,
    /// Its wait for a word from the model on this computer.
    local_wait: availability::LocalWait,
    /// Its one move from a cloud model to the model on this computer, once it starts.
    fallback: Option<fallback::Move>,
    /// The round that compacted inline since the run's last admitted build.
    compacted: Option<u32>,
    /// The draw call the engine's steps stream in, once it starts.
    draw: Option<run::DrawArgs>,
    draw_calls: Vec<provider_draw::DrawCall>,
    /// A stored round held a draw that wasn't clean, so later rounds keep their closing round.
    draw_failed: bool,
    /// Its stored rounds that held a refused compact drawing.
    refused_draws: u32,
    provider_calls: Vec<crate::dispatch::LedgerKey>,
    /// Why the run failed, for the shell.
    error: Option<UserError>,
    /// The engine ending that failed it, as the `run failed` line names it.
    finish: Option<crate::engines::FinishLog>,
    /// The run's tool calls, one entry per key.
    ledger: crate::dispatch::Ledger,
    activity: activity::Activity,
    /// The Claude Code launch authorized for the current build's calls: set once the brain
    /// authorizes the launch it seeds, and cleared when it's revoked.
    mcp: Option<crate::bridge::LaunchId>,
    /// What keeps `mcp` authorized, frozen at its bind.
    mcp_authority: Option<calls::McpAuthority>,
    /// Calls answered on their write's acknowledgement, for the tool loop to take.
    answered: Vec<(crate::dispatch::Caller, crate::dispatch::ToolOutput)>,
    /// The run's calls and the current round's native items.
    tools: tools::Loop,
    /// The engine's round completed while steps or its items' write were pending; the round
    /// ends with the last of them. A spoken run also stays here until its speech is final.
    finishing: bool,
    ending: Option<Ending>,
    /// The run's speech, when it was admitted with spoken replies loaded and an output device.
    reply: Option<crate::voice::reply::Reply>,
}

#[derive(Debug, Default)]
struct TurnProgress {
    text_bytes: usize,
    delivered_bytes: usize,
    withdrawn_reply: bool,
    speech_hints: speech::Hints,
    mood: reply_mood::Opening,
    wrote_reply: bool,
    /// The engine answered the user's turn, with text or without.
    answered: bool,
    paragraph: Paragraph,
    /// The first grant that could have sent the user's turn, not an inline compaction.
    first_grant: Option<BuildKey>,
    /// A held picture waiting on its first transport authorization.
    screen_grant: Option<lease::PendingScreenGrant>,
    /// An omission to retain even if its earlier history update failed.
    unsent_screen: Option<UnsentScreen>,
}

/// Where the delivered answer stands, in the order the shell sees it. This one state decides
/// every paragraph break, so text after a closed item or a narrated say gets exactly one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Paragraph {
    /// Newlines ending the delivered text, at most two. A reply starts as if after a blank line.
    newlines: usize,
    /// The item delivered last closed, so the next text starts a new paragraph.
    closed: bool,
}

impl Default for Paragraph {
    fn default() -> Self {
        Self {
            newlines: 2,
            closed: false,
        }
    }
}

impl Paragraph {
    /// Takes `text` as the next delivered text and returns the break it needs before it.
    fn before(&mut self, text: &str) -> &'static str {
        if text.is_empty() {
            return "";
        }
        let owed = if std::mem::take(&mut self.closed) && !text.starts_with(char::is_whitespace) {
            &"\n\n"[self.newlines..]
        } else {
            ""
        };
        let ending = text.len() - text.trim_end_matches('\n').len();
        let carried = if ending == text.len() {
            self.newlines
        } else {
            0
        };
        self.newlines = (carried + ending).min(2);
        owed
    }

    /// The item being delivered closed.
    fn close(&mut self) {
        self.closed = true;
    }
}

/// How an ended run is being written.
#[derive(Debug)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "the independent store and delivery fences can each settle separately"
)]
struct Ending {
    outcome: RunEnd,
    revealed: Option<Vec<u32>>,
    notify: Notify,
    /// A store operation of the run failed, so only `failed(store)` is written.
    failed: bool,
    /// The outcome was sent to the store.
    written: bool,
    /// The scene a Stop kept nothing of, cleared in the outcome's transaction.
    clear: Option<SceneId>,
    /// The Stop's selection was applied to the visible set; it stays for every outcome write.
    trimmed: bool,
    /// V1 durable scene frames must precede this interrupted run's final data frame.
    deferred_data: bool,
    /// The run's speech was revoked, so the shell hears how it ended only once the outcome is
    /// stored and the shell's output is quiet.
    quieting: bool,
    /// The store has the outcome.
    stored: bool,
    /// It called `draw` and none of its steps survived, told once `Done` is stored.
    drew_nothing: bool,
    /// It settles a repeat's stored begin that the shell was never told about.
    unnamed: bool,
    /// The thread whose turn stopped this run for a repeat: Kumo's note is written after the
    /// outcome.
    stopped_in: Option<ThreadId>,
}

impl Ending {
    fn data_end_unissued(&self) -> bool {
        self.notify == Notify::Shell
            && (self.deferred_data
                || self.quieting
                || (self.outcome == RunEnd::Done && !self.failed))
    }
}

impl Run {
    fn effective_snapshot(&self) -> Option<crate::context::RunSnapshot> {
        let mut snapshot = self.snapshot.clone()?;
        if let (Some(choice), Some(effort)) = (&mut snapshot.choice, self.effective_effort) {
            choice.effort = effort;
        }
        Some(snapshot)
    }

    /// Steps sent to the store; the ones waiting for the scene's id aren't.
    fn sent(&self) -> u32 {
        self.steps - u32::try_from(self.waiting.len()).expect("at most MAX_STEPS wait")
    }

    /// The engine started: the round's build was admitted.
    fn started(&self) -> bool {
        self.build.as_ref().is_some_and(admission::Build::admitted)
    }

    fn provider_failed(&self) -> bool {
        self.build
            .as_ref()
            .is_some_and(|build| build.admitted() && build.provider_failed)
    }

    /// The shell hears of it: it goes on, or ended with that shell there.
    fn told(&self) -> bool {
        (self.ending.as_ref()).is_none_or(|ending| ending.notify == Notify::Shell)
    }

    fn outstanding(&self) -> bool {
        !self.turn_stored || self.acked < self.sent() || self.tools.writing()
    }
}

/// The core loop's state.
#[expect(
    clippy::struct_excessive_bools,
    reason = "each flag is its own fact about the session, not one state spread over flags"
)]
pub struct Coordinator {
    drawing: crate::drawing::Drawing,
    drawing_reply: Option<drawing::StepReply>,
    drawing_held: Vec<(ThreadId, DataToShell, Option<RunId>)>,
    /// Whether `draw` may mark the user's screen: [`crate::drawing::SCREEN_MARKS`].
    screen_marks: crate::drawing::ScreenMarks,
    /// `[tuning.runs]`, set once at start.
    pub(crate) tuning: crate::config::tuning::RunTuning,
    /// Never deleted or renamed.
    main_thread: ThreadId,
    last_thread: ThreadId,
    last_run: RunId,
    /// The one owner of the core.
    current: owner::Owner,
    /// Runs that ended, until the store answers for their outcome.
    ending: Vec<Run>,
    /// The visible set, oldest first, at most four.
    scenes: Vec<SceneState>,
    /// Cleared scenes whose `scene_cleared` isn't committed yet, and whether a write for each
    /// is in the store; a failed one is retried with the next store operation.
    clearing: Vec<(SceneId, bool)>,
    /// Visible scenes whose kept selection no outcome recorded, the same way.
    keeping: Vec<(SceneId, Vec<u32>, bool)>,
    /// The first run the connection being served could start; older runs were drawn by a
    /// shell that's gone, so this one's Stop can't name them.
    session_start: RunId,
    /// The wait before owed writes are tried again, doubling while they keep failing.
    retry_after: Duration,
    /// The wait of the `ArmRetry` that's out and hasn't come back as `Retry`.
    retry_armed: Option<Duration>,
    /// An `ArmReadyWait` is out and hasn't come back as `ReadyWait`.
    ready_armed: bool,
    /// Deletes sent to the store and not answered yet, from any connection.
    deleting: Vec<delete::Deleting>,
    /// The main chat keeps its identity but shares the pending deletion fence.
    clearing_main: Option<delete::ClearingMain>,
    /// A Delete everything fenced every turn and ask; once it's recorded, for good.
    erasing: Option<EraseKey>,
    /// Threads hidden or removed on this connection while a submit sent before their delete is
    /// still unread, with how many submits came before it.
    fenced: Vec<(ThreadId, u32)>,
    /// Threads whose delete, sent on an earlier connection, was answered on this one before the
    /// shell's resend of it was read; that resend needs no second op.
    crossed: Vec<ThreadId>,
    model_choices: model_choice::ModelChoices,
    /// The turns taken on this connection.
    turns_read: u32,
    /// The app named for a typed turn's new task, until the next typed turn or the pair's end.
    task_app: Option<(u32, AppName)>,
    /// A delete on this connection was refused, so its thread wasn't hidden.
    refused_delete: bool,
    /// Build attempts started, so each has its own serial.
    attempts: u64,
    /// Granted sends that haven't settled, and failed ones, which fence their sources for good.
    leases: Vec<lease::Lease>,
    /// Grants made, so each lease has its own serial.
    sends: u64,
    /// A lease that wasn't held failed closed: nothing is granted again until the brain restarts.
    transport_failed: bool,
    /// Whether each kind's runs can be answered, and on which sign-in.
    availability: crate::connections::facts::PerKind<Availability>,
    /// The local server ready now: its tag and the identity it has. Kept here because a
    /// `Ready` speaks only for a sign-in's tag, and an arriving turn records the full identity.
    local_arrival: Option<LocalArrival>,
    /// Why each kind's models were never listed, when that's known: a turn refused for a model that
    /// isn't listed may then fall back, as one for a model that's gone never does.
    unread: crate::connections::facts::PerKind<Option<kumochi_protocol::message::FallbackReason>>,
    /// Whether the account's sign-in keeps `ChatGPT`'s history from a turn, as it last said.
    chatgpt_fenced: bool,
    /// Which routes may carry a picture.
    pictures: availability::PictureRoutes,
    /// The kinds whose availability changed since the runtime last took them.
    images_owed: crate::connections::facts::PerKind<bool>,
    /// The one background job.
    job: Option<job::Job>,
    /// The signed-in account's generation, while one can send.
    account: Option<u64>,
    /// The newest account generation that signed out.
    signed_out: Option<u64>,
    /// The shell's output device on this connection: its rate and generation.
    output: Option<(u32, OutputGeneration, ReportMode)>,
    /// The newest generation the shell withdrew on this connection; it never announces again.
    withdrawn: Option<OutputGeneration>,
    /// The language spoken replies are loaded for.
    spoken: Option<SpokenLanguage>,
    /// The registered queued pair's narration; `None` on a Legacy pair or before registration.
    narration: Option<Narration>,
    preview: preview::Preview,
}

impl std::fmt::Debug for Coordinator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Coordinator")
            .field("current_run", &self.current_run())
            .field("ending", &self.ending.len())
            .field("scenes", &self.scenes.len())
            .field("drawing", &self.drawing)
            .field("drawing_held", &self.drawing_held.len())
            .field("clearing", &self.clearing.len())
            .field("keeping", &self.keeping.len())
            .field("deleting", &self.deleting.len())
            .finish_non_exhaustive()
    }
}

/// The state a run starts with, before it owns the core.
struct Begun {
    run: RunId,
    thread: ThreadId,
    begin: Option<StoreOp>,
    sent_on: Option<kumochi_protocol::message::ScreenRecipient>,
    default: Option<DefaultIntent>,
    arrived: Arrived,
    control: ReadControl,
    hold: Option<HoldSnapshot>,
    screen: Option<hold::RunScreen>,
    finding: Option<availability::Finding>,
}

impl Coordinator {
    /// Starts from the store's main thread and high-water marks, so ids keep growing across
    /// restarts, and from the visible set the store recovered.
    pub fn new(
        main_thread: ThreadId,
        last_thread: ThreadId,
        last_run: RunId,
        scenes: Vec<SceneState>,
    ) -> Self {
        let drawing = crate::drawing::Drawing::default();
        Self {
            retry_after: drawing.tuning.first_retry,
            drawing,
            drawing_held: Vec::new(),
            drawing_reply: None,
            screen_marks: crate::drawing::SCREEN_MARKS,
            tuning: crate::config::tuning::RunTuning::default(),
            main_thread,
            last_thread,
            last_run,
            current: owner::Owner::new(),
            ending: Vec::new(),
            scenes,
            clearing: Vec::new(),
            keeping: Vec::new(),
            session_start: RunId(last_run.0 + 1),
            retry_armed: None,
            ready_armed: false,
            deleting: Vec::new(),
            clearing_main: None,
            erasing: None,
            fenced: Vec::new(),
            crossed: Vec::new(),
            model_choices: model_choice::ModelChoices::default(),
            turns_read: 0,
            refused_delete: false,
            attempts: 0,
            leases: Vec::new(),
            sends: 0,
            transport_failed: false,
            availability: crate::connections::facts::PerKind::new(|kind| match kind {
                ConnectionKind::ChatGpt => {
                    Availability::Unavailable(availability::sign_in_needed())
                }
                ConnectionKind::AnthropicKey
                | ConnectionKind::ClaudeCode
                | ConnectionKind::LocalChat => {
                    Availability::Unavailable(availability::model_unavailable())
                }
            }),
            chatgpt_fenced: false,
            local_arrival: None,
            unread: crate::connections::facts::PerKind::default(),
            pictures: availability::PictureRoutes::SHIPPED,
            images_owed: crate::connections::facts::PerKind::default(),
            job: None,
            account: None,
            signed_out: None,
            output: None,
            withdrawn: None,
            spoken: None,
            narration: None,
            preview: preview::Preview::default(),
            task_app: None,
        }
    }

    /// A coordinator the dev fixture answers for, as most tests need.
    #[cfg(any(test, all(debug_assertions, feature = "test-support")))]
    pub fn ready_for_tests(
        main_thread: ThreadId,
        last_thread: ThreadId,
        last_run: RunId,
        scenes: Vec<SceneState>,
    ) -> Self {
        let mut core = Self::new(main_thread, last_thread, last_run, scenes);
        core.availability[ConnectionKind::ChatGpt] = Availability::Ready(Ready::fixture());
        core
    }

    /// How many owner changes happened, so a watcher can notice one.
    /// Whether a repeat is waiting for the store, so no hold may start.
    pub(crate) fn owner_admitting(&self) -> bool {
        self.current.repeat().is_some()
    }

    /// How many owner changes happened, so a watcher can notice one.
    pub(crate) const fn owner_generation(&self) -> u64 {
        self.current.generation()
    }

    /// The run in flight, if any.
    pub fn current_run(&self) -> Option<RunId> {
        self.current.live().map(|run| run.id)
    }

    /// The admitted task; Kumo isn't a task and an ending run no longer owns the slot.
    pub(crate) fn working_task(&self) -> Option<WorkingTask> {
        let run = self
            .current
            .live()
            .filter(|run| run.thread != self.main_thread)?;
        Some(WorkingTask {
            thread: run.thread,
            run: run.id,
        })
    }

    pub(crate) fn replacement_for(&self, target: Option<ThreadId>) -> Option<WorkingTask> {
        self.working_task()
            .filter(|working| Some(working.thread) != target)
    }

    /// The kind `run` answers on, once its first build was admitted.
    pub(crate) fn route_kind(&self, run: RunId) -> Option<ConnectionKind> {
        self.ending
            .iter()
            .chain(self.current.owned())
            .find(|held| held.id == run)?
            .route
            .map(|route| route.kind)
    }

    /// How many ended runs still wait on the store.
    pub fn ending_runs(&self) -> usize {
        self.ending.len()
    }

    /// The app's name that came with the typed turn taken next, and the turn it's for. A turn that
    /// came with none clears an earlier one's.
    pub(crate) fn name_app(&mut self, app: Option<(u32, AppName)>) {
        self.task_app = app;
    }

    /// Acts on one input, once a bound Claude Code launch that lost its authority is revoked, so
    /// the input can't start more of its work.
    ///
    /// # Errors
    /// [`Stale`] when the input names a run that isn't current or answers nothing that is
    /// pending; nothing changed.
    ///
    /// # Panics
    /// Only if a run in the ending list has no ending record, which `end` never allows.
    pub fn handle(&mut self, input: Input) -> Result<Vec<Effect>, Stale> {
        self.fence_hold_input(&input);
        let mut fenced = Vec::new();
        self.fence_mcp(&mut fenced);
        let routed = self.route(input);
        if fenced.is_empty() {
            return routed;
        }
        fenced.extend(routed.unwrap_or_default());
        Ok(fenced)
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one exhaustive input router; handlers live in dedicated modules"
    )]
    fn route(&mut self, input: Input) -> Result<Vec<Effect>, Stale> {
        let mut effects = Vec::new();
        match input {
            Input::HoldPrepared { .. }
            | Input::TypedScreen(_)
            | Input::Attached(_)
            | Input::TypedPrepared { .. }
            | Input::IssueWritten { .. }
            | Input::ClearMainChat { .. }
            | Input::EraseProfile { .. }
            | Input::EraseChecked { .. }
            | Input::MainChatPurged { .. }
            | Input::MainChatUnsupported { .. } => return Err(Stale),
            Input::TaskAttentionRead {
                session,
                task,
                completed,
            } => {
                if session != self.model_session() {
                    return Err(Stale);
                }
                effects.push(Effect::Control(ControlToShell::TaskAttention {
                    task,
                    completed,
                }));
            }
            Input::TaskCountsRead { session, counts } => {
                if session != self.model_session() {
                    return Err(Stale);
                }
                effects.push(Effect::Control(ControlToShell::TaskCounts(counts)));
            }
            Input::TaskDoneAcknowledged { session } => {
                if session != self.model_session() {
                    return Err(Stale);
                }
                effects.push(Effect::Control(ControlToShell::ThreadsChanged));
            }
            Input::StopScenes { run, .. } if run < self.session_start || run > self.last_run => {
                return Err(Stale);
            }
            Input::StopScenes { run, cuts } => self.stop_drawings(run, cuts, &mut effects)?,
            Input::Drawing(input) => self.drawing_input(input, &mut effects)?,
            Input::DrawingWritten { serial, reply } => {
                self.drawing_written(serial, reply, &mut effects)?;
            }
            Input::ReadPage { key, page } => {
                let working = match &page {
                    PageOf::Tasks { .. } => self.working_task(),
                    _ => None,
                };
                let op = StoreOp::ReadPage { key, page, working };
                return Ok(vec![Effect::Store(op)]);
            }
            Input::PageRead { key, reply } => return Ok(vec![Effect::Page { key, reply }]),
            Input::ReadScenePreview { key, thread, scene } => {
                let effect = if self.refuses_history(thread) {
                    Effect::ScenePreview {
                        key,
                        chunks: Err(()),
                    }
                } else {
                    Effect::Store(StoreOp::ReadScenePreview { key, thread, scene })
                };
                return Ok(vec![effect]);
            }
            Input::ScenePreviewRead {
                key,
                thread,
                chunks,
            } => {
                let chunks = chunks.and_then(|chunks| {
                    if self.refuses_history(thread) {
                        Err(())
                    } else {
                        Ok(chunks)
                    }
                });
                return Ok(vec![Effect::ScenePreview { key, chunks }]);
            }
            Input::ReadCards { cards } => {
                return Ok(vec![Effect::Store(StoreOp::ReadCards { cards })]);
            }
            Input::CardsRead { cards, reply } => return Ok(vec![Effect::Cards { cards, reply }]),
            Input::Turn { turn, thread, text } => {
                self.typed(turn, thread, None, (text, Audience::Any), &mut effects);
            }
            Input::ScreenTurn {
                turn,
                thread,
                reason,
            } => {
                use kumochi_protocol::message::{CaptureFailure, ErrorKey};
                // The system's refusal is the capture's own end; any other turn was cancelled.
                let owed = Some(match reason {
                    Some(ErrorKey::ScreenNotPermitted) => CaptureFailure::NotPermitted,
                    _ => CaptureFailure::Cancelled,
                });
                self.screen_turn(turn, thread, owed, reason, &mut effects);
            }
            Input::TypedRefused {
                turn,
                thread,
                reason,
            } => {
                self.screen_turn(turn, thread, None, reason, &mut effects);
            }
            Input::TypedPicture(picture) => self.typed_picture(*picture, &mut effects),
            Input::ReplaceTask {
                turn,
                target,
                working,
                text,
            } => self.typed(
                turn,
                target,
                Some(working),
                (text, Audience::Any),
                &mut effects,
            ),
            Input::LocalTurn {
                turn,
                thread,
                working,
                sent_on,
                text,
            } => {
                let audience = sent_on.map_or(Audience::Local, Audience::SentOn);
                self.typed(turn, thread, working, (text, audience), &mut effects);
            }
            Input::Repeat {
                turn,
                thread,
                event,
                how,
                working,
                sent_on,
            } => self.repeated(turn, thread, (event, how), working, sent_on, &mut effects),
            Input::Ask {
                turn,
                scene,
                element,
            } => self.asked(turn, scene, element, &mut effects),
            Input::Stop { run, .. } if run < self.session_start => return Err(Stale),
            Input::Stop { run, revealed } if self.current_run() != Some(run) => {
                self.late_stop(run, revealed, &mut effects)?;
            }
            Input::Stop { run, mut revealed } => {
                let mut current = self.take(run)?;
                speech::revoke(
                    &mut current,
                    crate::voice::reply::Revoker::Shell,
                    &mut effects,
                );
                revealed.retain(|&index| index < current.acked);
                revealed.sort_unstable();
                revealed.dedup();
                let stopped = RunEnd::Interrupted(Interruption::Stop);
                self.end(
                    current,
                    stopped,
                    Some(revealed),
                    Notify::Shell,
                    &mut effects,
                );
            }
            Input::StopSpeech { run } => {
                let current = self.current(run)?;
                speech::revoke(current, crate::voice::reply::Revoker::Shell, &mut effects);
            }
            Input::Engine { key, event } => self.engine(key, event, &mut effects)?,
            Input::ContextBuilt(built) => self.context_built(built, &mut effects)?,
            Input::LocalSized { key, served } => self.local_sized(key, served, &mut effects)?,
            Input::SendReady { key, hold } => {
                self.request_send(key, hold, &mut effects);
            }
            Input::ScreenGrantStored { lease, result } => {
                self.screen_grant_stored(lease, result, &mut effects)?;
            }
            Input::ScreenRepaired { thread } => {
                if !self.deleting_thread(thread) {
                    effects.push(Effect::Data(DataToShell::EventsChanged { thread }));
                }
            }
            Input::CompactBuilt(built) => self.compact_built(built, &mut effects)?,
            Input::JobBuilt(built) => self.job_built(built, &mut effects)?,
            Input::JobDone { key, output } => self.job_done(key, output, &mut effects)?,
            Input::TitleSet { job, applied } => {
                // A committed title is news to the shell, whoever wrote it.
                if applied {
                    effects.push(Effect::Control(ControlToShell::ThreadsChanged));
                }
                self.job_written(job, &mut effects);
            }
            Input::ModelSet {
                session,
                request,
                thread,
                result,
            } => self.model_set(session, request, thread, result, &mut effects),
            Input::LineNoted { thread } | Input::TaskSet { thread } => {
                effects.push(Effect::Data(DataToShell::EventsChanged { thread }));
            }
            Input::ReadModel { request, thread } => self.read_model(request, thread, &mut effects),
            Input::ModelRead { read, result } => self.model_read(&read, result, &mut effects),
            Input::ModelReadsDue => self.model_reads_due(),
            Input::SummaryStored {
                owner: SendKey::Job(key),
                ..
            } => self.job_written(Some(key), &mut effects),
            Input::SummaryStored {
                owner: SendKey::Build(key),
                ..
            } => self.inline_written(key, &mut effects)?,
            Input::SignedIn { generation } => self.signed_in(generation, &mut effects)?,
            Input::SignedOut { generation } => self.signed_out(generation, &mut effects)?,
            Input::SendWrote { lease } => self.send_wrote(lease, &mut effects)?,
            Input::SendSettled { lease } => self.send_settled(lease, false, &mut effects)?,
            Input::SendUnsent { lease } => self.send_settled(lease, true, &mut effects)?,
            Input::SendDeadline { lease } => self.send_deadline(lease, &mut effects)?,
            Input::TurnStored { run } => self.turn_stored(run, &mut effects)?,
            Input::StepStored {
                run,
                index,
                step,
                scene,
            } => {
                self.step_stored(run, index, step, scene, &mut effects)?;
            }
            Input::RoundStored { run, round } => self.round_stored(run, round, &mut effects)?,
            Input::RunStored { run } => self.run_stored(run, &mut effects)?,
            Input::StoreFailed { run } => self.store_failed(run, None, &mut effects)?,
            Input::TurnRefused { run, reason } => {
                if let Ok(current) = self.current(run) {
                    current.error = Some(reason.clone());
                }
                self.store_failed(run, Some(reason), &mut effects)?;
            }
            Input::FellBack {
                thread,
                run,
                stored: true,
            } => self.fell_back(thread, run, &mut effects)?,
            Input::FellBack {
                run, stored: false, ..
            } => self.not_moved(run, &mut effects)?,
            Input::ShellLost => {
                self.drawing_input(crate::drawing::Input::RedrawDisconnected, &mut effects)?;
                self.preview_lost(&mut effects);
                self.begin_model_session();
                for (_, _, end) in &mut self.drawing_held {
                    *end = None;
                }
                for run in &mut self.ending {
                    if let Some(ending) = &mut run.ending {
                        ending.notify = Notify::Nobody;
                    }
                }
                let taken: Vec<_> = self.current.take_all().collect();
                for current in taken {
                    let lost = RunEnd::Interrupted(Interruption::ShellLost);
                    self.end(current, lost, None, Notify::Nobody, &mut effects);
                }
                self.output = None;
                if let Some((_, repeat)) = self.current.take_repeat() {
                    if repeat.begin.is_some() {
                        // Never written: no row to answer.
                        effects.push(Effect::Control(ControlToShell::TurnRefused {
                            turn: repeat.turn,
                            thread: Some(repeat.thread),
                            reason: None,
                        }));
                    } else {
                        // Its begin may be in the store, so the turn keeps an ending to
                        // answer, counted by the quit drain.
                        let mut run = self.begun(Begun {
                            run: repeat.run,
                            thread: repeat.thread,
                            begin: None,
                            sent_on: repeat.sent_on,
                            default: repeat.default,
                            arrived: self.arrived_now(),
                            control: ReadControl::new(Instant::now() + self.tuning.wall_clock),
                            hold: None,
                            screen: None,
                            finding: None,
                        });
                        run.turn_stored = repeat.stored;
                        let lost = RunEnd::Interrupted(Interruption::ShellLost);
                        self.end(run, lost, None, Notify::Nobody, &mut effects);
                    }
                }
                self.withdrawn = None;
                self.narration = None;
                let runs: Vec<_> = self.ending.iter().map(|run| run.id).collect();
                for run in runs {
                    self.release(run, &mut effects);
                }
            }
            Input::Stalled { run } => {
                let current = self.take(run)?;
                let stalled = RunEnd::Interrupted(Interruption::ViewStalled);
                self.end(current, stalled, None, Notify::Shell, &mut effects);
            }
            Input::Deadline { run } if self.has_preview(run) => {
                self.revoke_preview(run, &mut effects);
            }
            Input::Deadline { run } => {
                // The engine finished within its budget; only its last writes are being stored.
                let current = self.current(run)?;
                if current.finishing && !current.tools.calling() {
                    return Err(Stale);
                }
                if matches!(current.finding, Some(availability::Finding::Waiting { .. })) {
                    let reason = model_unavailable();
                    self.fail_with(run, Failure::Engine, reason, &mut effects)?;
                } else if current.provider_failed() {
                    self.fail(run, Failure::Engine, &mut effects)?;
                } else {
                    let current = self.take(run)?;
                    let over = RunEnd::Failed(Failure::Budget);
                    self.end(current, over, None, Notify::Shell, &mut effects);
                }
            }
            Input::Clear { scenes } => {
                self.clears_from_key_digest(|scene| scenes.contains(&scene));
                self.drawing_clear(scenes.clone(), &mut effects);
                self.clear(&scenes, &mut effects);
            }
            Input::ClearScenes { scenes } => {
                self.clears_from_key_digest(|scene| scenes.contains(&scene));
                let input = crate::drawing::Input::ClearScenes {
                    scenes: scenes.clone(),
                };
                self.drawing_input(input, &mut effects)?;
                self.clear(&scenes, &mut effects);
            }
            Input::ScenesCleared { scenes, ok: true } => self.cleared(&scenes),
            Input::ScenesCleared { scenes, ok: false } => self.clear_failed(&scenes),
            Input::ClearVisible => {
                self.clears_from_key_digest(|_| true);
                self.drawing_input(crate::drawing::Input::ClearVisible, &mut effects)?;
                self.clear_visible(&mut effects);
            }
            Input::SceneKept { scene, ok: true } => self.kept(scene),
            Input::SceneKept { scene, ok: false } => self.keep_failed(scene),
            Input::Retry => self.retry_now(&mut effects),
            Input::ReadyWait => {
                self.ready_armed = false;
                self.drawing_input(crate::drawing::Input::ReadyWait, &mut effects)?;
            }
            Input::LocalSlow => self.local_slow(&mut effects),
            input @ (Input::Delete { .. } | Input::Deleted { .. }) => {
                self.deletion(&input, &mut effects)?;
                self.drawing_sources_changed(&mut effects);
            }
            Input::MainChatStored { key, outcome } => {
                self.main_chat_stored(key, outcome, &mut effects)?;
                self.drawing_sources_changed(&mut effects);
            }
            Input::ThreadOp(op) => self.thread_op(op, &mut effects),
            Input::Engines(kind, now) => self.available(kind, now, &mut effects),
            Input::KeyRefused(refused) => self.key_refused(refused, &mut effects),
            Input::ReadFinished(done) => self.read_finished(done, &mut effects)?,
            Input::CallCommitted { key, outcome, then } => match outcome {
                crate::dispatch::Committed::Done => {
                    // The task exists whether or not its run is still current.
                    let refresh = matches!(
                        then,
                        Some(
                            crate::dispatch::Then::Created { .. }
                                | crate::dispatch::Then::IssueDrafted(_)
                        )
                    );
                    if refresh {
                        effects.push(Effect::Control(ControlToShell::ThreadsChanged));
                    }
                    // A run still going has its page read again as it ends; read sooner, the card
                    // would stand above live text that came before it.
                    if let Some(crate::dispatch::Then::IssueDrafted(thread)) = then
                        && self.current(key.run).is_err()
                    {
                        effects.push(Effect::Data(DataToShell::EventsChanged { thread }));
                    }
                    match self.call_committed(&key, then, &mut effects) {
                        Err(Stale) if refresh => {}
                        settled => settled?,
                    }
                }
                crate::dispatch::Committed::Refused(error) => {
                    self.call_refused(&key, error, &mut effects)?;
                }
                crate::dispatch::Committed::Failed => self.call_failed(&key, &mut effects)?,
            },
            Input::ShowScreenOff => {
                if let Some(carried) = self
                    .current
                    .live_mut()
                    .and_then(|run| run.key_digest.as_mut())
                {
                    carried.revoked = true;
                }
                for (id, recipient) in self
                    .ending
                    .iter()
                    .chain(self.current.owned())
                    .filter_map(|run| Some((run.id, run.picture_recipient.clone()?)))
                    .collect::<Vec<_>>()
                {
                    self.drawing.author(id, Some(&recipient));
                }
                self.drawing.revoke_private();
                self.pictures_off(&mut effects);
                if self.screen_marks == crate::drawing::ScreenMarks::On {
                    self.drawing_input(crate::drawing::Input::ScreenOff, &mut effects)?;
                }
            }
            input @ (Input::AudioOutput { .. }
            | Input::AudioOutputUnavailable { .. }
            | Input::VoiceRemoved { .. }
            | Input::SpokenReplies { .. }
            | Input::Tts { .. }
            | Input::SpeechProgress { .. }
            | Input::SegmentPlayed { .. }
            | Input::SpeechRetired(_)
            | Input::SpeechDecision(..)
            | Input::SpeechStopped { .. }
            | Input::DrainTimeout { .. }
            | Input::QuietTimeout { .. }) => self.speech_input(input, &mut effects)?,
        }
        self.drawing_settle(&mut effects);
        self.begin_turns(&mut effects);
        // A later handler may have removed the last unwritten ending without settling it
        // (a deleted thread, a failed write), so promotion is re-checked, not only told.
        self.promote_repeat(&mut effects);
        self.release_model_reads(&mut effects);
        self.retry_with(&mut effects);
        self.arm_retry(&mut effects);
        Ok(effects)
    }

    /// A run's turn is stored: its first round's context is built, unless it already ended.
    fn turn_stored(&mut self, run: RunId, effects: &mut Vec<Effect>) -> Result<(), Stale> {
        if self
            .current
            .repeat()
            .is_some_and(|repeat| repeat.run == run)
        {
            let repeat = self.current.repeat_mut().expect("checked above");
            if repeat.begin.is_some() || repeat.stored {
                return Err(Stale);
            }
            repeat.stored = true;
            self.admit_stored_repeat(effects);
            return Ok(());
        }
        let found = self.find(run)?;
        if found.begin.is_some() || found.turn_stored {
            return Err(Stale);
        }
        found.turn_stored = true;
        if let Some(hold) = &found.hold {
            effects.push(Effect::HoldStored(hold.key));
        } else if found.told() {
            effects.push(Effect::Control(ControlToShell::TurnKept {
                run,
                kept: true,
            }));
        }
        if found.ending.is_some() {
            self.settle(run, effects);
            return Ok(());
        }
        self.build(run, 1, effects);
        Ok(())
    }

    /// The store accepted a repeat's begin: stop the run it replaces, then start the repeat
    /// once that outcome is queued.
    fn admit_stored_repeat(&mut self, effects: &mut Vec<Effect>) {
        if self.current.repeat().is_some_and(|repeat| repeat.doomed) {
            self.promote_repeat(effects);
            return;
        }
        if let Some(live) = self.detach() {
            let end = RunEnd::Interrupted(Interruption::Replaced);
            self.end(live, end, None, Notify::Shell, effects);
        }
        self.promote_repeat(effects);
    }

    /// Starts a stored repeat once nothing it replaces is unwritten, or answers a doomed one.
    fn promote_repeat(&mut self, effects: &mut Vec<Effect>) {
        let Some(repeat) = self.current.repeat() else {
            return;
        };
        if !repeat.stored {
            return;
        }
        if repeat.doomed {
            let Some((live, repeat)) = self.current.take_repeat() else {
                return;
            };
            if let Some(live) = live {
                self.current.set(owner::Current::Live(live));
            }
            effects.push(Effect::Control(ControlToShell::TurnRefused {
                turn: repeat.turn,
                thread: Some(repeat.thread),
                reason: None,
            }));
            if repeat.begin.is_none() {
                // Its begin may be in the store, and a delete that fails leaves its row:
                // settle it durably, as its thread's hidden answer would.
                let deleted = RunEnd::Interrupted(Interruption::Deleted);
                self.repeat_ending(&repeat, deleted, effects);
            }
            return;
        }
        if self.current.live().is_some()
            || self
                .ending
                .iter()
                .any(|ended| ended.ending.as_ref().is_some_and(|ending| !ending.written))
        {
            return;
        }
        let Some((_, repeat)) = self.current.take_repeat() else {
            return;
        };
        let cancelled_summary = self.cancel_job(effects);
        let origin = kumochi_protocol::message::RunOrigin::Typed { turn: repeat.turn };
        let control = ReadControl::new(Instant::now() + self.tuning.wall_clock);
        let finding =
            (*self.claude_code() == Availability::Finding).then_some(availability::Finding::Due);
        let mut arrived = self.arrived_now();
        // The store bound the thread to the tag the begin carried, so the run reads that one.
        arrived.set_local(repeat.local.clone(), repeat.local_ready);
        let mut run = self.begun(Begun {
            run: repeat.run,
            thread: repeat.thread,
            begin: None,
            sent_on: repeat.sent_on,
            default: repeat.default,
            arrived,
            control,
            hold: None,
            screen: None,
            finding,
        });
        run.cancelled_summary = cancelled_summary == Some(run.thread);
        self.current.set(owner::Current::Live(run));
        self.named(repeat.run, repeat.thread, origin, effects);
        self.build(repeat.run, 1, effects);
    }

    /// Keeps a store-only ending for a repeat whose begin was sent, without building or naming
    /// its run: its turn is answered and its row gets the outcome, even when nothing else will
    /// reach it. Never runs the live drawing teardown, which a never-built run has no share of.
    fn repeat_ending(
        &mut self,
        repeat: &owner::Repeat,
        outcome: RunEnd,
        effects: &mut Vec<Effect>,
    ) {
        let mut arrived = self.arrived_now();
        arrived.set_local(repeat.local.clone(), repeat.local_ready);
        let mut run = self.begun(Begun {
            run: repeat.run,
            thread: repeat.thread,
            begin: None,
            sent_on: repeat.sent_on.clone(),
            default: repeat.default.clone(),
            arrived,
            control: ReadControl::new(Instant::now() + self.tuning.wall_clock),
            hold: None,
            screen: None,
            finding: None,
        });
        run.turn_stored = repeat.stored;
        run.ending = Some(Ending {
            outcome,
            revealed: None,
            notify: Notify::Nobody,
            failed: false,
            written: false,
            clear: None,
            trimmed: false,
            deferred_data: false,
            quieting: false,
            stored: false,
            drew_nothing: false,
            unnamed: true,
            stopped_in: None,
        });
        let id = run.id;
        self.ending.push(run);
        self.settle(id, effects);
    }

    /// A run's outcome is stored: it leaves the ending list, and the shell hears Done, unless its
    /// revoked speech isn't quiet yet.
    fn run_stored(&mut self, run: RunId, effects: &mut Vec<Effect>) -> Result<(), Stale> {
        let at = self.ending_at(run)?;
        let ending = self.ending[at]
            .ending
            .as_mut()
            .expect("an ending run has an Ending");
        if !ending.written || ending.stored {
            return Err(Stale);
        }
        ending.stored = true;
        self.release(run, effects);
        Ok(())
    }

    /// Lets a stored run go once the shell is quiet or gone, and tells the shell how it ended.
    fn release(&mut self, run: RunId, effects: &mut Vec<Effect>) {
        let Ok(at) = self.ending_at(run) else {
            return;
        };
        let ended = &self.ending[at];
        let ending = ended.ending.as_ref().expect("an ending run has an Ending");
        let quiet = ending.notify == Notify::Nobody
            || ended
                .reply
                .as_ref()
                .is_none_or(crate::voice::reply::Reply::is_final);
        if !ending.stored || !quiet {
            return;
        }
        let done = self.ending.swap_remove(at);
        let ending = done.ending.as_ref().expect("an ending run has an Ending");
        // shortcut: a run whose store write failed keeps no heard point, since its stored text
        // may lack what was heard; track the committed text prefix if that point is ever wanted.
        if !ending.failed
            && !done.progress.withdrawn_reply
            && let Some(heard) = done
                .reply
                .as_ref()
                .and_then(crate::voice::reply::Reply::heard)
        {
            effects.push(Effect::Store(StoreOp::Heard {
                run: done.id,
                heard,
            }));
        }
        if ending.quieting && ending.notify == Notify::Shell {
            let phase = if ending.failed {
                Phase::Failed
            } else {
                terminal(ending.outcome)
            };
            self.told(&done, phase, effects);
        }
        if let Some(Ending {
            outcome: RunEnd::Done,
            failed: false,
            ..
        }) = done.ending
        {
            self.after_run(done.thread, done.id, done.route, effects);
        }
        if let Some(Ending {
            outcome: RunEnd::Done,
            notify: Notify::Shell,
            failed: false,
            drew_nothing,
            ..
        }) = done.ending
        {
            if drew_nothing {
                effects.push(Effect::Control(ControlToShell::DrawingNotReturned {
                    thread: done.thread,
                    run: done.id,
                }));
            }
            self.told(&done, Phase::Done, effects);
        }
    }

    fn turn(
        &mut self,
        turn: u32,
        thread: Option<ThreadId>,
        (words, audience): (Words, Audience),
        effects: &mut Vec<Effect>,
    ) -> RunId {
        self.start_turn(
            kumochi_protocol::message::RunOrigin::Typed { turn },
            thread,
            words,
            Start {
                audience,
                ..Start::default()
            },
            effects,
        )
    }

    /// The thread a turn goes in. A new one comes with its title and the app named for this turn,
    /// which a hold brings as `held_app`.
    fn place(
        &mut self,
        thread: Option<ThreadId>,
        words: &Words,
        origin: RunOrigin,
        held_app: Option<AppName>,
    ) -> (ThreadId, Option<Content>, Option<AppName>) {
        if let Some(thread) = thread {
            return (thread, None, None);
        }
        self.last_thread = ThreadId(self.last_thread.0 + 1);
        let (Words::Typed(text) | Words::Composed(text)) = words else {
            return (self.last_thread, None, None);
        };
        let app = self
            .task_app
            .take_if(|(turn, _)| origin == RunOrigin::Typed { turn: *turn })
            .map(|(_, app)| app)
            .or(held_app);
        (self.last_thread, Some(title(text).into()), app)
    }

    fn start_turn(
        &mut self,
        origin: kumochi_protocol::message::RunOrigin,
        thread: Option<ThreadId>,
        words: Words,
        start: Start,
        effects: &mut Vec<Effect>,
    ) -> RunId {
        let Start {
            mut hold,
            screen,
            typed,
            choice,
            audience,
        } = start;
        debug_assert!(
            self.current.repeat().is_none(),
            "a start while a repeat is admitting loses its answer"
        );
        let cancelled_summary = self.cancel_job(effects);
        let replaced = self.detach().map(|current| {
            let replaced = WorkingTask {
                thread: current.thread,
                run: current.id,
            };
            let end = RunEnd::Interrupted(Interruption::Replaced);
            self.end(current, end, None, Notify::Shell, effects);
            replaced
        });
        self.last_run = RunId(self.last_run.0 + 1);
        let run = self.last_run;
        let held_app = hold.as_mut().and_then(|hold| hold.app.take());
        let (thread, title, app) = self.place(thread, &words, origin, held_app);
        if let Some(hold) = &mut hold {
            hold.defaults.origin = admission::origin(thread, self.main_thread);
        }
        let mut control = ReadControl::new(Instant::now() + self.tuning.wall_clock);
        if let Some(hold) = &hold {
            control = control.observe(std::sync::Arc::clone(&hold.cancel));
        }
        let arrived = hold
            .as_ref()
            .map(|hold| hold.arrived.clone())
            .or(typed.clone().map(|(arrived, _)| arrived))
            .unwrap_or_else(|| self.arrived_now());
        let local = self.local_for(&arrived);
        let local_screen = |tag| {
            screen.as_ref().is_some_and(|screen| {
                screen.route
                    == (crate::context::Route {
                        kind: ConnectionKind::LocalChat,
                        tag,
                    })
                    && self.pictured(screen.route, screen.model.as_ref())
            })
        };
        let written = matches!(words, Words::Typed(_));
        let begin = match words {
            Words::Typed(text) | Words::Composed(text) => StoreOp::BeginTurn {
                thread,
                title,
                app,
                run,
                text,
                written,
                screen: screen.as_ref().map(|screen| screen.screen.held()),
                local_default: DefaultIntent::Unknown,
                audience,
                local: local.map(|local| LocalArrival {
                    screen: local_screen(ConnectionTag(local.tag)),
                    ..local
                }),
                replaced,
                generation: typed.and_then(|(_, generation)| generation),
            },
            Words::Repeat(event, how) => StoreOp::BeginRepeat {
                thread,
                run,
                repeats: (event, how),
                local_default: DefaultIntent::Unknown,
                audience,
                local,
                replaced,
            },
        };
        let finding = (hold.is_none() && *self.claude_code() == Availability::Finding)
            .then_some(availability::Finding::Due);
        let mut started = self.begun(Begun {
            run,
            thread,
            sent_on: begin.sent_on(),
            begin: Some(begin),
            default: choice.map(DefaultIntent::from),
            arrived,
            control,
            hold,
            screen,
            finding,
        });
        started.cancelled_summary = cancelled_summary == Some(thread);
        self.current.set(owner::Current::Live(started));
        self.begin_turns(effects);
        self.named(run, thread, origin, effects);
        run
    }

    /// Names a run to the shell and arms its deadline.
    fn named(
        &mut self,
        run: RunId,
        thread: ThreadId,
        origin: kumochi_protocol::message::RunOrigin,
        effects: &mut Vec<Effect>,
    ) {
        effects.push(Effect::Control(ControlToShell::RunState {
            run,
            thread,
            phase: Phase::Thinking,
            error: None,
            origin: Some(origin),
        }));
        effects.push(Effect::ArmDeadline {
            run,
            after: self.tuning.wall_clock,
        });
    }

    /// A run's state at its start: `begin` is its turn's write, absent once the store has it.
    fn begun(&mut self, state: Begun) -> Run {
        let Begun {
            run,
            thread,
            begin,
            sent_on,
            default,
            arrived,
            control,
            hold,
            screen,
            finding,
        } = state;
        Run {
            control: crate::recall::control::CancelOnDrop(control),
            id: run,
            thread,
            cancelled_summary: false,
            turn_stored: begin.is_none(),
            begin,
            default,
            answering: false,
            unstored: ReplyText::default(),
            gate: gate::ReplyGate::default(),
            progress: TurnProgress::default(),
            steps: 0,
            acked: 0,
            scene: None,
            evict: None,
            waiting: VecDeque::new(),
            held: VecDeque::new(),
            snapshot: hold.as_ref().map(|hold| hold.defaults.clone()),
            effective_effort: None,
            hold,
            pictured: screen
                .as_ref()
                .is_some_and(|screen| screen.screen.is_picture()),
            screen_lost: None,
            grant_closed: None,
            screen,
            build: None,
            arrived,
            route: None,
            sent_on,
            sent: Vec::new(),
            key_granted: false,
            chatgpt_granted: false,
            picture_recipient: None,
            key_digest: None,
            finding,
            loading: false,
            local_wait: availability::LocalWait::default(),
            fallback: None,
            compacted: None,
            draw: None,
            draw_calls: Vec::new(),
            draw_failed: false,
            refused_draws: 0,
            provider_calls: Vec::new(),
            error: None,
            finish: None,
            ledger: crate::dispatch::Ledger::default(),
            activity: activity::Activity::default(),
            mcp: None,
            mcp_authority: None,
            answered: Vec::new(),
            tools: tools::Loop::default(),
            finishing: false,
            ending: None,
            reply: self
                .output
                .zip(self.spoken)
                .filter(|_| !self.preview_busy())
                .map(|((rate, generation, mode), language)| {
                    crate::voice::reply::Reply::new(run, language, rate, generation, mode)
                }),
        }
    }

    /// Whether a turn just started and needs the default it was sent under.
    pub(crate) fn wants_default(&self) -> bool {
        self.ending
            .iter()
            .chain(self.current.owned())
            .any(|run| run.default.is_none())
            || self
                .current
                .repeat()
                .is_some_and(|repeat| repeat.default.is_none())
    }

    /// Gives the turns just started the default they were sent under, `now`. Called as each
    /// input's effects are applied, before anything can change it.
    pub(crate) fn sent_under(&mut self, now: &DefaultIntent) {
        let runs = self.ending.iter_mut().chain(self.current.owned_mut());
        for default in runs.map(|run| &mut run.default) {
            default.get_or_insert_with(|| now.clone());
        }
        if let Some(repeat) = self.current.repeat_mut() {
            repeat.default.get_or_insert_with(|| now.clone());
        }
    }

    /// The default `run`'s turn was sent under.
    pub(crate) fn default_of(&self, run: RunId) -> Option<&DefaultIntent> {
        let mut runs = self.ending.iter().chain(self.current.owned());
        match runs.find(|held| held.id == run) {
            Some(held) => held.default.as_ref(),
            None => self
                .current
                .repeat()
                .filter(|repeat| repeat.run == run)
                .and_then(|repeat| repeat.default.as_ref()),
        }
    }

    /// Whether a change of `thread`'s model, asked for when `newest` was the newest run, waits: for a
    /// turn held back from the store, or for one whose first build hasn't read its model yet, the one
    /// its turn was stored for. That one is waited for when the user sent it on to a cloud model by
    /// name, or when a local server was saved as it arrived, since the change may then cross between
    /// the two. Later builds keep what was read. A turn newer than the change never holds it back.
    fn turn_waits(&self, thread: ThreadId, newest: RunId) -> bool {
        (self.current.live()).is_some_and(|run| {
            run.thread == thread
                && run.id <= newest
                && run.snapshot.is_none()
                && (run.sent_on.is_some() || run.arrived.local().is_some())
        }) || self
            .ending
            .iter()
            .chain(self.current.owned())
            .any(|run| run.thread == thread && run.id <= newest && run.begin.is_some())
            || self.current.repeat().is_some_and(|repeat| {
                repeat.thread == thread
                    && repeat.run <= newest
                    && (repeat.begin.is_some()
                        || repeat.sent_on.is_some()
                        || repeat.local.is_some())
            })
    }

    /// Queues held turns whose older runs all have their outcomes queued, so the store keeps a
    /// thread's events in run order and a replacement's engine starts only after its predecessor
    /// is stored. A turn goes after every change of its thread's model asked for before it.
    fn begin_turns(&mut self, effects: &mut Vec<Effect>) {
        self.release_model_sets(effects);
        let oldest_unwritten = self
            .ending
            .iter()
            .filter(|ended| ended.ending.as_ref().is_some_and(|ending| !ending.written))
            .map(|ended| ended.id)
            .min();
        for run in self.ending.iter_mut().chain(self.current.owned_mut()) {
            if oldest_unwritten.is_none_or(|oldest| run.id <= oldest)
                && let Some(begin) = run.begin.take()
            {
                effects.push(Effect::Store(begin));
            }
        }
        if let Some(repeat) = self.current.repeat_mut()
            && oldest_unwritten.is_none_or(|oldest| repeat.run <= oldest)
            && let Some(begin) = repeat.begin.take()
        {
            effects.push(Effect::Store(begin));
        }
    }

    /// The oldest unanswered operation of `run` failed: the turn, a step, or the outcome.
    /// A run whose turn or write wasn't stored fails; `reason`, when the store refused the turn,
    /// goes with the failure an already ending run is told, so a stopped run's shell learns it too.
    /// The shell is told first when it was the turn itself that wasn't kept.
    fn store_failed(
        &mut self,
        run: RunId,
        reason: Option<UserError>,
        effects: &mut Vec<Effect>,
    ) -> Result<(), Stale> {
        if self
            .current
            .repeat()
            .is_some_and(|repeat| repeat.run == run)
        {
            let (live, repeat) = self.current.take_repeat().expect("checked above");
            if let Some(live) = live {
                self.current.set(owner::Current::Live(live));
            }
            effects.push(Effect::Control(ControlToShell::TurnRefused {
                turn: repeat.turn,
                thread: Some(repeat.thread),
                reason,
            }));
            return Ok(());
        }
        let found = self.find(run)?;
        if found.begin.is_some() {
            return Err(Stale);
        }
        // A run may have failed, and said so, before its turn's write did: the word and a failure go
        // together, so it fails again.
        let again = !found.turn_stored
            && (found.ending.as_ref())
                .is_some_and(|ending| matches!(ending.outcome, RunEnd::Failed(_)));
        if !found.turn_stored && found.told() {
            effects.push(Effect::Control(ControlToShell::TurnKept {
                run,
                kept: false,
            }));
        }
        if let Ok(current) = self.current(run) {
            if !current.outstanding() {
                return Err(Stale);
            }
            let current = self.take(run)?;
            let failed = RunEnd::Failed(Failure::Store);
            self.end(current, failed, None, Notify::Shell, effects);
        }
        let at = self.ending_at(run)?;
        let ended = &mut self.ending[at];
        if ended.ending.as_ref().is_some_and(|ending| ending.stored) {
            return Err(Stale);
        }
        // Every telling of this ending, a quieting one's included, carries the refusal.
        if reason.is_some() {
            ended.error.clone_from(&reason);
        }
        let (id, thread) = (ended.id, ended.thread);
        let ending = ended.ending.as_mut().expect("an ending run has an Ending");
        if !ending.failed && !matches!(ending.outcome, RunEnd::Failed(_)) {
            log_failure(id, Failure::Store, None);
        }
        // A failed outcome was already told; any other ending now turns out failed. A quieting
        // one tells it once it's released.
        let tell_end = ending.notify == Notify::Shell
            && !ending.quieting
            && (again || !ending.failed && !matches!(ending.outcome, RunEnd::Failed(_)));
        if tell_end {
            effects.push(Effect::Control(ControlToShell::RunState {
                run: id,
                thread,
                phase: Phase::Failed,
                error: reason.or_else(|| ended.error.clone()),
                origin: None,
            }));
        }
        if tell_end && ending.outcome == RunEnd::Done {
            self.data_end(id, thread, effects);
        }
        let ended = &mut self.ending[at];
        let ending = ended.ending.as_mut().expect("an ending run has an Ending");
        if !ended.turn_stored || ending.written && ending.failed {
            // The turn never stored, so there's no row, or the failed(store) write failed too;
            // a run left active is marked failed(crash) at the next start. Its scene's clear or
            // kept selection is still owed, so it's retried on its own.
            let kept = ended
                .scene
                .zip(ending.revealed.take().filter(|_| ending.trimmed));
            let clear = ending.clear;
            // shortcut: the store gave up, so a quieting run is told without waiting for quiet.
            let tell = ending.quieting && ending.notify == Notify::Shell;
            let gone = self.ending.swap_remove(at);
            if tell {
                self.told(&gone, Phase::Failed, effects);
            }
            self.owe(clear, kept);
            return Ok(());
        }
        // The oldest pending write failed: the round's, the outcome, or the next step.
        if !ended.tools.write_failed() {
            if ending.written {
                ending.written = false;
            } else {
                ended.acked += 1;
            }
        }
        ending.failed = true;
        self.settle(run, effects);
        Ok(())
    }

    /// Ends a run: the engine is cancelled first, so it produces nothing more, and data it
    /// still held is dropped. Every ending but `Done` tells the shell at once; `Done` waits
    /// until the store has it. The outcome is written once the run's earlier writes are answered.
    /// A failure logs its kind and the line that ended the run, content-free.
    #[track_caller]
    fn end(
        &mut self,
        mut run: Run,
        outcome: RunEnd,
        revealed: Option<Vec<u32>>,
        notify: Notify,
        effects: &mut Vec<Effect>,
    ) {
        let outcome = history_failure::proven_end(&run, outcome);
        if let RunEnd::Failed(failure) = outcome {
            log_failure(run.id, failure, run.finish);
        }
        run.progress.mood = reply_mood::Opening::default();
        run.retain_drawing_reply(&self.drawing);
        if let RunEnd::Failed(failure) = outcome
            && failure != Failure::Store
        {
            run.retain_failed_reply(effects);
        } else {
            run.gate = gate::ReplyGate::default();
        }
        run.control.0.cancel();
        self.close_context_grants(run.id);
        if let Some(lease) = run.progress.screen_grant.take() {
            effects.push(Effect::Rebuild(lease.id.key));
        }
        // No send carrying the hold's picture was granted, or none wrote any of it, so its turn
        // mustn't say it was sent.
        if run.carried().is_some() {
            match &mut run.begin {
                Some(StoreOp::BeginTurn { screen, .. }) => *screen = Some(HeldScreen::Unsent),
                _ => run.progress.unsent_screen = Some(UnsentScreen::Unsent),
            }
        }
        if outcome != RunEnd::Done {
            speech::revoke(&mut run, crate::voice::reply::Revoker::Brain, effects);
        }
        let drew_nothing = outcome == RunEnd::Done && self.drawing.drew_nothing(run.id);
        let loss = match outcome {
            RunEnd::Interrupted(
                Interruption::Stop
                | Interruption::StoppedUnsent
                | Interruption::Replaced
                | Interruption::ReplacedUnsent
                | Interruption::Deleted,
            ) => crate::drawing::Loss::Drop,
            RunEnd::Done
            | RunEnd::Interrupted(Interruption::ShellLost | Interruption::ViewStalled)
            | RunEnd::Failed(_) => crate::drawing::Loss::Tell,
        };
        self.drawing_closed(run.id, loss, effects);
        run.tools.drop_round();
        if run.turn_stored
            && (outcome != RunEnd::Done
                || run.route.is_some_and(|route| {
                    route.kind == kumochi_protocol::message::ConnectionKind::AnthropicKey
                }))
        {
            effects.push(Effect::CancelEngine { run: run.id });
        }
        // Steps waiting for the scene's id were never sent, so no ack is owed for them.
        run.steps = run.sent();
        run.waiting.clear();
        if loss == crate::drawing::Loss::Drop {
            effects.push(Effect::Revoke { run: run.id });
        }
        run.held.clear();
        // Settling needs what the turn carried, never its bytes, and the store may take a while.
        if let Some(screen) = &mut run.screen {
            screen.screen.drop_bytes();
        }
        let quieting = notify == Notify::Shell
            && outcome != RunEnd::Done
            && run.reply.as_ref().is_some_and(|reply| !reply.is_final());
        let deferred_data = notify == Notify::Shell
            && outcome != RunEnd::Done
            && !quieting
            && self.drawing.pending_for(run.id);
        // A run an admitting repeat stopped carries the note its turn's thread shows, written
        // with its outcome however it settles.
        let stopped_in = self.current.repeat().and_then(|repeat| {
            repeat
                .stopped
                .filter(|(_, stopped)| *stopped == run.id)
                .map(|_| repeat.thread)
        });
        if notify == Notify::Shell && outcome != RunEnd::Done && !quieting {
            let phase = terminal(outcome);
            if deferred_data {
                effects.push(run_state(&run, phase));
            } else {
                self.told(&run, phase, effects);
            }
        }
        run.ending = Some(Ending {
            outcome,
            revealed,
            notify,
            failed: outcome == RunEnd::Failed(Failure::Store),
            written: false,
            clear: None,
            trimmed: false,
            deferred_data,
            quieting,
            stored: false,
            drew_nothing,
            unnamed: false,
            stopped_in,
        });
        let id = run.id;
        self.ending.push(run);
        self.revoke_pictures();
        self.settle(id, effects);
    }

    /// Writes an ended run's outcome once nothing earlier of it is pending. A Stop's revealed
    /// set becomes its scene's kept set here, once every step write has settled; a scene left
    /// with nothing kept is cleared in the same transaction.
    fn settle(&mut self, run: RunId, effects: &mut Vec<Effect>) {
        if self.drawing.pending_for(run) {
            return;
        }
        let Some(ended) = self.ending.iter_mut().find(|ended| ended.id == run) else {
            return;
        };
        if ended.outstanding() {
            return;
        }
        let (thread, text, scene) = (ended.thread, ended.unstored.take(), ended.scene);
        let Some(ending) = ended.ending.as_mut().filter(|ending| !ending.written) else {
            return;
        };
        ending.written = true;
        let stopped_in = ending.stopped_in;
        let tell_end = std::mem::take(&mut ending.deferred_data) && ending.notify == Notify::Shell;
        if let (Some(revealed), Some(scene)) = (&ending.revealed, scene)
            && !ending.trimmed
        {
            ending.trimmed = true;
            ending.clear = scenes::keep(&mut self.scenes, scene, revealed);
        }
        let op = StoreOp::EndRun {
            thread,
            run,
            text: text.filter(|_| !ending.failed),
            revealed: ending.revealed.clone(),
            clear: ending.clear,
            end: if ending.failed {
                RunEnd::Failed(Failure::Store)
            } else {
                ending.outcome
            },
            screen: ended.progress.unsent_screen,
        };
        if tell_end {
            self.data_end(run, thread, effects);
        }
        effects.push(Effect::Store(op));
        if let Some(note) = stopped_in {
            effects.push(Effect::Store(StoreOp::NoteTaskStopped {
                thread: note,
                task: thread,
                run,
            }));
        }
        self.promote_repeat(effects);
    }

    /// Tells the shell a run ended: its terminal phase on the control pipe, and the end of its
    /// produced data on the data pipe, after its run-bearing drawing frames.
    fn told(&mut self, run: &Run, phase: Phase, effects: &mut Vec<Effect>) {
        effects.push(run_state(run, phase));
        self.data_end(run.id, run.thread, effects);
    }

    fn current(&mut self, run: RunId) -> Result<&mut Run, Stale> {
        self.current
            .live_mut()
            .filter(|current| current.id == run)
            .ok_or(Stale)
    }

    fn take(&mut self, run: RunId) -> Result<Run, Stale> {
        self.current(run)?;
        self.detach().ok_or(Stale)
    }

    /// Takes the current run, its launch's binding revoked before it leaves, whatever ends it.
    fn detach(&mut self) -> Option<Run> {
        if let Some(current) = self.current.live_mut() {
            current.mcp_authority = None;
        }
        self.current.take_live()
    }

    fn ending_at(&self, run: RunId) -> Result<usize, Stale> {
        self.ending
            .iter()
            .position(|ended| ended.id == run)
            .ok_or(Stale)
    }

    /// The current run or one still ending.
    fn find(&mut self, run: RunId) -> Result<&mut Run, Stale> {
        if self
            .current
            .repeat()
            .is_some_and(|repeat| repeat.run == run)
        {
            // A repeat's run is built at promotion, so nothing of it is here yet.
            return Err(Stale);
        }
        if self.current.live().is_some_and(|current| current.id == run) {
            return self.current(run);
        }
        let at = self.ending_at(run)?;
        Ok(&mut self.ending[at])
    }
}

/// The phase that tells the shell a run ended other than `Done`.
fn terminal(outcome: RunEnd) -> Phase {
    match outcome {
        RunEnd::Interrupted(_) => Phase::Interrupted,
        RunEnd::Done | RunEnd::Failed(_) => Phase::Failed,
    }
}

fn run_state(run: &Run, phase: Phase) -> Effect {
    Effect::Control(ControlToShell::RunState {
        run: run.id,
        thread: run.thread,
        phase,
        error: run.error.clone().filter(|_| phase == Phase::Failed),
        origin: None,
    })
}

/// A new thread's title: the first line of its first turn, cut to [`TITLE_CHARS`].
fn title(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default()
        .chars()
        .take(TITLE_CHARS)
        .collect()
}

/// Logs `run`'s first turn to failure: its kind and the line that chose it, content-free.
#[track_caller]
fn log_failure(run: RunId, failure: Failure, finish: Option<crate::engines::FinishLog>) {
    let at = std::panic::Location::caller();
    let file = source_path(at.file());
    let at = format_args!("{file}:{}:{}", at.line(), at.column());
    if let Some(finish) = finish {
        tracing::warn!(
            run = run.0,
            ?failure,
            finish = %finish,
            at = %at,
            "run failed"
        );
    } else {
        tracing::warn!(run = run.0, ?failure, at = %at, "run failed");
    }
}

/// `file` from the crate's `src` folder on, `/`-separated, so no build's folders or user name
/// reach a log; a path with no `src` keeps only its file name.
fn source_path(file: &str) -> String {
    const SEPARATORS: [char; 2] = ['/', '\\'];
    let src = |at: usize| {
        file[..at]
            .strip_suffix("src")
            .is_some_and(|before| before.is_empty() || before.ends_with(SEPARATORS))
    };
    let start = file
        .rmatch_indices(SEPARATORS)
        .find(|&(at, _)| src(at))
        .or_else(|| file.rmatch_indices(SEPARATORS).next())
        .map_or(0, |(at, _)| at + 1);
    file[start..].replace('\\', "/")
}
