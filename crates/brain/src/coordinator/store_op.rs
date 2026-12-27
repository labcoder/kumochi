//! What the core loop asks of the store thread, and the answer a failed write gets.

use kumochi_protocol::message::{
    AppName, Content, DataToShell, Deleted, EventId, HeldScreen, ModelChoice, PageOf, RunId,
    SceneId, ScreenRecipient, Step, ThreadId, ThreadTitle, UserError, WorkingTask,
};

use std::{fmt, ops::Deref};

use crate::store::{EventKind, NewEvent};

/// The unflushed answer. Delayed delivery doesn't delay acceptance into this buffer.
#[derive(Clone, Default, PartialEq)]
pub struct ReplyText {
    text: String,
    delayed: usize,
    has_reply: bool,
    rows: Vec<Row>,
}

#[derive(Clone, PartialEq)]
enum Row {
    Narration {
        range: std::ops::Range<usize>,
        body: String,
    },
    Note {
        at: usize,
        text: String,
    },
    /// A started call keeps the place the shell heard it start; its body comes when it ends.
    ToolCall {
        at: usize,
        call: u32,
        body: Option<String>,
    },
}

impl ReplyText {
    /// Accepted text waits behind what was delivered until [`Self::release`] delivers it.
    pub(super) fn accept(&mut self, text: &str) {
        self.has_reply |= !text.is_empty();
        self.text.push_str(text);
        self.delayed += text.len();
    }

    pub(super) fn has_reply(&self) -> bool {
        self.has_reply
    }

    pub(super) fn delayed(&self) -> &str {
        &self.text[self.text.len() - self.delayed..]
    }

    pub(super) fn delivered_bytes(&self) -> usize {
        self.text.len() - self.delayed
    }

    /// Delivers the next `bytes` of accepted text, after `paragraph`.
    pub(super) fn release(&mut self, paragraph: &str, bytes: usize) {
        self.text
            .insert_str(self.text.len() - self.delayed, paragraph);
        self.delayed -= bytes;
    }

    pub(super) fn narrate(&mut self, line: &str, call: Option<&str>) {
        let at = self.text.len() - self.delayed;
        self.text.insert_str(at, line);
        if let Some(call) = call {
            let body = serde_json::json!({ "draw_call": call }).to_string();
            self.rows.push(Row::Narration {
                range: at..at + line.len(),
                body,
            });
        }
    }

    pub(super) fn note(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        let at = self.text.len() - self.delayed;
        if let Some(Row::Note {
            at: previous,
            text: note,
        }) = self.rows.last_mut()
            && *previous == at
        {
            note.push_str(text);
        } else {
            self.rows.push(Row::Note {
                at,
                text: text.to_owned(),
            });
        }
    }

    /// The calls started here that haven't ended.
    pub(super) fn started(&self) -> Vec<u32> {
        self.rows
            .iter()
            .filter_map(|row| match row {
                Row::ToolCall {
                    call, body: None, ..
                } => Some(*call),
                _ => None,
            })
            .collect()
    }

    /// The buffer to write, if it holds anything; a call that hasn't ended stays, at the start
    /// of what follows.
    pub(super) fn take(&mut self) -> Option<Self> {
        self.delayed = 0;
        let started = self.started();
        self.rows
            .retain(|row| !matches!(row, Row::ToolCall { body: None, .. }));
        let taken = (!self.text.is_empty() || !self.rows.is_empty()).then(|| std::mem::take(self));
        self.rows
            .extend(started.into_iter().map(|call| Row::ToolCall {
                at: self.text.len(),
                call,
                body: None,
            }));
        taken
    }

    pub(super) fn call_started(&mut self, call: u32) {
        self.rows.push(Row::ToolCall {
            at: self.text.len() - self.delayed,
            call,
            body: None,
        });
    }

    /// Writes an ended call into the place it started, or here when its start isn't held.
    pub(super) fn tool_call(&mut self, event: crate::store::ToolCallEvent) {
        let started = self.rows.iter_mut().find_map(|row| match row {
            Row::ToolCall {
                call,
                body: body @ None,
                ..
            } if *call == event.call => Some(body),
            _ => None,
        });
        match started {
            Some(body) => *body = Some(event.body()),
            None => self.rows.push(Row::ToolCall {
                at: self.text.len() - self.delayed,
                call: event.call,
                body: Some(event.body()),
            }),
        }
    }

    pub(super) fn withdraw_work(&mut self) {
        self.rows.retain(|row| matches!(row, Row::Narration { .. }));
    }

    #[cfg(test)]
    pub(super) fn without_calls(mut self) -> Option<Self> {
        self.rows.retain(|row| !matches!(row, Row::ToolCall { .. }));
        (!self.text.is_empty() || !self.rows.is_empty()).then_some(self)
    }

    pub(crate) fn events(&self) -> Vec<NewEvent<'_>> {
        let mut events = Vec::new();
        let mut at = 0;
        for row in &self.rows {
            let (start, end, event) = match row {
                Row::Narration { range, body } => (
                    range.start,
                    range.end,
                    assistant(&self.text[range.clone()], Some(body)),
                ),
                Row::Note { at, text } => (
                    *at,
                    *at,
                    NewEvent {
                        kind: EventKind::Note,
                        text: Some(text),
                        body: None,
                    },
                ),
                Row::ToolCall { body: None, .. } => continue,
                Row::ToolCall {
                    at,
                    body: Some(body),
                    ..
                } => (
                    *at,
                    *at,
                    NewEvent {
                        kind: EventKind::ToolCall,
                        text: None,
                        body: Some(body),
                    },
                ),
            };
            if at < start {
                events.push(assistant(&self.text[at..start], None));
            }
            events.push(event);
            at = end;
        }
        if at < self.text.len() {
            events.push(assistant(&self.text[at..], None));
        }
        events
    }
}

fn assistant<'a>(text: &'a str, body: Option<&'a str>) -> NewEvent<'a> {
    NewEvent {
        kind: EventKind::AssistantText,
        text: Some(text),
        body,
    }
}

impl Deref for ReplyText {
    type Target = str;

    fn deref(&self) -> &str {
        &self.text
    }
}

impl From<&str> for ReplyText {
    fn from(text: &str) -> Self {
        text.to_owned().into()
    }
}

impl From<String> for ReplyText {
    fn from(text: String) -> Self {
        Self {
            has_reply: !text.is_empty(),
            text,
            ..Self::default()
        }
    }
}

impl fmt::Debug for ReplyText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ReplyText")
            .field("bytes", &self.text.len())
            .field("delayed_bytes", &self.delayed)
            .field("rows", &self.rows.len())
            .finish_non_exhaustive()
    }
}

#[test]
fn unspoken_chat_debug_redacts_text_and_bytes() {
    const MARKER: &str = "private-narration";
    let key = super::BuildKey {
        run: RunId(1),
        round: 1,
        attempt: 1,
    };
    let mut reply = ReplyText::from(MARKER);
    reply.narrate(MARKER, Some(MARKER));
    reply.note(MARKER);
    let printed = format!(
        "{:?}",
        [
            super::Effect::Store(StoreOp::EndRun {
                screen: None,
                thread: ThreadId(1),
                run: key.run,
                text: Some(reply),
                revealed: None,
                clear: None,
                end: RunEnd::Done,
            }),
            super::Effect::DrawingReplyText {
                key,
                text: MARKER.into(),
                end: crate::drawing::TextEnd::Closed,
            },
        ]
    );
    crate::test_support::assert_no_preview(&printed, MARKER);
}

use super::{Input, MainChatStored};
use crate::store::{Generation, RunEnd, SceneTarget, TitleSource};

/// Who may answer a turn's words.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Audience {
    /// Whichever model its thread has.
    #[default]
    Any,
    /// Only the model on this computer, which they were written for.
    Local,
    /// That model, or this cloud one, which the user sent them on to by name.
    SentOn(ScreenRecipient),
}

/// The local server a turn arrived under, with the identity it had then: a parked turn carries
/// this, never the live server's later.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalArrival {
    /// Its `ConnectionTag`.
    pub(crate) tag: u64,
    /// The endpoint it answered on when the turn arrived.
    pub(crate) endpoint: crate::connections::local::endpoint::LoopbackEndpoint,
    /// The model it served when the turn arrived.
    pub(crate) model: kumochi_protocol::message::LocalModelId,
    /// The turn's screen was taken for this server's model, which takes pictures, so a turn for
    /// it may keep it.
    pub(crate) screen: bool,
    /// What it said of the model; none until the run has asked it.
    pub(crate) served: Option<Served>,
}

/// What a local server said of its model before a run sent it anything.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Served {
    /// The name every request of the run asks for the model by.
    pub(crate) name: kumochi_protocol::message::LocalModelId,
    /// The model's context size.
    pub(crate) window: crate::context::window::Window,
    /// What every request of the run says of thinking.
    pub(crate) thinking: crate::connections::chat::request::Thinking,
    pub(crate) vision: bool,
}

#[cfg(test)]
impl Served {
    /// A server that isn't Ollama, with room for everything.
    pub(crate) fn plain(model: &str) -> Self {
        Self {
            name: kumochi_protocol::message::LocalModelId::new(model).expect("id"),
            window: crate::context::window::Window::of(Some(32_768)),
            thinking: crate::connections::chat::request::Thinking::Unsaid,
            vision: true,
        }
    }
}

impl LocalArrival {
    /// Whether `other` is the same server: its tag, endpoint and model all. What a later check read
    /// of its context or pictures doesn't make it another one.
    pub(crate) fn same_server(&self, other: &Self) -> bool {
        self.tag == other.tag && self.endpoint == other.endpoint && self.model == other.model
    }

    /// The choice that names it, as a default that stands in for none saved does.
    pub(super) fn choice(&self) -> kumochi_protocol::message::ModelChoice {
        kumochi_protocol::message::ModelChoice {
            model: crate::connections::local::named(self.endpoint, &self.model).slug,
            effort: kumochi_protocol::message::Effort::Low,
            connection: kumochi_protocol::message::ConnectionKind::LocalChat,
        }
    }
}

/// A store operation: a bounded side read, or a write in one transaction.
#[derive(Clone, Debug, PartialEq)]
pub enum StoreOp {
    /// One issue-owner operation on the existing ordered store thread.
    Issue {
        /// The issue owner's outstanding operation identity.
        serial: u64,
        /// Typed data with content-free diagnostics.
        write: crate::issues::Write,
        /// The admitted operation's original cancellation and deadline, if it may advance.
        scope: Option<crate::issues::WriteScope>,
    },
    /// A v1 drawing read or durable transition; its arguments never enter logs.
    Drawing {
        /// The drawing reducer's outstanding operation identity.
        serial: u64,
        /// Typed data with content-free diagnostics.
        write: crate::drawing::Write,
    },
    /// A bounded read that neither stops nor postpones a purge.
    ReadPage {
        /// The admitted read.
        key: super::PageKey,
        /// The page to read.
        page: PageOf,
        /// The task the core admits as working when it asks, for a task page. The reader
        /// reports it only while the store names this exact pair as that task's latest run and
        /// that run is active.
        working: Option<WorkingTask>,
    },
    /// Read one settled scene for history on the page reader, in one snapshot.
    ReadScenePreview {
        /// The admitted preview.
        key: super::PageKey,
        /// The thread whose history names the scene.
        thread: ThreadId,
        /// The scene.
        scene: SceneId,
    },
    /// Read authoritative cards on the page reader, in one snapshot.
    ReadCards {
        /// The original admission and requested source identities.
        cards: std::sync::Arc<super::Cards>,
    },
    /// Build a round's context on the page reader, in one read transaction.
    BuildContext(super::BuildContext),
    /// Read a background job's request on the page reader, in one read transaction.
    ReadJob(super::ReadJob),
    /// Select a history call on the stamped page reader.
    ReadCall(crate::dispatch::ReadCall),
    /// Capture a hold's target choice and live deletion identity on the stamped reader.
    ReadHold(super::HoldRead),
    /// Pin a typed screen turn's thread to its choice on the stamped reader.
    ReadTyped(super::TypedRead),
    /// Read an inline compaction's request on the page reader, in one read transaction.
    CompactContext(super::CompactContext),
    /// The turn, its run, and the thread when `title` names a new one.
    BeginTurn {
        /// The thread.
        thread: ThreadId,
        /// The new thread's title, or `None` for an existing thread.
        title: Option<Content>,
        /// The app the new task is linked to.
        app: Option<AppName>,
        /// The run.
        run: RunId,
        /// The user's text.
        text: Content,
        /// The person typed or spoke `text`; false for words Kumochi composed.
        written: bool,
        /// What a screen hold carried into the turn; `None` for every other turn.
        screen: Option<HeldScreen>,
        /// What a thread with no choice of its own follows; the runtime fills it in as the write
        /// goes out, and one it left out refuses such a thread's turn.
        local_default: crate::config::DefaultIntent,
        /// Who may answer it: refused if its route is another's.
        audience: Audience,
        /// The local server when the turn arrived, which a turn for a local model is stored for, or
        /// why none was ready, which such a turn is refused with.
        local: Result<LocalArrival, UserError>,
        /// The run this turn's run replaced, and its thread, as the coordinator ended it.
        replaced: Option<kumochi_protocol::message::WorkingTask>,
        /// The thread's generation a typed screen turn's read saw; the turn is refused if the
        /// thread was cleared or deleted since. `None` for every other turn.
        generation: Option<Generation>,
    },
    /// A turn repeating `repeats`' stored words, and its run, in an existing thread.
    BeginRepeat {
        /// The thread.
        thread: ThreadId,
        /// The run.
        run: RunId,
        /// The user turn it repeats, and how.
        repeats: (EventId, kumochi_protocol::message::RepeatHow),
        /// As [`StoreOp::BeginTurn`]'s.
        local_default: crate::config::DefaultIntent,
        /// The cloud model the user sent the words on to, when it's named.
        audience: Audience,
        /// The local server when the turn arrived, as [`StoreOp::BeginTurn`]'s.
        local: Result<LocalArrival, UserError>,
        /// As [`StoreOp::BeginTurn`]'s.
        replaced: Option<kumochi_protocol::message::WorkingTask>,
    },
    /// The text streamed since the last write, then one step.
    CommitStep {
        /// The thread.
        thread: ThreadId,
        /// The run.
        run: RunId,
        /// Text streamed before the step, if any.
        text: Option<ReplyText>,
        /// A new scene for a run's first step, or the run's scene.
        scene: SceneTarget,
        /// Its index.
        index: u32,
        /// The step.
        step: Step,
    },
    /// A round's text, native items and results.
    RoundItems(super::RoundItems),
    /// The text streamed since the last write, the revealed set, then the run's outcome.
    EndRun {
        /// The thread.
        thread: ThreadId,
        /// The run.
        run: RunId,
        /// Text streamed since the last step, if any.
        text: Option<ReplyText>,
        /// The steps that stayed on screen, when the user stopped the run.
        revealed: Option<Vec<u32>>,
        /// The run's scene, when a Stop kept none of its steps.
        clear: Option<SceneId>,
        /// How it ended.
        end: RunEnd,
        /// The known-unsent screen correction, committed with the outcome.
        screen: Option<crate::store::UnsentScreen>,
    },
    /// The scenes that left the visible set, in one transaction.
    ClearScenes {
        /// The scenes.
        scenes: Vec<SceneId>,
    },
    /// The steps of a scene's run that stayed, for a Stop no outcome recorded.
    KeepScene {
        /// The scene.
        scene: SceneId,
        /// Indices of the steps that stayed.
        revealed: Vec<u32>,
    },
    /// Kumo's note that a turn in `thread` stopped `task`'s working run, after that run's
    /// outcome: nothing is written unless the run is stored ended `replaced`. `LineNoted` answers
    /// once it's stored.
    NoteTaskStopped {
        /// The thread the turn was sent in.
        thread: ThreadId,
        /// The stopped run's thread.
        task: ThreadId,
        /// The stopped run.
        run: RunId,
    },
    /// Delete a thread whatever its state, in up to two transactions.
    Delete {
        /// The thread.
        thread: ThreadId,
    },
    /// Start or stop publishing saved task attention for the pair.
    WatchTaskAttention {
        /// The pair served by the snapshot, or `None` when it is lost.
        session: Option<u64>,
    },
    /// Acknowledge only the Done run the current pair actually opened.
    AcknowledgeTaskDone {
        /// The admitting pair, which alone receives the committed reply.
        session: u64,
        /// The opened task.
        thread: ThreadId,
        /// The Done run displayed for the task.
        run: RunId,
    },
    /// Empty the pinned chat and record the owed purge in one transaction.
    ClearMain {
        /// The originating connection and request.
        key: super::ClearMainKey,
        /// The pinned thread, not a caller-selected target.
        thread: ThreadId,
    },
    /// Check, writing nothing, that no thread has an active run or a filing send, so an erase may
    /// be recorded. `EraseChecked` answers it.
    EraseAdmits {
        /// The fenced erase.
        key: super::EraseKey,
    },
    /// Retitle a live task. A user title always applies; a model title only over first words,
    /// and only in the deletion generation it names. `TitleSet` answers it.
    SetTitle {
        /// The task.
        thread: ThreadId,
        /// Its new title.
        title: ThreadTitle,
        /// Who set it, with a model's generation.
        source: TitleSource,
        /// The job that wrote it; `None` for the user's rename.
        job: Option<super::JobKey>,
    },
    /// Store a summary of a live thread's events, only in the deletion generation it names.
    /// `SummaryStored` answers it.
    StoreSummary {
        /// The job or build that wrote it.
        owner: super::SendKey,
        /// The thread.
        thread: ThreadId,
        /// The deletion generation it was read in.
        generation: Generation,
        /// The first and last events it covers.
        covers: (EventId, EventId),
        /// The summary.
        text: SummaryText,
        /// The model that wrote it; `None` when the engine took none.
        model: Option<String>,
    },
    /// Store or clear a live thread's model and effort; `ModelSet` answers what was committed.
    SetModel {
        /// The session that asked.
        session: u64,
        /// The shell's number for the write.
        request: u32,
        /// The thread.
        thread: ThreadId,
        /// The model and effort, or `None` to inherit.
        choice: Option<ModelChoice>,
    },
    /// Note the user's committed default model in Kumo's conversation; `LineNoted`
    /// answers once it's stored.
    NoteDefaultModel(ModelChoice),
    /// Say in this thread that older turns don't fit the context of the local model `run` answers
    /// on, once until the thread's model changes; `LineNoted` answers once it's stored.
    NoteOlderLeftOut {
        /// The run's thread.
        thread: ThreadId,
        /// The run whose request left them out.
        run: RunId,
    },
    /// Read a thread's committed model choice on the page reader; `ModelRead` answers.
    ReadModel(super::ModelRead),
    /// A tool call's write and its ledger row, in one transaction; answered by `CallCommitted`.
    CommitCall(crate::dispatch::CommitCall),
    /// How far the user heard a released spoken run. Nothing answers it: the run is gone.
    Heard {
        /// The run.
        run: RunId,
        /// The point.
        heard: crate::voice::reply::Heard,
    },
    /// Commit a picture's write-ahead class, answered by `ScreenGrantStored`.
    GrantScreen {
        /// The waiting build's authorization, not a transport lease yet.
        lease: super::LeaseId,
    },
    /// A grant proved unsent and the same held picture may try again.
    RestoreScreen {
        /// The run.
        run: RunId,
    },
    /// The user withdrew a picture before any request could write it.
    WithdrawScreen {
        /// The run.
        run: RunId,
    },
    /// A lease proved its picture unsent; the writer retains the correction until it commits.
    RepairScreen {
        /// The run.
        run: RunId,
        /// What replaces the unsent authorization.
        correction: crate::store::UnsentScreen,
    },
    /// A run's image couldn't go to its model before any request carried it, so its turn's
    /// pending picture becomes `model_cant_see`. Nothing answers it.
    CantSeeScreen {
        /// The run.
        run: RunId,
    },
    /// A send carrying a run's image may have written some of it, so its authorization becomes
    /// `attached` or `screen`. A failed write leaves the authorization for recovery.
    SentScreen {
        /// The run.
        run: RunId,
    },
    /// The cloud model the user sent a run's words on to has them, or may, so the run is ordinary
    /// cloud history from here. A failed write leaves it local. `LineNoted` answers when the run
    /// had already ended.
    ReachedCloud {
        /// The run.
        run: RunId,
        /// That model.
        to: ScreenRecipient,
    },
    /// A run whose cloud model has nothing of an answer to give moves to a local server: from here
    /// it's that server's alone. Answered by `FellBack`, and nothing is sent before.
    FallBack {
        /// Kumo's chat.
        thread: ThreadId,
        /// The run.
        run: RunId,
        /// The server.
        local: LocalArrival,
        /// What the chat says of it.
        moved: crate::store::FellBack,
    },
}

/// A summary's text. Its `Debug` shows only the length, so formatting a write never prints it.
#[derive(Clone, PartialEq)]
pub struct SummaryText(pub String);

impl fmt::Debug for SummaryText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("SummaryText").field(&self.0.len()).finish()
    }
}

impl StoreOp {
    /// The cloud model the user sent the words of the turn this begins on to, when it's named.
    pub(super) fn sent_on(&self) -> Option<ScreenRecipient> {
        match self {
            Self::BeginTurn { audience, .. } | Self::BeginRepeat { audience, .. } => match audience
            {
                Audience::SentOn(to) => Some(to.clone()),
                Audience::Any | Audience::Local => None,
            },
            _ => None,
        }
    }

    /// The run a write belongs to; page reads and clears have none.
    pub fn run(&self) -> Option<RunId> {
        match self {
            Self::Drawing {
                write: crate::drawing::Write::Step { run, .. },
                ..
            }
            | Self::BeginTurn { run, .. }
            | Self::BeginRepeat { run, .. }
            | Self::CommitStep { run, .. }
            | Self::EndRun { run, .. } => Some(*run),
            Self::CommitCall(call) => Some(call.key.run),
            Self::RoundItems(round) => Some(round.run),
            Self::Issue { .. }
            | Self::Drawing { .. }
            | Self::ReadPage { .. }
            | Self::ReadScenePreview { .. }
            | Self::ReadCards { .. }
            | Self::BuildContext(_)
            | Self::ReadJob(_)
            | Self::ReadCall(_)
            | Self::ReadHold(_)
            | Self::ReadTyped(_)
            | Self::CompactContext(_)
            | Self::ClearScenes { .. }
            | Self::KeepScene { .. }
            | Self::Delete { .. }
            | Self::WatchTaskAttention { .. }
            | Self::AcknowledgeTaskDone { .. }
            | Self::ClearMain { .. }
            | Self::EraseAdmits { .. }
            | Self::SetTitle { .. }
            | Self::StoreSummary { .. }
            | Self::SetModel { .. }
            | Self::NoteDefaultModel(_)
            | Self::NoteOlderLeftOut { .. }
            | Self::ReadModel(_)
            | Self::Heard { .. }
            | Self::GrantScreen { .. }
            | Self::NoteTaskStopped { .. }
            | Self::RestoreScreen { .. }
            | Self::WithdrawScreen { .. }
            | Self::RepairScreen { .. }
            | Self::CantSeeScreen { .. }
            | Self::SentScreen { .. }
            | Self::ReachedCloud { .. }
            | Self::FallBack { .. } => None,
        }
    }

    /// Answers an operation that couldn't reach the store, when it has a reply.
    #[expect(
        clippy::too_many_lines,
        reason = "one exhaustive table of failure replies"
    )]
    pub fn failed(&self) -> Option<Input> {
        Some(match self {
            Self::ReadHold(read) => Input::HoldPrepared {
                key: read.snapshot.key,
                result: Err(()),
            },
            Self::ReadTyped(read) => Input::TypedPrepared {
                key: read.snapshot.key,
                result: Err(()),
            },
            Self::Issue { serial, .. } => Input::IssueWritten {
                serial: *serial,
                reply: Err(()),
            },
            Self::ReadCall(call) => Input::ReadFinished(crate::dispatch::ReadFinished {
                key: call.key.clone(),
                build: call.build,
                result: Err(crate::recall::Error::Read),
            }),
            Self::ReadCards { cards } => Input::CardsRead {
                cards: std::sync::Arc::clone(cards),
                reply: Err(()),
            },
            Self::Drawing { serial, .. } => Input::DrawingWritten {
                serial: *serial,
                reply: Err(()),
            },
            Self::ReadPage { key, .. } => Input::PageRead {
                key: key.clone(),
                reply: DataToShell::PageFailed {
                    request: key.request,
                },
            },
            Self::ReadScenePreview { key, thread, .. } => Input::ScenePreviewRead {
                key: key.clone(),
                thread: *thread,
                chunks: Err(()),
            },
            Self::BuildContext(build) => Input::ContextBuilt(super::ContextBuilt {
                key: build.key,
                snapshot: build.snapshot.clone(),
                result: Err(super::Unbuilt::Failed),
            }),
            Self::CompactContext(read) => Input::CompactBuilt(super::CompactBuilt {
                key: read.key,
                result: Err(super::Unbuilt::Failed),
            }),
            Self::ReadJob(read) => Input::JobBuilt(super::JobBuilt {
                key: read.key,
                result: Err(super::Unbuilt::Failed),
            }),
            Self::SetTitle { job, .. } => Input::TitleSet {
                job: *job,
                applied: false,
            },
            Self::StoreSummary { owner, .. } => Input::SummaryStored {
                owner: *owner,
                applied: false,
            },
            Self::BeginTurn { run, .. }
            | Self::BeginRepeat { run, .. }
            | Self::CommitStep { run, .. }
            | Self::EndRun { run, .. } => Input::StoreFailed { run: *run },
            Self::RoundItems(round) => Input::StoreFailed { run: round.run },
            Self::FallBack { thread, run, .. } => Input::FellBack {
                thread: *thread,
                run: *run,
                stored: false,
            },
            Self::ClearScenes { scenes } => Input::ScenesCleared {
                scenes: scenes.clone(),
                ok: false,
            },
            Self::KeepScene { scene, .. } => Input::SceneKept {
                scene: *scene,
                ok: false,
            },
            Self::Delete { thread } => Input::Deleted {
                thread: *thread,
                outcome: Deleted::NotHidden,
                last_run: None,
            },
            Self::ClearMain { key, .. } => Input::MainChatStored {
                key: *key,
                outcome: MainChatStored::Failed,
            },
            Self::EraseAdmits { key } => Input::EraseChecked {
                key: *key,
                admitted: None,
            },
            Self::CommitCall(call) => Input::CallCommitted {
                key: call.key.clone(),
                outcome: crate::dispatch::Committed::Failed,
                then: None,
            },
            Self::SetModel {
                session,
                request,
                thread,
                ..
            } => Input::ModelSet {
                session: *session,
                request: *request,
                thread: *thread,
                result: kumochi_protocol::message::ChoiceRead::Failed,
            },
            Self::ReadModel(read) => Input::ModelRead {
                read: read.clone(),
                result: kumochi_protocol::message::ChoiceRead::Failed,
            },
            Self::GrantScreen { lease } => Input::ScreenGrantStored {
                lease: *lease,
                result: Err(super::ScreenGrantRefusal::Store),
            },
            Self::Heard { .. }
            | Self::WatchTaskAttention { .. }
            | Self::AcknowledgeTaskDone { .. }
            | Self::NoteTaskStopped { .. }
            | Self::RestoreScreen { .. }
            | Self::WithdrawScreen { .. }
            | Self::RepairScreen { .. }
            | Self::CantSeeScreen { .. }
            | Self::SentScreen { .. }
            | Self::ReachedCloud { .. }
            | Self::NoteDefaultModel(_)
            | Self::NoteOlderLeftOut { .. } => return None,
        })
    }
}
