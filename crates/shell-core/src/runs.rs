//! The runs as the shell shows them: which one is moving, which turns Esc has cancelled before
//! their run was named, which runs it has fenced off, and the newest one's answer. Their steps
//! go to the [`Drawing`]. Plain state, so every rule is unit-tested.
//!
//! The fence is checked when a message is applied, not when it's received (architecture v1
//! §3.3), so messages already queued in the shell when Esc fences their run are dropped too.
//! Data for a run no `RunState` has named yet is held, with its credit, until one does, so a run
//! Esc cancelled before it was named never shows anything.

use std::collections::{BTreeMap, VecDeque};
use std::fmt;
use std::time::Instant;

mod choice;
mod claimed;
pub use claimed::Claimed;
mod clear;
mod erase;
pub use choice::{Choice, MODEL_READ_RETRY, MODEL_READ_TIME, MODEL_WRITE_TIME};
pub use clear::ClearChatUpdate;
pub use erase::{EraseStatus, EraseUpdate, Maintenance, Models, NotSent, Notice, Refusal};
mod hold;
mod offer;
pub mod pacing;
mod repeat;
mod reply_mood;
pub mod turn;
use hold::Hold;
pub use hold::{HoldInk, HoldRelease, HoldState, ScreenLine, ScreenNotice, ScreenTarget};
pub use repeat::{Asking, RepeatDecision, RepeatRefusal};

use kumochi_protocol::frame::{HEADER_LEN, Pipe};
use kumochi_protocol::message::{
    Action, AudioSession, Content, ControlToBrain, ControlToShell, DATA_WINDOW, DataToBrain,
    DataToShell, Deleted, ErrorKey, GestureId, Incarnation, MAX_PAGE_BYTES, MAX_PENDING_DELETES,
    MAX_PENDING_TURNS, MAX_VISIBLE_SCENES, ModelChoice, ModelName, Phase, RunId, RunOrigin,
    SavedChoice, SceneDescriptor, SceneId, ScreenChoice, TaskRun, TaskRunOutcome, ThreadId,
    ThreadKind, ThreadRow, UserError, WorkingTask,
};

#[cfg(any(test, feature = "test-support"))]
use crate::drawing::Scene;
use crate::drawing::{Broken, Chunk, Drawing, Effect};
use crate::link::SendDenied;
use crate::speaker::Frontier;
use crate::voice;

/// The most streamed answer text kept until history replaces it, from the end [guess].
const TEXT_KEPT: usize = 4096;

#[derive(Clone, Copy, Default)]
enum AnswerText {
    #[default]
    Tail,
    HistoryPrefix,
}
/// Room in a data frame for a `TextSubmit`'s other fields [guess].
const SUBMIT_OVERHEAD: usize = 64;
/// Room for a pictured `TextSubmit`'s other fields, each at its longest encoding, with the model its
/// words were sent on to.
const PICTURED_OVERHEAD: usize = 143;
/// Room for an attached image's `TextSubmit`'s other fields, each at its longest encoding.
const ATTACHED_OVERHEAD: usize = 87;

/// The room in a data frame a `TextSubmit` choosing `screen` takes besides its text.
fn overhead(screen: &ScreenChoice) -> usize {
    match screen {
        ScreenChoice::None => SUBMIT_OVERHEAD,
        ScreenChoice::Include { .. } | ScreenChoice::Screen(_) | ScreenChoice::ScreenSentOn(..) => {
            PICTURED_OVERHEAD
        }
        ScreenChoice::Attached(_) | ScreenChoice::AttachedSentOn(_) => ATTACHED_OVERHEAD,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RunTail {
    pub run: RunId,
    pub thread: ThreadId,
    pub control_closed: bool,
    pub data_ended: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunDisposition {
    Live,
    Stopped,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Registration {
    #[default]
    Unknown,
    Named(RunDisposition),
    Invalid,
}

impl From<RunDisposition> for Registration {
    fn from(disposition: RunDisposition) -> Self {
        Self::Named(disposition)
    }
}

fn registration_limit() -> usize {
    usize::try_from(DATA_WINDOW).expect("data window fits") / HEADER_LEN
}

struct PendingStop {
    /// `None` until the run's first `RunState`, for a run the presenter showed first.
    thread: Option<ThreadId>,
    control_closed: bool,
    data_ended: bool,
}
/// Failures that may restore a submission before its run starts answering, whether or not the brain
/// kept the turn: a sign-in's, a server on this computer the turn never reached, and an attached
/// image that could no longer go before any send.
const RECONNECT: [ErrorKey; 13] = [
    ErrorKey::SessionEnded,
    ErrorKey::AccountRefused,
    ErrorKey::SignInNeeded,
    ErrorKey::ConnectionNeeded,
    ErrorKey::ClaudeCodeSignedOut,
    ErrorKey::AnthropicKeyRejected,
    ErrorKey::RenewalUnconfirmed,
    ErrorKey::LocalNotAnswering,
    ErrorKey::LocalModelGone,
    ErrorKey::LocalTooLong,
    ErrorKey::LocalRemote,
    ErrorKey::LocalOllamaOld,
    ErrorKey::ImageUnavailable,
];
/// Failures of the server on this computer that restore a submission as [`RECONNECT`]'s do, but
/// that it may have received first: the same key answers a turn that was never sent.
const UNPROVEN: [ErrorKey; 4] = [
    ErrorKey::LocalMoved,
    ErrorKey::LocalUnfinished,
    ErrorKey::LocalRefused,
    ErrorKey::LocalUnreadable,
];
/// Refusals the brain gives before it keeps a turn, so its text exists only here and a thread it
/// named for New was never made. A box's claimed turn goes by `TurnKept` instead, whatever the error;
/// a turn sent without a claim has only these.
const UNKEPT: [ErrorKey; 3] = [
    ErrorKey::ConfigUnreadable,
    ErrorKey::LocalOff,
    ErrorKey::LocalUnsent,
];

/// The words an unanswered clear or erase covers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unconfirmed {
    Everything,
    MainChat(ThreadId),
}

/// Why a turn wasn't sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// Nothing but whitespace: the brain ignores it, so it would never be answered.
    Blank,
    /// Longer than a data frame can carry.
    TooLong,
    /// The queue is full, or the input needs a current confirmation or run state.
    Busy,
    /// No brain to send it to.
    Offline,
}

impl From<SendDenied> for Refused {
    fn from(denied: SendDenied) -> Self {
        match denied {
            SendDenied::Busy => Self::Busy,
            SendDenied::Offline => Self::Offline,
        }
    }
}

/// What the first Esc tells the brain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stopped {
    /// The moving run's `Stop`, once it is fenced.
    pub run: Option<ControlToBrain>,
    /// A fully written run's `StopSpeech`: the run isn't fenced and its drawing goes on.
    pub voice: Option<ControlToBrain>,
    /// `CancelPictured` when a stopped turn asked for the screen before its run was named.
    pub pictured: Option<ControlToBrain>,
}

/// A one-use typed confirmation, bound to the draft, target, connection and working run.
pub struct TaskReplacement {
    connection: Option<u64>,
    revision: u64,
    turn: u32,
    target: Option<ThreadId>,
    working: WorkingTask,
    draft: Content,
}

impl fmt::Debug for TaskReplacement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TaskReplacement")
            .field("target", &self.target)
            .field("working", &self.working)
            .field("draft_len", &self.draft.len())
            .finish_non_exhaustive()
    }
}

impl TaskReplacement {
    /// The task that the confirmation must name.
    pub fn working(&self) -> WorkingTask {
        self.working
    }
}

/// The exact interrupted task displayed when the host offered Carry on.
#[derive(Debug)]
pub struct CarryOn {
    connection: Option<u64>,
    revision: u64,
    task: ThreadId,
    stopped: RunId,
}

/// The newest run on screen.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Shown {
    pub run: RunId,
    /// Its thread, when its run was the live one as it began showing.
    pub thread: Option<ThreadId>,
    /// A bounded preview: the chat history keeps a prefix, the presence keeps the tail.
    pub text: String,
    pub cut: bool,
    pub done: bool,
    /// The turn's delivered reply length and its work, in delivered bytes.
    pub turn: turn::Turn,
    /// How much of the delivered reply may show while Kumo speaks it.
    pub pacing: pacing::Pacing,
    /// Whether the brain said the reply speaks before its first text or drawing step came, which
    /// the data pipe orders: set once, by whichever came first.
    pub speaks: Option<bool>,
}

impl Shown {
    /// An unpaced run that delivered `bytes` of reply and no work.
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn replied(bytes: usize) -> Self {
        Self {
            turn: turn::Turn::replied(bytes),
            pacing: pacing::Pacing::replied(bytes),
            speaks: (bytes != 0).then_some(false),
            ..Self::default()
        }
    }

    /// An unpaced run that delivered `bytes` of reply and no work, then ended.
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn ended(bytes: usize) -> Self {
        Self {
            turn: turn::Turn::ended(bytes),
            ..Self::replied(bytes)
        }
    }

    /// Nothing of the turn has arrived: no text and no work.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.text.is_empty() && self.turn.groups().is_empty()
    }

    /// The kept text of the turn's part `part` (see [`turn::Turn::part`]), and whether the
    /// retention cut it. Parts are only meaningful for the chat's kept prefix.
    #[must_use]
    pub fn part(&self, part: usize) -> (&str, bool) {
        let range = self.turn.part(part);
        let end = self
            .text
            .floor_char_boundary(range.end.min(self.pacing.revealed()));
        let text = self.text.get(range.start.min(end)..end).unwrap_or_default();
        let reached = self.pacing.revealed() >= self.text.len();
        (text, self.cut && reached && range.end > self.text.len())
    }

    /// The part-relative ranges of visible silent text while the run is paced. Empty once pacing
    /// opens, when the whole part is named. Final edges stay inside the retained UTF-8 text.
    pub fn unspoken(&self, part: usize) -> impl Iterator<Item = std::ops::Range<usize>> + '_ {
        let range = self.turn.part(part);
        let (text, _) = self.part(part);
        self.pacing.unspoken().filter_map(move |silent| {
            let start = silent.start.saturating_sub(range.start);
            let end = silent
                .end
                .min(range.end)
                .saturating_sub(range.start)
                .min(text.len());
            if start >= end {
                return None;
            }
            let start = text.ceil_char_boundary(start);
            let end = text.floor_char_boundary(end);
            (start < end).then_some(start..end)
        })
    }
}

impl fmt::Debug for Shown {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Shown")
            .field("run", &self.run)
            .field("thread", &self.thread)
            .field("text_len", &self.text.len())
            .field("pacing", &self.pacing)
            .field("cut", &self.cut)
            .field("done", &self.done)
            .field("turn", &self.turn)
            .field("speaks", &self.speaks)
            .finish()
    }
}

/// What applying a `RunState` asks of the caller.
#[derive(Default, PartialEq, Eq)]
pub struct Applied {
    /// The first state's scene verdict, before either ending can retire the stop.
    pub registration: Registration,
    pub input_ended: bool,
    pub hold: Option<HoldState>,
    /// A `Stop` for a run cancelled before it was named, a retired hold's or a turn Esc or Stop
    /// cancelled: it names that run alone, whose later commits are stopped.
    pub stop: Option<ControlToBrain>,
    /// Credit for held data frames this state classified.
    pub credit: u32,
    /// The run isn't fenced off, by Esc or a delete, so its feedback may show.
    pub visible: bool,
    /// The text of a turn that failed before answering, given back once for an empty
    /// composer.
    pub restore: Option<Content>,
}

impl fmt::Debug for Applied {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Applied")
            .field("registration", &self.registration)
            .field("stop", &self.stop)
            .field("credit", &self.credit)
            .field("input_ended", &self.input_ended)
            .field("hold", &self.hold)
            .field("visible", &self.visible)
            .field("restore_len", &self.restore.as_ref().map(|text| text.len()))
            .finish()
    }
}

/// A turn sent and not answered yet, then its named run's until that run's first terminal state.
struct Submitted {
    /// The selection it was typed at.
    revision: u64,
    /// The number it was sent under on this connection.
    turn: u32,
    /// The thread it continues; a New target's is the one its run names.
    thread: Option<ThreadId>,
    /// Only a confirmed replacement can give its draft back on a pre-run refusal.
    replaces: Option<RunId>,
    /// What was typed, until nothing may put it back.
    text: Option<Content>,
    /// Input custody holds its words, so a refusal or an unkept end gives nothing back here;
    /// only Retry reads them.
    claimed: bool,
    answering: bool,
    /// It asked for the screen: a refusal before its run gives its words back, and a stop before
    /// its run is named cancels the picture.
    pictured: bool,
}

impl fmt::Debug for Submitted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Submitted")
            .field("revision", &self.revision)
            .field("turn", &self.turn)
            .field("thread", &self.thread)
            .field("replaces", &self.replaces)
            .field("text_len", &self.text.as_ref().map(|text| text.len()))
            .field("claimed", &self.claimed)
            .field("answering", &self.answering)
            .field("pictured", &self.pictured)
            .finish()
    }
}

/// The newest named run, until both its terminal `RunState` and its `RunEnd` have been applied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Live {
    run: RunId,
    thread: ThreadId,
    /// The turn number and selection of the submission it answered, when it answered one.
    typed: Option<(u32, u64)>,
    /// The turns sent and the selection when the hold it answers began, when it answers one.
    spoken: Option<(u32, u64)>,
    /// A hold's run, by its gesture: the screen watch may be showing its marks, or expecting them,
    /// and a Stop pressed for that hold stops it.
    held: Option<GestureId>,
    state_ended: bool,
    data_ended: bool,
    answer: Answer,
}

/// How far a live run's answer is, for what a stop of it ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Answer {
    Writing,
    /// Only its speech is left.
    Written,
    /// Written, and its voice was stopped here.
    Quieted,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Target {
    #[default]
    Kumo,
    Task(ThreadId),
    New,
}

#[derive(Default)]
pub struct Runs {
    answer_text: AnswerText,
    pending_stops: BTreeMap<RunId, PendingStop>,
    /// First registrations on this pair whose ordered data end hasn't arrived yet.
    registrations: VecDeque<RunId>,
    connection: Option<u64>,
    hold: Option<Hold>,
    /// The run the last hold became and that hold's line about the screen, if it had one: the
    /// answer goes on saying it after the hold is gone.
    answered_line: Option<(RunId, GestureId, hold::ScreenLine)>,
    hold_high: u32,
    hold_cancel: Option<GestureId>,
    /// The standing or correlated state usable on this connection.
    screen_holds: Option<kumochi_protocol::message::ScreenHolds>,
    screen_offer: offer::Offer,
    /// Counts what can move a screen target: a selection, a choice, a pending write, the screen
    /// state or the pair. The shell resolves the target only when it moved.
    screen_epoch: u64,
    turns_sent: u32,
    /// The last turn and hold begun when the person last changed tabs: no run answering one of
    /// them moves the input.
    tab_changed: (u32, u32),
    /// The newest named run while its output may still arrive.
    live: Option<Live>,
    /// The newest run that moved to a model on this computer, and that model's name.
    moved: Option<(RunId, ModelName)>,
    expression: Option<reply_mood::Expression>,
    /// The newest hold's run that a newer run replaced as the live one before both its endings
    /// were in. The screen watch may still show its marks or expect them, so its end is still
    /// told; a newer hold has reset that watch, so one run is all it can need.
    replaced: Option<Live>,
    /// The typed run a newer run replaced as the live one. Its end isn't told, but a view it
    /// starts late must still know whether its state ended.
    superseded: Option<Live>,
    /// The run the newest replacement whose run was named stopped, and where its words went.
    stopped_by: Option<(RunId, Target)>,
    /// The highest run Esc stopped; anything of it or older is dropped when applied.
    fence: RunId,
    clear: clear::Clear,
    erase: erase::Erase,
    /// The highest run any `RunState` named; only its first state can bind a typed turn.
    answered: RunId,
    /// The newest named admission to this selection, including after that run ends.
    selected_admission: Option<RunId>,
    /// The run whose two endings came in last, until the caller takes it.
    ended: Option<RunId>,
    /// Turns sent and not answered yet.
    submitted: VecDeque<Submitted>,
    /// The newest named run's submission, until that run's first terminal `RunState`.
    named: Option<(RunId, Submitted)>,
    recovery: Option<(RunId, Submitted)>,
    /// The run whose turn the brain said it never kept, just before that run's failure.
    unkept: Option<RunId>,
    /// How many of the oldest submitted turns Esc cancelled.
    cancelled: usize,
    /// Data frames, with their size, for runs not named yet. Their credit is withheld, so the
    /// brain's credit window bounds them.
    held: Vec<(DataToShell, u32)>,
    /// The thread the next turn continues.
    target: Target,
    main: Option<ThreadId>,
    revision: u64,
    /// The target is known to be stored: picked from the store's list, or answered by a run, which
    /// starts only once its turn is stored.
    durable: bool,
    shown: Option<Shown>,
    detached_shown_thread: Option<ThreadId>,
    drawing: Drawing,
    /// The brain the last connection reached.
    incarnation: Option<Incarnation>,
    /// Threads confirmed deleted whose delete isn't answered yet.
    deleting: Vec<ThreadId>,
    /// Threads hidden or removed while turns sent before were unanswered, with how many still
    /// are. Each holds one of the slots `deleting` shares.
    gone: Vec<(ThreadId, usize)>,
    /// The target's committed model choice, read by id.
    choice: choice::Tracker,
    /// The one repeat a click started, until its turn is answered.
    repeating: Option<repeat::Repeating>,
}

impl fmt::Debug for Runs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Runs")
            .field("connection", &self.connection)
            .field("hold", &self.hold)
            .field("turns_sent", &self.turns_sent)
            .field("live", &self.live)
            .field("moved", &self.moved)
            .field("replaced", &self.replaced)
            .field("superseded", &self.superseded)
            .field("stopped_by", &self.stopped_by)
            .field("fence", &self.fence)
            .field("answered", &self.answered)
            .field("submitted", &self.submitted)
            .field("named", &self.named)
            .field("recovery", &self.recovery)
            .field("unkept", &self.unkept)
            .field("cancelled", &self.cancelled)
            .field("held", &self.held.len())
            .field("target", &self.target)
            .field("main", &self.main)
            .field("revision", &self.revision)
            .field("durable", &self.durable)
            .field("shown", &self.shown)
            .field("incarnation", &self.incarnation)
            .field("deleting", &self.deleting)
            .field("gone", &self.gone)
            .field("repeating", &self.repeating)
            .finish_non_exhaustive()
    }
}

impl Runs {
    /// A growing history row must keep its start in place until its stored event arrives.
    pub fn for_chat_history() -> Self {
        Self {
            answer_text: AnswerText::HistoryPrefix,
            ..Self::default()
        }
    }

    /// Retires this profile's named and as-yet unnamed output. Credit belongs to the old pair.
    pub fn retire_preview(&mut self) -> u32 {
        self.shown = None;
        self.detached_shown_thread = None;
        self.fence = self.fence.max(self.answered);
        let mut credit = 0_u32;
        for (message, bytes) in self.held.drain(..) {
            if let Some(run) = run_of(&message) {
                self.fence = self.fence.max(run);
            }
            credit = credit.saturating_add(bytes);
        }
        credit
    }

    fn detach_preview(&mut self) {
        if matches!(self.answer_text, AnswerText::HistoryPrefix) {
            let _old_pair_credit = self.retire_preview();
        } else if let Some(shown) = &mut self.shown {
            self.detached_shown_thread = shown.thread.or(self.detached_shown_thread);
            shown.thread = None;
            shown.done = false;
        }
    }

    pub fn select_row(&mut self, row: &ThreadRow) -> bool {
        if row.kind == ThreadKind::Main {
            self.back_to_kumo();
            true
        } else {
            self.select_thread(Some(row.id))
        }
    }

    /// Selects the thread the next typed turn continues; no message or store write is needed.
    /// Refuses, changing nothing, a thread that holds a delete slot, so the caller leaves the
    /// open thread alone too.
    pub fn select_thread(&mut self, thread: Option<ThreadId>) -> bool {
        if thread.is_some_and(|thread| self.holds(thread)) {
            return false;
        }
        self.cancel_hold();
        if self.thread() != thread {
            self.selected_admission = self
                .live
                .filter(|run| Some(run.thread) == thread)
                .map(|run| run.run);
        }
        self.target = match thread {
            Some(thread) if Some(thread) == self.main => Target::Kumo,
            Some(thread) => Target::Task(thread),
            None => Target::New,
        };
        self.durable = thread.is_some();
        self.revision = self.revision.wrapping_add(1);
        self.selection_moved();
        self.forget_texts(|_| true);
        true
    }

    pub fn target(&self) -> Target {
        self.target
    }

    /// A turn typed to the current selection is unanswered, whatever that selection is.
    pub fn turn_owed(&self) -> bool {
        self.submitted
            .iter()
            .any(|submitted| submitted.revision == self.revision)
    }

    /// A turn typed to the current New selection is unanswered, so its task may still be named.
    pub fn new_task_owed(&self) -> bool {
        self.submitted
            .iter()
            .any(|submitted| submitted.thread.is_none() && submitted.revision == self.revision)
    }

    /// What the brain last answered about the target's model choice, Kumo's main chat included.
    pub fn model_choice(&self) -> Choice {
        if matches!(self.target, Target::Kumo) && self.main.is_none() {
            // Kumo's chat exists and may have a saved choice; only its id hasn't arrived.
            return Choice::Unknown;
        }
        self.choice.choice(self.revision, self.thread())
    }

    /// What a write not settled yet asks for on the target; `None` while none is out.
    pub fn model_asked(&self) -> Option<SavedChoice> {
        self.choice.asked(self.revision, self.thread())
    }

    /// `EventsChanged`: a turn may have set `thread` to the local default it followed, so its choice
    /// is read again while it's the target; the last answer shows until then.
    pub fn events_changed(&mut self, thread: ThreadId) {
        self.choice.sync(self.revision, self.thread());
        self.choice.changed(thread);
    }

    /// The read the target's choice is owed: after focus, promotion, Kumo's id arriving,
    /// reconnect, a change to the chat's stored events, or a write whose answer was lost. Send it on
    /// the control pipe.
    pub fn model_read(&mut self, now: Instant) -> Option<ControlToBrain> {
        self.choice.sync(self.revision, self.thread());
        // A read, and a read's retry, move no screen target: only an answer does. Counting
        // them would resolve the catalog again on every quiet settle.
        self.choice.read(now)
    }

    /// When the pump must run for the model choice if no event comes first: a failed read's retry,
    /// or an unanswered read's or write's deadline.
    pub fn model_due(&self) -> Option<Instant> {
        self.choice.due()
    }

    /// Sets the target's model and effort, or clears them with `None` so each later run uses
    /// the global default. Nothing is sent unless the current answer names a live thread and no
    /// write is unanswered; the choice stays unknown until the brain answers.
    pub fn set_model(
        &mut self,
        choice: Option<ModelChoice>,
        now: Instant,
    ) -> Option<ControlToBrain> {
        self.choice.sync(self.revision, self.thread());
        let write = self.choice.write(choice, now);
        if write.is_some() {
            self.screen_moved();
        }
        write
    }

    /// A model read or write wasn't sent. It retries at `MODEL_READ_RETRY`; it moves no screen
    /// target, since an owed or pending read already reads as unsettled.
    pub fn model_unsent(&mut self, message: &ControlToBrain, now: Instant) {
        self.choice.unsent(message, now);
    }

    /// A `ThreadModelSet` or `ThreadModelRead` from the current connection.
    pub fn apply_model(&mut self, reply: &ControlToShell, now: Instant) {
        self.choice.sync(self.revision, self.thread());
        self.choice.apply(reply, now);
        self.screen_moved();
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// The lengths of the typed texts still held: pending turns oldest first, then the named run's.
    #[cfg(any(test, feature = "test-support"))]
    pub fn kept(&self) -> Vec<usize> {
        self.submitted
            .iter()
            .chain(self.named.as_ref().map(|(_, submitted)| submitted))
            .chain(self.recovery.as_ref().map(|(_, submitted)| submitted))
            .filter_map(|submitted| submitted.text.as_ref().map(|text| text.len()))
            .collect()
    }

    pub fn settings(&mut self, main: ThreadId) {
        let previous = self.thread();
        self.main = Some(main);
        if self.thread() != previous {
            self.selection_moved();
            self.dismiss_retry();
        }
    }

    pub fn back_to_kumo(&mut self) {
        self.cancel_hold();
        self.target = Target::Kumo;
        self.selected_admission = None;
        self.durable = true;
        self.revision = self.revision.wrapping_add(1);
        self.selection_moved();
        self.forget_texts(|_| true);
    }

    /// Drops the text of every submission, pending or named, whose captured thread `owned`
    /// accepts, so nothing can put it back.
    fn forget_texts(&mut self, owned: impl Fn(Option<ThreadId>) -> bool) {
        if self
            .recovery
            .as_ref()
            .is_some_and(|(_, submitted)| owned(submitted.thread))
        {
            self.recovery = None;
        }
        for submitted in &mut self.submitted {
            if owned(submitted.thread) {
                submitted.text = None;
            }
        }
        if self
            .named
            .as_ref()
            .is_some_and(|(_, submitted)| owned(submitted.thread))
        {
            self.named = None;
        }
    }

    /// The composer accepted a user edit. A later refusal must not put the confirmed draft back,
    /// even if the user clears their new text again. Do not call for the clear after enqueue.
    pub fn draft_edited(&mut self) {
        self.forget_confirmed_draft(|submitted| submitted.replaces.is_some() || submitted.pictured);
    }

    fn forget_confirmed_draft(&mut self, owned: impl FnOnce(&Submitted) -> bool) {
        if let Some(submitted) = self
            .submitted
            .back_mut()
            .filter(|submitted| owned(submitted))
        {
            submitted.text = None;
        }
    }

    pub fn thread(&self) -> Option<ThreadId> {
        match self.target {
            Target::Kumo => self.main,
            Target::Task(thread) => Some(thread),
            Target::New => None,
        }
    }

    /// The turn `text` would be sent as now, or why it wouldn't be, building nothing.
    fn next_turn(&self, text: &str) -> Result<u32, Refused> {
        self.next_turn_with(text, SUBMIT_OVERHEAD)
    }

    /// [`Runs::next_turn`], leaving `overhead` bytes of the frame for the turn's other fields.
    fn next_turn_with(&self, text: &str, overhead: usize) -> Result<u32, Refused> {
        if text.trim().is_empty() {
            return Err(Refused::Blank);
        }
        if text.len() > Pipe::Data.max_payload() - overhead {
            return Err(Refused::TooLong);
        }
        self.next_slot()
    }

    /// The turn anything typed would be sent as now, or why it wouldn't be.
    fn next_slot(&self) -> Result<u32, Refused> {
        if self.connection.is_none() || self.main.is_none() {
            return Err(Refused::Offline);
        }
        if self.write_blocked() || self.hold.is_some() || self.hold_cancel.is_some() {
            return Err(Refused::Busy);
        }
        if self.target == Target::New && self.turn_owed()
            || self.submitted.len() + 1 >= MAX_PENDING_TURNS
        {
            return Err(Refused::Busy);
        }
        self.turns_sent.checked_add(1).ok_or(Refused::Busy)
    }

    /// The notice for a hold or message that would replace a working task.
    pub fn task_replacement_notice(&self) -> Option<crate::strings::Text> {
        self.hold_warning()
            .map(|_| crate::strings::Text::AnotherTaskWorking)
    }

    /// The working task a hold at the current target would stop. A host must warn about this
    /// exact task before opting in to a replacement hold.
    pub fn hold_warning(&self) -> Option<WorkingTask> {
        self.working_beside(self.thread())
    }

    /// The working task a send to `thread` would stop, read before input targets it.
    pub fn working_beside(&self, thread: Option<ThreadId>) -> Option<WorkingTask> {
        let live = self.live.filter(|live| {
            !live.state_ended
                && live.run > self.fence
                && self.owned_disposition(live.run) == RunDisposition::Live
                && Some(live.thread) != self.main
                && Some(live.thread) != thread
        })?;
        Some(WorkingTask {
            thread: live.thread,
            run: live.run,
        })
    }

    /// Validate the draft without sending or stopping anything. The host presents the returned
    /// task before consuming the confirmation.
    ///
    /// # Errors
    /// Returns the reason the draft can't be submitted.
    pub fn offer_task_replacement(&self, draft: &str) -> Result<Option<TaskReplacement>, Refused> {
        let turn = self.next_turn(draft)?;
        Ok(self.hold_warning().map(|working| TaskReplacement {
            connection: self.connection,
            revision: self.revision,
            turn,
            target: self.thread(),
            working,
            draft: draft.into(),
        }))
    }

    /// Whether the question `offer` asks still applies: the same pair, target and working run,
    /// and its draft would still go as the turn it was offered as. A host closes the question,
    /// stopping nothing, once this is false.
    pub fn replacement_stands(&self, offer: &TaskReplacement) -> bool {
        self.replacement_matches(offer) && self.next_turn(&offer.draft) == Ok(offer.turn)
    }

    fn replacement_matches(&self, offer: &TaskReplacement) -> bool {
        offer.connection == self.connection
            && offer.revision == self.revision
            && offer.target == self.thread()
            && Some(offer.working) == self.hold_warning()
    }

    /// Consumes a confirmation even if its draft, target, pair or working run no longer matches.
    ///
    /// # Errors
    /// Returns `Busy` for stale consent, or the reason the turn couldn't be sent.
    pub fn confirm_task_replacement(
        &mut self,
        offer: TaskReplacement,
        draft: &str,
        audio: AudioSession,
        send: impl FnOnce(DataToBrain) -> Result<(), SendDenied>,
    ) -> Result<(), Refused> {
        if !self.replacement_matches(&offer)
            || offer.draft.as_str() != draft
            || self.next_turn(draft)? != offer.turn
        {
            return Err(Refused::Busy);
        }
        let working = offer.working;
        drop(offer);
        self.submit_turn(draft, audio, Some(working), ScreenChoice::None, send)
    }

    /// Pins a Carry on action to the selected task's displayed latest interruption.
    ///
    /// # Errors
    /// Returns `Busy` if the displayed interruption no longer applies.
    pub fn offer_carry_on(&self, task: &ThreadRow, stopped: RunId) -> Result<CarryOn, Refused> {
        if !self.can_carry_on(task, stopped) {
            return Err(Refused::Busy);
        }
        Ok(CarryOn {
            connection: self.connection,
            revision: self.revision,
            task: task.id,
            stopped,
        })
    }

    fn can_carry_on(&self, task: &ThreadRow, stopped: RunId) -> bool {
        self.connection.is_some()
            && self.target == Target::Task(task.id)
            && !self.holds(task.id)
            && !self
                .submitted
                .iter()
                .any(|turn| turn.thread == Some(task.id))
            && task.kind == ThreadKind::Thread
            && task.task.and_then(|fact| fact.latest_run)
                == Some(TaskRun {
                    id: stopped,
                    outcome: TaskRunOutcome::Interrupted,
                })
            && self.selected_admission.is_none_or(|run| run <= stopped)
    }

    /// Sends a fresh turn into the stopped task's saved conversation. The latest displayed
    /// interruption fences the action here; the brain checks authority over any working task
    /// again when admitting the new turn.
    ///
    /// # Errors
    /// Returns `Busy` if the displayed interruption no longer applies, or the submit refusal.
    #[expect(
        clippy::needless_pass_by_value,
        reason = "the caller may spend this displayed action only once"
    )]
    pub fn carry_on(
        &mut self,
        task: &ThreadRow,
        action: CarryOn,
        text: &str,
        consent: Option<TaskReplacement>,
        audio: AudioSession,
        send: impl FnOnce(DataToBrain) -> Result<(), SendDenied>,
    ) -> Result<(), Refused> {
        let CarryOn {
            connection,
            revision,
            task: offered,
            stopped,
        } = action;
        if connection != self.connection
            || revision != self.revision
            || offered != task.id
            || !self.can_carry_on(task, stopped)
        {
            return Err(Refused::Busy);
        }
        let result = match consent {
            Some(offer) => self.confirm_task_replacement(offer, text, audio, send),
            None => self.submit_with_audio(text, audio, send),
        };
        // Carry on's words aren't a draft: a refusal gives nothing back to the box.
        if result.is_ok() {
            self.forget_confirmed_draft(|submitted| submitted.replaces.is_some());
        }
        result
    }

    /// The target that addresses `thread`.
    fn addressed(&self, thread: ThreadId) -> Target {
        if Some(thread) == self.main {
            Target::Kumo
        } else {
            Target::Task(thread)
        }
    }

    /// Where the send that stopped `run` went, once its replacing run was named on this
    /// connection.
    pub fn stopped_by(&self, run: RunId) -> Option<Target> {
        self.stopped_by
            .filter(|(stopped, _)| *stopped == run)
            .map(|(_, to)| to)
    }

    /// The highest run any `RunState` has named so far on this brain.
    pub fn newest_run(&self) -> RunId {
        self.answered
    }

    /// The accepted turn frontier on this pair, including turns not yet named by the brain.
    pub fn newest_submission(&self) -> u32 {
        self.turns_sent
    }

    /// The legacy drawing's exact shown membership when no other snapshot is in flight.
    pub fn escape_scenes(&self) -> Option<[Option<SceneId>; MAX_VISIBLE_SCENES]> {
        self.drawing.escape_scenes()
    }

    /// The run whose terminal `RunState` and `RunEnd` are now both in, whichever came last,
    /// once: the live run, or the hold's run it replaced. A run that Esc or a delete fenced
    /// off before it was named never comes this way.
    pub fn take_ended(&mut self) -> Option<RunId> {
        self.ended.take()
    }

    /// A run is [`Self::moving`], or a turn is waiting for its run.
    pub fn working(&self) -> bool {
        self.hold.is_some() || self.moving().is_some() || self.submitted.len() > self.cancelled
    }

    /// Steps are on screen, or a recovery Esc could cancel is under way.
    pub fn drawing(&self) -> bool {
        self.drawing.active()
    }

    /// The scenes on screen, oldest first.
    #[cfg(any(test, feature = "test-support"))]
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "only this crate's tests read it")
    )]
    pub(crate) fn scenes(&self) -> impl Iterator<Item = &Scene> {
        self.drawing.shown().map(|(_, scene)| scene)
    }

    pub fn shown(&self) -> Option<&Shown> {
        self.shown.as_ref()
    }

    /// The main chat's live run, until either pipe ends it or it's stopped here.
    #[must_use]
    pub fn moving_chat(&self) -> Option<RunId> {
        self.live
            .filter(|live| {
                Some(live.thread) == self.main
                    && !live.state_ended
                    && !live.data_ended
                    && !self.output_fenced(live.run)
            })
            .map(|live| live.run)
    }

    /// Whether the main chat's moving answer shows nothing yet: no words and no work.
    #[must_use]
    pub fn wordless(&self) -> bool {
        self.moving_chat().is_some_and(|run| {
            let shown = self.shown.as_ref().filter(|shown| shown.run == run);
            shown.is_none_or(|shown| {
                shown.turn.groups().is_empty() && shown.part(0).0.trim().is_empty()
            })
        })
    }

    pub fn retry_ready(&self, run: RunId) -> bool {
        self.recovery.as_ref().is_some_and(|(owner, submitted)| {
            *owner == run
                && submitted.text.is_some()
                && submitted.revision == self.revision
                && submitted.thread == self.thread()
        })
    }

    pub fn dismiss_retry(&mut self) {
        self.recovery = None;
    }

    /// The model on this computer now answers `run`.
    pub fn moved_to_local(&mut self, run: RunId, model: ModelName) {
        self.moved = Some((run, model));
    }

    /// The model on this computer that is answering, when the live run moved to it.
    pub fn answering_locally(&self) -> Option<&str> {
        let (run, model) = self.moved.as_ref()?;
        self.live
            .is_some_and(|live| live.run == *run && !live.state_ended && *run > self.fence)
            .then(|| model.as_str())
    }

    /// The notice for a drawing `run` of `thread` that didn't come back. A typed run whose draw
    /// calls left nothing on screen keeps its text for Retry, as a failed run's does, while it's
    /// still the named, unfenced run and its thread and selection are current. The brain sends
    /// this notice before the run's `Done`, which would use the submission up.
    pub fn drawing_notice(&mut self, key: ErrorKey, thread: ThreadId, run: RunId) -> UserError {
        let retryable = key == ErrorKey::DrawingNotReturned
            && run > self.fence
            && self.owned_disposition(run) == RunDisposition::Live
            && self.thread() == Some(thread)
            && self.named.as_ref().is_some_and(|(named, submitted)| {
                *named == run
                    && submitted.text.is_some()
                    && submitted.revision == self.revision
                    && submitted.thread == Some(thread)
            });
        if !retryable {
            return key.into();
        }
        self.recovery = self.named.take();
        UserError::new(key, Vec::new(), vec![Action::Retry]).expect("one action is within bounds")
    }

    pub fn retry(
        &mut self,
        run: RunId,
        draft: &str,
        send: impl FnOnce(DataToBrain) -> bool,
    ) -> Result<(), Refused> {
        if self.write_blocked() {
            return Err(Refused::Busy);
        }
        let Some((_, submitted)) = self.recovery.take_if(|(owner, _)| *owner == run) else {
            return Err(Refused::Busy);
        };
        if !draft.is_empty()
            || submitted.revision != self.revision
            || submitted.thread != self.thread()
        {
            return Err(Refused::Busy);
        }
        let text = submitted.text.ok_or(Refused::Busy)?;
        self.submit(&text, send)
    }

    /// The playback frontier of the run it names: text shows as speech reaches it.
    pub fn frontier(&mut self, level: Frontier, now: Instant) {
        if let Some(shown) = self.shown.as_mut().filter(|shown| shown.run == level.run) {
            shown.pacing.frontier(level, now);
        }
    }

    /// The shown run's pacing deadline fired, or may have.
    pub fn pace(&mut self, now: Instant) {
        if let Some(shown) = &mut self.shown {
            shown.pacing.tick(now);
        }
    }

    /// When to call [`Runs::pace`] next.
    pub fn pace_deadline(&self) -> Option<Instant> {
        self.shown.as_ref()?.pacing.deadline()
    }

    /// `run`'s speech stopped, by any stop decision or the brain's revoke: its text all shows.
    pub fn speech_stopped(&mut self, run: RunId) {
        if let Some(shown) = self.shown.as_mut().filter(|shown| shown.run == run) {
            shown.pacing.stopped();
        }
    }

    /// The stoppable run, only with proof it is the work a Stop pressed for `shown`, with turns
    /// through `newest` sent and `hold` live, was pressed for: it is the shown run, it answers a
    /// turn sent by then, or it is that hold's.
    pub fn stoppable_for(
        &self,
        shown: Option<RunId>,
        newest: u32,
        hold: Option<GestureId>,
    ) -> Option<RunId> {
        let live = self
            .live
            .filter(|live| self.stoppable() == Some(live.run))?;
        let pressed = shown == Some(live.run)
            || live.typed.is_some_and(|(turn, _)| turn <= newest)
            || live.held.is_some_and(|held| hold == Some(held));
        pressed.then_some(live.run)
    }

    /// Cancels the turns sent through `newest` that no run answered yet; a later turn keeps
    /// going. The `CancelPictured` to tell when a newly cancelled one carried a picture.
    pub fn cancel_through(&mut self, newest: u32) -> Option<ControlToBrain> {
        let through = (self.submitted.iter())
            .take_while(|submitted| submitted.turn <= newest)
            .count();
        let pictured = (self.submitted.iter().take(through))
            .skip(self.cancelled)
            .any(|submitted| submitted.pictured);
        self.cancelled = self.cancelled.max(through);
        pictured.then_some(ControlToBrain::CancelPictured { through: newest })
    }

    /// Whether Esc or Stop cancelled `turn`, which nothing has answered yet.
    pub fn cancelled(&self, turn: u32) -> bool {
        (self.submitted.iter().take(self.cancelled)).any(|submitted| submitted.turn == turn)
    }

    /// The moving run, unless Esc has stopped it.
    pub fn stoppable(&self) -> Option<RunId> {
        self.live
            .map(|live| live.run)
            .filter(|&run| !self.output_fenced(run))
    }

    /// The stoppable run, unless it was fully written and its voice was stopped here: only its
    /// drawing, which the presenter knows, can still give a stop something to end.
    pub fn moving(&self) -> Option<RunId> {
        self.stoppable()
            .filter(|_| self.live.is_none_or(|live| live.answer != Answer::Quieted))
    }

    pub fn output_fenced(&self, run: RunId) -> bool {
        run <= self.fence || self.owned_disposition(run) == RunDisposition::Stopped
    }

    /// Whether `run` is the live run and its terminal `RunState` came before its `RunEnd`.
    pub fn state_ended(&self, run: RunId) -> bool {
        self.live
            .is_some_and(|live| live.run == run && live.state_ended)
    }

    pub fn owned_disposition(&self, run: RunId) -> RunDisposition {
        if self.pending_stops.contains_key(&run) {
            RunDisposition::Stopped
        } else {
            RunDisposition::Live
        }
    }

    pub(crate) fn scene_disposition(&self, run: RunId) -> Registration {
        if run > self.answered && !self.held_end(run) {
            Registration::Unknown
        } else if self.registrations.binary_search(&run).is_ok() {
            Registration::Named(self.owned_disposition(run))
        } else {
            Registration::Invalid
        }
    }

    fn held_end(&self, run: RunId) -> bool {
        self.held.iter().any(
            |(message, _)| matches!(message, DataToShell::RunEnd { run: ended } if *ended == run),
        )
    }

    pub fn stop_owned(&mut self, tail: RunTail) -> Option<ControlToBrain> {
        let stoppable = self.stoppable() == Some(tail.run);
        self.speech_stopped(tail.run);
        self.retire_expression(tail.run);
        if let Some(pending) = self.pending_stops.get_mut(&tail.run) {
            pending.control_closed |= tail.control_closed;
            pending.data_ended |= tail.data_ended;
            self.retire_stop(tail.run);
        } else if !tail.control_closed || !tail.data_ended {
            self.pending_stops.insert(
                tail.run,
                PendingStop {
                    thread: Some(tail.thread),
                    control_closed: tail.control_closed,
                    data_ended: tail.data_ended,
                },
            );
        }
        self.named.take_if(|(run, _)| *run == tail.run);
        self.recovery.take_if(|(run, _)| *run == tail.run);
        self.forget_confirmed_draft(|submitted| submitted.replaces == Some(tail.run));
        stoppable.then(|| ControlToBrain::Stop {
            run: tail.run,
            revealed: self.drawing.revealed(tail.run),
        })
    }

    fn retire_stop(&mut self, run: RunId) {
        if self
            .pending_stops
            .get(&run)
            .is_some_and(|pending| pending.control_closed && pending.data_ended)
        {
            self.pending_stops.remove(&run);
            if self.pending_stops.is_empty() {
                self.pending_stops.clear();
            }
        }
    }

    /// A recognized hold talking over `run`: fences that run alone, while it is still the
    /// stoppable one or one whose first `RunState` hasn't come yet, as when the presenter showed
    /// it first, and returns its `Stop`. Until both its endings are in, it stays stopped, so a
    /// late scene commit or `RunState` of it shows nothing. Unlike [`Runs::stop`], turns and the
    /// hold stay.
    pub fn fence_run(&mut self, run: RunId) -> Option<ControlToBrain> {
        let stop = if let Some(live) = self.live.filter(|_| self.stoppable() == Some(run)) {
            self.fence = run;
            (!live.state_ended || !live.data_ended).then_some(PendingStop {
                thread: Some(live.thread),
                control_closed: live.state_ended,
                data_ended: live.data_ended,
            })
        } else if run > self.answered && run > self.fence {
            Some(PendingStop {
                thread: None,
                control_closed: false,
                // Its `RunEnd` may already be held for its first `RunState`.
                data_ended: self.held_end(run),
            })
        } else {
            return None;
        };
        self.recovery.take_if(|(owner, _)| *owner == run);
        self.forget_confirmed_draft(|submitted| submitted.replaces == Some(run));
        self.speech_stopped(run);
        if let Some(stop) = stop {
            self.pending_stops.insert(run, stop);
        }
        Some(ControlToBrain::Stop {
            run,
            revealed: self.drawing.revealed(run),
        })
    }

    /// Stops only the voice of `run`, whose answer is fully written, and returns its `StopSpeech`.
    /// The run isn't fenced, so its drawing goes on at its own pace. None for any other run.
    pub fn quiet_run(&mut self, run: RunId) -> Option<ControlToBrain> {
        if self.stoppable() != Some(run) {
            return None;
        }
        let live = self
            .live
            .as_mut()
            .filter(|live| live.answer != Answer::Writing)?;
        live.answer = Answer::Quieted;
        self.speech_stopped(run);
        Some(ControlToBrain::StopSpeech { run })
    }

    /// The first Esc: cancels every turn sent and not yet answered and stops the moving run. One
    /// fully written loses only its voice, and [`crate::escape::stop_moving`] fences it at a later
    /// press while its drawing has work left; any other is fenced off, keeping what's on screen (a
    /// placeholder step has no entrance, so every one shown has finished entering). Returns what to
    /// tell the brain after. A cancelled turn's `Stop` comes from [`Runs::apply_state`] once its run
    /// is named.
    pub fn stop(&mut self) -> Stopped {
        let (run, voice) = match (self.moving(), self.live.map(|live| live.answer)) {
            (Some(run), Some(Answer::Written)) => (None, self.quiet_run(run)),
            (Some(run), _) => (self.fence_run(run), None),
            (None, _) => (None, None),
        };
        let pictured = self
            .submitted
            .iter()
            .skip(self.cancelled)
            .any(|submitted| submitted.pictured)
            .then_some(ControlToBrain::CancelPictured {
                through: self.turns_sent,
            });
        self.cancel_hold();
        self.forget_texts(|_| true);
        self.cancelled = self.submitted.len();
        Stopped {
            run,
            voice,
            pictured,
        }
    }

    /// The second Esc, or Esc while nothing moves: clears the drawing, recovery included, and
    /// returns the `ClearDrawing` to send after. The text stays.
    pub fn clear(&mut self) -> Effect {
        self.cancel_hold();
        self.forget_texts(|_| true);
        self.drawing.clear()
    }

    /// The connection's `Scenes`.
    ///
    /// # Errors
    /// [`Broken`] when the list breaks the protocol.
    pub fn apply_scenes(&mut self, scenes: &[SceneDescriptor]) -> Result<Effect, Broken> {
        self.drawing.apply_scenes(scenes)
    }

    /// A snapshot chunk from connection `generation`; returns the credit to grant now.
    ///
    /// # Errors
    /// [`Broken`] when the chunk breaks the protocol.
    pub fn apply_snapshot(&mut self, generation: u64, chunk: Chunk) -> Result<u32, Broken> {
        self.drawing.apply_snapshot(generation, chunk)
    }

    /// Sends a typed turn through `send`, which says whether it went, unless it would be refused.
    /// Every attempt, refused or not, ends any earlier turn's chance to have its text put back.
    ///
    /// # Errors
    /// [`Refused`] says why it wasn't sent.
    pub fn submit(
        &mut self,
        text: &str,
        send: impl FnOnce(DataToBrain) -> bool,
    ) -> Result<(), Refused> {
        self.submit_with_audio(text, AudioSession::Legacy, |message| {
            if send(message) {
                Ok(())
            } else {
                Err(SendDenied::Offline)
            }
        })
    }

    /// Whether `text` would be accepted as the next turn now, without sending or changing
    /// anything.
    ///
    /// # Errors
    /// [`Refused`] says why it wouldn't be sent.
    pub fn check_draft(&self, text: &str) -> Result<(), Refused> {
        self.next_turn(text)?;
        if self.hold_warning().is_some() {
            return Err(Refused::Busy);
        }
        Ok(())
    }

    /// The turn pictured `text` would be sent as now, or why it wouldn't be, changing nothing: read
    /// before the screen is covered for it.
    ///
    /// # Errors
    /// [`Refused`] says why it wouldn't be sent.
    pub fn pictured_turn(&self, text: &str) -> Result<u32, Refused> {
        self.unasked_turn(text, PICTURED_OVERHEAD)
    }

    /// [`Runs::next_turn_with`], refused while a working task would have to be asked about.
    fn unasked_turn(&self, text: &str, overhead: usize) -> Result<u32, Refused> {
        let turn = self.next_turn_with(text, overhead)?;
        if self.hold_warning().is_some() {
            return Err(Refused::Busy);
        }
        Ok(turn)
    }

    /// Queued refusal preserves earlier recovery until a fresh turn is actually accepted.
    /// # Errors
    /// [`Refused`] says why the turn wasn't sent.
    pub fn submit_with_audio(
        &mut self,
        text: &str,
        audio: AudioSession,
        send: impl FnOnce(DataToBrain) -> Result<(), SendDenied>,
    ) -> Result<(), Refused> {
        self.submit_typed(text, audio, ScreenChoice::None, send)
    }

    fn submit_typed(
        &mut self,
        text: &str,
        audio: AudioSession,
        screen: ScreenChoice,
        send: impl FnOnce(DataToBrain) -> Result<(), SendDenied>,
    ) -> Result<(), Refused> {
        if self.write_blocked() {
            return Err(Refused::Busy);
        }
        if self.hold_warning().is_some() {
            self.next_turn_with(text, overhead(&screen))?;
            return Err(Refused::Busy);
        }
        self.submit_turn(text, audio, None, screen, send)
    }

    fn submit_turn(
        &mut self,
        text: &str,
        audio: AudioSession,
        working: Option<WorkingTask>,
        screen: ScreenChoice,
        send: impl FnOnce(DataToBrain) -> Result<(), SendDenied>,
    ) -> Result<(), Refused> {
        if working.is_none() && audio == AudioSession::Legacy {
            if self.hold.is_some_and(|hold| hold.run.is_none()) {
                self.cancel_hold();
            }
            self.forget_texts(|_| true);
        }
        let turn = self.next_turn_with(text, overhead(&screen))?;
        let target = self.thread();
        let pictured = !matches!(screen, ScreenChoice::None);
        let message = if let Some(working) = working {
            DataToBrain::ReplaceTask {
                turn,
                target,
                working,
                text: text.into(),
            }
        } else {
            DataToBrain::TextSubmit {
                turn,
                screen,
                thread: target,
                text: text.into(),
            }
        };
        send(message)?;
        if working.is_some() || audio == AudioSession::QueuedRequired {
            self.forget_texts(|_| true);
        }
        self.submitted.push_back(Submitted {
            revision: self.revision,
            turn,
            thread: target,
            replaces: working.map(|task| task.run),
            text: Some(text.into()),
            claimed: false,
            answering: false,
            pictured,
        });
        self.turns_sent = turn;
        Ok(())
    }

    /// A run's `Focus`. It moves the target, as an explicit switch does, only while `run` is
    /// the newest named run and not stopped, answers a turn or a hold asked at the current
    /// selection, and the person has since sent no turn on this connection, even one the brain
    /// then refused, begun no hold and changed no tab.
    pub fn focus(&mut self, run: RunId, thread: ThreadId) -> bool {
        let now = (self.turns_sent, self.revision);
        let current = self.connection.is_some()
            && run > self.fence
            && self.owned_disposition(run) == RunDisposition::Live
            && run == self.answered
            && self.hold.is_none_or(|hold| hold.run == Some(run))
            && self.live.is_some_and(|live| {
                let typed = live.typed == Some(now) && self.turns_sent > self.tab_changed.0;
                let spoken = live.spoken == Some(now)
                    && live.held == Some(GestureId(self.hold_high))
                    && self.hold_high > self.tab_changed.1;
                live.run == run && (typed || spoken)
            });
        if !current {
            return false;
        }
        // The hold asking for the move is answered here: the switch must not cancel it.
        let asking = self.hold.take();
        let moved = self.select_thread(Some(thread));
        self.hold = asking;
        moved
    }

    /// The person changed tabs, so nothing they asked before may move the input.
    pub fn tab_changed(&mut self) {
        self.tab_changed = (self.turns_sent, self.hold_high);
    }

    /// The brain this connection reached. A new one can reuse the run id of a turn the last
    /// one never stored, so nothing the last one numbered may fence or match its runs.
    pub fn met(&mut self, incarnation: Incarnation) {
        if self.incarnation.replace(incarnation) == Some(incarnation) {
            return;
        }
        self.cancel_hold();
        self.hold_cancel = None;
        self.detach_preview();
        self.answered = RunId(0);
        self.answered_line = None;
        self.registrations.clear();
        self.selected_admission = None;
        self.fence = RunId(0);
        self.clear = clear::Clear::default();
        self.pending_stops.clear();
        self.forget_texts(|_| true);
        // A new thread whose first turn the last brain never stored doesn't exist for this one.
        if !self.durable {
            self.back_to_kumo();
        }
        if let Some(shown) = &mut self.shown {
            shown.run = RunId(0);
        }
        self.drawing.forget_runs();
    }

    /// A delete slot is free.
    pub fn can_delete(&self) -> bool {
        self.deleting.len() + self.gone.len() < MAX_PENDING_DELETES
    }

    /// `thread` holds a delete slot: its delete is unanswered, or turns sent before it are.
    pub(crate) fn holds(&self, thread: ThreadId) -> bool {
        self.deleting.contains(&thread) || self.gone.iter().any(|(gone, _)| *gone == thread)
    }

    /// `holds`, for the shell's tests.
    #[cfg(any(test, feature = "test-support"))]
    pub fn holds_for_tests(&self, thread: ThreadId) -> bool {
        self.holds(thread)
    }

    /// The threads whose delete is unanswered.
    pub fn deleting(&self) -> &[ThreadId] {
        &self.deleting
    }

    /// The user confirmed deleting `thread`: it takes a slot and returns input to Kumo if
    /// this was the target. False when every slot is held or it already holds one.
    pub fn confirm_delete(&mut self, thread: ThreadId) -> bool {
        if !self.can_delete() || self.holds(thread) {
            return false;
        }
        self.deleting.push(thread);
        if self.hold.is_some_and(|hold| hold.thread == Some(thread)) {
            self.cancel_hold();
        }
        self.forget_texts(|owner| owner == Some(thread));
        if self.target == Target::Task(thread) {
            self.back_to_kumo();
        }
        true
    }

    /// The brain answered `thread`'s delete. On a hide or removal, every run up to `last_run`
    /// is fenced before the thread's text goes, and held frames the fence now covers are dropped
    /// with their credit, which this returns. An answer for a thread with no slot is ignored.
    pub fn deleted(&mut self, thread: ThreadId, outcome: Deleted, last_run: Option<RunId>) -> u32 {
        let Some(at) = self.deleting.iter().position(|held| *held == thread) else {
            return 0;
        };
        self.deleting.remove(at);
        if outcome == Deleted::NotHidden {
            return 0;
        }
        self.pending_stops.retain(|_, pending| {
            pending.control_closed |= pending.thread == Some(thread);
            !pending.control_closed || !pending.data_ended
        });
        if self.pending_stops.is_empty() {
            self.pending_stops.clear();
        }
        self.fence = self.fence.max(last_run.unwrap_or_default());
        let fence = self.fence;
        let mut credit = 0_u32;
        self.held.retain(|(message, bytes)| {
            let fenced = run_of(message).is_some_and(|run| run <= fence);
            if fenced {
                credit = credit.saturating_add(*bytes);
            }
            !fenced
        });
        if !self.submitted.is_empty() {
            self.gone.push((thread, self.submitted.len()));
        }
        // A view with no known owner began under a superseded run, so it may be this thread's.
        if self
            .shown
            .as_ref()
            .is_some_and(|shown| shown.thread.is_none_or(|owner| owner == thread))
        {
            self.shown = None;
        }
        if self.live.is_some_and(|live| live.thread == thread) {
            self.live = None;
        }
        credit
    }

    /// Settles a refusal before a run was named. The latest confirmed input may give its
    /// still-owned text back once, for an empty composer. No run or target changes.
    pub fn refused(
        &mut self,
        turn: u32,
        thread: Option<ThreadId>,
        reason: Option<&UserError>,
    ) -> Option<Content> {
        self.refused_turn(turn, thread, reason)
            .filter(|submitted| {
                !submitted.claimed && (submitted.replaces.is_some() || submitted.pictured)
            })?
            .text
    }

    /// Settles a refusal, returning its submission only while it still owns the input.
    fn refused_turn(
        &mut self,
        turn: u32,
        thread: Option<ThreadId>,
        reason: Option<&UserError>,
    ) -> Option<Submitted> {
        let at = self
            .submitted
            .iter()
            .position(|submitted| submitted.turn == turn && submitted.thread == thread)?;
        let submitted = self.submitted.remove(at)?;
        let refusal = match reason.map(UserError::key) {
            Some(ErrorKey::NotRepeatable) => RepeatRefusal::Unrepeatable,
            Some(ErrorKey::ModelUnavailable) => RepeatRefusal::ModelUnavailable,
            _ => RepeatRefusal::Busy,
        };
        self.repeat_answered(turn, Some(refusal));
        let owned = at >= self.cancelled
            && turn == self.turns_sent
            && submitted.revision == self.revision
            && thread == self.thread()
            && thread.is_none_or(|thread| !self.holds(thread));
        self.answered_one(at);
        owned.then_some(submitted)
    }

    /// Only prefixes containing the removed pending entry wait on one fewer.
    fn answered_one(&mut self, at: usize) {
        if at < self.cancelled {
            self.cancelled -= 1;
        }
        for (_, waiting) in &mut self.gone {
            if at < *waiting {
                *waiting -= 1;
            }
        }
        self.gone.retain(|(_, waiting)| *waiting > 0);
    }

    /// A deleted thread's scenes left the visible set; returns the credit of held chunks dropped.
    pub fn remove_scenes(&mut self, scenes: &[SceneId]) -> u32 {
        self.drawing.remove(scenes)
    }

    /// `Scenes` has been applied on this connection, so resent deletes follow it.
    pub fn described(&self) -> bool {
        self.drawing.described()
    }

    /// The link connected, as connection `generation`.
    pub fn connected(&mut self, generation: u64) {
        if self.connection != Some(generation) {
            self.registrations.clear();
        }
        self.choice.connected(generation);
        self.expression = None;
        self.connection = Some(generation);
        self.clear.connected(generation);
        self.erase.connected(generation);
        self.reset_screen_offer();
        self.turns_sent = 0;
        self.tab_changed.0 = 0;
        self.drawing.connected(generation);
    }

    /// What an unanswered privacy request may have removed: it may have committed before its receipt
    /// was lost, so a lost brain gives back no words it covers.
    pub fn unconfirmed(&self) -> Option<Unconfirmed> {
        if self.erase.pending() {
            Some(Unconfirmed::Everything)
        } else {
            self.unconfirmed_main_chat_clear()
                .map(Unconfirmed::MainChat)
        }
    }

    pub(crate) fn discard_unconfirmed_voice_recovery(&self, voice: &mut voice::State) {
        match self.unconfirmed() {
            Some(Unconfirmed::Everything) => voice.forget_recovery(),
            Some(Unconfirmed::MainChat(thread)) => voice.discard_thread_recovery(thread),
            None => {}
        }
    }

    /// The link lost the brain: nothing of the runs it knew can arrive any more, and the turns
    /// it hadn't answered never will be.
    pub fn disconnected(&mut self) {
        self.registrations.clear();
        self.choice.disconnected();
        self.cancel_hold();
        self.hold_cancel = None;
        self.connection = None;
        self.expression = None;
        if let Some(main) = self.unconfirmed_main_chat_clear() {
            let _ = self.discard_main_preview(main);
        }
        self.clear.disconnected();
        self.erase.disconnected();
        self.reset_screen_offer();
        self.detach_preview();
        self.fence = self.fence.max(self.answered);
        if let Some(shown) = &mut self.shown {
            shown.pacing.stopped();
        }
        self.live = None;
        self.moved = None;
        self.replaced = None;
        self.superseded = None;
        self.stopped_by = None;
        self.selected_admission = None;
        self.pending_stops.clear();
        self.ended = None;
        self.main = None;
        self.submitted.clear();
        self.named = None;
        self.recovery = None;
        self.unkept = None;
        self.repeating = None;
        self.cancelled = 0;
        self.held.clear();
        self.gone.clear();
        self.drawing.disconnected();
    }

    /// The brain never kept `run`'s turn; its failure comes next.
    pub fn turn_unkept(&mut self, run: RunId) {
        self.unkept = Some(run);
    }

    /// The brain kept `run`'s turn, so the thread it named for New is made, however the run ends.
    pub fn turn_kept(&mut self, run: RunId) {
        self.durable |= self.selected_admission == Some(run);
    }

    /// A `RunState`. A run newer than any before answers only its matching typed turn once,
    /// fenced or not, and is fenced before any of its output is applied if Esc cancelled that
    /// turn. Only a pending turn at the current revision can adopt a New target's thread.
    /// A `RunState` with the brain's reason: what applying it asks, and the notice to show, which
    /// is withheld once Esc or a delete has fenced the run off. A failure that means the turn
    /// needs sign-in restores its text once before answering, only while its thread and selection are
    /// current, and so does a refusal before the brain kept it, which also returns New's target.
    pub fn apply_run_state(
        &mut self,
        run: RunId,
        thread: ThreadId,
        phase: Phase,
        error: Option<UserError>,
        origin: Option<RunOrigin>,
    ) -> (Applied, Option<UserError>) {
        let applied = self.apply(run, thread, phase, error.as_ref(), origin, Instant::now);
        let notice = error.filter(|_| applied.visible);
        (applied, notice)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn apply_state(
        &mut self,
        run: RunId,
        thread: ThreadId,
        phase: Phase,
        origin: Option<RunOrigin>,
    ) -> Applied {
        self.apply(run, thread, phase, None, origin, Instant::now)
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one state transition preserves input closure and terminal feedback ordering"
    )]
    fn apply(
        &mut self,
        run: RunId,
        thread: ThreadId,
        phase: Phase,
        error: Option<&UserError>,
        origin: Option<RunOrigin>,
        now: impl FnOnce() -> Instant,
    ) -> Applied {
        if self.main_run_cleared(run, thread) {
            return Applied::default();
        }
        let mut applied = Applied::default();
        let newly_named = run > self.answered;
        let disposition = self.owned_disposition(run);
        let stopped = disposition == RunDisposition::Stopped;
        applied.input_ended = [self.live, self.replaced]
            .into_iter()
            .flatten()
            .any(|live| live.run == run && live.data_ended);
        applied.hold =
            self.apply_hold_state(run, thread, phase, origin, disposition, &mut applied.stop);
        if newly_named {
            self.answered = run;
            // A turn sent before its thread's delete never targets it, and shows nothing.
            let deleted = self.holds(thread);
            if deleted {
                self.fence = self.fence.max(run);
            }
            let mut typed = None;
            if let Some(RunOrigin::Typed { turn }) = origin
                && let Some(at) = self.submitted.iter().position(|submitted| {
                    submitted.turn == turn && submitted.thread.is_none_or(|owner| owner == thread)
                })
                && let Some(mut submitted) = self.submitted.remove(at)
            {
                typed = Some((submitted.turn, submitted.revision));
                self.repeat_answered(turn, None);
                if submitted.thread.is_none()
                    && submitted.revision == self.revision
                    && self.target == Target::New
                    && !deleted
                {
                    self.target = if Some(thread) == self.main {
                        Target::Kumo
                    } else {
                        Target::Task(thread)
                    };
                    self.selection_moved();
                }
                let cancelled = at < self.cancelled;
                self.answered_one(at);
                if cancelled {
                    self.fence = self.fence.max(run);
                    applied.stop = Some(ControlToBrain::Stop {
                        run,
                        revealed: Vec::new(),
                    });
                }
                submitted.thread = Some(thread);
                if let Some(stopped) = submitted.replaces {
                    self.stopped_by = Some((stopped, self.addressed(thread)));
                }
                self.named = (run > self.fence).then_some((run, submitted));
            }
            if self.target == Target::Task(thread) && !deleted {
                self.selected_admission = Some(run);
            }
            applied.registration =
                Registration::Named(if stopped || applied.stop.is_some() || deleted {
                    RunDisposition::Stopped
                } else {
                    RunDisposition::Live
                });
            if run > self.fence && !stopped {
                let live = Live {
                    run,
                    thread,
                    typed,
                    spoken: self
                        .hold
                        .filter(|hold| hold.run == Some(run))
                        .map(|hold| (hold.sent, hold.revision)),
                    held: match origin {
                        Some(RunOrigin::Hold { gesture }) => Some(gesture),
                        _ => None,
                    },
                    state_ended: false,
                    data_ended: false,
                    answer: Answer::Writing,
                };
                if let Some(old) = self.live.replace(live) {
                    if old.held.is_some() {
                        self.replaced = Some(old);
                    } else {
                        self.superseded = Some(old);
                    }
                }
            }
        }
        if newly_named {
            self.admit_expression(run, thread);
        }
        self.expression_phase(run, phase, now);
        if phase == Phase::Answering
            && let Some((_, submitted)) = self.named.as_mut().filter(|(named, _)| *named == run)
        {
            submitted.answering = true;
        }
        if matches!(phase, Phase::Answering | Phase::Done) && self.thread() == Some(thread) {
            self.durable = true;
        }
        if phase == Phase::Done
            && self
                .live
                .is_some_and(|live| live.run == run && !live.state_ended)
            && let Some(shown) = self.view(run)
        {
            shown.thread = Some(thread);
            shown.done = true;
        }
        let unkept = phase == Phase::Failed && self.unkept == Some(run);
        if matches!(phase, Phase::Done | Phase::Interrupted | Phase::Failed) {
            self.end(run, |live| live.state_ended = true);
            if let Some(old) = self.superseded.as_mut().filter(|old| old.run == run) {
                old.state_ended = true;
            }
            if let Some(shown) = self.shown.as_mut().filter(|shown| shown.run == run) {
                shown.turn.end();
            }
            // The first terminal state uses the submission up, so a duplicate finds nothing.
            if let Some((_, submitted)) = self.named.take_if(|(named, _)| *named == run)
                && phase == Phase::Failed
                && run > self.fence
                && !stopped
                && submitted.revision == self.revision
                && submitted.thread == Some(thread)
                && self.thread() == Some(thread)
            {
                if !submitted.answering
                    && (unkept
                        || error.is_some_and(|error| {
                            [&UNKEPT[..], &RECONNECT, &UNPROVEN]
                                .iter()
                                .any(|keys| keys.contains(&error.key()))
                        }))
                {
                    applied.restore = submitted.text.filter(|_| !submitted.claimed);
                } else if error.is_some_and(|error| error.actions().contains(&Action::Retry)) {
                    self.recovery = Some((run, submitted));
                }
            }
            // A refusal before any turn was kept means a New target's thread was never made,
            // whichever of its turns the refusal answers; one still owed an answer keeps it.
            let owed = self
                .submitted
                .iter()
                .chain(self.named.as_ref().map(|(_, submitted)| submitted))
                .any(|submitted| submitted.thread == Some(thread));
            if phase == Phase::Failed
                && (unkept || error.is_some_and(|error| UNKEPT.contains(&error.key())))
                && !self.durable
                && self.target == Target::Task(thread)
                && !owed
            {
                self.target = Target::New;
                self.selection_moved();
            }
        }
        if let Some(pending) = self.pending_stops.get_mut(&run) {
            pending.thread.get_or_insert(thread);
        }
        let (credit, input_ended) = self.release(run);
        applied.credit = credit;
        applied.input_ended |= input_ended;
        if matches!(phase, Phase::Done | Phase::Interrupted | Phase::Failed)
            && let Some(pending) = self.pending_stops.get_mut(&run)
        {
            pending.control_closed = true;
            self.retire_stop(run);
        }
        if !stopped && applied.registration == Registration::Named(RunDisposition::Stopped) {
            let _stop = self.stop_owned(RunTail {
                run,
                thread,
                control_closed: matches!(phase, Phase::Done | Phase::Interrupted | Phase::Failed),
                data_ended: applied.input_ended,
            });
        }
        if newly_named && !applied.input_ended {
            if self.registrations.len() == registration_limit() {
                applied.registration = Registration::Invalid;
            } else {
                self.registrations.push_back(run);
            }
        }
        applied.visible = run > self.fence && !stopped;
        applied
    }

    /// A data frame of `bytes` on the pipe. Returns the credit to grant for it now: none while
    /// it's held for its run's first `RunState`.
    pub fn apply_data(&mut self, message: DataToShell, bytes: u32) -> u32 {
        if let DataToShell::RunEnd { run } = &message
            && let Ok(at) = self.registrations.binary_search(run)
        {
            self.registrations.remove(at);
        }
        let run = run_of(&message);
        if run.is_some_and(|run| self.cleared_run_data(run)) {
            return bytes;
        }
        if let DataToShell::RunEnd { run } = &message
            && let Some(pending) = self.pending_stops.get_mut(run)
        {
            pending.data_ended = true;
            self.retire_stop(*run);
        }
        if run.is_some_and(|run| run > self.answered && run > self.fence) {
            self.held.push((message, bytes));
            return 0;
        }
        self.show(message);
        bytes
    }

    /// Applies the held frames whose run is named now, in arrival order, and returns their credit.
    fn release(&mut self, observe_run: RunId) -> (u32, bool) {
        let answered = self.answered;
        let (ready, held): (Vec<_>, Vec<_>) = std::mem::take(&mut self.held)
            .into_iter()
            .partition(|(message, _)| run_of(message).is_none_or(|run| run <= answered));
        self.held = held;
        ready
            .into_iter()
            .fold((0_u32, false), |(credit, ended), (message, bytes)| {
                let ended =
                    ended || matches!(&message, DataToShell::RunEnd { run } if *run == observe_run);
                self.show(message);
                (credit.saturating_add(bytes), ended)
            })
    }

    /// A newer run takes over the view, and anything fenced, cleared or older than the view is
    /// dropped.
    fn show(&mut self, message: DataToShell) {
        match message {
            DataToShell::AssistantText { run, delta } => {
                let retention = self.answer_text;
                if let Some(shown) = self.view(run) {
                    if !delta.is_empty() {
                        shown.speaks.get_or_insert(false);
                    }
                    shown.turn.text(delta.len());
                    shown.pacing.text(shown.turn.reply(), Instant::now());
                    match retention {
                        AnswerText::Tail => {
                            shown.text.push_str(&delta);
                            shown.cut |= keep_end(&mut shown.text, TEXT_KEPT);
                        }
                        AnswerText::HistoryPrefix if !shown.cut => {
                            let room = MAX_PAGE_BYTES - shown.text.len();
                            let end = delta.floor_char_boundary(room.min(delta.len()));
                            shown.text.push_str(&delta[..end]);
                            shown.cut = end < delta.len();
                        }
                        AnswerText::HistoryPrefix => {}
                    }
                    self.answered_from(run);
                }
            }
            DataToShell::StepCommit {
                run,
                scene,
                index,
                step,
            } => {
                if let Some(shown) = self.view(run) {
                    shown.speaks.get_or_insert(false);
                    self.drawing.step(run, scene, index, step);
                    self.answered_from(run);
                }
            }
            DataToShell::RunEnd { run } => self.end_data(run),
            DataToShell::ReplySpeech { run, spoken } => {
                if let Some(shown) = self.view(run) {
                    if spoken {
                        shown.speaks.get_or_insert(true);
                        shown.pacing.spoken();
                    } else {
                        shown.pacing.stopped();
                    }
                }
            }
            DataToShell::ReplySegment {
                run,
                segment,
                text_end,
            } => {
                if let Some(shown) = self.view(run) {
                    shown.pacing.segment(segment, text_end, Instant::now());
                }
            }
            DataToShell::ReplyUnsegmented {
                run,
                text_start,
                text_end,
            } => self.reply_unsegmented(run, text_start..text_end),
            DataToShell::ReplyWritten { run } => {
                if let Some(live) = self.live.as_mut().filter(|live| live.run == run) {
                    live.answer = Answer::Written;
                }
            }
            DataToShell::ReplyMood { run, mood } => self.apply_expression(run, mood),
            DataToShell::Work { run, work } => {
                if let Some(shown) = self.view(run) {
                    shown.turn.work(work);
                    self.answered_from(run);
                }
            }
            DataToShell::IssueCard(_)
            | DataToShell::IssueCardRead { .. }
            | DataToShell::IssueCardsDone { .. }
            | DataToShell::IssueReview { .. }
            | DataToShell::HoldWords { .. }
            | DataToShell::HoldStored { .. }
            | DataToShell::EventsChanged { .. }
            | DataToShell::ThreadList { .. }
            | DataToShell::TaskPage { .. }
            | DataToShell::Page { .. }
            | DataToShell::PageFailed { .. }
            | DataToShell::ScenePreview { .. }
            | DataToShell::SceneSnapshot { .. }
            | DataToShell::ScenesRemoved { .. }
            | DataToShell::ScenesReplaced { .. }
            | DataToShell::SceneBegin { .. }
            | DataToShell::SceneStepCommit { .. }
            | DataToShell::SceneSnapshotV1 { .. }
            | DataToShell::SceneCutApplied { .. }
            | DataToShell::SceneEnd { .. }
            | DataToShell::Models { .. }
            | DataToShell::Transcript(_)
            | DataToShell::SegmentQueued { .. }
            | DataToShell::SpeechPcm(_) => {
                // shortcut: Presence consumes v1 frames through Presenter first; B3 removes placeholder routing.
                // Presence hands the catalog to Settings, so it never reaches here.
                // shortcut: voice frames are credited and dropped until slice 7's PR 6 plays them.
            }
        }
    }

    fn end_data(&mut self, run: RunId) {
        self.end_expression_data(run);
        self.end(run, |live| live.data_ended = true);
        if let Some(shown) = self.shown.as_mut().filter(|shown| shown.run == run) {
            shown.pacing.ended();
        }
    }

    fn reply_unsegmented(&mut self, run: RunId, range: std::ops::Range<u32>) {
        if matches!(self.answer_text, AnswerText::HistoryPrefix)
            && self.shown.as_ref().is_some_and(|shown| shown.run == run)
            && let Some(shown) = self.view(run)
        {
            shown.pacing.unsegmented(range, &shown.text);
        }
    }

    /// Output of the live run of the target thread proves the thread stored, since a run's
    /// engine starts only once its turn is; an older run's output proves nothing.
    fn answered_from(&mut self, run: RunId) {
        if self
            .live
            .is_some_and(|live| live.run == run && self.thread() == Some(live.thread))
        {
            self.durable = true;
        }
    }

    /// Marks one of `run`'s two endings; the live run, or the hold's run it replaced, settles
    /// once both are in, and an older run's ending never touches a newer one.
    fn end(&mut self, run: RunId, mark: impl FnOnce(&mut Live)) {
        let slot = if self.replaced.is_some_and(|live| live.run == run) {
            &mut self.replaced
        } else {
            &mut self.live
        };
        if let Some(live) = slot.as_mut().filter(|live| live.run == run) {
            mark(live);
            if live.state_ended && live.data_ended {
                *slot = None;
                self.ended = Some(run);
            }
        }
    }

    /// The view `run`'s data goes to, if it isn't fenced or older than the view.
    fn view(&mut self, run: RunId) -> Option<&mut Shown> {
        if self.output_fenced(run) || self.shown.as_ref().is_some_and(|shown| run < shown.run) {
            return None;
        }
        if self.shown.as_ref().is_none_or(|shown| run > shown.run) {
            let thread = self
                .live
                .filter(|live| live.run == run)
                .map(|live| live.thread);
            let mut shown = Shown {
                run,
                thread,
                ..Shown::default()
            };
            if self.ended == Some(run)
                || [self.live, self.replaced, self.superseded]
                    .into_iter()
                    .flatten()
                    .any(|live| live.run == run && live.state_ended)
            {
                shown.turn.end();
            }
            self.shown = Some(shown);
            self.detached_shown_thread = None;
        }
        self.shown.as_mut()
    }
}

fn run_of(message: &DataToShell) -> Option<RunId> {
    match message {
        DataToShell::AssistantText { run, .. }
        | DataToShell::Work { run, .. }
        | DataToShell::ReplySpeech { run, .. }
        | DataToShell::ReplySegment { run, .. }
        | DataToShell::ReplyUnsegmented { run, .. }
        | DataToShell::ReplyWritten { run }
        | DataToShell::ReplyMood { run, .. }
        | DataToShell::StepCommit { run, .. }
        | DataToShell::RunEnd { run }
        | DataToShell::SegmentQueued { run, .. } => Some(*run),
        DataToShell::Transcript(transcript) => Some(transcript.run),
        DataToShell::SpeechPcm(pcm) => Some(pcm.run),
        DataToShell::ThreadList { .. }
        | DataToShell::TaskPage { .. }
        | DataToShell::Page { .. }
        | DataToShell::PageFailed { .. }
        | DataToShell::ScenePreview { .. }
        | DataToShell::SceneSnapshot { .. }
        | DataToShell::ScenesRemoved { .. }
        | DataToShell::ScenesReplaced { .. }
        | DataToShell::SceneBegin { .. }
        | DataToShell::SceneStepCommit { .. }
        | DataToShell::SceneSnapshotV1 { .. }
        | DataToShell::SceneCutApplied { .. }
        | DataToShell::SceneEnd { .. } => {
            // shortcut: Presence consumes v1 frames through Presenter first; B3 removes placeholder routing.
            None
        }
        DataToShell::Models { .. }
        | DataToShell::IssueCard(_)
        | DataToShell::IssueCardRead { .. }
        | DataToShell::IssueCardsDone { .. }
        | DataToShell::IssueReview { .. }
        | DataToShell::HoldWords { .. }
        | DataToShell::HoldStored { .. }
        | DataToShell::EventsChanged { .. } => None,
    }
}

/// Drops the start of `text` so at most `max` bytes stay, cutting at a character boundary.
fn keep_end(text: &mut String, max: usize) -> bool {
    if text.len() <= max {
        return false;
    }
    let mut cut = text.len() - max;
    while !text.is_char_boundary(cut) {
        cut += 1;
    }
    text.drain(..cut);
    true
}

#[cfg(test)]
mod choice_tests;

#[cfg(test)]
mod claimed_tests;

#[cfg(test)]
mod delete_tests;

#[cfg(test)]
mod drawing_retry_tests;

#[cfg(test)]
mod focus_tests;

#[cfg(test)]
mod pictured_tests;

#[cfg(test)]
mod recovery_tests;

#[cfg(test)]
mod repeat_tests;

#[cfg(test)]
mod tests;

#[cfg(test)]
#[path = "runs_hold_tests.rs"]
mod hold_tests;
