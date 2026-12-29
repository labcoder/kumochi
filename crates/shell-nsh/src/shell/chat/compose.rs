//! The message box's pump: the open question, the composer it shows, and what its turns answer.
//! A box's press and a card's reply are input custody's ([`super::boxed`]), and so are Carry on
//! and a repeat, as canned presses ([`super::canned`]).

use std::fmt;
use std::time::Instant;

use kumochi_protocol::message::{
    AppName, ControlToBrain, DataToShell, ErrorKey, GestureId, Phase, RunId, RunOrigin, UserError,
    WorkingTask,
};
use kumochi_protocol::voice::VoicePart;
use kumochi_shell_core::attach;
use kumochi_shell_core::escape::{self, MovingStop};
use kumochi_shell_core::link::{InputFence, LinkEvent, Session};
use kumochi_shell_core::picker::Picker;
use kumochi_shell_core::presence::typing::{self, Decision, ScreenCheck, Submission};
use kumochi_shell_core::presenter::owner::{self, Port};
use kumochi_shell_core::runs::{Applied, TaskReplacement};
use kumochi_shell_core::speaker::PlaybackFailure;
use kumochi_shell_core::strings::{Strings, Text};

use kumochi_shell_core::custody::{self, Heard, Offer, Pane, SlotKey, Source, Veto, Why};

use super::super::{Next, Owed, Scenes, Shell};
use super::attach::{AttachInput, ImageShown, Seen};
use super::boxed::{BoxInput, BoxTold, Boxes};
use super::canned::{Canned, Issuer};
use super::model::ChipTarget;
use super::pick::{self, ChipShown, PickInput};
use super::screen_send::{ScreenInput, ScreenSend, ScreenShown};
use super::{Chat, Visit};

/// What the box asks of the pump.
pub(crate) enum Input {
    /// The box's words changed: a send's question asked about the old words, so it closes as Not
    /// now does; a repeat's and a Carry on's ask about a stopped conversation, so they stay.
    Edited,
    /// Stop, for the work the box showed when it was pressed.
    Stop(StopFor),
    /// The model chip and its picker.
    Pick(PickInput),
    /// The screen button and its chip.
    Screen(ScreenInput),
    /// The screen button's window took focus.
    Looked,
    /// The picture button and the image's chip.
    Attach(AttachInput),
    /// The remove button of the app the new task in that draft is linked to.
    Unlink(SlotKey),
    /// A box mounted as an input custody editor.
    Box(BoxInput),
}

impl fmt::Debug for Input {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Edited => f.write_str("Edited"),
            Self::Stop(stop) => f.debug_tuple("Stop").field(stop).finish(),
            Self::Pick(input) => f.debug_tuple("Pick").field(input).finish(),
            Self::Screen(input) => f.debug_tuple("Screen").field(input).finish(),
            Self::Looked => f.write_str("Looked"),
            Self::Attach(input) => f.debug_tuple("Attach").field(input).finish(),
            Self::Unlink(slot) => f.debug_tuple("Unlink").field(slot).finish(),
            Self::Box(input) => f.debug_tuple("Box").field(input).finish(),
        }
    }
}

/// What the pump tells the box once.
#[derive(Debug)]
pub(crate) enum Told {
    /// For one box's editor, through input custody.
    Box(BoxTold),
}

/// The work shown at the press. The holds it ends are the link's to say
/// ([`InputFence::stop_holds`]): a released hold can still own its run while another gesture waits
/// for that run's speech to drain.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct StopFor {
    pub(crate) pair: u64,
    pub(crate) hold: Option<GestureId>,
    pub(crate) run: Option<RunId>,
    pub(crate) newest: u32,
    pub(crate) waiting: Option<u64>,
    pub(crate) drain: Option<u64>,
    pub(crate) cover: Option<u64>,
    /// The newest run the brain has named whose drawing still moves, which can outlast its answer.
    pub(crate) drawing: Option<RunId>,
    /// Another task's working run, which this press never ends: a send asks before it stops that one.
    pub(crate) spares: Option<RunId>,
}

impl StopFor {
    /// What a Stop pressed `now` on `pair` is for.
    fn shown(pair: u64, shell: &Shell, m: &super::Model, now: Instant) -> Self {
        let custody = &m.compose.boxes.custody;
        let spares = m.runs.hold_warning().map(|task| task.run);
        Self {
            pair,
            hold: (custody.holding())
                .filter(|(_, held)| *held == pair)
                .map(|(gesture, _)| gesture),
            run: m.runs.stoppable().filter(|run| Some(*run) != spares),
            newest: m.runs.newest_submission(),
            waiting: custody.waiting(),
            drain: shell.drain_waiting(pair),
            cover: (m.compose.covering.as_ref())
                .map(ScreenSend::press)
                .filter(|(covered, _)| *covered == pair)
                .and_then(|(_, permit)| permit),
            drawing: (shell.drawing_runs(now))
                .filter(|run| *run <= m.runs.newest_run() && Some(*run) != spares)
                .max(),
            spares,
        }
    }
}

/// The box's Stop on its way to the pump, with a visit to go with: every hold recognized by now on
/// the connection it was shown for ends before the pump hears the press, not just those the box had
/// shown.
pub(crate) fn press_stop(stop: StopFor, fence: Option<&InputFence>, post: impl FnOnce(Input)) {
    if let Some(fence) = fence {
        fence.stop_holds(stop.pair);
    }
    post(Input::Stop(stop));
}

/// What the box shows from the pump's state.
#[derive(Clone, Default, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each is a fact of its own that the box reads alone"
)]
pub(crate) struct Composer {
    /// A pair is open, so Send can be pressed.
    pub(crate) online: bool,
    /// This chat's own turn works, a drawing still moves, or a hold waits on the speech it cut, so
    /// Stop shows instead of Send.
    pub(crate) working: bool,
    /// What Stop stops, while it shows.
    pub(crate) stop: Option<StopFor>,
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
    /// The brain's reason for turning that item down.
    pub(crate) held_for: Option<ErrorKey>,
    /// A hold's picture was lost with words of that item.
    pub(crate) held_pictured: bool,
    /// What to say of that slot's draft while it is words that came back, untouched.
    pub(crate) given_back: Option<Said>,
    pub(crate) reply_notice: Option<Text>,
    /// That slot's images and the picture button; none where no image can be attached.
    pub(crate) image: Option<ImageShown>,
    /// The app that slot's new task is linked to.
    pub(crate) app: Option<AppName>,
    /// The screen button and its chip; none where no typed message can include the screen.
    pub(crate) screen: Option<ScreenShown>,
}

/// A line beside the box: the shell's own, or the brain's reason in the words of its error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Said {
    Text(Text),
    Error(ErrorKey),
    /// The same of a hold's words, whose picture wasn't kept.
    ErrorPictured(ErrorKey),
    /// Only this many of the chosen images were added.
    ImagesCut(usize),
}

impl From<Text> for Said {
    fn from(text: Text) -> Self {
        Self::Text(text)
    }
}

impl Said {
    pub(crate) fn words(self, strings: &Strings) -> String {
        match self {
            Self::Text(text) => strings.get(text),
            Self::Error(key) => strings.error(&key.into()),
            Self::ErrorPictured(key) => and_picture(strings, &strings.error(&key.into())),
            Self::ImagesCut(added) => strings.images_cut(added),
        }
    }
}

/// `said` of a hold's words, then that its picture wasn't kept.
pub(crate) fn and_picture(strings: &Strings, said: &str) -> String {
    strings.notice_pair(said, &strings.get(Text::PictureNotKept))
}

/// `text` about words that are kept, then the brain's reason for turning them down.
pub(crate) fn kept_line(strings: &Strings, text: Text, reason: Option<ErrorKey>) -> String {
    let kept = strings.get(text);
    match reason {
        Some(key) => strings.notice_pair(&kept, &strings.error(&key.into())),
        None => kept,
    }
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
    /// The image and the included screen this shows, as a press made on them carries them.
    pub(crate) fn seen(&self) -> Seen {
        Seen {
            screen: (self.screen.as_ref()).and_then(|screen| screen.included),
            ..self.image.as_ref().map_or_default(ImageShown::seen)
        }
    }

    /// Stop while this chat's turn works; otherwise the keys until the box holds words or an image,
    /// then Send.
    pub(crate) fn trailing(&self, draft: &str) -> Trailing {
        if self.working {
            Trailing::Stop
        } else if draft.trim().is_empty() && !self.holds_image() {
            Trailing::Keys
        } else {
            Trailing::Send
        }
    }

    fn holds_image(&self) -> bool {
        self.image
            .as_ref()
            .is_some_and(|image| !image.chips.is_empty())
    }

    /// Whether an image is there, or nearly, for words that aren't.
    pub(crate) fn awaits_words(&self) -> bool {
        self.holds_image() && self.image.as_ref().is_some_and(|i| i.blocked().is_none())
    }
}

/// The question a send asks while a task works.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Asking {
    /// The working task's title, when a page names its exact run.
    pub(crate) task: Option<String>,
    /// The offer this question was rendered for: an answer carries it back, and only the
    /// question that asked it takes it.
    pub(crate) offer: Option<Offer>,
}

impl fmt::Debug for Asking {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Asking")
            .field("task_len", &self.task.as_ref().map(String::len))
            .field("offer", &self.offer)
            .finish()
    }
}

impl fmt::Debug for Composer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Composer")
            .field("online", &self.online)
            .field("working", &self.working)
            .field("stop", &self.stop)
            .field("stops", &self.stops)
            .field("asking", &self.asking)
            .field("chip", &self.chip)
            .field("slot", &self.slot)
            .field("held", &self.held)
            .field("held_for", &self.held_for)
            .field("held_pictured", &self.held_pictured)
            .field("given_back", &self.given_back)
            .field("reply_notice", &self.reply_notice)
            .field("image", &self.image)
            .field("app", &self.app)
            .field("screen", &self.screen)
            .finish()
    }
}

/// What the open question would send once a working task may be stopped.
pub(super) enum Question {
    /// A custody box's send: custody's question, at the source that asked it, and the frame
    /// `Runs` builds once it is confirmed.
    Boxed(Source, Offer, TaskReplacement),
    /// A canned press's: custody's question, and Carry on's frame once it is confirmed.
    Canned(Canned, Offer, Option<TaskReplacement>),
}

impl Question {
    fn working(&self) -> WorkingTask {
        match self {
            Self::Boxed(_, offer, _) | Self::Canned(_, offer, _) => offer.working(),
        }
    }

    /// The offer this question answers: a press carries it back so a stale one can't settle it.
    pub(super) fn offer(&self) -> Offer {
        match self {
            Self::Boxed(_, offer, _) | Self::Canned(_, offer, _) => *offer,
        }
    }

    /// Whether `editor`'s Not now or Send and stop it answers this question: a box's own only from
    /// that box, a canned press's from whichever box shows it.
    pub(super) fn answered_by(&self, editor: custody::EditorId) -> bool {
        match self {
            Self::Boxed(at, ..) => at.editor == editor,
            Self::Canned(..) => true,
        }
    }
}

/// The pump's half of the box: the open question, the boxes' custody, and what is owed.
#[derive(Default)]
pub(super) struct Compose {
    pub(super) asking: Option<(Visit, Question)>,
    pub(super) boxes: Boxes,
    /// The canned press waiting for its pair's `TextReady`, and once custody resumed it.
    pub(super) canned: Option<Canned>,
    pub(super) resumed: Option<(Canned, custody::Ticket)>,
    /// The repeat a row holds back until the user sends its words on.
    pub(super) repeat_line: Option<super::canned::RepeatLine>,
    /// Why the last Carry on wasn't sent, for the control that pressed it.
    pub(super) carried: Option<(Issuer, Text)>,
    /// The pair, turn and control of the newest Carry on sent, whose refusal says so.
    pub(super) carrying: Option<(u64, u32, Issuer)>,
    pub(super) told: Vec<Told>,
    /// Why presses were kept, for the reasons that end by themselves (`Model::kept_settle`).
    pub(super) passing: Vec<custody::Keep>,
    /// Each conversation's attached images.
    pub(super) attached: attach::Attachments,
    /// The screen check, ticked under the offer it stands for.
    pub(super) screen: Option<ScreenCheck>,
    /// The conversation whose message the check was last ticked for.
    pub(super) screen_at: Option<SlotKey>,
    /// Conversations whose draft lost its check, each until its own box ticks or unticks, or the
    /// draft is sent: a press that sends nothing leaves it. The check can go while no box shows, and
    /// the person hears it once back there.
    pub(super) screen_gone: Vec<SlotKey>,
    /// A test's own switch, in place of the build's.
    #[cfg(test)]
    pub(super) typed_screen: Option<bool>,
    /// What the newest pictured press pointed at, until its send goes on: it can wait for its pair
    /// or for speech to end, and the pointer may be on another display by then.
    pub(super) aim: Option<super::screen_send::Aim>,
    /// A pictured send waiting for its cover and the screen watch.
    pub(super) covering: Option<super::screen_send::ScreenSend>,
    /// The newest pictured send written, until it is refused.
    pub(super) pictured: Option<super::screen_send::Pictured>,
    /// The conversation a pictured send the person stopped came home to, and the check it used,
    /// until the field answers for its words.
    pub(super) stopped: Option<(SlotKey, ScreenCheck)>,
    /// What the box was last told, while a visit shows it.
    pub(super) shown: Option<Composer>,
    /// The model picker while it's open, and what its chip edited when it opened.
    pub(super) picker: Option<(ChipTarget, Picker)>,
}

impl Compose {
    /// No question or cover stands, so a new send may be decided.
    pub(super) fn free(&self) -> bool {
        self.asking.is_none() && self.covering.is_none()
    }

    /// The check a message includes the screen under: ticked, or its send's own while that covers.
    pub(super) fn included(&self) -> Option<ScreenCheck> {
        (self.screen).or_else(|| self.covering.as_ref().map(ScreenSend::check))
    }

    /// Whether `slot`'s message has an image, or a file window is choosing one: a message carries
    /// one picture, so not the screen too.
    pub(super) fn imaged(&self, slot: Option<SlotKey>) -> bool {
        let shown = slot.is_some_and(|slot| self.attached.stamp(slot).is_some());
        self.attached.picking() || shown
    }
}

impl super::Model {
    /// Closes the open question; a repeat's ask goes with it. False when none was open.
    pub(super) fn close_question(&mut self) -> bool {
        let closed = self.compose.asking.take();
        match &closed {
            Some((_, Question::Canned(canned, offer, _))) => {
                self.compose.boxes.custody.decline_canned(offer);
                if !canned.issuer.carries_on() {
                    self.runs.drop_repeat();
                    self.refresh();
                }
            }
            Some((_, Question::Boxed(source, offer, _))) => {
                self.compose.boxes.custody.decline(*source, offer);
            }
            None => {}
        }
        closed.is_some()
    }

    /// A Carry on asks first or waits for its pair, so a lent target stays meanwhile.
    pub(super) fn holds_carry_on(&self) -> bool {
        let compose = &self.compose;
        let asked = match &compose.asking {
            Some((_, Question::Canned(canned, ..))) => Some(canned),
            _ => None,
        };
        (asked.into_iter())
            .chain(&compose.canned)
            .chain(compose.resumed.as_ref().map(|(canned, _)| canned))
            .any(|canned| canned.issuer.carries_on())
    }
}

impl Shell {
    pub(in crate::platform::shell) fn open_session(&self) -> Option<Session> {
        self.session.clone().filter(Session::open)
    }

    /// Whether `generation` is the pair the shell holds, open or not. A closed one stays held until
    /// its loss is heard, so what its brain said first still settles the turns sent on it. Sends and
    /// output ask [`Self::open_session`].
    pub(super) fn holds_pair(&self, generation: u64) -> bool {
        (self.session.as_ref()).is_some_and(|session| session.generation() == generation)
    }

    pub(crate) fn compose(&mut self, visit: &Visit, input: Input, now: Instant) {
        if let Input::Box(input) = input {
            return self.box_input(visit, input, super::boxed::Route::Box, now);
        }
        // The read is no visit's: whichever box draws the button may ask for it.
        if matches!(input, Input::Looked) {
            return self.screen_looked();
        }
        let visited =
            self.admits_chat(visit.host()) && self.chat.0.borrow().visit.as_ref() == Some(visit);
        if let Input::Stop(stop) = input {
            return self.stop_for(stop, visited.then_some(visit));
        }
        if !visited {
            return;
        }
        match input {
            Input::Edited => {
                let mut m = self.chat.0.borrow_mut();
                if matches!(m.compose.asking, Some((_, Question::Boxed(..)))) {
                    m.close_question();
                }
            }
            Input::Pick(input) => self.pick(pick::PickAt::Chat, input),
            Input::Screen(input) => self.screen_input(input),
            Input::Attach(input) => self.attach_input(input, now),
            Input::Unlink(slot) => self.chat.0.borrow_mut().unlink(slot),
            Input::Stop(_) | Input::Box(_) | Input::Looked => {}
        }
    }

    /// Asks the draw-timing fixture's question once the pair admits turns, the brain has answered
    /// the replay's model, and a drawing stage has made its device, as a typed send would, with no
    /// box to answer. A narrated one also waits for the brain's voice, or its steps would fall back
    /// to silence.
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
        if matches!(&self.scenes, Scenes::Drawn(drawings) if drawings.times_speech())
            && !self
                .prefs
                .voice_ready(session.generation(), VoicePart::SpokenReplies)
        {
            return;
        }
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
        let m = self.chat.0.borrow();
        m.compose.asking.is_some() || m.card_asks()
    }

    /// The box's question, or a card's, which closes as its Not now does.
    pub(crate) fn close_question(&mut self) -> bool {
        let mut m = self.chat.0.borrow_mut();
        m.close_card_question() | m.close_question()
    }

    /// The one stop of Esc and Stop: cancels the turns sent and not answered and fences the moving
    /// run. On a drawing shell the presenter stops that run's drawing as the brain is told, or the
    /// drawing alone when only it moves. False when nothing moves.
    pub(crate) fn stop_moving(&mut self) -> bool {
        self.typed_gave_way(Instant::now());
        if self.cancel_cover() {
            return true;
        }
        // A stopped turn answers no more previews: what it asked for is cancelled with it.
        // Queued for the settle after the stops: a cancel is retried and a stop is not.
        self.queue_preview_retirement();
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
            MovingStop::Voice(message) => driver.tell(message),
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

    /// The box's Stop, delivered: it stops only the work it was pressed for. On the pair it was
    /// pressed on, the run proven to be that work is fenced and stopped by name first, with its own
    /// drawing and speaker; then a hold recognized by the press is retired, and the turns sent by
    /// then are cancelled. Later turns and holds keep going. A press whose visit is gone retires
    /// only its hold.
    fn stop_for(&mut self, stop: StopFor, visit: Option<&Visit>) {
        self.stop_for_pair(stop, visit);
        // A cancel is retried and a stop is not, so the press's own stops go first.
        self.send_preview_cancels();
    }

    /// [`Self::stop_for`]'s stops, before the preview cancels they yield to.
    fn stop_for_pair(&mut self, stop: StopFor, visit: Option<&Visit>) {
        let now = Instant::now();
        self.drain_hold_gave_way(now);
        let hold = self
            .chat
            .custody(|custody| custody.holding())
            .filter(|(gesture, pair)| *pair == stop.pair && self.link.hold_stopped(*gesture))
            .map(|(gesture, _)| gesture);
        let end_hold = |chat: &Chat| {
            if let Some(gesture) = hold {
                chat.retire(chat.custody(|custody| custody.end(gesture, stop.pair)));
            }
        };
        if visit.is_none() {
            return end_hold(&self.chat);
        }
        // Stop retires only the previews of the pair and visit it was pressed on: a stale press
        // must not cancel the pair that replaced it.
        if self
            .open_session()
            .is_some_and(|session| session.generation() == stop.pair)
        {
            // Its own stops go first: a cancel is retried and a stop is not.
            self.queue_preview_retirement();
            if let Some(newest) = stop.drawing {
                self.stop_drawings(newest, now);
            }
        }
        if let Some(permit) = stop.cover {
            let covering = (self.chat.0.borrow().compose.covering.as_ref()).map(ScreenSend::press);
            if covering == Some((stop.pair, Some(permit))) {
                self.cancel_cover();
            }
            return end_hold(&self.chat);
        }
        if let Some(waiting) = stop.waiting {
            self.chat.custody(|custody| custody.withdraw_of(waiting));
        }
        if let Some(permit) = stop.drain {
            self.drain_gave_way(stop.pair, permit, now);
        }
        let session = self.open_session().filter(|s| s.generation() == stop.pair);
        if let Some(session) = session.clone() {
            let fenced = {
                let mut m = self.chat.0.borrow_mut();
                let run = [stop.hold, hold]
                    .into_iter()
                    .find_map(|gesture| m.runs.stoppable_for(stop.run, stop.newest, gesture))
                    .filter(|run| Some(*run) != stop.spares);
                run.and_then(|run| m.runs.fence_run(run))
            };
            if let Some(ControlToBrain::Stop { run, revealed }) = fenced {
                self.stop_named(session, run, revealed, now);
            }
        }
        self.chat.0.borrow_mut().veto(Veto::StopFor {
            pair: stop.pair,
            through: stop.newest,
            hold,
        });
        let pictured = (session.as_ref())
            .and_then(|_| self.chat.0.borrow_mut().runs.cancel_through(stop.newest));
        if let Some((pictured, session)) = pictured.zip(session)
            && !self.tell_stop(session, pictured)
        {
            tracing::warn!("couldn't cancel a stopped turn's picture");
        }
    }

    /// The runs whose drawing still moves.
    fn drawing_runs(&self, now: Instant) -> impl Iterator<Item = RunId> + '_ {
        let drawings = match &self.scenes {
            Scenes::Drawn(drawings) => Some(drawings),
            Scenes::Refused(_) => None,
        };
        (drawings.into_iter()).flat_map(move |drawings| drawings.presenter().moving_runs(now))
    }

    /// Stops each drawing that has outlasted its answer, through run `newest`'s. The live run's goes
    /// with that run, if the press was for it.
    fn stop_drawings(&mut self, newest: RunId, now: Instant) {
        let live = self.chat.runs().stoppable();
        let mut last = None;
        while let Some(run) = (self.drawing_runs(now))
            .filter(|run| *run <= newest && last.is_none_or(|last| *run < last))
            .filter(|run| Some(*run) != live)
            .max()
        {
            let Some(session) = self.open_session() else {
                return;
            };
            self.stop_named(session, run, Vec::new(), now);
            last = Some(run);
        }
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
        for stop in [stop.run, stop.voice, stop.pictured].into_iter().flatten() {
            if !self.tell_stop(session.clone(), stop) {
                tracing::warn!("couldn't send a typed run's stop");
            }
        }
        true
    }

    /// The pair's answers to the box's turns. `ran` is what `Runs` applied of a run state, which they do
    /// only on an open pair: read once for both, so a pair closing meanwhile can't split them.
    pub(crate) fn compose_heard(&mut self, event: &LinkEvent, ran: Option<&Applied>) {
        let shown = self.chat.custody(|custody| {
            custody.shown_stored(
                |pair, run, hold| event.shows_stored(pair, run, hold),
                |pair, thread| event.lists(pair, thread),
            )
        });
        for (pair, run, gesture) in shown {
            self.chat.runs_mut().turn_kept(run);
            if let Some(gesture) = gesture {
                self.hold.state.stored(pair, gesture);
            }
        }
        match *event {
            // Home already, or stored: the loss mustn't say they are lost.
            LinkEvent::Data {
                generation,
                message: DataToShell::HoldWords { gesture, .. },
                ..
            } if self.holds_pair(generation)
                && (self.chat)
                    .custody(|custody| custody.hears(gesture, generation))
                    .is_none() =>
            {
                self.hold.state.discard_recovery(gesture);
            }
            LinkEvent::TextReady { generation } => {
                let ready = Heard::Ready { pair: generation };
                (self.chat.0.borrow_mut()).box_heard(Some(ready), None);
                self.canned_resumed();
            }
            LinkEvent::RunState {
                generation,
                run,
                thread,
                phase,
                ref error,
                origin,
            } if self.holds_pair(generation) => {
                let mut m = self.chat.0.borrow_mut();
                let mut spoken = None;
                if ran.is_none() {
                    let custody = &mut m.compose.boxes.custody;
                    if let Some(RunOrigin::Hold { gesture }) = origin {
                        custody.hold_named(gesture, generation, run, thread);
                    }
                    spoken =
                        (custody.spoken_as(generation, run)).filter(|_| phase != Phase::Thinking);
                }
                let heard = (m.runs)
                    .heard(generation, run, thread, phase, error.as_ref(), origin)
                    .map(|heard| if ran.is_some() { heard } else { heard.late() });
                m.box_heard(heard, error.as_ref().map(UserError::key));
                // Stored, or its words are here: the loss mustn't say they are lost.
                if let Some(gesture) = spoken
                    && m.compose.boxes.custody.hears(gesture, generation) != Some(false)
                {
                    self.hold.state.discard_recovery(gesture);
                }
                if let Some(RunOrigin::Typed { turn }) = origin {
                    m.carry_on_named(generation, turn);
                }
            }
            LinkEvent::TurnRefused {
                generation,
                turn,
                thread,
                ref reason,
            } if self.holds_pair(generation) => {
                let mut m = self.chat.0.borrow_mut();
                let stopped = m.runs.cancelled(turn);
                // Every turn sent here is claimed, so custody brings its words home; `Runs` only
                // settles its ledger.
                drop(m.runs.refused(turn, thread, reason.as_ref()));
                m.carry_on_refused(generation, turn);
                let refused = Heard::Refused {
                    pair: generation,
                    turn,
                    target: thread,
                };
                let pictured =
                    (m.compose.pictured).take_if(|p| (p.pair, p.turn) == (generation, turn));
                // The person's stop wins over a refusal that crossed it: its reason isn't said.
                let reason = (reason.as_ref()).filter(|_| !(stopped && pictured.is_some()));
                let home = m.box_heard(Some(refused), reason.map(UserError::key));
                if let Some(pictured) = pictured.filter(|_| reason.is_none()) {
                    if stopped {
                        m.compose.stopped = home.map(|slot| (slot, pictured.check));
                    } else {
                        m.tell(BoxTold::Kept {
                            editor: pictured.editor,
                            slot: home,
                            text: Text::TypedScreenFailed,
                        });
                    }
                }
                m.refresh();
            }
            _ => {}
        }
    }

    /// Closes input the visit, target, pair or task no longer backs before intent follows it.
    pub(super) fn settle_compose_input(&mut self) {
        self.screen_settle();
        // Read under a shared borrow: admission reads the runs too.
        let asking = {
            let m = self.chat.0.borrow();
            let current =
                |visit: &Visit| m.visit.as_ref() == Some(visit) && self.admits_chat(visit.host());
            m.compose.asking.as_ref().is_some_and(|(visit, question)| {
                current(visit)
                    && match question {
                        Question::Boxed(_, _, replacement)
                        | Question::Canned(_, _, Some(replacement)) => {
                            m.runs.replacement_stands(replacement)
                        }
                        Question::Canned(_, offer, None) => {
                            m.runs.repeat_asked().is_some()
                                && m.runs.hold_warning() == Some(offer.working())
                        }
                    }
            })
        };
        let mut m = self.chat.0.borrow_mut();
        if !asking {
            m.close_question();
        }
        if m.visit.is_none() {
            m.compose.picker = None;
        }
        m.box_settle(self.session.as_ref().map(Session::generation));
        m.kept_settle(self.open_session().as_ref().map(Session::generation));
        m.canned_settle();
    }

    /// Owes the box what changed, after input returned to the visible conversation.
    pub(super) fn compose_settle(&mut self, now: Instant) {
        let session = self.open_session();
        let open = session.as_ref().map(Session::generation);
        let online = open.is_some();
        let stops = !matches!(
            self.escape_decision(escape::Panel::Open, now),
            escape::Escape::Dismiss
        );
        let target = self.chip_settle();
        let offered = self.screen_offered();
        let mut m = self.chat.0.borrow_mut();
        let boxed = m.follow_box();
        let backing = self.attach_now(&m);
        m.attach_settle(&backing);
        let slot = match boxed {
            custody::Shown::Chat => Some(SlotKey::Kumo),
            custody::Shown::Detail(slot) => Some(slot),
            custody::Shown::Overview => None,
        };
        let reply_notice = slot
            .filter(|_| !m.runs.maintenance_connection())
            .and_then(|slot| {
                let thread = match slot {
                    SlotKey::Kumo => m
                        .threads
                        .settings
                        .as_ref()
                        .map(|settings| settings.main_thread),
                    SlotKey::Task(thread) => Some(thread),
                    SlotKey::New(_) => None,
                };
                self.drawing_notice(thread).or_else(|| {
                    let answer = m.phase.filter(|a| {
                        Some(a.thread) == thread
                            && a.answer != super::Answer::Stopped
                            && !m.runs.output_fenced(a.run)
                    })?;
                    match session.as_ref()?.playback_failure(answer.run)? {
                        PlaybackFailure::Unavailable => Some(Text::SpokenPlaybackUnavailable),
                        PlaybackFailure::Interrupted => Some(Text::SpokenPlaybackFailed),
                    }
                })
            });
        let image = slot.and_then(|slot| m.image_shown(slot, &backing, self.pick_blocked(&m, now)));
        let app = slot.and_then(|slot| m.compose.boxes.app(slot).cloned());
        let screen = slot.and_then(|_| self.screen_shown(&m, offered));
        let drafts = &m.compose.boxes;
        let (slot, held, held_for, held_pictured, given_back) = (
            slot.map(|slot| (slot, drafts.custody.pane())),
            slot.and_then(|slot| drafts.custody.held(slot)),
            slot.and_then(|slot| drafts.custody.held_for(slot)),
            slot.is_some_and(|slot| drafts.custody.held_pictured(slot)),
            slot.and_then(|slot| drafts.given_back(slot)),
        );
        // Another task's run asks before it stops, so Send stays for it. A hold's cut fences the run
        // it stops at once, so while that hold waits for the quiet it is the work.
        let runs = m.runs.working() && m.runs.hold_warning().is_none();
        let stop = open
            .map(|pair| StopFor::shown(pair, self, &m, now))
            .filter(|stop| {
                runs || stop.drawing.is_some() || self.hold_waiting(stop.pair).is_some()
            });
        let shown = Composer {
            online: online && !m.runs.maintenance_connection(),
            working: stop.is_some(),
            stop,
            stops,
            asking: m.compose.asking.as_ref().map(|(_, question)| Asking {
                task: m.working_name(question.working()).map(str::to_owned),
                offer: Some(question.offer()),
            }),
            chip: pick::chat_chip(
                &self.prefs,
                &m.chip_choice(),
                target,
                m.compose.picker.as_ref().map(|(_, picker)| picker),
            ),
            slot,
            held,
            held_for,
            held_pictured,
            given_back,
            reply_notice,
            image,
            app,
            screen,
        };
        let told = std::mem::take(&mut m.compose.told);
        // Told again on each visit, so no box shows what was true before it was hidden.
        let shown = m.visit.is_some().then_some(shown);
        let changed = shown.is_some() && m.compose.shown != shown;
        // The box starts to show the screen button, with its visit or as the offer appears in one.
        let screens = |shown: &Option<Composer>| shown.as_ref().is_some_and(|c| c.screen.is_some());
        let looks = screens(&shown) && !screens(&m.compose.shown);
        m.compose.shown.clone_from(&shown);
        drop(m);
        if looks {
            self.screen_looked();
        }
        self.carry_out(now);
        self.owed
            .extend(told.into_iter().map(|told| Owed::Next(Next::Compose(told))));
        if let Some(shown) = shown.filter(|_| changed) {
            self.owed.push(Owed::Next(Next::Composer(Box::new(shown))));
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

    /// What the last composer says of the box's draft, and why its slot holds an unsent item.
    pub(crate) fn box_says_for_tests(&self) -> (Option<Said>, Option<Why>) {
        let m = self.chat.0.borrow();
        let shown = m.compose.shown.as_ref().expect("the box shows");
        (shown.given_back, shown.held)
    }

    /// Attaches an image to `slot` as its button will while `slot` shows and its model is `to`:
    /// being prepared, or sealed with `result`.
    pub(crate) fn attach_for_tests(
        &self,
        slot: SlotKey,
        to: &kumochi_protocol::message::ScreenRecipient,
        result: Option<Result<attach::Attachment, attach::SealError>>,
    ) {
        let (id, now) = self.pick_for_tests(slot, to);
        let mut m = self.chat.0.borrow_mut();
        let attached = &mut m.compose.attached;
        let file = [std::path::PathBuf::from("chart.png")];
        let asks = attached.picked(id, attach::Picked::Files(&file), &now);
        assert_eq!(asks.len(), 1);
        if let Some(result) = result {
            attached.sealed(id, result);
        }
        m.attach_changed(slot);
    }

    /// Opens the file window for `slot` as its button will while `slot` shows and its model is `to`,
    /// and leaves it open.
    pub(crate) fn pick_for_tests(
        &self,
        slot: SlotKey,
        to: &kumochi_protocol::message::ScreenRecipient,
    ) -> (attach::AttachId, attach::Context) {
        let mut m = self.chat.0.borrow_mut();
        let now = attach::Context {
            shown: Some(slot),
            to: attach::Recipient::Known(to.clone()),
            ..self.attach_now(&m)
        };
        let attached = &mut m.compose.attached;
        let shown = attached.shown(slot).into_iter();
        let shown: Vec<_> = shown
            .map(|(id, shown)| match shown {
                attach::Shown::Preparing(_) => (id, true, false),
                attach::Shown::Ready(_) => (id, false, false),
                attach::Shown::Blocked(..) => (id, false, true),
            })
            .collect();
        for (id, ..) in shown.iter().filter(|(_, preparing, _)| *preparing) {
            attached.remove(slot, *id);
        }
        let over = shown.iter().find(|(.., blocked)| *blocked);
        let id = attached.pick(slot, over.map(|(id, ..)| *id), &now);
        let id = id.expect("a file window");
        m.attach_changed(slot);
        (id, now)
    }

    /// What a press of the box on `slot` would be now.
    pub(crate) fn attached_for_tests(&self, slot: SlotKey) -> attach::Press {
        let m = self.chat.0.borrow();
        m.compose.attached.press(slot, &self.attach_now(&m))
    }

    /// Whether `slot`'s next words would go linked to an app.
    pub(crate) fn links_for_tests(&self, slot: SlotKey) -> bool {
        self.chat.0.borrow().compose.boxes.app(slot).is_some()
    }

    /// Takes `slot`'s images off as their chips' buttons will.
    pub(crate) fn remove_attached_for_tests(&self, slot: SlotKey) {
        let mut m = self.chat.0.borrow_mut();
        let ids: Vec<_> = (m.compose.attached.shown(slot).iter())
            .map(|(id, _)| *id)
            .collect();
        assert!(!ids.is_empty(), "an image");
        for id in ids {
            assert!(m.compose.attached.remove(slot, id));
        }
        m.attach_changed(slot);
    }

    /// Who an image picked in the box now would go to.
    pub(crate) fn recipient_for_tests(&self) -> attach::Recipient {
        self.attach_now(&self.chat.0.borrow()).to
    }

    /// The composer the view was last told.
    pub(crate) fn composer_for_tests(&self) -> Option<Composer> {
        self.chat.0.borrow().compose.shown.clone()
    }

    /// The offer of the question the pump holds now, which its buttons answer.
    pub(crate) fn asking_offer_for_tests(&self) -> Option<Offer> {
        let m = self.chat.0.borrow();
        m.compose
            .asking
            .as_ref()
            .map(|(_, question)| question.offer())
    }

    /// A Stop pressed now on the open pair, whether or not the box shows one.
    pub(crate) fn stop_for_tests(&self) -> Input {
        let pair = self
            .open_session()
            .map_or(0, |session| session.generation());
        let m = self.chat.0.borrow();
        let mut pressed = None;
        let fence = self.link.input_fence();
        press_stop(
            StopFor::shown(pair, self, &m, Instant::now()),
            Some(&fence),
            |input| {
                pressed = Some(input);
            },
        );
        pressed.expect("a Stop is posted")
    }
}
