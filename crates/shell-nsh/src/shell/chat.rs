//! The panel borrows history and live text on the engine thread; only the pump talks to the pair.

use std::cell::{Ref, RefCell, RefMut};
use std::fmt;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use kumochi_protocol::message::{DataToShell, Phase, RunId, SettingsView, ThreadId};
use kumochi_shell_core::link::{LinkEvent, PageSend, Session, policy};
use kumochi_shell_core::presence::wanted::Generation;
use kumochi_shell_core::runs::{Runs, Shown};
use kumochi_shell_core::threads::chat::{
    Answer, AnswerHandoff, ChatRows, Day, LiveAnswer, Mapping, MineFacts, Reading, RunPreview,
};
use kumochi_shell_core::threads::{HistoryEdge, Threads};

use super::{Next, Owed, Page, Shell};

#[path = "chat/compose.rs"]
pub(crate) mod compose;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Host {
    Panel(u64),
    Window(Generation),
}

#[derive(Clone)]
pub(crate) struct Visit {
    host: Host,
    identity: Arc<()>,
}

impl Visit {
    pub(crate) fn new(host: Host) -> Self {
        Self {
            host,
            identity: Arc::default(),
        }
    }

    pub(crate) fn host(&self) -> Host {
        self.host
    }
}

impl PartialEq for Visit {
    fn eq(&self, other: &Self) -> bool {
        self.host == other.host && Arc::ptr_eq(&self.identity, &other.identity)
    }
}

impl Eq for Visit {}

#[derive(Clone, Copy)]
pub(crate) enum Input {
    Enter,
    Leave,
    Scrolled(Mapping, Reading, HistoryEdge),
    Latest,
    Retry,
}

/// The Tasks tab's visit: Browse lists tasks only while a tab shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TasksInput {
    Enter,
    Leave,
}

#[derive(Clone)]
pub(crate) struct Chat(Rc<RefCell<Model>>);

impl fmt::Debug for Chat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Chat")
    }
}

struct Model {
    threads: Threads,
    /// The task list and the open task's history, sharing the read slots with `threads`.
    browse: Threads,
    tasks: Option<Visit>,
    runs: Runs,
    phase: Option<LiveAnswer>,
    day_at: fn(i64) -> Day,
    rows: ChatRows,
    handoff: Option<AnswerHandoff>,
    visit: Option<Visit>,
    version: u64,
    retired_at: u64,
    project: bool,
    changed: bool,
    requests: bool,
    retry_at: Option<Instant>,
    /// The pacing deadline the pump was last asked to wake for.
    pace_at: Option<Instant>,
    /// The live reply's rows and reveal as last published, so a reveal by any path shows.
    published: Option<Paced>,
    compose: compose::Compose,
}

impl Model {
    fn refresh(&mut self) {
        self.published = self.runs.shown().map(paced);
        self.version = self.version.wrapping_add(1);
        self.project = true;
        self.changed |= self.visit.is_some();
        self.requests = true;
    }

    fn answer(&self) -> Option<LiveAnswer> {
        let shown = self.runs.shown()?;
        self.phase.filter(|answer| {
            answer.run == shown.run && shown.thread == Some(answer.thread) && !shown.is_empty()
        })
    }

    fn project(&mut self) {
        if !std::mem::take(&mut self.project) {
            return;
        }
        let answer = self.answer();
        let preview = RunPreview {
            answer,
            clearing: self.runs.unconfirmed_main_chat_clear(),
            shown: answer.and(self.runs.shown()),
        };
        let handoff = self.rows.update(&self.threads, preview, self.day_at, |_| {
            MineFacts::default()
        });
        self.handoff = handoff.or_else(|| {
            self.handoff.take().filter(|old| {
                self.rows
                    .rows()
                    .iter()
                    .any(|(key, _)| old.keys.iter().any(|(_, stored)| stored == key))
            })
        });
    }

    fn disconnected(&mut self, surviving_pair: Option<&Session>) {
        let had_history = self.threads.open.is_some()
            || self.threads.settings.is_some()
            || !self.threads.events.is_empty()
            || self.runs.shown().is_some();
        let credit = self.runs.retire_preview();
        if credit != 0
            && let Some(pair) = surviving_pair
        {
            pair.grant(credit);
        }
        self.threads.disconnected();
        self.browse.disconnected();
        self.threads.select(None);
        self.threads.settings = None;
        self.phase = None;
        self.handoff = None;
        self.retry_at = None;
        if had_history {
            self.refresh();
            self.retired_at = self.version;
            self.changed = true;
            self.project();
        }
    }

    fn leave_tasks(&mut self) {
        self.tasks = None;
        self.browse.hide();
    }
}

impl Chat {
    pub(crate) fn new(day_at: fn(i64) -> Day) -> Self {
        let (browse, mut threads) = Threads::bounded_pair();
        threads.show();
        Self(Rc::new(RefCell::new(Model {
            threads,
            browse,
            tasks: None,
            runs: Runs::for_chat_history(),
            phase: None,
            day_at,
            rows: ChatRows::default(),
            handoff: None,
            visit: None,
            version: 0,
            retired_at: 0,
            project: true,
            changed: false,
            requests: false,
            retry_at: None,
            pace_at: None,
            published: None,
            compose: compose::Compose::default(),
        })))
    }

    pub(crate) fn read<T>(&self, f: impl FnOnce(&Threads, &ChatRows, Option<&Shown>) -> T) -> T {
        if self.0.borrow().project {
            self.0.borrow_mut().project();
        }
        let model = self.0.borrow();
        let shown = model.runs.shown().filter(|s| {
            model.threads.online() && s.thread.is_some() && s.thread == model.threads.open
        });
        f(&model.threads, &model.rows, shown)
    }

    pub(crate) fn day(&self, ms: i64) -> Day {
        (self.0.borrow().day_at)(ms)
    }

    pub(crate) fn version(&self) -> u64 {
        self.0.borrow().version
    }

    pub(crate) fn reading_life(&self) -> Option<(u64, ThreadId)> {
        let model = self.0.borrow();
        model
            .threads
            .open
            .filter(|_| model.threads.online())
            .map(|thread| (model.retired_at, thread))
    }

    /// Borrows the history preview without projecting the list or copying the body.
    pub(crate) fn answer_text<T>(
        &self,
        (epoch, thread): (u64, ThreadId),
        run: RunId,
        read: impl FnOnce(Option<&Shown>) -> T,
    ) -> T {
        let model = self.0.borrow();
        read(model.runs.shown().filter(|shown| {
            model.retired_at == epoch
                && model.threads.online()
                && model.threads.open == Some(thread)
                && shown.thread == Some(thread)
                && shown.run == run
        }))
    }

    pub(crate) fn writing(&self) -> bool {
        let model = self.0.borrow();
        model
            .answer()
            .is_some_and(|a| a.answer == Answer::Writing && Some(a.thread) == model.threads.open)
    }

    pub(crate) fn handoff(&self) -> Option<AnswerHandoff> {
        self.read(|_, _, _| self.0.borrow().handoff.clone())
    }

    pub(super) fn runs(&self) -> Ref<'_, Runs> {
        Ref::map(self.0.borrow(), |m| &m.runs)
    }

    pub(super) fn runs_mut(&self) -> RefMut<'_, Runs> {
        RefMut::map(self.0.borrow_mut(), |m| &mut m.runs)
    }

    pub(super) fn settings(&self, view: &SettingsView, pair: &Session) {
        let mut m = self.0.borrow_mut();
        if m.threads
            .settings
            .as_ref()
            .is_some_and(|old| old.main_thread != view.main_thread)
        {
            m.disconnected(Some(pair));
            m.threads.connected();
            m.browse.connected();
        }
        m.runs.settings(view.main_thread);
        m.threads.follow(Some(view.main_thread));
        m.threads.set_settings(view.clone());
        m.refresh();
    }

    pub(super) fn take_change(&self) -> bool {
        std::mem::take(&mut self.0.borrow_mut().changed)
    }

    pub(crate) fn disconnected(&self) {
        let mut m = self.0.borrow_mut();
        m.runs.disconnected();
        m.disconnected(None);
    }

    fn input(&self, visit: Visit, input: Input) {
        let mut m = self.0.borrow_mut();
        match input {
            Input::Leave => {
                if m.visit.as_ref() == Some(&visit) {
                    m.visit = None;
                }
                return;
            }
            Input::Enter => m.visit = Some(visit),
            _ if m.visit.as_ref() != Some(&visit) => return,
            Input::Scrolled(mapping, reading, edge) => {
                m.project();
                if mapping != m.rows.mapping() || !m.threads.chat_scrolled(reading, edge) {
                    return;
                }
            }
            Input::Latest => m.threads.latest_chat(),
            Input::Retry => m.threads.retry_chat_history(),
        }
        m.refresh();
    }

    fn tasks_input(&self, visit: Visit, input: TasksInput) {
        let mut m = self.0.borrow_mut();
        match input {
            TasksInput::Enter => {
                m.tasks = Some(visit);
                m.browse.show();
                m.requests = true;
            }
            TasksInput::Leave if m.tasks.as_ref() == Some(&visit) => m.leave_tasks(),
            TasksInput::Leave => {}
        }
    }

    #[cfg(test)]
    pub(crate) fn fixture_input(&self, input: Input) {
        let visit = self.0.borrow().visit.clone();
        if let Some(visit) =
            visit.or_else(|| matches!(input, Input::Enter).then(|| Visit::new(Host::Panel(1))))
        {
            self.input(visit, input);
        }
    }

    #[cfg(test)]
    pub(crate) fn fixture_update(&self, f: impl FnOnce(&mut Threads, &mut Runs)) {
        let mut m = self.0.borrow_mut();
        let Model { threads, runs, .. } = &mut *m;
        f(threads, runs);
        m.phase = runs.shown().and_then(|s| {
            Some(LiveAnswer {
                thread: s.thread?,
                run: s.run,
                created_ms: 0,
                answer: if s.done {
                    Answer::Done
                } else {
                    Answer::Writing
                },
            })
        });
        m.refresh();
    }

    #[cfg(test)]
    pub(crate) fn listed_for_tests(&self) -> Vec<ThreadId> {
        self.0
            .borrow()
            .browse
            .rows
            .iter()
            .map(|row| row.id)
            .collect()
    }

    /// Ends the live answer as the brain's terminal phase would.
    #[cfg(test)]
    pub(crate) fn fixture_ended(&self, answer: Answer) {
        let mut m = self.0.borrow_mut();
        if let Some(live) = &mut m.phase {
            live.answer = answer;
        }
        m.refresh();
    }
}

#[cfg(test)]
impl Default for Chat {
    fn default() -> Self {
        Self::new(|ms| Day(ms.div_euclid(86_400_000)))
    }
}

pub(super) fn takes(message: &DataToShell) -> bool {
    matches!(
        message,
        DataToShell::AssistantText { .. }
            | DataToShell::Work { .. }
            | DataToShell::RunEnd { .. }
            | DataToShell::ReplyMood { .. }
            | DataToShell::ReplySpeech { .. }
            | DataToShell::ReplySegment { .. }
            | DataToShell::ThreadList { .. }
            | DataToShell::Page { .. }
            | DataToShell::PageFailed { .. }
            | DataToShell::IssueCardRead { .. }
            | DataToShell::IssueCardsDone { .. }
            | DataToShell::EventsChanged { .. }
    )
}

impl Shell {
    /// Shows the live reply as far as playback has reached, and asks to be woken at the run's
    /// pacing deadline. The output owner's changes wake the pump with a `Tick`.
    fn pace(&mut self, now: Instant) {
        let level = self.session.as_ref().and_then(Session::frontier);
        let mut m = self.chat.0.borrow_mut();
        if let Some(level) = level {
            m.runs.frontier(level, now);
        }
        m.runs.pace(now);
        let current = m.runs.shown().map(paced);
        let published = std::mem::replace(&mut m.published, current);
        if current.map(|(rows, _)| rows) != published.map(|(rows, _)| rows) {
            m.refresh();
        } else if current != published {
            m.changed |= m.visit.is_some();
        }
        let at = m.runs.pace_deadline();
        if std::mem::replace(&mut m.pace_at, at) != at
            && let Some(at) = at
        {
            self.owed.push(Owed::Next(Next::Wake(at)));
        }
    }

    fn admits_chat(&self, host: Host) -> bool {
        !self.quit
            && !self.inert()
            && !matches!(self.page, Page::Welcome(_))
            && match host {
                Host::Panel(opening) => self
                    .panel()
                    .is_some_and(|p| p.activated && p.opening.id() == opening),
                Host::Window(generation) => self.window_admitted(generation),
            }
    }

    pub(super) fn chat_input(&self, visit: Visit, input: Input) {
        if matches!(input, Input::Leave) || self.admits_chat(visit.host()) {
            self.chat.input(visit, input);
        }
    }

    pub(super) fn tasks_input(&self, visit: Visit, input: TasksInput) {
        if input == TasksInput::Leave || self.admits_chat(visit.host()) {
            self.chat.tasks_input(visit, input);
        }
    }

    pub(super) fn chat_settle(&mut self, now: Instant) {
        self.pace(now);
        self.compose_settle();
        let hosts = {
            let m = self.chat.0.borrow();
            [&m.visit, &m.tasks].map(|visit| visit.as_ref().map(Visit::host))
        };
        let [chat, tasks] = hosts.map(|host| host.map(|host| self.admits_chat(host)));
        let mut model = self.chat.0.borrow_mut();
        if chat == Some(false) {
            model.visit = None;
        }
        if tasks == Some(false) {
            model.leave_tasks();
        }
        let chat = chat == Some(true) && model.threads.open.is_some();
        let tasks = tasks == Some(true);
        let Some(session) = self.session.as_ref().filter(|s| s.open()) else {
            return;
        };
        if !(chat || tasks) || model.retry_at.is_some_and(|at| now < at) || !model.requests {
            return;
        }
        model.retry_at = None;
        let m = &mut *model;
        let mut sent = PageSend::Queued;
        if chat {
            sent = self.link.try_send_pages(session, &mut m.threads);
        }
        if tasks && sent == PageSend::Queued {
            sent = self.link.try_send_pages(session, &mut m.browse);
        }
        match sent {
            PageSend::Queued => m.requests = false,
            PageSend::Busy => {
                let at = now + Duration::from_millis(16);
                m.retry_at = Some(at);
                self.owed.push(Owed::Next(Next::Wake(at)));
            }
            PageSend::Refused => {
                drop(model);
                if let Some(end) = self.end_session() {
                    self.owed.push(Owed::Act(end));
                }
            }
        }
    }

    pub(super) fn chat_heard(&self, event: &LinkEvent) {
        let mut m = self.chat.0.borrow_mut();
        match event {
            LinkEvent::Connected(session) if session.open() => {
                if m.threads.online() {
                    m.disconnected(None);
                }
                m.threads.connected();
                m.browse.connected();
            }
            LinkEvent::State(_) | LinkEvent::Connected(_) => {
                m.disconnected(None);
                return;
            }
            LinkEvent::ProfileErase { generation, .. } if m.runs.maintenance_connection() => {
                if let Some(pair) = self
                    .session
                    .as_ref()
                    .filter(|s| s.generation() == *generation)
                {
                    m.disconnected(Some(pair));
                }
                return;
            }
            _ if m.runs.maintenance_connection() => return,
            _ if self.session.as_ref().is_none_or(|s| !s.open()) => return,
            LinkEvent::ThreadsChanged => {
                m.threads.changed();
                m.browse.changed();
            }
            &LinkEvent::RunState {
                generation,
                run,
                thread,
                phase,
                ref error,
                origin,
            } => {
                let Some(session) = self
                    .session
                    .as_ref()
                    .filter(|s| s.generation() == generation)
                else {
                    return;
                };
                let (mut applied, _) =
                    m.runs
                        .apply_run_state(run, thread, phase, error.clone(), origin);
                if applied.credit != 0 {
                    session.grant(applied.credit);
                }
                if let Some(stop) = applied.stop.take()
                    && !self.link.send_control(session, stop)
                {
                    tracing::warn!("couldn't send a cancelled turn's stop");
                }
                if let Some(text) = applied.restore.take() {
                    m.compose.restore(text);
                }
                if policy::settles(&m.runs, run, phase, &applied) {
                    m.threads.settled(thread, run);
                }
                if applied.visible && m.phase.is_none_or(|a| a.run <= run) {
                    let answer = match phase {
                        Phase::Done => Answer::Done,
                        Phase::Interrupted => Answer::Stopped,
                        Phase::Failed => Answer::BrokeOff,
                        _ => Answer::Writing,
                    };
                    let prior = m.phase.filter(|a| a.run == run);
                    if prior.is_none_or(|a| a.answer == Answer::Writing) {
                        m.phase = Some(LiveAnswer {
                            run,
                            thread,
                            answer,
                            created_ms: prior.map_or_else(now_ms, |a| a.created_ms),
                        });
                    }
                }
                m.threads.run_state(thread);
                m.browse.run_state(thread);
            }
            _ => return,
        }
        m.refresh();
    }

    pub(super) fn chat_data(&self, generation: u64, message: DataToShell, bytes: u32) {
        let Some(session) = self
            .session
            .as_ref()
            .filter(|s| s.open() && s.generation() == generation)
        else {
            return;
        };
        let mut m = self.chat.0.borrow_mut();
        if m.runs.maintenance_connection() {
            session.grant(bytes);
            return;
        }
        let credit = match message {
            DataToShell::AssistantText { .. }
            | DataToShell::Work { .. }
            | DataToShell::RunEnd { .. }
            | DataToShell::ReplyMood { .. }
            | DataToShell::ReplySpeech { .. }
            | DataToShell::ReplySegment { .. } => {
                let before = m.answer();
                let prefix = |s: &Shown| (s.text.len().min(s.pacing.revealed()), s.cut);
                let old_prefix = m.runs.shown().map(prefix);
                let old_rows = m.runs.shown().map(rows);
                let note = matches!(message, DataToShell::Work { .. });
                let credit = m.runs.apply_data(message, bytes);
                if before == m.answer() && old_rows == m.runs.shown().map(rows) {
                    m.changed |= m.visit.is_some()
                        && before.is_some_and(|a| Some(a.thread) == m.threads.open)
                        && (note || old_prefix != m.runs.shown().map(prefix));
                } else {
                    m.refresh();
                }
                credit
            }
            DataToShell::EventsChanged { thread } => {
                m.threads.events_changed(thread);
                m.refresh();
                bytes
            }
            DataToShell::Page { request, .. }
            | DataToShell::ThreadList { request, .. }
            | DataToShell::PageFailed { request }
            | DataToShell::IssueCardRead { request, .. }
            | DataToShell::IssueCardsDone { request, .. }
                if m.threads.owns_request(request) =>
            {
                let credit = m.threads.receive(message, bytes);
                m.refresh();
                credit
            }
            DataToShell::Page { request, .. }
            | DataToShell::ThreadList { request, .. }
            | DataToShell::PageFailed { request }
                if m.browse.owns_request(request) =>
            {
                m.requests = true;
                m.browse.receive(message, bytes)
            }
            _ => bytes,
        };
        if credit != 0 {
            session.grant(credit);
        }
    }
}

/// The live reply's rows and how far it is revealed.
type Paced = ((u32, Option<usize>), usize);

fn paced(shown: &Shown) -> Paced {
    (rows(shown), shown.pacing.revealed())
}

/// What the turn's rows show: its work, and while paced, how many of its parts show text or the
/// cut caption, since a part's row appears only once one of them does.
fn rows(shown: &Shown) -> (u32, Option<usize>) {
    (
        shown.turn.rows(),
        shown.pacing.paced().then(|| {
            (0..=shown.turn.groups().len())
                .filter(|&part| {
                    let (text, cut) = shown.part(part);
                    cut || !text.is_empty()
                })
                .count()
        }),
    )
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

#[cfg(test)]
mod tests {
    use kumochi_protocol::message::{DockPosition, EraseState, Incarnation, RunId, ThreadId};
    use kumochi_shell_core::link::{LinkHandle, Session};

    use super::super::tests::settings_at;
    use super::*;

    #[test]
    fn maintenance_as_the_first_control_report_repays_early_data_once() {
        let mut shell = Shell::new(LinkHandle::detached());
        let pair = Session::detached(1, Incarnation(1));
        let _ = shell.apply(LinkEvent::Connected(pair.clone()));
        shell.chat_data(
            1,
            DataToShell::AssistantText {
                run: RunId(7),
                delta: "private-held-sentinel".into(),
            },
            17,
        );
        assert_eq!(pair.granted(), 0);
        for _ in 0..2 {
            let _ = shell.apply(LinkEvent::ProfileErase {
                generation: 1,
                request: None,
                state: EraseState::Erasing,
                maintenance: true,
            });
            assert!(shell.chat.runs().maintenance_connection());
            assert_eq!(pair.granted(), 17);
        }
    }

    #[test]
    fn replacing_the_main_thread_releases_unclassified_text_only_to_its_pair() {
        let mut shell = Shell::new(LinkHandle::detached());
        let pair = Session::detached(1, Incarnation(1));
        let _ = shell.apply(LinkEvent::Connected(pair.clone()));
        let _ = shell.apply(settings_at(1, DockPosition::Center));
        let delta = |run, words: &str, bytes| LinkEvent::Data {
            generation: 1,
            message: DataToShell::AssistantText {
                run: RunId(run),
                delta: words.into(),
            },
            bytes,
        };
        let _ = shell.apply(delta(7, "old-held-sentinel", 11));
        assert_eq!(pair.granted(), 0);
        let mut settings = settings_at(1, DockPosition::Center);
        let LinkEvent::Settings { view, .. } = &mut settings else {
            unreachable!();
        };
        view.main_thread = ThreadId(2);
        let _ = shell.apply(settings);
        assert_eq!(pair.granted(), 11);
        let _ = shell.apply(delta(7, "late-old-sentinel", 13));
        assert_eq!(pair.granted(), 24);
        let state = |run| LinkEvent::RunState {
            generation: 1,
            run: RunId(run),
            thread: ThreadId(2),
            phase: Phase::Answering,
            origin: None,
            error: None,
        };
        let _ = shell.apply(state(7));
        assert_eq!(pair.granted(), 24);
        assert_eq!(shell.chat.runs().shown(), None);
        let _ = shell.apply(state(8));
        let _ = shell.apply(delta(8, "new profile", 17));
        assert_eq!(pair.granted(), 41);
        assert_eq!(shell.chat.runs().shown().unwrap().text, "new profile");
    }

    #[test]
    fn a_spoken_reply_waits_for_speech_then_opens_at_its_deadline_or_end() {
        use kumochi_protocol::message::SegmentId;

        for ending in ["deadline", "run end"] {
            let mut shell = Shell::new(LinkHandle::detached());
            let _ = shell.apply(LinkEvent::Connected(Session::detached(1, Incarnation(1))));
            let _ = shell.apply(settings_at(1, DockPosition::Center));
            let data = |message| LinkEvent::Data {
                generation: 1,
                message,
                bytes: 8,
            };
            let run = RunId(7);
            for event in [
                LinkEvent::RunState {
                    generation: 1,
                    run,
                    thread: ThreadId(1),
                    phase: Phase::Answering,
                    origin: None,
                    error: None,
                },
                data(DataToShell::ReplySpeech { run, spoken: true }),
                data(DataToShell::AssistantText {
                    run,
                    delta: "One. ".into(),
                }),
                data(DataToShell::ReplySegment {
                    run,
                    segment: SegmentId(0),
                    text_end: 5,
                }),
            ] {
                let _ = shell.apply(event);
            }
            let shown = |shell: &Shell| shell.chat.read(|_, _, s| s.unwrap().part(0).0.to_owned());
            assert_eq!(shown(&shell), "");
            shell.chat_settle(Instant::now());
            let deadline = shell
                .chat
                .runs()
                .pace_deadline()
                .expect("a hidden sentence waits");
            assert!(
                shell
                    .owed
                    .iter()
                    .any(|owed| matches!(owed, Owed::Next(Next::Wake(at)) if *at == deadline)),
                "the pump is woken at the deadline"
            );
            if ending == "run end" {
                let _ = shell.apply(data(DataToShell::RunEnd { run }));
            } else {
                shell.chat_settle(deadline);
            }
            assert_eq!(shown(&shell), "One. ", "{ending}");
            assert_eq!(shell.chat.runs().pace_deadline(), None, "{ending}");
        }
    }

    #[test]
    fn a_stop_that_reveals_a_paced_reply_publishes_it_at_the_next_settle() {
        use kumochi_protocol::message::SegmentId;

        let mut shell = Shell::new(LinkHandle::detached());
        let _ = shell.apply(LinkEvent::Connected(Session::detached(1, Incarnation(1))));
        let _ = shell.apply(settings_at(1, DockPosition::Center));
        let data = |message| LinkEvent::Data {
            generation: 1,
            message,
            bytes: 8,
        };
        let run = RunId(7);
        for event in [
            LinkEvent::RunState {
                generation: 1,
                run,
                thread: ThreadId(1),
                phase: Phase::Answering,
                origin: None,
                error: None,
            },
            data(DataToShell::ReplySpeech { run, spoken: true }),
            data(DataToShell::AssistantText {
                run,
                delta: "One. ".into(),
            }),
            data(DataToShell::ReplySegment {
                run,
                segment: SegmentId(0),
                text_end: 5,
            }),
        ] {
            let _ = shell.apply(event);
        }
        shell.chat_settle(Instant::now());
        let version = |shell: &Shell| shell.chat.0.borrow().version;
        let hidden = version(&shell);
        assert!(shell.stop_typed(), "the run was working");
        shell.chat_settle(Instant::now());
        assert_eq!(
            shell.chat.read(|_, _, s| s.map(|s| s.part(0).0.to_owned())),
            Some("One. ".to_owned())
        );
        assert_eq!(
            version(&shell),
            hidden.wrapping_add(1),
            "the stop's reveal is projected"
        );
    }

    #[test]
    fn a_first_sentence_speech_reaches_after_its_work_arrived_changes_the_rows() {
        use kumochi_protocol::message::{SegmentId, Tool, Work};
        use kumochi_shell_core::speaker::Frontier;

        let mut shell = Shell::new(LinkHandle::detached());
        let _ = shell.apply(LinkEvent::Connected(Session::detached(1, Incarnation(1))));
        let _ = shell.apply(settings_at(1, DockPosition::Center));
        let data = |message| LinkEvent::Data {
            generation: 1,
            message,
            bytes: 8,
        };
        let run = RunId(7);
        for event in [
            LinkEvent::RunState {
                generation: 1,
                run,
                thread: ThreadId(1),
                phase: Phase::Answering,
                origin: None,
                error: None,
            },
            data(DataToShell::ReplySpeech { run, spoken: true }),
            data(DataToShell::AssistantText {
                run,
                delta: "Here's a soft background.".into(),
            }),
            data(DataToShell::ReplySegment {
                run,
                segment: SegmentId(0),
                text_end: 25,
            }),
            data(DataToShell::Work {
                run,
                work: Work::CallStarted {
                    call: 0,
                    tool: Tool::Draw,
                },
            }),
        ] {
            let _ = shell.apply(event);
        }
        let seen = |shell: &Shell| {
            let m = shell.chat.0.borrow();
            let shown = m.runs.shown().unwrap();
            (shown.part(0).0.to_owned(), rows(shown).1, m.version)
        };
        shell.chat_settle(Instant::now());
        let (text, parts, hidden) = seen(&shell);
        assert_eq!((text.as_str(), parts), ("", Some(0)), "the sentence waits");
        let level = Frontier {
            run,
            started: Some(SegmentId(0)),
            finished: None,
            silent: false,
        };
        shell
            .chat
            .0
            .borrow_mut()
            .runs
            .frontier(level, Instant::now());
        shell.chat_settle(Instant::now());
        assert_eq!(
            seen(&shell),
            (
                "Here's a soft background.".to_owned(),
                Some(1),
                hidden.wrapping_add(1)
            ),
            "speech reached the first part, so its row is projected once"
        );
    }

    #[test]
    fn a_cut_preview_publishes_its_caption_once_and_credits_later_text() {
        use kumochi_protocol::message::MAX_PAGE_BYTES;

        let mut shell = Shell::new(LinkHandle::detached());
        let pair = Session::detached(1, Incarnation(1));
        let _ = shell.apply(LinkEvent::Connected(pair.clone()));
        let _ = shell.apply(settings_at(1, DockPosition::Center));
        let _ = shell.apply(LinkEvent::RunState {
            generation: 1,
            run: RunId(7),
            thread: ThreadId(1),
            phase: Phase::Answering,
            origin: None,
            error: None,
        });
        shell.chat.input(Visit::new(Host::Panel(1)), Input::Enter);
        let delta = |text: &str| {
            shell.chat_data(
                1,
                DataToShell::AssistantText {
                    run: RunId(7),
                    delta: text.into(),
                },
                16 + u32::try_from(text.len()).unwrap(),
            );
        };
        delta(&"x".repeat(MAX_PAGE_BYTES));
        assert!(shell.chat.take_change());
        shell.chat.read(|_, _, shown| assert!(!shown.unwrap().cut));
        delta("!");
        assert!(
            shell.chat.take_change(),
            "the prefix stayed still but acquired a caption"
        );
        shell.chat.read(|_, _, shown| {
            let shown = shown.unwrap();
            assert_eq!((shown.text.len(), shown.cut), (MAX_PAGE_BYTES, true));
        });
        let before = pair.granted();
        delta("hidden");
        assert_eq!(pair.granted(), before + 22);
        assert!(
            !shell.chat.take_change(),
            "the retained prefix and caption are unchanged"
        );
    }

    #[test]
    fn hidden_history_retires_its_owned_text_without_reopening_a_maintenance_pair() {
        let mut shell = Shell::new(LinkHandle::detached());
        let session = Session::detached(1, Incarnation(1));
        let _ = shell.apply(LinkEvent::Connected(session.clone()));
        assert!(shell.chat.runs_mut().select_thread(Some(ThreadId(9))));
        let _ = shell.apply(settings_at(1, DockPosition::Center));
        shell
            .chat
            .read(|threads, _, _| assert_eq!(threads.open, Some(ThreadId(1))));
        let _ = shell.apply(LinkEvent::RunState {
            generation: 1,
            run: RunId(7),
            thread: ThreadId(1),
            phase: Phase::Answering,
            origin: None,
            error: None,
        });
        let delta = || LinkEvent::Data {
            generation: 1,
            message: DataToShell::AssistantText {
                run: RunId(7),
                delta: "private-maintenance-sentinel".into(),
            },
            bytes: 8,
        };
        let _ = shell.apply(delta());
        shell.chat.read(|_, _, shown| {
            assert_eq!(shown.unwrap().text, "private-maintenance-sentinel");
        });
        assert!(!shell.chat.take_change());
        let _ = shell.apply(LinkEvent::ProfileErase {
            generation: 1,
            request: None,
            state: EraseState::Erasing,
            maintenance: true,
        });
        assert!(shell.chat.take_change());
        let _ = shell.apply(delta());
        assert_eq!(session.granted(), 16);
        assert_eq!(shell.chat.runs().shown(), None);
        assert!(shell.chat.runs().maintenance_connection());
        shell.chat.read(|threads, _, _| {
            assert_eq!(threads.events, []);
            assert_eq!(threads.settings, None);
        });
    }
}
