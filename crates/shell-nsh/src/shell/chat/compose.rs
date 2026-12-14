//! The message box's pump: the open question, the composer it shows, and what its turns answer.
//! A box's press is input custody's ([`super::boxed`]); a card's reply and Carry on still answer
//! with [`Told::Answered`] until they move onto custody too.

use std::fmt;
use std::time::Instant;

use kumochi_protocol::message::{Content, EventId, RepeatHow, ThreadId, WorkingTask};
use kumochi_shell_core::escape::{self, MovingStop};
use kumochi_shell_core::link::{LinkEvent, Session};
use kumochi_shell_core::picker::Picker;
use kumochi_shell_core::presence::typing::{self, Decision, ScreenCheck, Submission};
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
    Box(BoxInput),
}

impl fmt::Debug for Input {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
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
            Self::Box(told) => f.debug_tuple("Box").field(told).finish(),
        }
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
            Self::CarryOn(_, _, offer) | Self::Boxed(_, _, offer) => offer.working(),
            Self::Repeat(working) => *working,
        }
    }

    /// Whether `editor`'s Not now or Send and stop it answers this question: a box's own only from
    /// that box, a repeat's or a Carry on's from whichever box shows it.
    pub(super) fn answered_by(&self, editor: custody::EditorId) -> bool {
        match self {
            Self::Boxed(at, ..) => at.editor == editor,
            Self::Repeat(_) | Self::CarryOn(..) => true,
        }
    }
}

/// The pump's half of the box: the open question, the boxes' custody, and what is owed.
#[derive(Default)]
pub(super) struct Compose {
    pub(super) asking: Option<(Visit, Question)>,
    pub(super) boxes: Boxes,
    /// The visit whose repeat waits for its pair's `TextReady`.
    repeat_held: Option<Visit>,
    pub(super) told: Vec<Told>,
    /// The screen check, ticked under the offer it stands for.
    pub(super) screen: Option<ScreenCheck>,
    /// A pictured send waiting for its cover and the screen watch.
    pub(super) covering: Option<super::screen_send::ScreenSend>,
    /// The pair and turn of the newest pictured send written, whose refusal says so.
    pub(super) pictured: Option<(u64, u32)>,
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

    /// The box asks before a Carry on stops a working task, so a lent target stays meanwhile.
    pub(super) fn asks_carry_on(&self) -> bool {
        matches!(self.compose.asking, Some((_, Question::CarryOn(..))))
    }
}

impl Shell {
    pub(in crate::platform::shell) fn open_session(&self) -> Option<Session> {
        self.session.clone().filter(Session::open)
    }

    pub(crate) fn compose(&mut self, visit: &Visit, input: Input, now: Instant) {
        if let Input::Box(input) = input {
            return self.box_input(visit, input, now);
        }
        if !self.admits_chat(visit.host()) || self.chat.0.borrow().visit.as_ref() != Some(visit) {
            return;
        }
        match input {
            Input::Edited => {
                let mut m = self.chat.0.borrow_mut();
                if matches!(m.compose.asking, Some((_, Question::Boxed(..)))) {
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

    /// Send and stop it, for a repeat's or a Carry on's question at `visit`: what it asked about
    /// goes, stopping the working task. A box's own question is custody's (`box_press`).
    pub(super) fn confirm_asked(&mut self, visit: &Visit) {
        let question = (self.chat.0.borrow_mut().compose.asking).take_if(|(asked, question)| {
            asked == visit && matches!(question, Question::Repeat(_) | Question::CarryOn(..))
        });
        match question {
            Some((_, Question::Repeat(working))) => {
                self.decide_repeat(visit.clone(), Some(working));
            }
            Some((_, Question::CarryOn(thread, action, offer))) => {
                self.carry_on_with(thread, action, Some(offer));
            }
            _ => {}
        }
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
        self.typed_gave_way(Instant::now());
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
        let asking = {
            let m = self.chat.0.borrow();
            let current =
                |visit: &Visit| m.visit.as_ref() == Some(visit) && self.admits_chat(visit.host());
            m.compose.asking.as_ref().is_some_and(|(visit, question)| {
                current(visit)
                    && match question {
                        Question::CarryOn(_, _, offer) | Question::Boxed(_, _, offer) => {
                            m.runs.replacement_stands(offer)
                        }
                        Question::Repeat(working) => {
                            m.runs.repeat_asked().is_some()
                                && m.runs.hold_warning() == Some(*working)
                        }
                    }
            })
        };
        let target = self.chip_settle();
        let mut m = self.chat.0.borrow_mut();
        if !asking {
            m.close_question();
        }
        if m.visit.is_none() {
            m.compose.picker = None;
        }
        let open = self.open_session().map(|session| session.generation());
        m.box_settle(open);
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
}
