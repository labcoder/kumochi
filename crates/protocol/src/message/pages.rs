//! Content-bearing page records deliberately omit user content from `Debug`.

use std::fmt;

use serde::{Deserialize, Serialize};

use super::{AppName, ModelChoice, RunId, ThreadId, ThreadKind};

/// One stored event, ordered within a thread by its id.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct EventId(pub u64);

/// The last thread sent: in descending updated-time and id order, or for a search, in rank
/// and descending id order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadCursor {
    /// Unix milliseconds when the thread last changed.
    pub updated_ms: i64,
    /// Breaks timestamp and rank ties.
    pub id: ThreadId,
    /// A search's rank for the thread, as `f64` bits compared exactly; 0 for the plain list.
    pub rank_bits: u64,
}

/// Which list to read and where to continue it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PageOf {
    /// Live threads, or phrase matches when search words are present.
    Threads {
        /// User content, never diagnostic text.
        search: Option<String>,
        /// The previous page's continuation key.
        after: Option<ThreadCursor>,
    },
    /// A live thread's events, newest first.
    Events {
        /// The thread to read.
        thread: ThreadId,
        /// The previous page's oldest id.
        before: Option<EventId>,
    },
    /// A live thread's nearest newer events, with an exclusive lower bound.
    EventsAfter {
        /// The thread to read.
        thread: ThreadId,
        /// The newest event already held by the reader.
        after: EventId,
    },
    /// Live tasks only, never Kumo's chat, in the threads list's order, answered by
    /// [`DataToShell::TaskPage`](super::DataToShell::TaskPage) with totals over every match.
    Tasks {
        /// Phrase words, or none for every task. User content, never diagnostic text.
        search: Option<String>,
        /// Where the page starts.
        seek: TaskSeek,
    },
}

/// Where a task page starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TaskSeek {
    /// The list's first tasks.
    First,
    /// The tasks right after this edge, which is not repeated.
    After(TaskEdge),
    /// The tasks right before this edge, which is not repeated, still in list order.
    Before(TaskEdge),
}

/// One end of a sent task page, valid only while its list still reads as the same result.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskEdge {
    /// The sent task at this end.
    pub key: ThreadCursor,
    /// The list result the page came from: a digest of every task's id and order key.
    pub revision: u64,
}

/// A task page, or why there is none.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TaskResult {
    /// The tasks from the seek.
    Window {
        /// Tasks in list order. An empty page has no edges.
        tasks: Vec<ThreadRow>,
        /// Read the tasks before this page from this edge, or none come before it.
        previous: Option<TaskEdge>,
        /// Read the tasks after this page from this edge, or none follow it.
        next: Option<TaskEdge>,
        /// The whole list's tasks by state, from the same read.
        totals: TaskTotals,
    },
    /// The list no longer reads as the seek's result, so the reader starts again from First.
    Changed,
    /// The search matches more than one read goes through, so it lists nothing: the reader asks
    /// for more words.
    Narrow,
}

/// A task list's tasks by saved state, over every task it holds, not only those on the page.
/// One store read gives the page and these, so they agree.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskTotals {
    /// Awake tasks whose saved state is Needs you.
    pub needs_you: u32,
    /// Awake tasks whose latest saved run completed and wasn't opened since.
    pub done: u32,
    /// Every other awake task.
    pub earlier: u32,
    /// Tasks with no real activity for over [`TaskFact::QUIET_MS`].
    pub sleeping: u32,
    /// The one admitted working task, when this list holds it. It stays in its saved bucket
    /// above; a reader that shows it as Working moves it there. A reader reads the page again
    /// only when this names a different run than its newest announcement, or when a committed
    /// change invalidates the list; `None` is not evidence that the task stopped, since a list
    /// that excludes it reports none too.
    ///
    /// The payload is positional, so this field's place between `sleeping` and `as_of_ms` is part
    /// of the wire: a later field goes after `as_of_ms`, never between existing ones, unless the
    /// payload is versioned on purpose. An optional field is not a compatibility story, since an
    /// old reader doesn't skip what it doesn't know; the task-page fixture pins both layouts.
    pub working: Option<TaskWorking>,
    /// Unix milliseconds the states were read at, which a page's task facts share.
    pub as_of_ms: i64,
}

impl fmt::Debug for PageOf {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Threads { after, .. } => f
                .debug_struct("Threads")
                .field("after", after)
                .finish_non_exhaustive(),
            Self::Events { thread, before } => f
                .debug_struct("Events")
                .field("thread", thread)
                .field("before", before)
                .finish(),
            Self::EventsAfter { thread, after } => f
                .debug_struct("EventsAfter")
                .field("thread", thread)
                .field("after", after)
                .finish(),
            Self::Tasks { seek, .. } => f
                .debug_struct("Tasks")
                .field("seek", seek)
                .finish_non_exhaustive(),
        }
    }
}

/// A live thread's list row.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadRow {
    /// Its store id.
    pub id: ThreadId,
    /// User content, never diagnostic text.
    pub title: String,
    /// Unix milliseconds when it last changed.
    pub updated_ms: i64,
    /// The main thread or a task; the shell labels the main thread from its settings, since its
    /// stored title is empty.
    pub kind: ThreadKind,
    /// The stored model and effort, even one the catalog no longer offers.
    pub choice: Option<ModelChoice>,
    /// Saved task facts as of this page read; absent for Kumo’s chat.
    pub task: Option<TaskFact>,
    /// User content: the first line of a listed task's last message as plain text, at most
    /// [`MAX_LAST_LINE_BYTES`]. Empty for Kumo's chat, a task with no message, and the bar's notice.
    pub last_line: String,
    /// The app a listed task was started from, a label that permits nothing. `None` for Kumo's
    /// chat, a task started another way, and the bar's notice.
    pub app: Option<AppName>,
}

/// The most bytes of [`ThreadRow::last_line`].
pub const MAX_LAST_LINE_BYTES: usize = 200;

/// The working task as one task list holds it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskWorking {
    /// The admitted task and run.
    pub task: WorkingTask,
    /// The state it's saved in, which the list's totals still count it in.
    pub saved: TaskState,
}

/// How many awake tasks need you and how many sleep, over every live task.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskCounts {
    /// Awake tasks whose saved state is Needs you.
    pub needs_you: u32,
    /// Tasks with no real activity for over [`TaskFact::QUIET_MS`].
    pub sleeping: u32,
}

impl fmt::Debug for ThreadRow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ThreadRow")
            .field("id", &self.id)
            .field("updated_ms", &self.updated_ms)
            .field("kind", &self.kind)
            .field("choice", &self.choice)
            .finish_non_exhaustive()
    }
}

/// The task and exact run named by an admission or replacement warning.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkingTask {
    /// The working task, never Kumo's chat.
    pub thread: ThreadId,
    /// The exact admitted run.
    pub run: RunId,
}

/// The latest saved facts for a task, independent of any live run announcement.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskFact {
    /// The task's latest stored run, if it has started one.
    pub latest_run: Option<TaskRun>,
    /// Unix milliseconds of the last real run or conversation activity.
    pub last_activity_ms: i64,
    /// Derived on the read, never written as task state.
    pub state: TaskState,
}

impl TaskFact {
    /// A task sleeps strictly after this many milliseconds without real activity.
    pub const QUIET_MS: i64 = 5 * 24 * 60 * 60 * 1_000;
}

/// A saved run reference and its stored outcome.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskRun {
    /// Its store id.
    pub id: RunId,
    /// The persisted outcome, even when the task has aged into Sleeping.
    pub outcome: TaskRunOutcome,
}

/// The stored run's outcome. Active is not evidence that a task is Working.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TaskRunOutcome {
    /// The store has no terminal outcome for this run.
    Active,
    /// The run completed.
    Done,
    /// The run was stopped before it completed.
    Interrupted,
    /// The run failed, including one recovered after a crash.
    Failed,
}

/// What persisted evidence alone can say about a task.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TaskState {
    /// No saved completion or explicit need for attention.
    Earlier,
    /// A saved interruption or failure needs attention.
    NeedsYou,
    /// The latest saved run completed.
    Done,
    /// Its last real activity was over five days ago.
    Sleeping,
}

/// A connection failure recorded for a user turn with known delivery evidence.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryFailure {
    /// The closed connection reason, not provider text.
    pub cause: HistoryFailureCause,
    /// Evidence recorded at the original attempt, not inferred on read.
    pub delivery: DeliveryProof,
}

/// Connection failures that can be named in saved history.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum HistoryFailureCause {
    /// The `ChatGPT` plan connection requires sign-in again.
    ChatGptSignIn,
    /// The `ChatGPT` plan reached its usage limit.
    ChatGptUsageLimit,
    /// Anthropic refused the configured key.
    AnthropicKeyRejected,
    /// The Anthropic account ran out of credit.
    AnthropicCredit,
    /// Claude Code confirmed it was signed out.
    ClaudeCodeSignedOut,
    /// The session's model request budget ran out.
    LiveBudgetSpent,
    /// The turn was refused with no cause of its own to name: by Kumochi before any request could
    /// carry it, or whole by the provider. The delivery says which.
    Refused,
    /// Anthropic runs the chosen model only where data is kept for 30 days. Appended.
    AnthropicRetention,
    /// A newer turn replaced the turn before any request could carry it. Appended.
    Replaced,
    /// The user stopped the turn before any request could carry it. Appended.
    Stopped,
    /// Nothing answered at the model server on this computer. Appended, as are the five after it.
    LocalNotAnswering,
    /// The model server on this computer no longer lists the model.
    LocalModelGone,
    /// The message alone is too long for the model on this computer.
    LocalTooLong,
    /// The model runs on Ollama's servers, not on this computer.
    LocalRemote,
    /// The Ollama on this computer is too old to answer.
    LocalOllamaOld,
    /// The local model the conversation started with isn't the one there now.
    LocalMoved,
    /// `ChatGPT` couldn't be reached, so nothing was sent. Appended.
    ChatGptUnreachable,
    /// Anthropic couldn't be reached, so nothing was sent. Appended.
    AnthropicUnreachable,
    /// The plan can't be used right now.
    ChatGptPlanOffline,
    /// The app route or requested capability isn't supported.
    ChatGptUnsupported,
    /// The request was invalid.
    ChatGptInvalid,
    /// An organization or workspace reached its spending limit.
    AnthropicSpendLimit,
    /// The account needs billing attention.
    AnthropicBilling,
    /// The key lacks permission for this request.
    AnthropicPermission,
    /// The message exceeds the request size limit.
    AnthropicTooLarge,
    /// The request was invalid.
    AnthropicInvalid,
    /// The provider is overloaded.
    AnthropicBusy,
    /// Billing needs attention.
    ClaudeCodeBilling,
    /// The sign-in wasn't accepted; sign-out isn't confirmed.
    ClaudeCodeAuth,
    /// Access was denied for this account.
    ClaudeCodeAccess,
    /// A usage limit was reached.
    ClaudeCodeRateLimited,
    /// The request was invalid.
    ClaudeCodeInvalid,
    /// The provider is overloaded.
    ClaudeCodeOverloaded,
    /// The account isn't eligible to use its plan here.
    PlanUnavailable,
    /// The app's authorization was refused.
    AccountMisconfigured,
    /// The provider is limiting requests for this key.
    AnthropicRateLimited,
}

impl HistoryFailureCause {
    /// A temporary refusal the same request may get past later without a change.
    #[must_use]
    pub const fn temporary(self) -> bool {
        matches!(
            self,
            Self::ChatGptPlanOffline
                | Self::AnthropicRateLimited
                | Self::AnthropicBusy
                | Self::ClaudeCodeRateLimited
                | Self::ClaudeCodeOverloaded
        )
    }
}

/// What is known about a saved failure's delivery.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DeliveryProof {
    /// The request never left the app.
    NotSent,
    /// The provider explicitly rejected the first request after receiving it, before any answer
    /// or accepted effect.
    NotAccepted,
    /// An answer was received but broke off.
    PartialAnswer,
    /// Nothing proves what became of the request; only the cause is known.
    Unproven,
}

/// What a stored event records.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PageEventKind {
    /// The user's turn.
    User,
    /// The assistant's stored text.
    AssistantText,
    /// A committed drawing step.
    SceneStep,
    /// An issue draft or outcome, read back by its durable draft id.
    Issue {
        /// The durable action to read back.
        draft: super::DraftId,
    },
    /// Kumo's note that a task was deleted. Its text is empty: the note keeps no title.
    TaskDeleted,
    /// The stored drawing is not reconstructed in history; this is not a live scene failure.
    NoVisual {
        /// The scene identified by the stored step, not a provider call id.
        scene: super::SceneId,
    },
    /// The user's turn of a screen hold, with what the hold carried into it. A picture here is the
    /// receipt that a request carrying it may have left the machine; one not yet sent reads as
    /// `User`. Appended.
    HeldTurn {
        /// The image, or why not.
        screen: super::HeldScreen,
    },
    /// A user turn whose run is stored as failed, including after crash recovery.
    /// Says nothing about delivery or whether retrying would be safe.
    FailedUser,
    /// A failed run's held turn, with its original screen metadata.
    FailedHeldTurn {
        /// The image, or why not.
        screen: super::HeldScreen,
    },
    /// A failed user turn, or one replaced before it was sent, with a known reason and delivery
    /// evidence.
    ConnectionFailed {
        /// The recorded outcome.
        failure: HistoryFailure,
        /// The original held-screen status, if this was a screen hold.
        screen: Option<super::HeldScreen>,
    },
    /// A repair note, separate from the reply.
    Note,
    /// A settled tool call, without arguments or results.
    ToolCall {
        /// The run-local call number.
        call: u32,
        /// The known tool kind.
        tool: super::Tool,
        /// What the caller was told.
        outcome: super::CallOutcome,
    },
    /// A failed user turn that a later turn repeated, with what it was stored with. Appended.
    Repeated {
        /// How the later turn repeated it.
        how: RepeatHow,
        /// Its recorded failure, as [`PageEventKind::ConnectionFailed`] carries one.
        failure: Option<HistoryFailure>,
        /// What a hold carried into it, as the page reads it; `None` for a typed turn.
        screen: Option<super::HeldScreen>,
    },
    /// The user's model choice committed for this conversation: Kumo's default in Kumo's chat,
    /// or a task's own; `None` when a task went back to Kumo's default. Appended.
    ModelChanged {
        /// What was chosen.
        choice: Option<super::ModelChoice>,
    },
    /// Kumo's note, after the user's turn in Kumo's chat, that the turn's run stopped a working
    /// task. It names the task and its stopped run by id only: no title, which a reader looks up.
    /// Appended.
    TaskStopped {
        /// The stopped task.
        thread: ThreadId,
        /// Its run that the turn replaced.
        run: RunId,
    },
    /// The turn after it doesn't carry the ones just before it, which were for a model on this
    /// computer. Appended.
    TurnsLeftOut,
    /// A failed user turn written for a model on this computer, which the user sent on to a cloud
    /// model that never got it, or one a cloud model couldn't take that fell back to the model on
    /// this computer. Sent again to a cloud model, it needs their yes again. Appended.
    FailedLocal {
        /// Its recorded failure, as [`PageEventKind::ConnectionFailed`] carries one.
        failure: Option<HistoryFailure>,
    },
    /// Older turns no longer fit the context of the model on this computer that answers here.
    /// Appended.
    OlderLeftOut,
    /// The cloud model provably never got the turn before it, or refused it before any answer, so
    /// the model on this computer took it. Appended.
    FellBack {
        /// What stopped the cloud model.
        why: FallbackReason,
        /// The connection that was to answer.
        from: super::ConnectionKind,
        /// The model on this computer, as its picker shows it.
        model: super::ModelName,
        /// The turn was held to share the screen, and went on without its screenshot.
        without_screen: bool,
    },
}

/// Why a turn went to the model on this computer instead of the chosen cloud one. The store keeps
/// these names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FallbackReason {
    /// The connection is signed out, or its sign-in or saved key can't be used, though the account may
    /// still show as signed in.
    SignedOut,
    /// The plan's usage limit was reached.
    PlanUsedUp,
    /// The account's plan can't be used here, or wasn't turned on.
    PlanUnavailable,
    /// The provider refused the key.
    KeyRefused,
    /// The key's account is out of credit.
    OutOfCredit,
    /// No connection to the provider could be opened.
    Unreachable,
    /// The provider turned this message away for an outage or a rate limit.
    Outage,
    /// Claude Code can't be started.
    NotWorking,
    /// The provider wasn't available before the turn was sent, and nothing says more: it may have
    /// answered something else with a reply nobody could use. Appended.
    Unavailable,
    /// The key lacks permission for this request.
    AnthropicPermission,
    /// The account needs billing attention.
    AnthropicBilling,
    /// An organization or workspace reached its spending limit.
    AnthropicSpendLimit,
    /// A newer build recorded a reason this build does not know.
    #[serde(other)]
    Unknown,
}

/// How a failed user turn may be sent again, from the delivery its run recorded.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RepeatHow {
    /// It never left the machine, or the provider refused it with no cause to fix: the same
    /// words go again.
    TryAgain,
    /// It may have been read: the same words go as a new question.
    AskAgain,
}

impl RepeatHow {
    /// The same decision for the newest chat row and the store that authorizes the repeat.
    #[must_use]
    pub fn offered(failure: Option<HistoryFailure>) -> Option<Self> {
        use HistoryFailureCause as Cause;
        let Some(HistoryFailure { cause, delivery }) = failure else {
            return Some(Self::AskAgain);
        };
        if delivery == DeliveryProof::NotSent {
            return Some(Self::TryAgain);
        }
        match cause {
            cause if cause.temporary() || cause == Cause::Refused => {}
            Cause::Replaced
            | Cause::Stopped
            | Cause::ChatGptUsageLimit
            | Cause::LocalNotAnswering
            | Cause::LocalModelGone
            | Cause::LocalTooLong
            | Cause::LocalRemote
            | Cause::LocalOllamaOld
            | Cause::LocalMoved
            | Cause::LiveBudgetSpent
            | Cause::ChatGptUnreachable
            | Cause::AnthropicUnreachable
                if delivery != DeliveryProof::NotAccepted => {}
            _ => return None,
        }
        Some(match delivery {
            DeliveryProof::NotSent | DeliveryProof::NotAccepted => Self::TryAgain,
            DeliveryProof::PartialAnswer | DeliveryProof::Unproven => Self::AskAgain,
        })
    }
}

/// An event as the thread panel reads it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PageEvent {
    /// Its store id.
    pub id: EventId,
    /// Unix milliseconds when the event was stored, for display rather than ordering.
    pub created_ms: i64,
    /// The run it belongs to, when present.
    pub run: Option<RunId>,
    /// What it records.
    pub kind: PageEventKind,
    /// User content, never diagnostic text.
    pub text: String,
    /// The frame budget cut the text at a character boundary.
    pub cut: bool,
    /// The person typed or spoke the text. False for every event that isn't their message, for a
    /// message Kumochi composed, and for one stored before the store kept this.
    pub written: bool,
}

impl fmt::Debug for PageEvent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PageEvent")
            .field("id", &self.id)
            .field("run", &self.run)
            .field("kind", &self.kind)
            .field("cut", &self.cut)
            .field("written", &self.written)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::message::{DataToBrain, DataToShell, Effort, ModelSlug, ThreadOp};

    #[test]
    fn history_unavailable_appends_its_tag_and_round_trips_a_bounded_page() {
        use crate::frame::{self, Pipe};
        use crate::message::{ControlToShell, DraftId, SceneId};

        for (tag, kind) in [
            PageEventKind::User,
            PageEventKind::AssistantText,
            PageEventKind::SceneStep,
            PageEventKind::Issue { draft: DraftId(9) },
            PageEventKind::TaskDeleted,
            PageEventKind::NoVisual {
                scene: SceneId(u64::MAX),
            },
            PageEventKind::HeldTurn {
                screen: crate::message::HeldScreen::Attached,
            },
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(
                usize::from(postcard::to_allocvec(&kind).expect("encodes")[0]),
                tag
            );
        }
        assert_eq!(
            postcard::to_allocvec(&ControlToShell::NoVisual { run: RunId(1) })
                .expect("legacy control")[0],
            10
        );
        let page = DataToShell::Page {
            request: u32::MAX,
            thread: ThreadId(u64::MAX),
            events: vec![
                PageEvent {
                    id: EventId(u64::MAX),
                    created_ms: i64::MAX,
                    run: Some(RunId(u64::MAX)),
                    kind: PageEventKind::NoVisual {
                        scene: SceneId(u64::MAX)
                    },
                    text: String::new(),
                    cut: false,
                    written: true,
                };
                crate::message::MAX_PAGE_ROWS
            ],
            next: Some(EventId(u64::MAX)),
        };
        let encoded = frame::encode(&page, Pipe::Data).expect("bounded Page frame");
        assert_eq!(
            encoded.len(),
            frame::HEADER_LEN + 1 + 5 + 10 + 1 + 50 * 45 + 11
        );
        assert!(
            encoded.len() <= crate::message::MAX_PAGE_BYTES,
            "the new scene identity is charged within the page frame cap"
        );
        assert_eq!(
            frame::read::<DataToShell>(&mut encoded.as_slice(), Pipe::Data).expect("decoded Page"),
            Some(page)
        );
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "one table of every saved failure kind and its exact bytes"
    )]
    fn saved_failure_kinds_append_their_wire_tags_and_round_trip() {
        use crate::frame::{self, Pipe};
        use crate::message::HeldScreen;

        let kinds = [
            (PageEventKind::FailedUser, &[7][..]),
            (
                PageEventKind::FailedHeldTurn {
                    screen: HeldScreen::Screen,
                },
                &[8, 3],
            ),
            (
                PageEventKind::FailedHeldTurn {
                    screen: HeldScreen::Unsent,
                },
                &[8, 4],
            ),
            (
                PageEventKind::ConnectionFailed {
                    failure: HistoryFailure {
                        cause: HistoryFailureCause::ChatGptSignIn,
                        delivery: DeliveryProof::NotSent,
                    },
                    screen: None,
                },
                &[9, 0, 0, 0],
            ),
            (
                PageEventKind::ConnectionFailed {
                    failure: HistoryFailure {
                        cause: HistoryFailureCause::AnthropicKeyRejected,
                        delivery: DeliveryProof::NotAccepted,
                    },
                    screen: Some(HeldScreen::Screen),
                },
                &[9, 2, 1, 1, 3],
            ),
            (
                PageEventKind::ConnectionFailed {
                    failure: HistoryFailure {
                        cause: HistoryFailureCause::ClaudeCodeSignedOut,
                        delivery: DeliveryProof::PartialAnswer,
                    },
                    screen: None,
                },
                &[9, 4, 2, 0],
            ),
            (
                PageEventKind::ConnectionFailed {
                    failure: HistoryFailure {
                        cause: HistoryFailureCause::LiveBudgetSpent,
                        delivery: DeliveryProof::Unproven,
                    },
                    screen: None,
                },
                &[9, 5, 3, 0],
            ),
            (
                PageEventKind::ConnectionFailed {
                    failure: HistoryFailure {
                        cause: HistoryFailureCause::Refused,
                        delivery: DeliveryProof::NotSent,
                    },
                    screen: None,
                },
                &[9, 6, 0, 0],
            ),
            (
                PageEventKind::ConnectionFailed {
                    failure: HistoryFailure {
                        cause: HistoryFailureCause::AnthropicRetention,
                        delivery: DeliveryProof::NotAccepted,
                    },
                    screen: None,
                },
                &[9, 7, 1, 0],
            ),
            (
                PageEventKind::ConnectionFailed {
                    failure: HistoryFailure {
                        cause: HistoryFailureCause::Replaced,
                        delivery: DeliveryProof::NotSent,
                    },
                    screen: None,
                },
                &[9, 8, 0, 0],
            ),
            (
                PageEventKind::ConnectionFailed {
                    failure: HistoryFailure {
                        cause: HistoryFailureCause::Stopped,
                        delivery: DeliveryProof::NotSent,
                    },
                    screen: None,
                },
                &[9, 9, 0, 0],
            ),
            (
                PageEventKind::ConnectionFailed {
                    failure: HistoryFailure {
                        cause: HistoryFailureCause::LocalNotAnswering,
                        delivery: DeliveryProof::NotSent,
                    },
                    screen: None,
                },
                &[9, 10, 0, 0],
            ),
            (
                PageEventKind::ConnectionFailed {
                    failure: HistoryFailure {
                        cause: HistoryFailureCause::LocalMoved,
                        delivery: DeliveryProof::NotSent,
                    },
                    screen: None,
                },
                &[9, 15, 0, 0],
            ),
            (
                PageEventKind::ConnectionFailed {
                    failure: HistoryFailure {
                        cause: HistoryFailureCause::ChatGptUnreachable,
                        delivery: DeliveryProof::NotSent,
                    },
                    screen: None,
                },
                &[9, 16, 0, 0],
            ),
            (
                PageEventKind::ConnectionFailed {
                    failure: HistoryFailure {
                        cause: HistoryFailureCause::AnthropicUnreachable,
                        delivery: DeliveryProof::NotSent,
                    },
                    screen: None,
                },
                &[9, 17, 0, 0],
            ),
        ];
        let events = kinds
            .into_iter()
            .zip(1..)
            .map(|((kind, bytes), id)| {
                assert_eq!(postcard::to_allocvec(&kind).expect("kind"), bytes);
                PageEvent {
                    id: EventId(id),
                    created_ms: 0,
                    run: Some(RunId(id)),
                    kind,
                    text: "user text".to_owned(),
                    cut: false,
                    written: false,
                }
            })
            .collect();
        let page = DataToShell::Page {
            request: 1,
            thread: ThreadId(1),
            events,
            next: None,
        };
        let encoded = frame::encode(&page, Pipe::Data).expect("page");
        assert_eq!(
            frame::read::<DataToShell>(&mut encoded.as_slice(), Pipe::Data).expect("decoded page"),
            Some(page)
        );
    }

    #[test]
    fn a_repeat_needs_both_the_right_cause_and_the_right_delivery() {
        use DeliveryProof::{NotAccepted, NotSent, PartialAnswer, Unproven};
        use HistoryFailureCause as Cause;
        use RepeatHow::{AskAgain, TryAgain};

        for (cause, delivery, offer) in [
            (Cause::ChatGptSignIn, NotSent, Some(TryAgain)),
            (Cause::ChatGptUsageLimit, NotAccepted, None),
            (Cause::ChatGptUsageLimit, PartialAnswer, Some(AskAgain)),
            (Cause::ChatGptUsageLimit, Unproven, Some(AskAgain)),
            (Cause::AnthropicSpendLimit, NotAccepted, None),
            (Cause::AnthropicSpendLimit, Unproven, None),
            (Cause::AnthropicRateLimited, NotAccepted, Some(TryAgain)),
            (Cause::AnthropicRateLimited, PartialAnswer, Some(AskAgain)),
            (Cause::ClaudeCodeBilling, PartialAnswer, None),
            (Cause::ClaudeCodeRateLimited, Unproven, Some(AskAgain)),
        ] {
            let failure = HistoryFailure { cause, delivery };
            assert_eq!(RepeatHow::offered(Some(failure)), offer, "{failure:?}");
        }
    }

    #[test]
    fn a_model_change_appends_its_tag_and_round_trips() {
        let choice = ModelChoice {
            model: ModelSlug::new("gpt-6.2-sol").expect("valid"),
            effort: Effort::High,
            connection: crate::message::ConnectionKind::ChatGpt,
        };
        let chosen = PageEventKind::ModelChanged {
            choice: Some(choice),
        };
        let encoded = postcard::to_allocvec(&chosen).expect("chosen");
        assert_eq!(&encoded[..3], &[13, 1, 11]);
        assert_eq!(&encoded[3..14], b"gpt-6.2-sol");
        assert_eq!(
            postcard::from_bytes::<PageEventKind>(&encoded).expect("decoded"),
            chosen
        );
        assert_eq!(
            postcard::to_allocvec(&PageEventKind::ModelChanged { choice: None }).expect("cleared"),
            [13, 0]
        );
    }

    #[test]
    fn a_task_page_appends_its_tags_and_round_trips_without_its_words_in_debug() {
        use crate::frame::Pipe;
        use crate::tap::{Direction, Record};

        let edge = TaskEdge {
            key: ThreadCursor {
                updated_ms: 5,
                id: ThreadId(7),
                rank_bits: 0,
            },
            revision: 300,
        };
        for (seek, tail) in [
            (TaskSeek::First, &[0][..]),
            (TaskSeek::After(edge), &[1, 10, 7, 0, 0xac, 2]),
            (TaskSeek::Before(edge), &[2, 10, 7, 0, 0xac, 2]),
        ] {
            let request = PageOf::Tasks {
                search: Some("needle".to_owned()),
                seek,
            };
            let mut bytes = vec![3, 1, 6];
            bytes.extend_from_slice(b"needle");
            bytes.extend_from_slice(tail);
            assert_eq!(postcard::to_allocvec(&request).expect("request"), bytes);
            assert_eq!(postcard::from_bytes::<PageOf>(&bytes), Ok(request.clone()));
            let shown = format!(
                "{:?}",
                DataToBrain::PageRequest {
                    request: 1,
                    page: request
                }
            );
            assert!(!shown.contains("needle"), "{shown}");
            assert!(!shown.contains(&format!("{:?}", b"needle")), "{shown}");
        }
        let working = TaskWorking {
            task: WorkingTask {
                thread: ThreadId(7),
                run: RunId(9),
            },
            saved: TaskState::Earlier,
        };
        // The totals are positional, so both layouts are pinned: an absent `working` is no bytes
        // where a present one is four, and the timestamp after it stays nonzero either way.
        let totals = |working| TaskTotals {
            needs_you: 1,
            done: 2,
            earlier: 3,
            sleeping: 4,
            working,
            as_of_ms: 5,
        };
        let window = |working| DataToShell::TaskPage {
            request: 9,
            result: TaskResult::Window {
                tasks: Vec::new(),
                previous: None,
                next: Some(edge),
                totals: totals(working),
            },
        };
        let changed = DataToShell::TaskPage {
            request: 9,
            result: TaskResult::Changed,
        };
        let narrow = DataToShell::TaskPage {
            request: 9,
            result: TaskResult::Narrow,
        };
        for (page, bytes) in [
            (
                window(None),
                &[29, 9, 0, 0, 0, 1, 10, 7, 0, 0xac, 2, 1, 2, 3, 4, 0, 10][..],
            ),
            (
                window(Some(working)),
                &[
                    29, 9, 0, 0, 0, 1, 10, 7, 0, 0xac, 2, 1, 2, 3, 4, 1, 7, 9, 0, 10,
                ][..],
            ),
            (changed, &[29, 9, 1]),
            (narrow, &[29, 9, 2]),
        ] {
            assert_eq!(postcard::to_allocvec(&page).expect("page"), bytes);
            assert_eq!(postcard::from_bytes::<DataToShell>(bytes), Ok(page.clone()));
            let tap = Record::of(Pipe::Data, Direction::ToShell, &page, bytes.len()).expect("tap");
            assert_eq!(tap.payload, None);
            assert_eq!(tap.describe(), format!("TaskPage ({} bytes)", bytes.len()));
        }
    }

    #[test]
    fn each_left_out_line_appends_its_tag() {
        for (line, tag) in [
            (PageEventKind::TurnsLeftOut, 15),
            (PageEventKind::OlderLeftOut, 17),
        ] {
            assert_eq!(postcard::to_allocvec(&line).expect("line"), [tag]);
            assert_eq!(postcard::from_bytes::<PageEventKind>(&[tag]), Ok(line));
        }
    }

    #[test]
    fn a_failed_turn_for_the_local_model_appends_its_tag() {
        let refused = HistoryFailure {
            cause: HistoryFailureCause::Refused,
            delivery: DeliveryProof::NotSent,
        };
        for (failure, bytes) in [(None, &[16, 0][..]), (Some(refused), &[16, 1, 6, 0])] {
            let kind = PageEventKind::FailedLocal { failure };
            assert_eq!(postcard::to_allocvec(&kind).expect("kind"), bytes);
            assert_eq!(postcard::from_bytes::<PageEventKind>(bytes), Ok(kind));
        }
    }

    #[test]
    fn a_fallbacks_line_appends_its_tag() {
        use crate::message::{ConnectionKind, ModelName};

        for (tag, why) in [
            FallbackReason::SignedOut,
            FallbackReason::PlanUsedUp,
            FallbackReason::PlanUnavailable,
            FallbackReason::KeyRefused,
            FallbackReason::OutOfCredit,
            FallbackReason::Unreachable,
            FallbackReason::Outage,
            FallbackReason::NotWorking,
            FallbackReason::Unavailable,
            FallbackReason::AnthropicPermission,
            FallbackReason::AnthropicBilling,
            FallbackReason::AnthropicSpendLimit,
        ]
        .into_iter()
        .enumerate()
        {
            let without_screen = why == FallbackReason::Outage;
            let line = PageEventKind::FellBack {
                why,
                from: ConnectionKind::ChatGpt,
                model: ModelName::new("Qwen").expect("a name"),
                without_screen,
            };
            let bytes = [
                18,
                u8::try_from(tag).expect("small"),
                0,
                4,
                b'Q',
                b'w',
                b'e',
                b'n',
                u8::from(without_screen),
            ];
            assert_eq!(postcard::to_allocvec(&line).expect("line"), bytes);
            assert_eq!(postcard::from_bytes::<PageEventKind>(&bytes), Ok(line));
        }
    }

    #[test]
    fn a_stopped_tasks_note_appends_its_tag_and_round_trips_in_a_page() {
        use crate::frame::{self, Pipe};

        let stopped = PageEventKind::TaskStopped {
            thread: ThreadId(300),
            run: RunId(7),
        };
        assert_eq!(
            postcard::to_allocvec(&stopped).expect("note"),
            [14, 0xac, 0x02, 7]
        );
        let page = DataToShell::Page {
            request: 1,
            thread: ThreadId(1),
            events: vec![PageEvent {
                id: EventId(2),
                created_ms: 3,
                run: None,
                kind: stopped,
                text: String::new(),
                cut: false,
                written: false,
            }],
            next: None,
        };
        let encoded = frame::encode(&page, Pipe::Data).expect("page");
        assert_eq!(
            frame::read::<DataToShell>(&mut encoded.as_slice(), Pipe::Data).expect("decoded page"),
            Some(page)
        );
    }

    /// A reader fails a kind whose tag it doesn't know instead of guessing at its fields, as a
    /// shell older than a kind's tag does with that tag.
    #[test]
    fn a_kind_tag_the_reader_doesnt_know_fails_its_decode() {
        for bytes in [&[19][..], &[19, 0xac, 0x02, 7]] {
            assert_eq!(
                postcard::from_bytes::<PageEventKind>(bytes),
                Err(postcard::Error::SerdeDeCustom)
            );
        }
    }

    #[test]
    fn page_debug_never_contains_search_titles_or_text() {
        let debug = |[words, title, text, issue_title, slug, said]: [&str; 6]| {
            let choice = ModelChoice {
                model: ModelSlug::new(slug).expect("valid"),
                effort: Effort::Medium,
                connection: crate::message::ConnectionKind::ChatGpt,
            };
            let set_model = ThreadOp::SetModel {
                request: 1,
                thread: ThreadId(1),
                choice: Some(choice.clone()),
            };
            let page = PageOf::Threads {
                search: Some(words.to_owned()),
                after: None,
            };
            let row = ThreadRow {
                id: ThreadId(1),
                title: title.to_owned(),
                updated_ms: 2,
                kind: ThreadKind::Thread,
                choice: Some(choice),
                task: Some(TaskFact {
                    latest_run: Some(TaskRun {
                        id: RunId(4),
                        outcome: TaskRunOutcome::Failed,
                    }),
                    last_activity_ms: 2,
                    state: TaskState::NeedsYou,
                }),
                last_line: said.to_owned(),
                app: None,
            };
            let event = PageEvent {
                id: EventId(3),
                created_ms: 0,
                run: Some(RunId(4)),
                kind: PageEventKind::User,
                text: text.to_owned(),
                cut: false,
                written: false,
            };
            let issue = PageEvent {
                id: EventId(1),
                created_ms: 0,
                run: None,
                kind: PageEventKind::Issue {
                    draft: crate::message::DraftId(2),
                },
                text: issue_title.to_owned(),
                cut: false,
                written: false,
            };
            let issue_debug = format!("{issue:?}");
            format!(
                "{page:?} {row:?} {event:?} {issue_debug} {set_model:?} {:?} {:?} {:?}",
                DataToBrain::PageRequest {
                    request: 1,
                    page: page.clone()
                },
                DataToShell::ThreadList {
                    request: 2,
                    threads: vec![row.clone()],
                    next: None
                },
                DataToShell::Page {
                    request: 3,
                    thread: ThreadId(1),
                    events: vec![event.clone(), issue],
                    next: None
                }
            )
        };
        let original = [
            "private search words",
            "private thread title",
            "private event text",
            "zqx-private-title",
            "zqxprivatemodel",
            "private last line",
        ];
        let other = [
            "another query phrase",
            "another dialog label",
            "another post entry",
            "abc-queued-letter",
            "abc-another-llm",
            "another final row",
        ];
        let output = debug(original);
        assert!(output == debug(other), "stored content affected Debug");
        for content in original {
            assert!(!output.contains(content));
            assert!(!output.contains(&format!("{:?}", content.as_bytes())));
        }
    }
}
