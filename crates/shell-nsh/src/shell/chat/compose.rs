//! The message box's sends. Whether a send goes now, asks first, waits for its pair or is refused
//! is one shell-core decision ([`typing::decide`]); the pump answers the box that asked, which
//! keeps the words until a send of exactly them is accepted ([`typing::settle`]).

use std::fmt;
use std::time::Instant;

use kumochi_protocol::message::{Content, EventId, RepeatHow, ThreadId, WorkingTask};
use kumochi_shell_core::escape::{self, MovingStop};
use kumochi_shell_core::link::output::TurnBlock;
use kumochi_shell_core::link::{LinkEvent, Session};
use kumochi_shell_core::picker::Picker;
use kumochi_shell_core::presence::typing::{self, Admission, Decision, ScreenCheck, Submission};
use kumochi_shell_core::presenter::owner::{self, Port};
use kumochi_shell_core::runs::{CarryOn, Refused, RepeatDecision, Runs, Target, TaskReplacement};
use kumochi_shell_core::strings::{Strings, Text};

use kumochi_shell_core::custody::{self, Heard, Offer, Pane, SlotKey, Source, Veto, Why};

use super::super::{Next, Owed, Scenes, Shell};
use super::Visit;
use super::boxed::{BoxInput, BoxTold, Boxes};
use super::model::ChipTarget;
use super::pick::{self, ChipShown, PickInput};

/// What the box asks of the pump.
pub(crate) enum Input {
    /// Enter or Send, with the box's words.
    Send(String),
    /// The words a deferred send gave back, sent again as the box still holds them.
    Resend(String),
    /// "Send and stop it", with the box's words now.
    Replace(String),
    /// "Not now": the question closes and the words stay.
    NotNow,
    /// The box's words changed: a send's question asked about the old words, so it closes as Not
    /// now does; a repeat's and a Carry on's ask about a stopped conversation, so they stay.
    Edited,
    /// Stop, or Esc while Kumo works.
    Stop,
    /// The model chip and its picker.
    Pick(PickInput),
    /// The screen check ticked or unticked.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "the view ticks it once typed screen is offered (OSC-1105 E)"
        )
    )]
    ScreenCheck(bool),
    /// A box mounted as an input custody editor.
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "the box view moves onto input custody next (OSC-1670)"
        )
    )]
    Box(BoxInput),
}

impl fmt::Debug for Input {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Send(words) => f.debug_struct("Send").field("len", &words.len()).finish(),
            Self::Resend(words) => f.debug_struct("Resend").field("len", &words.len()).finish(),
            Self::Replace(words) => f
                .debug_struct("Replace")
                .field("len", &words.len())
                .finish(),
            Self::NotNow => f.write_str("NotNow"),
            Self::Edited => f.write_str("Edited"),
            Self::Stop => f.write_str("Stop"),
            Self::Pick(input) => f.debug_tuple("Pick").field(input).finish(),
            Self::ScreenCheck(on) => f.debug_tuple("ScreenCheck").field(on).finish(),
            Self::Box(input) => f.debug_tuple("Box").field(input).finish(),
        }
    }
}

/// What the pump tells the box once.
pub(crate) enum Told {
    /// The answer to a send of `sent` to `to`.
    Answered {
        sent: String,
        submission: Submission,
        to: Target,
    },
    /// A turn the brain refused before keeping it, for `to`'s box while it is empty.
    Restore { words: Content, to: Target },
    /// The pair opened to turns: the box sends `sent` again only if it still holds exactly it.
    Ready(String),
    /// For one box's editor, through input custody.
    Box(BoxTold),
}

impl fmt::Debug for Told {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Answered {
                sent,
                submission,
                to,
            } => f
                .debug_struct("Answered")
                .field("len", &sent.len())
                .field("submission", submission)
                .field("to", to)
                .finish(),
            Self::Restore { words, to } => f
                .debug_struct("Restore")
                .field("len", &words.len())
                .field("to", to)
                .finish(),
            Self::Ready(sent) => f.debug_struct("Ready").field("len", &sent.len()).finish(),
            Self::Box(told) => f.debug_tuple("Box").field(told).finish(),
        }
    }
}

/// What a box's words were typed for: Kumo's chat, or the Tasks pane its view entered.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Route {
    Chat,
    Pane(u64),
}

/// A send waiting, from `visit`'s box on `route` and `pair`: while its pair's stopped speech
/// drains, or until the pair is ready. The box keeps its words, and sends them again only while
/// it still holds exactly them. No `Debug`: it carries the words.
pub(crate) struct CutSend {
    visit: Visit,
    route: Route,
    pair: u64,
    words: String,
}

impl CutSend {
    pub(crate) fn pair(&self) -> u64 {
        self.pair
    }
}

/// What the box shows from the pump's state.
#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct Composer {
    /// A pair is open, so Send can be pressed.
    pub(crate) online: bool,
    /// This chat's own turn works, so Stop shows instead of Send.
    pub(crate) working: bool,
    /// The panel's Esc stops or clears something, another task's run included, so the panel stays.
    pub(crate) stops: bool,
    /// The open question.
    pub(crate) asking: Option<Asking>,
    /// The model chip and its picker.
    pub(crate) chip: ChipShown,
    /// The slot a box mounting now enters, under its pane; none on the overview.
    pub(crate) slot: Option<(SlotKey, Pane)>,
    /// Why that slot holds an unsent item, shown with Restore.
    pub(crate) held: Option<Why>,
}

/// What ends the message box's second row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Trailing {
    /// The talk keys, a reminder while the box is empty.
    Keys,
    Send,
    Stop,
}

impl Composer {
    /// Stop while this chat's turn works; otherwise the keys until the box holds words, then Send.
    pub(crate) fn trailing(&self, draft: &str) -> Trailing {
        if self.working {
            Trailing::Stop
        } else if draft.trim().is_empty() {
            Trailing::Keys
        } else {
            Trailing::Send
        }
    }
}

/// The question a send asks while a task works.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Asking {
    /// The working task's title, when a page names its exact run.
    pub(crate) task: Option<String>,
}

impl fmt::Debug for Asking {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Asking")
            .field("task_len", &self.task.as_ref().map(String::len))
            .finish()
    }
}

impl fmt::Debug for Composer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Composer")
            .field("online", &self.online)
            .field("working", &self.working)
            .field("stops", &self.stops)
            .field("asking", &self.asking)
            .field("chip", &self.chip)
            .field("slot", &self.slot)
            .field("held", &self.held)
            .finish()
    }
}

/// What the open question would send once a working task may be stopped.
pub(super) enum Question {
    Send(TaskReplacement),
    /// A custody box's send: custody's question, at the source that asked it, and the frame
    /// `Runs` builds once it is confirmed.
    Boxed(Source, Offer, TaskReplacement),
    /// A message's repeat, which `Runs` holds.
    Repeat(WorkingTask),
    /// The open task's Carry on, spent with the question's answer.
    CarryOn(ThreadId, CarryOn, TaskReplacement),
}

impl Question {
    fn working(&self) -> WorkingTask {
        match self {
            Self::Send(offer) | Self::CarryOn(_, _, offer) | Self::Boxed(_, _, offer) => {
                offer.working()
            }
            Self::Repeat(working) => *working,
        }
    }
}

/// The pump's half of the box: the open question, a send held for its pair, and what is owed.
#[derive(Default)]
pub(super) struct Compose {
    pub(super) asking: Option<(Visit, Question)>,
    pub(super) boxes: Boxes,
    held: Option<CutSend>,
    /// The send whose words went back to its box: the box's resend goes only on it.
    ready: Option<CutSend>,
    /// The visit whose repeat waits for its pair's `TextReady`.
    repeat_held: Option<Visit>,
    pub(super) told: Vec<Told>,
    /// The screen check, ticked under the offer it stands for.
    pub(super) screen: Option<ScreenCheck>,
    /// A pictured send waiting for its cover and the screen watch.
    pub(super) covering: Option<super::screen_send::ScreenSend>,
    /// The pair and turn of the newest pictured send written, whose refusal says so.
    pub(super) pictured: Option<(u64, u32)>,
    /// A settle dropped a ticked check since the box's last Enter: a deferred send, and the box's
    /// resend of it, are refused, never sent plain.
    pub(super) screen_lost: bool,
    /// What the box was last told, while a visit shows it.
    shown: Option<Composer>,
    /// The model picker while it's open, and what its chip edited when it opened.
    pub(super) picker: Option<(ChipTarget, Picker)>,
}

impl Compose {
    /// No question or cover stands, so a new send may be decided.
    pub(super) fn free(&self) -> bool {
        self.asking.is_none() && self.covering.is_none()
    }

    pub(super) fn restore(&mut self, words: Content, to: Target) {
        self.told.push(Told::Restore { words, to });
    }
}

impl super::Model {
    /// Closes the open question; a repeat's ask goes with it. False when none was open.
    pub(super) fn close_question(&mut self) -> bool {
        let closed = self.compose.asking.take();
        match &closed {
            Some((_, Question::Repeat(_))) => {
                self.runs.drop_repeat();
                self.refresh();
            }
            Some((_, Question::Boxed(source, offer, _))) => {
                self.compose.boxes.custody.decline(*source, offer);
            }
            _ => {}
        }
        closed.is_some()
    }

    /// Where `visit`'s box sends now: Chat while no Tasks visit shows on its host, else the pane
    /// its view entered. None until the view shows the current pane: words sent before were
    /// typed for another.
    // shortcut: a send is checked against the pane its box last entered, not the field that typed
    // it; input custody (OSC-1670) carries that seat on the event and deletes this.
    fn route(&self, visit: &Visit) -> Option<Route> {
        match &self.tasks {
            Some(tasks) if tasks.host() == visit.host() => {
                self.overview.entered_pane(tasks, visit).map(Route::Pane)
            }
            _ => Some(Route::Chat),
        }
    }

    /// The box asks before a Carry on stops a working task, so a lent target stays meanwhile.
    pub(super) fn asks_carry_on(&self) -> bool {
        matches!(self.compose.asking, Some((_, Question::CarryOn(..))))
    }
}

impl Shell {
    pub(in crate::platform::shell) fn open_session(&self) -> Option<Session> {
        self.session.clone().filter(Session::open)
    }

    pub(crate) fn compose(&mut self, visit: Visit, input: Input, now: Instant) {
        if let Input::Box(input) = input {
            return self.box_input(&visit, input, now);
        }
        let route = {
            let m = self.chat.0.borrow();
            if !self.admits_chat(visit.host()) || m.visit.as_ref() != Some(&visit) {
                return;
            }
            m.route(&visit)
        };
        let route = match &input {
            Input::Resend(words) => self.ready_route(&visit, words),
            _ => route,
        };
        // Words sent before the view showed the current pane were typed for another, and a resend
        // goes only where its words were first sent: they stay in the box.
        if route.is_none() && matches!(input, Input::Send(_) | Input::Resend(_)) {
            return;
        }
        if matches!(input, Input::Send(_)) {
            self.chat.0.borrow_mut().compose.screen_lost = false;
        }
        match input {
            Input::Resend(words) if self.chat.0.borrow().compose.screen_lost => {
                self.lost_resend(words);
            }
            Input::Send(words) | Input::Resend(words) => {
                let free = self.chat.0.borrow().compose.free();
                if free && let Some(route) = route {
                    self.send(visit, route, words, now);
                }
            }
            Input::Replace(words) => self.replace(&visit, words),
            Input::NotNow => {
                self.chat.0.borrow_mut().close_question();
            }
            Input::Edited => {
                let mut m = self.chat.0.borrow_mut();
                if matches!(
                    m.compose.asking,
                    Some((_, Question::Send(_) | Question::Boxed(..)))
                ) {
                    m.close_question();
                }
            }
            Input::Stop => {
                self.stop_moving();
            }
            Input::Pick(input) => self.pick(pick::PickAt::Chat, input),
            Input::ScreenCheck(on) => self.tick_screen(on),
            Input::Box(_) => {}
        }
    }

    fn send(&mut self, visit: Visit, route: Route, words: String, now: Instant) {
        let session = self.open_session();
        if self.typed_cut(&visit, route, session.as_ref(), &words, now) {
            return;
        }
        let admission = typing::admit(&self.link, session.as_ref());
        let screen = self.screen_now();
        let mut m = self.chat.0.borrow_mut();
        let to = m.runs.target();
        // A lent target stays on its task until the brain answers the turn sent there.
        let decision = if m.lent.is_some() {
            Decision::Refused(Text::TurnBusy)
        } else {
            typing::decide(&m.runs, admission, &words)
        };
        if let Some(taken) = super::screen_send::taken(&mut m.compose.screen, screen, &decision) {
            drop(m);
            return self.typed_screen_send(visit, words, to, taken, now);
        }
        let accepted = matches!(decision, Decision::Now);
        let submission = match decision {
            Decision::Now => typing::submit(&mut m.runs, &self.link, session.as_ref(), &words),
            Decision::Refused(text) => Submission::Refused(text),
            Decision::Ask(offer) => {
                m.compose.asking = Some((visit, Question::Send(offer)));
                return;
            }
            Decision::Wait => {
                if let Some(session) = &session {
                    m.compose.held = Some(CutSend {
                        visit,
                        route,
                        pair: session.generation(),
                        words,
                    });
                }
                return;
            }
            Decision::Ignore => return,
        };
        m.compose.held = None;
        m.compose.told.push(Told::Answered {
            sent: words,
            submission,
            to,
        });
        drop(m);
        // An accepted send is the newest explicit input, even if it then failed.
        if accepted {
            self.typed_gave_way(now);
        }
    }

    /// An Enter over this pair's queued speech, or while its stopped speech drains: words only
    /// the pair keeps out wait on that drain, unsent and still in the box. False sends or refuses
    /// them the ordinary way.
    fn typed_cut(
        &mut self,
        visit: &Visit,
        route: Route,
        session: Option<&Session>,
        words: &str,
        now: Instant,
    ) -> bool {
        let Some(session) = session else {
            return false;
        };
        {
            let m = self.chat.0.borrow();
            if m.lent.is_some()
                || !matches!(
                    typing::decide(&m.runs, Admission::Proceed, words),
                    Decision::Now
                )
            {
                return false;
            }
        }
        // The worker's own presentation, read before anything else can wait on a lock.
        let speaking = session.speaking();
        let run = match speaking.map(|run| (run, self.link.text_block(session, run))) {
            Some((run, Ok(TurnBlock::Speech))) => Some((run, true)),
            Some((run, Err(_))) => Some((run, false)),
            _ if matches!(
                typing::admit(&self.link, Some(session)),
                Admission::Refused(_)
            ) =>
            {
                None
            }
            _ => return false,
        };
        let send = CutSend {
            visit: visit.clone(),
            route,
            pair: session.generation(),
            words: words.to_owned(),
        };
        self.typed_wait(send, run, now)
    }

    /// Whether `send` still is its box's: that visit shows the pane it was typed for, on its pair.
    pub(in crate::platform::shell) fn typed_current(&self, send: &CutSend) -> bool {
        let m = self.chat.0.borrow();
        !self.link.is_quitting()
            && self.admits_chat(send.visit.host())
            && m.visit.as_ref() == Some(&send.visit)
            && m.route(&send.visit) == Some(send.route)
            && (self.open_session()).is_some_and(|session| session.generation() == send.pair)
    }

    /// The route of the send whose words `visit`'s box resends, while that send is still current.
    // shortcut: one receipt held beside the box's own draft; input custody (OSC-1670) keeps a
    // waiting send in its slot and deletes this.
    fn ready_route(&mut self, visit: &Visit, words: &str) -> Option<Route> {
        let ready = self.chat.0.borrow_mut().compose.ready.take()?;
        (ready.visit == *visit && ready.words == words && self.typed_current(&ready))
            .then_some(ready.route)
    }

    /// Gives `send`'s words back to its box, which may send them again only on this receipt.
    fn give_back(&mut self, send: CutSend) {
        let told = self.replayed(send.words.clone());
        let mut m = self.chat.0.borrow_mut();
        if matches!(told, Told::Ready(_)) {
            m.compose.ready = Some(send);
        }
        m.compose.told.push(told);
    }

    /// The pair takes the waiting send: its box sends it again while it holds exactly it.
    pub(in crate::platform::shell) fn typed_ready(&mut self, send: CutSend) {
        if self.typed_current(&send) {
            self.give_back(send);
        }
    }

    /// A send that won't go on stays in its box, refused only when the pair never took it.
    pub(in crate::platform::shell) fn typed_dropped(
        &mut self,
        send: CutSend,
        notice: Option<Text>,
    ) {
        let refusal = match notice {
            Some(Text::HoldCancelled) | None => return,
            Some(Text::AnotherTaskWorking) => Text::AnotherTaskWorking,
            Some(Text::HoldFailed) => Text::TurnNotSent,
            Some(_) => Text::TurnBusy,
        };
        if self.typed_current(&send) {
            let mut m = self.chat.0.borrow_mut();
            let to = m.runs.target();
            m.compose.told.push(Told::Answered {
                sent: send.words,
                submission: Submission::Refused(refusal),
                to,
            });
        }
    }

    fn replace(&mut self, visit: &Visit, words: String) {
        let session = self.open_session();
        let mut m = self.chat.0.borrow_mut();
        let Some((_, question)) = m.compose.asking.take_if(|(asked, _)| *asked == *visit) else {
            return;
        };
        let offer = match question {
            Question::Send(offer) => offer,
            Question::Boxed(source, offer, _) => {
                m.compose.boxes.custody.decline(source, &offer);
                return;
            }
            Question::Repeat(working) => {
                drop(m);
                self.decide_repeat(visit.clone(), Some(working));
                return;
            }
            Question::CarryOn(thread, action, offer) => {
                drop(m);
                self.carry_on_with(thread, action, Some(offer));
                return;
            }
        };
        let to = m.runs.target();
        let audio = self.link.audio_session();
        let result = m
            .runs
            .confirm_task_replacement(offer, &words, audio, |turn| {
                session
                    .as_ref()
                    .is_some_and(|session| self.link.send_data(session, turn))
            });
        m.compose.told.push(Told::Answered {
            sent: words,
            submission: result.into(),
            to,
        });
    }

    /// The open task's Carry on: a new turn in its stopped conversation, asking first, as a send
    /// does, when another task is working.
    pub(in crate::platform::shell) fn carry_on(&mut self) {
        let visit = self.chat.0.borrow().visit.clone();
        let Some(visit) = visit.filter(|visit| self.admits_chat(visit.host())) else {
            return;
        };
        let Target::Task(thread) = self.chat.0.borrow().runs.target() else {
            return;
        };
        self.carry_on_in(visit, thread);
    }

    /// Kumo's chat's Carry on, on its note `event` that the user's turn stopped a task: input's
    /// target is lent to the task, as a card's reply lends it, so a hold meanwhile goes to the
    /// task too. A press once the task moved on sends nothing.
    pub(in crate::platform::shell) fn carry_on_from_chat(&mut self, visit: &Visit, event: EventId) {
        if !self.admits_chat(visit.host()) {
            return;
        }
        let thread = {
            let mut m = self.chat.0.borrow_mut();
            // A lent target is the task's, so a second press while it is lent does nothing.
            if m.visit.as_ref() != Some(visit) || m.runs.target() != Target::Kumo {
                return;
            }
            let Some((thread, run)) = m.stopped_task(event) else {
                return;
            };
            if !m.waiting(thread, run) || !m.runs.select_thread(Some(thread)) {
                return;
            }
            m.lent = Some(thread);
            m.refresh();
            thread
        };
        self.carry_on_in(visit.clone(), thread);
    }

    fn carry_on_in(&mut self, visit: Visit, thread: ThreadId) {
        let mut m = self.chat.0.borrow_mut();
        // Runs refuses a latest run that wasn't stopped.
        let latest = m.carry_on_row(thread).and_then(|row| row.task?.latest_run);
        let words = Strings::english().get(Text::TaskCarryOnWords);
        let offered = m
            .carry_on_row(thread)
            .zip(latest)
            .map_or(Err(Refused::Busy), |(row, latest)| {
                m.runs.offer_carry_on(row, latest.id)
            });
        let action = match offered {
            Ok(action) => action,
            Err(refused) => {
                m.compose.told.push(Told::Answered {
                    sent: words,
                    submission: Err(refused).into(),
                    to: Target::Task(thread),
                });
                return;
            }
        };
        match m.runs.offer_task_replacement(&words) {
            Ok(Some(offer)) => {
                m.compose.asking = Some((visit, Question::CarryOn(thread, action, offer)));
            }
            Ok(None) => {
                drop(m);
                self.carry_on_with(thread, action, None);
            }
            Err(refused) => m.compose.told.push(Told::Answered {
                sent: words,
                submission: Err(refused).into(),
                to: Target::Task(thread),
            }),
        }
    }

    fn carry_on_with(
        &mut self,
        thread: ThreadId,
        action: CarryOn,
        consent: Option<TaskReplacement>,
    ) {
        let session = self.open_session();
        let audio = self.link.audio_session();
        let words = Strings::english().get(Text::TaskCarryOnWords);
        let mut m = self.chat.0.borrow_mut();
        let m = &mut *m;
        let row = m.carry_on_row(thread).cloned();
        let result = match row {
            Some(row) => m
                .runs
                .carry_on(&row, action, &words, consent, audio, |turn| {
                    session
                        .as_ref()
                        .is_some_and(|session| self.link.send_data(session, turn))
                }),
            None => Err(Refused::Busy),
        };
        m.compose.told.push(Told::Answered {
            sent: words,
            submission: result.into(),
            to: Target::Task(thread),
        });
    }

    /// A message's Try again or Ask again: a second press while one goes does nothing.
    pub(crate) fn repeat(&mut self, visit: Visit, event: EventId, how: RepeatHow) {
        if !self.admits_chat(visit.host()) || self.chat.0.borrow().visit.as_ref() != Some(&visit) {
            return;
        }
        if self.chat.0.borrow_mut().runs.ask_repeat(event, how) {
            self.decide_repeat(visit, None);
        }
    }

    /// Decides the asked repeat against what its page offers now; one that would stop a working
    /// task asks first, and one its pair isn't ready for waits for `TextReady`.
    fn decide_repeat(&mut self, visit: Visit, confirmed: Option<WorkingTask>) {
        let session = self.open_session();
        let admission = typing::admit(&self.link, session.as_ref());
        let mut m = self.chat.0.borrow_mut();
        m.project();
        let offered = m
            .runs
            .repeat_asked()
            .and_then(|event| m.member().1.offered(event));
        let decision = m.runs.decide_repeat(
            admission,
            |_| offered,
            confirmed,
            |message| {
                session
                    .as_ref()
                    .is_some_and(|session| self.link.send_data(session, message))
            },
        );
        match decision {
            RepeatDecision::Wait => m.compose.repeat_held = Some(visit),
            RepeatDecision::Ask(working) => {
                m.compose.asking = Some((visit, Question::Repeat(working)));
            }
            RepeatDecision::Sent | RepeatDecision::Refused(_) | RepeatDecision::Ignore => {}
        }
        m.refresh();
    }

    /// Asks the draw-timing fixture's question once the pair admits turns, the brain has answered
    /// the replay's model, and a drawing stage has made its device, as a typed send would, with no
    /// box to answer.
    pub(in crate::platform::shell) fn ask_fixture(&mut self) {
        let Some(ask) = self.fixture else {
            return;
        };
        if self.replay_owed.is_some() {
            return;
        }
        // The question stands in for a hold, whose start wakes the stage before anything is asked.
        if let Scenes::Drawn(drawings) = &mut self.scenes
            && !drawings.warmed()
        {
            drawings.wake();
            return;
        }
        let Some(session) = self.open_session() else {
            return;
        };
        let admission = typing::admit(&self.link, Some(&session));
        let mut m = self.chat.0.borrow_mut();
        if !matches!(typing::decide(&m.runs, admission, ask), Decision::Now) {
            return;
        }
        self.fixture = None;
        if typing::submit(&mut m.runs, &self.link, Some(&session), ask) != Submission::Sent {
            tracing::warn!("the draw-timing fixture wasn't sent");
        }
    }

    /// Esc's first claim: an open question closes as Not now does, stopping nothing. False when
    /// none is open.
    /// An open question, which Esc closes ahead of anything else.
    pub(crate) fn asking(&self) -> bool {
        self.chat.0.borrow().compose.asking.is_some()
    }

    pub(crate) fn close_question(&mut self) -> bool {
        self.chat.0.borrow_mut().close_question()
    }

    /// The one stop of Esc and Stop: cancels the turns sent and not answered and fences the moving
    /// run. On a drawing shell the presenter stops that run's drawing as the brain is told, or the
    /// drawing alone when only it moves. False when nothing moves.
    pub(crate) fn stop_moving(&mut self) -> bool {
        if self.cancel_cover() {
            return true;
        }
        self.chat.0.borrow_mut().veto(Veto::Stop);
        let now = Instant::now();
        let (working, (stop, pictured)) = {
            let Scenes::Drawn(drawings) = &self.scenes else {
                return self.stop_typed();
            };
            let mut m = self.chat.0.borrow_mut();
            let working = m.runs.working();
            if working {
                m.compose.held = None;
            }
            (
                working,
                escape::stop_moving(&mut m.runs, drawings.presenter(), now),
            )
        };
        let moving = working || !matches!(stop, MovingStop::Idle);
        self.drive(|driver| match stop {
            MovingStop::Run(message) => owner::stop_run(driver, message),
            MovingStop::Drawing => {
                driver.place();
                match escape::stop_drawing(driver.presenter(), now) {
                    Some(effects) => owner::scene_effects(driver, effects),
                    None => owner::draw_changed(driver),
                }
            }
            MovingStop::Idle => {}
        });
        if let Some(message) = pictured {
            self.drive(|driver| owner::stop_run(driver, message));
        }
        moving
    }

    /// A typed run's stop with no drawing owner: told on the open pair only.
    fn stop_typed(&mut self) -> bool {
        let Some(session) = self.open_session() else {
            return false;
        };
        let stop = {
            let mut m = self.chat.0.borrow_mut();
            if !m.runs.working() {
                return false;
            }
            m.compose.held = None;
            m.runs.stop()
        };
        for stop in [stop.run, stop.pictured].into_iter().flatten() {
            if !self.tell_stop(session.clone(), stop) {
                tracing::warn!("couldn't send a typed run's stop");
            }
        }
        true
    }

    /// The pair's turn answers that only the box's sends start.
    pub(crate) fn compose_heard(&mut self, event: &LinkEvent) {
        match *event {
            LinkEvent::TextReady { generation } => {
                (self.chat.0.borrow_mut()).box_heard(Some(Heard::Ready { pair: generation }));
                let repeat = self.chat.0.borrow_mut().compose.repeat_held.take();
                if let Some(visit) = repeat {
                    self.decide_repeat(visit, None);
                }
                let held = self.chat.0.borrow_mut().compose.held.take();
                if let Some(send) = held
                    && send.pair == generation
                    && self.typed_current(&send)
                {
                    self.give_back(send);
                }
            }
            LinkEvent::RunState {
                generation,
                run,
                thread,
                phase,
                ref error,
                origin,
            } if self
                .open_session()
                .is_some_and(|s| s.generation() == generation) =>
            {
                let heard = Runs::heard(generation, run, thread, phase, error.as_ref(), origin);
                self.chat.0.borrow_mut().box_heard(heard);
            }
            LinkEvent::TurnRefused {
                generation,
                turn,
                thread,
            } if self
                .open_session()
                .is_some_and(|s| s.generation() == generation) =>
            {
                let mut m = self.chat.0.borrow_mut();
                if let Some(thread) = thread
                    && let Some(draft) = m.overview.refused(generation, turn, thread)
                {
                    if let Some(words) = m.runs.refused_card(turn, thread) {
                        self.owed.push(Owed::Next(Next::Answered(
                            thread,
                            draft,
                            Told::Restore {
                                words,
                                to: Target::Task(thread),
                            },
                        )));
                    }
                } else {
                    // `Runs` settles its ledger and gives nothing back for a claimed turn, whose
                    // words custody brings home.
                    if let Some(text) = m.runs.refused(turn, thread) {
                        let to = m.runs.target();
                        m.compose.restore(text, to);
                    }
                    m.box_heard(Some(Heard::Refused {
                        pair: generation,
                        turn,
                        target: thread,
                    }));
                }
                if (m.compose.pictured)
                    .take_if(|p| *p == (generation, turn))
                    .is_some()
                {
                    let to = m.runs.target();
                    m.compose
                        .told
                        .push(super::screen_send::refusal(String::new(), to));
                }
                m.refresh();
            }
            _ => {}
        }
    }

    /// Closes a question or held send its visit, target, pair or task no longer backs, and owes
    /// the box what changed.
    pub(super) fn compose_settle(&mut self, now: Instant) {
        self.screen_settle();
        let online = self.open_session().is_some();
        let stops = !matches!(
            self.escape_decision(escape::Panel::Open, now),
            escape::Escape::Dismiss
        );
        // Read under a shared borrow: admission reads the runs too.
        let (asking, held) = {
            let m = self.chat.0.borrow();
            let current =
                |visit: &Visit| m.visit.as_ref() == Some(visit) && self.admits_chat(visit.host());
            let asking = m.compose.asking.as_ref().is_some_and(|(visit, question)| {
                current(visit)
                    && match question {
                        Question::Send(offer)
                        | Question::CarryOn(_, _, offer)
                        | Question::Boxed(_, _, offer) => m.runs.replacement_stands(offer),
                        Question::Repeat(working) => {
                            m.runs.repeat_asked().is_some()
                                && m.runs.hold_warning() == Some(*working)
                        }
                    }
            });
            let held = m.compose.held.as_ref().is_some_and(|send| {
                current(&send.visit)
                    && m.route(&send.visit) == Some(send.route)
                    && self
                        .session
                        .as_ref()
                        .is_some_and(|s| s.generation() == send.pair)
            });
            (asking, held)
        };
        let target = self.chip_settle();
        let mut m = self.chat.0.borrow_mut();
        if !asking {
            m.close_question();
        }
        if !held {
            m.compose.held = None;
        }
        if m.visit.is_none() {
            m.compose.picker = None;
        }
        let open = self.open_session().map(|session| session.generation());
        m.paired(open);
        let boxed = m.box_shown();
        let retired = m.compose.boxes.custody.intent(boxed);
        debug_assert!(retired.gesture().is_none(), "custody holds no hold yet");
        let slot = match boxed {
            custody::Shown::Chat => Some(SlotKey::Kumo),
            custody::Shown::Detail(slot) => Some(slot),
            custody::Shown::Overview => None,
        };
        let custody = &m.compose.boxes.custody;
        let (slot, held) = (
            slot.map(|slot| (slot, custody.pane())),
            slot.and_then(|slot| custody.held(slot)),
        );
        let shown = Composer {
            online: online && !m.runs.maintenance_connection(),
            // Another task's run asks before it stops, so Send stays for it.
            working: online && m.runs.working() && m.runs.hold_warning().is_none(),
            stops,
            asking: m.compose.asking.as_ref().map(|(_, question)| Asking {
                task: m.working_name(question.working()).map(str::to_owned),
            }),
            chip: pick::chat_chip(
                &self.prefs,
                &m.runs.model_choice(),
                target,
                m.compose.picker.as_ref().map(|(_, picker)| picker),
            ),
            slot,
            held,
        };
        let told = std::mem::take(&mut m.compose.told);
        // Told again on each visit, so no box shows what was true before it was hidden.
        let shown = m.visit.is_some().then_some(shown);
        let changed = shown.is_some() && m.compose.shown != shown;
        m.compose.shown.clone_from(&shown);
        drop(m);
        self.owed
            .extend(told.into_iter().map(|told| Owed::Next(Next::Compose(told))));
        if let Some(shown) = shown.filter(|_| changed) {
            self.owed.push(Owed::Next(Next::Composer(shown)));
        }
    }
}

#[cfg(test)]
impl Shell {
    /// The slot and pane the last composer told the box to mount on.
    pub(crate) fn box_slot_for_tests(&self) -> Option<(SlotKey, Pane)> {
        let m = self.chat.0.borrow();
        m.compose.shown.as_ref().and_then(|shown| shown.slot)
    }

    /// Holds `words` for pair `pair`, as a send a queued pair's registration made wait; the
    /// recording link never awaits a registration, so tests can't reach `Decision::Wait` itself.
    pub(crate) fn hold_send(&mut self, visit: Visit, pair: u64, words: &str) {
        let mut m = self.chat.0.borrow_mut();
        let route = m.route(&visit).expect("the box shows its pane");
        m.compose.held = Some(CutSend {
            visit,
            route,
            pair,
            words: words.into(),
        });
    }
}
