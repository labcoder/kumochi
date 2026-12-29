//! The message box through input custody (custody.md): the pump's half. Each mounted box is an
//! editor whose events carry the [`Source`] they were made at, and custody decides where its words
//! go.

use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;
use std::time::Instant;

use kumochi_protocol::geometry::{DisplayId, ReleasePointer};
use kumochi_protocol::message::{
    AppName, Content, ErrorKey, GestureId, HoldStatus, RunId, ScreenRecipient, ThreadId,
};
use kumochi_shell_core::attach::{self, Attachments, Press, Recipient};
use kumochi_shell_core::custody::{
    self, Answer, Audience, Back, Custody, EditorId, Entered, Field, Heard, Kind, Offer, Pane,
    Permit, Pressed, Reader, Reminder, Retirement, Shown, SlotKey, Source, Ticket, Veto, Write,
    WriteId,
};
use kumochi_shell_core::link::{Outgoing, Session};
use kumochi_shell_core::presence::typing::{
    self, Admission, Decision, ScreenCheck, Submission, Ticked, Unpictured,
};
use kumochi_shell_core::runs::{
    Choice, Claimed, Refused, RunTail, Target, TaskReplacement, Unconfirmed,
};
use kumochi_shell_core::strings::Text;
use kumochi_shell_core::tasks::Open;
use kumochi_shell_core::threads::chat::Connected;

use super::super::hold::barge::SpeechCut;
use super::attach::Seen;
use super::compose::{Question, Said, Told};
use super::screen_send::Aim;
use super::{Host, Model, Shell, Visit};

/// Custody's hosts: the dock's panel and the pop-out window.
const PANEL: custody::Host = custody::Host(0);
const WINDOW: custody::Host = custody::Host(1);

/// Whose field an event came from: a host's message box, or the reply field of a Needs you
/// card on the overview, for its task.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Route {
    Box,
    Card(ThreadId),
}

/// What a mounted box or card field tells the pump.
#[derive(PartialEq, Eq)]
pub(crate) enum BoxInput {
    /// Mounted on `slot`, as the pump projected it under `pane`.
    Enter {
        editor: EditorId,
        slot: SlotKey,
        pane: Pane,
    },
    /// The field's last words; the editor stops writing.
    Leave {
        source: Source,
        words: Content,
    },
    /// The whole field of an editor that left, edited since: for the draft it left.
    Late {
        source: Source,
        words: Content,
    },
    Answered {
        id: WriteId,
        answer: Answer,
    },
    /// Enter or Send, on the image the box showed.
    Press {
        source: Source,
        words: String,
        seen: Seen,
    },
    /// Enter or Send again, under the line that said whose the words were.
    PressAgain {
        source: Source,
        words: String,
        line: Reminder,
        seen: Seen,
    },
    /// An edit left the field empty.
    Emptied {
        source: Source,
    },
    /// The ticket a waiting send was given, posted back behind the box's queued events.
    Resume {
        source: Source,
        ticket: Ticket,
        words: String,
    },
    /// "Send and stop it", for the question `offer` was shown with.
    Confirm {
        source: Source,
        words: String,
        offer: Option<Offer>,
    },
    /// Not now, for the question `offer` was shown with.
    NotNow {
        source: Source,
        offer: Option<Offer>,
    },
    /// Restore, with the field's words now.
    Restore {
        source: Source,
        field: String,
    },
}

impl BoxInput {
    /// A press as its box posts it, on `NativeShell`'s engine thread, where the app hears the
    /// press: with the screen ticked, the input counter is read, then the pointer and its
    /// display, so a slow read can't make an old aim look fresh. The pump takes the press later
    /// and reads neither: the pointer may be on another display by then. The system's own thread
    /// heard the key or click one queue earlier, so a pointer that crosses displays before the
    /// engine hears the press names the later one.
    pub(crate) fn aimed(
        mut self,
        counter: Option<fn() -> i64>,
        pointed: fn() -> Option<(ReleasePointer, Option<DisplayId>)>,
    ) -> Self {
        if let Self::Press { seen, .. } | Self::PressAgain { seen, .. } = &mut self
            && seen.screen.is_some()
        {
            seen.aim = counter
                .and_then(|read| u64::try_from(read()).ok())
                .and_then(|t_qpc| pointed().map(|(pointer, display)| (t_qpc, pointer, display)));
        }
        self
    }
}

impl fmt::Debug for BoxInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Enter { editor, slot, pane } => f
                .debug_struct("Enter")
                .field("editor", editor)
                .field("slot", slot)
                .field("pane", pane)
                .finish(),
            Self::Leave { source, words } => f
                .debug_struct("Leave")
                .field("source", source)
                .field("len", &words.len())
                .finish(),
            Self::Late { source, words } => f
                .debug_struct("Late")
                .field("source", source)
                .field("len", &words.len())
                .finish(),
            Self::Answered { id, answer } => f
                .debug_struct("Answered")
                .field("id", id)
                .field("answer", answer)
                .finish(),
            Self::Press {
                source,
                words,
                seen,
            } => f
                .debug_struct("Press")
                .field("source", source)
                .field("len", &words.len())
                .field("seen", seen)
                .finish(),
            Self::PressAgain {
                source,
                words,
                line,
                seen,
            } => f
                .debug_struct("PressAgain")
                .field("seen", seen)
                .field("source", source)
                .field("len", &words.len())
                .field("line", line)
                .finish(),
            Self::Emptied { source } => f.debug_struct("Emptied").field("source", source).finish(),
            Self::Confirm {
                source,
                words,
                offer,
            } => f
                .debug_struct("Confirm")
                .field("source", source)
                .field("len", &words.len())
                .field("offer", offer)
                .finish(),
            Self::Resume {
                source,
                ticket,
                words,
            } => f
                .debug_struct("Resume")
                .field("source", source)
                .field("ticket", ticket)
                .field("len", &words.len())
                .finish(),
            Self::NotNow { source, offer } => f
                .debug_struct("NotNow")
                .field("source", source)
                .field("offer", offer)
                .finish(),
            Self::Restore { source, field } => f
                .debug_struct("Restore")
                .field("source", source)
                .field("len", &field.len())
                .finish(),
        }
    }
}

/// What the pump tells one box, by its editor.
pub(crate) enum BoxTold {
    Entered {
        editor: EditorId,
        entered: Entered,
    },
    Write(Write),
    /// A lost brain's spoken words, for a field still empty at the write's source.
    Fill(Write),
    /// Empties the field that sent `sent`, or only those words once the user typed on.
    Clear {
        write: Write,
        sent: String,
    },
    Resume(Ticket),
    /// A box's press sent nothing, and why; its words stay in the draft of `slot`, the only one
    /// that says so.
    Kept {
        editor: EditorId,
        slot: Option<SlotKey>,
        text: Text,
    },
    /// What `text` told of a kept press is over: no box or card says it any more.
    Over(Text),
    /// A press sent nothing: its words were for the model on this computer, and it would have
    /// sent them to `model`. They stay in the field, under a line that says so.
    Remind {
        editor: EditorId,
        line: Reminder,
        model: String,
    },
    /// A card's press sent nothing, or its sent reply came back unsent, and why: its card says
    /// so, open or closed.
    Unsent {
        thread: ThreadId,
        text: Text,
        /// The brain's own, for a reply it turned down.
        reason: Option<ErrorKey>,
    },
}

impl fmt::Debug for BoxTold {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Entered { editor, entered } => f
                .debug_struct("Entered")
                .field("editor", editor)
                .field("entered", entered)
                .finish(),
            Self::Write(write) => f.debug_tuple("Write").field(write).finish(),
            Self::Fill(write) => f.debug_tuple("Fill").field(write).finish(),
            Self::Clear { write, sent } => f
                .debug_struct("Clear")
                .field("write", write)
                .field("len", &sent.len())
                .finish(),
            Self::Resume(ticket) => f.debug_tuple("Resume").field(ticket).finish(),
            Self::Kept { editor, slot, text } => f
                .debug_struct("Kept")
                .field("editor", editor)
                .field("slot", slot)
                .field("text", text)
                .finish(),
            Self::Over(text) => f.debug_tuple("Over").field(text).finish(),
            Self::Remind { editor, line, .. } => f
                .debug_struct("Remind")
                .field("editor", editor)
                .field("line", line)
                .finish(),
            Self::Unsent {
                thread,
                text,
                reason,
            } => f
                .debug_struct("Unsent")
                .field("thread", thread)
                .field("text", text)
                .field("reason", reason)
                .finish(),
        }
    }
}

/// The boxes' custody, and the New draft the box shows.
#[derive(Default)]
pub(super) struct Boxes {
    pub(super) custody: Custody,
    /// The New draft opening New shows, until a run names it.
    new: Option<SlotKey>,
    links: Vec<Link>,
    /// New drafts a rollback gave back while `new` held words, oldest first.
    queued: Vec<SlotKey>,
    /// Permits an [`OwedPermit`] dropped unanswered, freed at the next settle.
    dropped: Rc<RefCell<Vec<Permit>>>,
    /// The hold custody retired, until the shell carries it out (`Shell::carry_out`).
    pub(super) retired: Option<Retirement>,
    /// What the peek says next of a hold's words that came back to the box.
    spoken: Option<Text>,
}

/// What a hold's words that came back say, in the peek and beside the box.
#[expect(
    clippy::fn_params_excessive_bools,
    reason = "whether the hold asked for a picture"
)]
pub(in crate::platform::shell) const fn spoken_says(pictured: bool) -> Text {
    if pictured {
        Text::HoldLostRestoredPictured
    } else {
        Text::HoldLostRestored
    }
}

impl Boxes {
    /// What to say of `slot`'s draft while it is words that came back, untouched: what became of a
    /// lost hold or a typed turn, or why the brain turned the turn down.
    pub(super) fn given_back(&self, slot: SlotKey) -> Option<Said> {
        let pictured = self.custody.given_back_pictured(slot);
        Some(match self.custody.given_back(slot)? {
            Back::Hold => spoken_says(pictured).into(),
            Back::Restored => Text::PictureNotKept.into(),
            Back::Unknown => Text::TurnDeliveryUnknown.into(),
            Back::Turn(Some(reason)) if pictured => Said::ErrorPictured(reason),
            Back::Turn(Some(reason)) => Said::Error(reason),
            Back::Turn(None) if pictured => Text::TurnNotSentPictured.into(),
            Back::Turn(None) => Text::TurnNotSent.into(),
        })
    }
}

/// The app a new task's draft is linked to. It keeps the draft's own key, which a rollback gives back
/// after a run named a task for it.
struct Link {
    slot: SlotKey,
    app: AppName,
    at: LinkAt,
}

/// Where a link is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum LinkAt {
    /// With the draft: its next words take it.
    Draft,
    /// Told to the brain with this hold's release: the draft's again if the hold ends unnamed.
    Hold(GestureId),
    /// It went with the draft's words, so only their coming home brings it back.
    Sent,
}

/// A permit held past one call. Its only way out is [`OwedPermit::take`]; one dropped instead goes
/// back to custody at the next settle, so a lost path frees its slot in every build.
pub(crate) struct OwedPermit {
    permit: Option<Permit>,
    dropped: Rc<RefCell<Vec<Permit>>>,
}

impl OwedPermit {
    /// The permit's id while it waits: unique to its press.
    pub(super) fn id(&self) -> Option<u64> {
        self.permit.as_ref().map(Permit::id)
    }

    pub(super) fn permit(&self) -> &Permit {
        self.permit.as_ref().expect("an owed permit is taken once")
    }

    pub(super) fn take(mut self) -> Permit {
        self.permit.take().expect("an owed permit is taken once")
    }
}

impl Drop for OwedPermit {
    fn drop(&mut self) {
        if let Some(permit) = self.permit.take() {
            self.dropped.borrow_mut().push(permit);
        }
    }
}

/// A box's send whose permit waits while its pair's stopped speech drains (barge.rs). Custody
/// holds the words in the field; this holds what the frame needs, with no `Debug`.
pub(crate) struct DrainSend {
    owed: OwedPermit,
    pair: u64,
    visit: Visit,
    source: Source,
    route: Route,
    words: String,
    /// A confirmed replacement's frame, which the drain must not refuse for the task it stops.
    consent: Option<TaskReplacement>,
    /// What a pictured press pointed at; none when that couldn't be read, which refuses it.
    aim: Option<Aim>,
}

impl DrainSend {
    pub(crate) fn pair(&self) -> u64 {
        self.pair
    }

    /// Its press, by its pair and permit.
    pub(crate) fn press(&self) -> (u64, Option<u64>) {
        (self.pair, self.owed.id())
    }

    /// A confirmed replacement: the working task it stops never refuses it.
    pub(crate) fn consented(&self) -> bool {
        self.consent.is_some()
    }
}

impl Boxes {
    fn new_slot(&mut self) -> SlotKey {
        *(self.new).get_or_insert_with(|| self.custody.new_draft())
    }

    /// Whether `draft` holds nothing. Custody can't know of an image or a link.
    fn empty(&self, draft: SlotKey, attached: &Attachments) -> bool {
        attached.stamp(draft).is_none() && self.app(draft).is_none() && self.custody.idle(draft)
    }

    /// The New draft its box shows: one that waits, once the one before it is empty and its box has
    /// left. That one waits instead, since a key the box took as it left may still come.
    fn show_new(&mut self, attached: &Attachments) -> SlotKey {
        let new = self.new_slot();
        if self.empty(new, attached)
            && let Some(at) = (self.queued.iter()).position(|&key| !self.empty(key, attached))
        {
            self.new = Some(std::mem::replace(&mut self.queued[at], new));
        }
        self.new_slot()
    }

    /// The app the next words from `slot` link their new task to.
    pub(super) fn app(&self, slot: SlotKey) -> Option<&AppName> {
        let held = self.custody.holding().map(|(gesture, _)| gesture);
        (self.links.iter())
            .find(|link| link.slot == slot)
            .filter(|link| match link.at {
                LinkAt::Draft => true,
                LinkAt::Hold(gesture) => held != Some(gesture),
                LinkAt::Sent => false,
            })
            .map(|link| &link.app)
    }

    /// The app to send with `permit`'s words, read as they go.
    pub(super) fn app_with(&self, permit: &Permit) -> Option<AppName> {
        self.app(self.custody.slot_of_permit(permit)?).cloned()
    }

    /// Words went from `slot`, with its link if it had one left. One that went before is forgotten.
    fn link_went(&mut self, slot: SlotKey) {
        self.links.retain_mut(|link| {
            link.slot != slot || std::mem::replace(&mut link.at, LinkAt::Sent) != LinkAt::Sent
        });
    }

    /// Words came home to `slot`, and the link that went with them.
    fn link_home(&mut self, slot: SlotKey) {
        if let Some(link) = self.links.iter_mut().find(|link| link.slot == slot) {
            link.at = LinkAt::Draft;
        }
    }

    fn unlink(&mut self, slot: SlotKey) {
        self.links.retain(|link| link.slot != slot);
    }

    /// Custody rekeyed a draft, and its image goes with it. A New draft that holds only an image or a
    /// link isn't empty, which custody can't know.
    fn moved(&mut self, from: SlotKey, to: SlotKey, attached: &mut Attachments) {
        self.queued.retain(|key| *key != from);
        match (from, to) {
            (SlotKey::New(_), SlotKey::Task(_)) if self.new == Some(from) => {
                let late = |link: &&mut Link| link.slot == from && link.at == LinkAt::Draft;
                self.new = if let Some(link) = self.links.iter_mut().find(late) {
                    // Set after the words went, so it's for the next new task, ahead of any that waits.
                    link.slot = self.custody.new_draft();
                    Some(link.slot)
                } else {
                    (!self.queued.is_empty()).then(|| self.queued.remove(0))
                };
            }
            (SlotKey::Task(_), SlotKey::New(_)) => {
                if self.new.is_none_or(|new| self.empty(new, attached)) {
                    self.new = Some(to);
                } else {
                    self.queued.push(to);
                }
            }
            _ => {}
        }
        attached.moved(from, to);
    }
}

/// How a press reached the pump.
enum How {
    Fresh(Seen),
    /// Under the line that said whose its words were.
    Under(Reminder, Seen),
    Resume(Ticket),
    /// Send and stop it, with the offer it was shown for.
    Confirm(Option<Offer>),
}

/// Custody's hold, as the pump's hold owner moves it (`shell/hold.rs`).
impl super::Chat {
    pub(in crate::platform::shell) fn custody<T>(&self, call: impl FnOnce(&mut Custody) -> T) -> T {
        call(&mut self.0.borrow_mut().compose.boxes.custody)
    }

    /// A hold's words come home for `target`, as after a loss. `to` is who the hold was for.
    #[cfg(test)]
    pub(in crate::platform::shell) fn hold_home(
        &self,
        target: Target,
        words: Content,
        to: &Reader,
        says: Text,
    ) {
        let slot = match target {
            Target::Kumo => SlotKey::Kumo,
            Target::Task(thread) => SlotKey::Task(thread),
            Target::New => return,
        };
        let pictured = says == Text::HoldLostRestoredPictured;
        let mut m = self.0.borrow_mut();
        let custody = &mut m.compose.boxes.custody;
        let write = custody.spoken_home(slot, words, to);
        if pictured {
            custody.picture_lost(slot);
        }
        let told = custody::Told::Spoken {
            slot,
            why: custody::Why::DeliveryUnknown,
            write,
            pictured,
        };
        m.box_told(vec![told]);
        m.refresh();
    }

    /// The brain's status for a hold: a negative one brings its words home.
    pub(in crate::platform::shell) fn hold_status(
        &self,
        gesture: GestureId,
        pair: u64,
        status: HoldStatus,
    ) {
        let mut m = self.0.borrow_mut();
        let covers = m.unanswered();
        let custody = &mut m.compose.boxes.custody;
        custody.status(gesture, pair, status);
        let told = custody.refused(gesture, pair, status, covers);
        m.box_told(told);
    }

    /// What the brain heard of a hold.
    pub(in crate::platform::shell) fn hold_words(
        &self,
        gesture: GestureId,
        pair: u64,
        words: Content,
    ) {
        let mut m = self.0.borrow_mut();
        let covers = m.unanswered();
        let told = (m.compose.boxes.custody).words(gesture, pair, words, covers);
        m.box_told(told);
    }

    /// What the peek owes of the words that just came back to the box.
    pub(in crate::platform::shell) fn take_spoken(&self) -> Option<Text> {
        self.0.borrow_mut().compose.boxes.spoken.take()
    }

    /// The pair is ending: words a clear or erase still unanswered may have removed don't come home.
    /// Asked while `Runs` still know of the request.
    pub(in crate::platform::shell) fn forget_unconfirmed(&self) {
        let mut m = self.0.borrow_mut();
        let slot = match m.runs.unconfirmed() {
            Some(Unconfirmed::Everything) => None,
            Some(Unconfirmed::MainChat(_)) => Some(SlotKey::Kumo),
            None => return,
        };
        m.compose.boxes.custody.forget_sent(slot);
    }

    /// Links the New draft to `app`, in place of any other. A send of it that waits is taken back:
    /// it was pressed before the box showed the link.
    pub(in crate::platform::shell) fn link_new(&self, app: AppName) {
        let mut m = self.0.borrow_mut();
        let boxes = &mut m.compose.boxes;
        let slot = boxes.new_slot();
        boxes.unlink(slot);
        boxes.links.push(Link {
            slot,
            app,
            at: LinkAt::Draft,
        });
        m.attach_changed(slot);
    }

    /// Takes any link off the New draft.
    pub(in crate::platform::shell) fn unlink_new(&self) {
        let boxes = &mut self.0.borrow_mut().compose.boxes;
        let slot = boxes.new_slot();
        boxes.unlink(slot);
    }

    /// Custody follows the box before a hold is admitted for it.
    /// Whether a hold now would find no box: custody refuses it as `Nowhere` at its admission.
    pub(in crate::platform::shell) fn hold_nowhere(&self) -> bool {
        self.0.borrow().overview_shown()
    }

    pub(in crate::platform::shell) fn follow_box(&self) {
        self.0.borrow_mut().follow_box();
    }

    /// Custody retired a hold the shell carries out next.
    pub(in crate::platform::shell) fn retire(&self, retired: Retirement) {
        self.0.borrow_mut().retired(retired);
    }

    /// The retirement waiting to be carried out, if it is `gesture`'s or `gesture` is none.
    pub(in crate::platform::shell) fn take_retired(
        &self,
        gesture: Option<GestureId>,
    ) -> Option<Retirement> {
        let retired = &mut self.0.borrow_mut().compose.boxes.retired;
        retired.take_if(|r| gesture.is_none_or(|gesture| r.gesture() == Some(gesture)))
    }

    /// The app the live hold `gesture`'s words link their new task to, which goes with its release.
    pub(in crate::platform::shell) fn hold_app(&self, gesture: GestureId) -> Option<AppName> {
        let boxes = &mut self.0.borrow_mut().compose.boxes;
        let slot = boxes.custody.hold_slot(gesture)?;
        let app = boxes.app(slot)?.clone();
        let link = boxes.links.iter_mut().find(|link| link.slot == slot)?;
        link.at = LinkAt::Hold(gesture);
        Some(app)
    }

    /// A spoken run named its hold: a New box becomes the run's task.
    pub(in crate::platform::shell) fn adopted(&self, gesture: GestureId, pair: u64, run: RunTail) {
        let mut m = self.0.borrow_mut();
        for link in &mut m.compose.boxes.links {
            if link.at == LinkAt::Hold(gesture) {
                link.at = LinkAt::Sent;
            }
        }
        let told = m.compose.boxes.custody.adopted(gesture, pair, run);
        m.box_told(told);
        m.follow_sent(Some(run.thread));
    }
}

impl Model {
    /// The slots a clear or erase the user confirmed, still unanswered, covers.
    fn unanswered(&self) -> impl Fn(SlotKey) -> bool + use<> {
        let unconfirmed = self.runs.unconfirmed();
        move |slot| match unconfirmed {
            Some(Unconfirmed::Everything) => true,
            Some(Unconfirmed::MainChat(_)) => slot == SlotKey::Kumo,
            None => false,
        }
    }

    /// Where box presses go now. Opening New shows its one draft until a run names it.
    /// The Tasks overview shows, with no box for a hold to go to.
    fn overview_shown(&self) -> bool {
        self.tasks.is_some() && self.overview.open() == Open::Overview
    }

    pub(super) fn box_shown(&mut self) -> Shown {
        if self.overview_shown() {
            return Shown::Overview;
        }
        // A lent target is the card's, not the box's: the box shows the detail the view has open.
        let target = match self.overview.open() {
            _ if self.lent.is_none() => self.runs.target(),
            Open::New if self.tasks.is_some() => Target::New,
            Open::Task(thread) if self.tasks.is_some() => Target::Task(thread),
            _ => Target::Kumo,
        };
        match target {
            Target::Kumo => Shown::Chat,
            Target::Task(thread) => Shown::Detail(SlotKey::Task(thread)),
            Target::New => {
                let compose = &mut self.compose;
                Shown::Detail(compose.boxes.show_new(&compose.attached))
            }
        }
    }

    fn box_told(&mut self, told: Vec<custody::Told>) {
        self.box_told_for(told, None);
    }

    /// Passes custody's answers on. Words home with no write show as the slot's item. `reason` is
    /// the brain's for turning them down.
    fn box_told_for(&mut self, told: Vec<custody::Told>, reason: Option<ErrorKey>) {
        for told in told {
            match told {
                // Custody has one pending intent: a canned one resumes the pump's waiting press.
                custody::Told::Resume(ticket) => match self.compose.canned.take() {
                    Some(canned) if self.compose.boxes.custody.waits_canned() => {
                        self.compose.resumed = Some((canned, ticket));
                    }
                    _ => self.tell(BoxTold::Resume(ticket)),
                },
                custody::Told::Moved { from, to } => {
                    (self.compose.boxes).moved(from, to, &mut self.compose.attached);
                    if let (SlotKey::Task(thread), SlotKey::New(_)) = (from, to) {
                        self.task_unmade(thread);
                    }
                }
                custody::Told::Spoken {
                    slot,
                    why,
                    write,
                    pictured,
                } => {
                    // shortcut: words typed here after the hold was stopped may have taken the link, so
                    // it shows again and can be removed; tie it to its hold's claim if that misleads.
                    self.compose.boxes.link_home(slot);
                    let says = spoken_says(pictured);
                    // The loss told the peek itself, before the pair went.
                    let shown = self.compose.boxes.custody.box_slot() == Some(slot);
                    if shown && why == custody::Why::NotSent {
                        self.compose.boxes.spoken = Some(says);
                    }
                    if let Some(fill) = write {
                        self.tell(BoxTold::Fill(fill));
                    }
                    self.refresh();
                }
                custody::Told::Home {
                    slot,
                    why,
                    write,
                    from,
                    kind,
                } => {
                    self.box_write(write);
                    self.compose.boxes.link_home(slot);
                    if kind == Kind::Attached {
                        self.compose.attached.came_back(slot);
                    }
                    if let (Field::Card, SlotKey::Task(thread)) = (from, slot) {
                        let text = match why {
                            custody::Why::NotSent => Text::TurnUnsentKept,
                            custody::Why::DeliveryUnknown => Text::TurnDeliveryUnknown,
                        };
                        self.tell(BoxTold::Unsent {
                            thread,
                            text,
                            reason,
                        });
                    }
                }
            }
        }
    }

    /// Whether the box's own conversation is the one whose model the shell keeps read: a card's
    /// reply lends that read to its task meanwhile.
    fn reads_box(&self) -> bool {
        match (self.runs.target(), self.compose.boxes.custody.box_slot()) {
            (Target::Kumo, Some(SlotKey::Kumo)) | (Target::New, Some(SlotKey::New(_))) => true,
            (Target::Task(thread), Some(SlotKey::Task(slot))) => thread == slot,
            _ => false,
        }
    }

    /// The brain's answer to a turn: `reason` is its own for one it turned down, which stays with
    /// the words that come home. The conversation typed words came home to, if any did.
    pub(super) fn box_heard(
        &mut self,
        heard: Option<Heard>,
        reason: Option<ErrorKey>,
    ) -> Option<SlotKey> {
        let covers = self.unanswered();
        let custody = &mut self.compose.boxes.custody;
        let told = custody.heard_under(heard?, reason, covers);
        self.box_turned(told, reason)
    }

    /// Passes on the words the brain turned down for `reason`, and says where typed ones came home.
    fn box_turned(
        &mut self,
        told: Vec<custody::Told>,
        reason: Option<ErrorKey>,
    ) -> Option<SlotKey> {
        let mut came = None;
        for home in &told {
            if let custody::Told::Home { slot, .. } = home {
                (self.compose.boxes.custody).turned_down(*slot, reason);
                came = Some(*slot);
            }
        }
        self.box_told_for(told, reason);
        came
    }

    /// The link's remove button on `slot`'s box. A send that waits goes on, without it.
    pub(super) fn unlink(&mut self, slot: SlotKey) {
        self.compose.boxes.unlink(slot);
    }

    pub(super) fn veto(&mut self, veto: Veto) {
        if matches!(veto, Veto::Erase) {
            self.compose.boxes.links.clear();
        }
        let (told, retired) = self.compose.boxes.custody.veto(veto);
        self.retired(retired);
        self.box_told(told);
    }

    /// Custody follows where box presses and holds go now; a hold for elsewhere is retired.
    pub(super) fn follow_box(&mut self) -> Shown {
        let boxed = self.box_shown();
        let retired = self.compose.boxes.custody.intent(boxed);
        self.retired(retired);
        boxed
    }

    /// Custody retired its one hold: the shell carries it out after this event.
    pub(super) fn retired(&mut self, retired: Retirement) {
        if retired.gesture().is_some() {
            debug_assert!(self.compose.boxes.retired.is_none(), "one hold at a time");
            self.compose.boxes.retired = Some(retired);
        }
    }

    /// Once per settle: permits dropped unanswered go back, and words the brain turned down while a
    /// refused clear or erase was unanswered come home. Then only `pair` isn't lost, so what
    /// custody holds on any other pair comes home as delivery unknown. A closed pair is lost only
    /// once the link says so: its last frames, a hold's words or receipt among them, can still be
    /// queued ahead of that.
    pub(super) fn box_settle(&mut self, pair: Option<u64>) {
        let dropped = std::mem::take(&mut *self.compose.boxes.dropped.borrow_mut());
        let lost = dropped.len();
        for permit in dropped {
            let write = self.compose.boxes.custody.unsent(permit);
            self.box_write(write);
        }
        if lost > 0 {
            tracing::warn!(
                lost,
                "box permits were dropped unanswered; their slots are freed"
            );
        }
        let covers = self.unanswered();
        while let Some((told, reason)) = self.compose.boxes.custody.decided(&covers) {
            // A pictured send's check went with it, and its words come back without one.
            for home in &told {
                if let custody::Told::Home {
                    slot,
                    kind: Kind::Pictured,
                    ..
                } = *home
                    && (self.compose.screen.is_none() || self.compose.screen_at != Some(slot))
                {
                    self.compose.screen_gone.push(slot);
                }
            }
            self.box_turned(told, reason);
        }
        let (told, retired) = self.compose.boxes.custody.paired(pair);
        self.retired(retired);
        self.box_told(told);
        debug_assert_eq!(lost, 0, "every owed permit is sent or unsent");
    }

    /// Once per settle, after custody's: images the pair, account or model no longer backs go, and
    /// a press made with one ends unsent.
    pub(super) fn attach_settle(&mut self, now: &attach::Context) {
        let custody = &self.compose.boxes.custody;
        let wiped = (self.compose.attached).settle(now, |slot| custody.has(slot));
        for slot in wiped {
            self.attach_changed(slot);
        }
    }

    /// `slot`'s image and the ticked check, and what a press on them is now.
    pub(super) fn seen_now(&self, slot: SlotKey, now: &attach::Context) -> Seen {
        let attached = &self.compose.attached;
        Seen {
            id: attached.stamp(slot),
            press: attached.press(slot, now),
            screen: self.compose.screen,
            aim: None,
        }
    }

    /// What a press in `editor`, on the picture `seen` there, sends. An image or a ticked check
    /// makes the press its kind, so custody decides it like any press, and a resume or confirm
    /// once either came or went is `Changed`, never plain. None when the conversation's image
    /// can't go, or the box showed another picture than there is now: the box says why.
    fn press_kind(
        &mut self,
        route: Route,
        editor: EditorId,
        seen: Option<Seen>,
        now: &attach::Context,
    ) -> Option<Kind> {
        let slot = self.compose.boxes.custody.slot_of(editor);
        let is = slot.map_or_else(Seen::default, |slot| self.seen_now(slot, now));
        let press = match (route, seen) {
            (Route::Box, Some(seen)) => seen.holds(is),
            _ => is.press,
        };
        let text = match (route, press) {
            (Route::Box, Press::Plain) if self.compose.screen.is_some() => {
                return Some(Kind::Pictured);
            }
            (_, Press::Plain) => return Some(Kind::Plain),
            (Route::Box, Press::Attached) => return Some(Kind::Attached),
            // A card has no chip, so its reply never takes or leaves behind its task's image.
            (Route::Card(_), Press::Attached | Press::Kept(_)) => Text::AttachInTask,
            (Route::Box, Press::Kept(text)) => text,
        };
        if let Some(slot) = slot {
            self.attach_changed(slot);
        }
        self.keep(route, editor, text);
        None
    }

    /// `slot`'s image or the box's check came, went or changed: a question asked about its words
    /// closes, and its send is taken back, whether it waits to be decided, for speech to end or
    /// for its cover.
    pub(super) fn attach_changed(&mut self, slot: SlotKey) {
        let on = |m: &Self, editor| m.compose.boxes.custody.slot_of(editor) == Some(slot);
        if matches!(&self.compose.asking, Some((_, Question::Boxed(at, ..))) if on(self, at.editor))
        {
            self.close_question();
        }
        if self.card_question().is_some_and(|at| on(self, at.editor)) {
            self.close_card_question();
        }
        self.compose.boxes.custody.withdraw_slot(slot);
    }

    /// Whether the image of the conversation `owed` was pressed in changed since.
    pub(super) fn recalled(&self, owed: &OwedPermit) -> bool {
        (owed.permit.as_ref()).is_some_and(|permit| self.compose.boxes.custody.recalled(permit))
    }

    /// Takes the question a Send and stop it pressed in `editor` answers, where `route` asked it.
    fn answered(
        &mut self,
        visit: &Visit,
        editor: EditorId,
        route: Route,
        offer: Option<Offer>,
    ) -> Option<(Offer, TaskReplacement)> {
        if route != Route::Box {
            return self.overview.answer(visit, editor);
        }
        let asked = self.compose.asking.take_if(|(asked, question)| {
            asked == visit
                && Some(question.offer()) == offer
                && matches!(question, Question::Boxed(at, ..) if at.editor == editor)
        });
        match asked {
            Some((_, Question::Boxed(_, offer, replacement))) => Some((offer, replacement)),
            _ => None,
        }
    }

    pub(super) fn tell(&mut self, told: BoxTold) {
        self.compose.told.push(Told::Box(told));
    }

    /// A send that won't go: its permit goes back, and the box says why unless `text` is none.
    pub(super) fn unsent(&mut self, owed: OwedPermit, editor: EditorId, text: Option<Text>) {
        let slot = self.compose.boxes.custody.slot_of_permit(owed.permit());
        let write = self.compose.boxes.custody.unsent(owed.take());
        self.box_write(write);
        if let Some(text) = text {
            self.tell(BoxTold::Kept { editor, slot, text });
        }
    }

    /// Why a press sent nothing, told where it was pressed: a card's by its task, so it shows
    /// also once that card's field closed, and never in the box.
    pub(super) fn keep(&mut self, route: Route, editor: EditorId, text: Text) {
        self.tell(match route {
            Route::Box => BoxTold::Kept {
                editor,
                slot: self.compose.boxes.custody.slot_of(editor),
                text,
            },
            Route::Card(thread) => BoxTold::Unsent {
                thread,
                text,
                reason: None,
            },
        });
    }

    /// What custody's `keep` says. A reason that ends by itself is remembered until it does.
    pub(super) fn kept(&mut self, keep: custody::Keep) -> Text {
        let passes = matches!(keep, custody::Keep::Offline | custody::Keep::NoModel);
        if passes && !self.compose.passing.contains(&keep) {
            self.compose.passing.push(keep);
        }
        kept(keep)
    }

    /// Once per settle: takes back each reason told for a kept press that no longer holds. The
    /// words stay where they are, unsent.
    pub(super) fn kept_settle(&mut self, pair: Option<u64>) {
        let reached = pair.is_some() && self.threads.settings.is_some();
        let answers = self.connected == Connected::Something;
        let over = (self.compose.passing).extract_if(.., |keep| match keep {
            custody::Keep::NoModel => answers,
            _ => reached,
        });
        for text in over.map(kept).collect::<Vec<_>>() {
            if self.compose.carried.is_some_and(|(_, said)| said == text) {
                self.compose.carried = None;
                self.overview.dirty = true;
            }
            if text == Text::ChatNoModelTitle {
                self.runs.model_connected();
            }
            self.refresh();
            self.tell(BoxTold::Over(text));
        }
    }

    fn box_write(&mut self, write: Option<Write>) {
        if let Some(write) = write {
            self.tell(BoxTold::Write(write));
        }
    }

    /// Where a press custody decided goes. Speech is cut only for words the runs would take: a
    /// press they refuse is kept at once with their refusal, and stops nothing (voice.md,
    /// "Input that cuts speech").
    fn box_dispatch(
        &mut self,
        shell: &Shell,
        pressed: Pressed,
        press: Pressing,
        cut: Option<SpeechCut>,
        screen: Option<ScreenCheck>,
    ) -> Decided {
        let Pressing {
            visit,
            source,
            words,
            consent,
            route,
        } = press;
        let editor = source.editor;
        match pressed {
            Pressed::Reminded(line) => {
                let Reader::Cloud(to) = shell.reader(self, route) else {
                    return Decided::Nothing;
                };
                let model = shell.model_name(&to);
                self.tell(BoxTold::Remind {
                    editor,
                    line,
                    model,
                });
                Decided::Nothing
            }
            Pressed::Send(permit) => {
                let kind = permit.kind();
                let check = || {
                    self.runs
                        .check_claimed(&words, kind, consent.as_ref())
                        .err()
                };
                if let Some(refused) = cut.and_then(|_| check()) {
                    let write = self.compose.boxes.custody.unsent(permit);
                    self.box_write(write);
                    if let Some(text) = refusal(refused) {
                        self.keep(route, editor, text);
                    }
                    return Decided::Nothing;
                }
                let pair = permit.pair();
                let send = DrainSend {
                    owed: OwedPermit {
                        permit: Some(permit),
                        dropped: Rc::clone(&self.compose.boxes.dropped),
                    },
                    pair,
                    visit,
                    source,
                    route,
                    words,
                    consent,
                    aim: (kind == Kind::Pictured)
                        .then(|| self.compose.aim.take())
                        .flatten(),
                };
                match cut {
                    Some(SpeechCut(run)) => Decided::Drains(send, run),
                    None => self.box_send(shell, send, screen),
                }
            }
            Pressed::Asked(offer) if route == Route::Box && self.compose.screen.is_some() => {
                // A replacement carries no screen, so a ticked press that would ask is refused; its
                // check stays for the next press.
                self.compose.boxes.custody.decline(source, &offer);
                self.keep(route, editor, Text::TypedScreenWorking);
                Decided::Nothing
            }
            Pressed::Asked(offer) => {
                match self.runs.offer_task_replacement(&words) {
                    Ok(Some(replacement)) if route != Route::Box => {
                        self.overview.ask(visit, source, offer, replacement);
                    }
                    Ok(Some(replacement)) => {
                        let question = Question::Boxed(source, offer, replacement);
                        self.compose.asking = Some((visit, question));
                    }
                    refused => {
                        self.compose.boxes.custody.decline(source, &offer);
                        let text = refused.err().map_or(Some(Text::TurnBusy), refusal);
                        if let Some(text) = text {
                            self.keep(route, editor, text);
                        }
                    }
                }
                Decided::Nothing
            }
            Pressed::Kept(keep) => {
                let text = self.kept(keep);
                self.keep(route, editor, text);
                Decided::Nothing
            }
            Pressed::Waiting | Pressed::Stale => Decided::Nothing,
        }
    }

    /// A decided send goes: a pictured one to its cover with its permit, any other as its frame.
    /// Either only while input still targets the permit's thread (D1).
    fn box_send(&mut self, shell: &Shell, send: DrainSend, screen: Option<ScreenCheck>) -> Decided {
        let DrainSend {
            owed,
            visit,
            source,
            route,
            words,
            consent,
            aim,
            ..
        } = send;
        let (kind, target) = (owed.permit.as_ref())
            .map(|permit| (permit.kind(), permit.target()))
            .expect("a drained send holds its permit");
        let editor = source.editor;
        match kind {
            Kind::Plain | Kind::Canned | Kind::Attached => {
                return if self.write_permit(shell, owed.take(), (source, route), words, consent) {
                    Decided::Sent
                } else {
                    Decided::Nothing
                };
            }
            Kind::Pictured => {}
        }
        if self.runs.thread() != target {
            self.unsent(owed, editor, Some(Text::TurnNotSent));
            return Decided::Nothing;
        }
        let taken = super::screen_send::taken(&mut self.compose.screen, screen, &Decision::Now);
        match taken.unwrap_or(Err(Unpictured::Moved)) {
            Ok((ticked, check)) => Decided::Pictured(Covering {
                visit,
                source,
                words,
                owed,
                ticked,
                check,
                aim,
            }),
            Err(unpictured) => {
                let text = match unpictured {
                    Unpictured::Working => Text::TypedScreenWorking,
                    Unpictured::Moved => Text::TypedScreenFailed,
                };
                self.unsent(owed, editor, Some(text));
                Decided::Nothing
            }
        }
    }

    /// Sends the one frame `permit` allows, only while input still goes where it was pressed and
    /// on its pair; otherwise its words stay. True when the frame went.
    fn write_permit(
        &mut self,
        shell: &Shell,
        permit: Permit,
        (source, route): (Source, Route),
        words: String,
        consent: Option<TaskReplacement>,
    ) -> bool {
        let session = (shell.open_session()).filter(|s| s.generation() == permit.pair());
        let session = session.filter(|_| self.runs.thread() == permit.target());
        let to = shell.reader(self, route);
        let session =
            session.and_then(|s| Some((s, self.compose.boxes.custody.goes(&permit, &to)?)));
        let app = self.compose.boxes.app_with(&permit);
        let sent = match (&session, permit.kind()) {
            (Some((session, audience)), Kind::Attached) => {
                self.write_attached(shell, session, &permit, (&words, audience, app))
            }
            (Some((session, audience)), Kind::Plain | Kind::Canned | Kind::Pictured) => {
                let frame = consent.map_or(Claimed::Plain, Claimed::Replacing);
                (self.runs)
                    .submit_claimed(
                        &words,
                        shell.link.audio_session(),
                        frame,
                        audience,
                        |message| (shell.link).send_data(session, Outgoing::linked(message, app)),
                    )
                    .map_err(refusal)
            }
            (None, _) => Err(Some(Text::TurnNotSent)),
        };
        match sent {
            Ok(turn) => {
                let sent = self.sent(permit, turn, words.as_str().into());
                if let Some(write) = sent.clear {
                    self.tell(BoxTold::Clear { write, sent: words });
                }
                true
            }
            Err(text) => {
                let write = self.compose.boxes.custody.unsent(permit);
                self.box_write(write);
                if let Some(text) = text {
                    self.keep(route, source.editor, text);
                }
                false
            }
        }
    }

    /// Link accepted `permit`'s frame as `turn`. Its draft went, and with it the line that says its
    /// screen came off. A canned press sends the button's own words, so the draft keeps its line.
    pub(super) fn sent(&mut self, permit: Permit, turn: u32, words: Content) -> custody::Sent {
        let compose = &mut self.compose;
        let slot = compose.boxes.custody.slot_of_permit(&permit);
        if permit.kind() != Kind::Canned {
            compose.screen_gone.retain(|gone| Some(*gone) != slot);
        }
        if permit.target().is_none()
            && let Some(slot) = slot
        {
            compose.boxes.link_went(slot);
        }
        self.follow_sent(permit.target());
        self.compose.boxes.custody.sent(permit, turn, words)
    }

    /// Writes `words` with the images of the conversation `permit` was pressed in, which leave it
    /// only once the link has it all. The turn names their model itself, so the brain refuses it
    /// for any other.
    fn write_attached(
        &mut self,
        shell: &Shell,
        session: &Session,
        permit: &Permit,
        (words, audience, app): (&str, &Audience, Option<AppName>),
    ) -> Result<u32, Option<Text>> {
        let now = shell.attach_now(self);
        let audio = shell.link.audio_session();
        let slot = self.compose.boxes.custody.slot_of_permit(permit);
        let Model { runs, compose, .. } = self;
        slot.and_then(|slot| {
            compose.attached.send(slot, &now, |to, mut images| {
                let sent =
                    runs.submit_claimed(words, audio, Claimed::Attached(to), audience, |message| {
                        let sending = std::mem::take(&mut images);
                        (shell.link)
                            .send_attached(session, Outgoing::linked(message, app), sending)
                            .map_err(|(denied, back)| {
                                images = back;
                                denied
                            })
                    });
                sent.map_err(|refused| (refusal(refused), images))
            })
        })
        .unwrap_or(Err(Some(Text::TurnNotSent)))
    }
}

/// What a refused send says; a blank one says nothing.
pub(super) fn refusal(refused: Refused) -> Option<Text> {
    match Submission::from(Err(refused)) {
        Submission::Refused(text) => Some(text),
        _ => None,
    }
}

/// A press custody kept, or a lend it refused: its permit goes back and the box is told busy.
fn kept_busy(m: &mut Model, pressed: Pressed, source: Source) -> Pressed {
    let custody = &mut m.compose.boxes.custody;
    match pressed {
        Pressed::Send(permit) => {
            let write = custody.unsent(permit);
            m.box_write(write);
            Pressed::Kept(custody::Keep::Busy)
        }
        Pressed::Asked(offer) => {
            custody.decline(source, &offer);
            Pressed::Kept(custody::Keep::Busy)
        }
        pressed => pressed,
    }
}

pub(crate) fn kept(keep: custody::Keep) -> Text {
    match keep {
        custody::Keep::Offline => Text::TurnOffline,
        custody::Keep::NoModel => Text::ChatNoModelTitle,
        custody::Keep::Busy => Text::TurnBusy,
        custody::Keep::Held => Text::TurnUnsentHeld,
        custody::Keep::Sent => Text::TurnAlreadySent,
        custody::Keep::Changed => Text::TurnNotSent,
    }
}

impl Shell {
    /// Whether `visit` still shows the box or card on `route`.
    fn box_current(&self, visit: &Visit, route: Route) -> bool {
        let m = self.chat.0.borrow();
        let shown = match route {
            Route::Box => &m.visit,
            Route::Card(_) => &m.tasks,
        };
        self.admits_chat(visit.host()) && shown.as_ref() == Some(visit)
    }

    /// A box's event. Leaves, late words and write answers count whatever the visit, so no words are lost
    /// with it; custody ignores a stale one itself.
    pub(super) fn box_input(&mut self, visit: &Visit, input: BoxInput, route: Route, now: Instant) {
        let current = self.box_current(visit, route);
        let mut m = self.chat.0.borrow_mut();
        let custody = &mut m.compose.boxes.custody;
        match input {
            BoxInput::Leave { source, words } => {
                let write = custody.leave(source, words);
                m.box_write(write);
                if let Route::Card(_) = route {
                    m.card_not_now(visit, source.editor);
                }
            }
            BoxInput::Answered { id, answer } => {
                let write = custody.answered(id, answer);
                m.box_write(write);
            }
            BoxInput::Late { source, words } => {
                let write = custody.late(source, words);
                m.box_write(write);
            }
            // Every entry is answered, so a box never waits on one the pump dropped.
            BoxInput::Enter { editor, .. } if !current => {
                let entered = Entered::Stale;
                m.tell(BoxTold::Entered { editor, entered });
            }
            _ if !current => {}
            BoxInput::Enter { editor, slot, pane } => {
                let host = match visit.host() {
                    Host::Panel(_) => PANEL,
                    Host::Window(_) => WINDOW,
                };
                let field = match route {
                    Route::Box => Field::Box,
                    Route::Card(_) => Field::Card,
                };
                let entered = custody.enter(editor, host, field, slot, pane);
                m.tell(BoxTold::Entered { editor, entered });
            }
            BoxInput::NotNow { source, .. } if route != Route::Box => {
                m.card_not_now(visit, source.editor);
            }
            BoxInput::NotNow { source, offer } => {
                let stands = matches!(
                    &m.compose.asking,
                    Some((asked, question))
                        if asked == visit
                            && question.answered_by(source.editor)
                            && Some(question.offer()) == offer
                );
                if stands {
                    m.close_question();
                }
            }
            BoxInput::Emptied { source } => custody.emptied(source),
            BoxInput::Restore { source, field } => {
                let write = custody.restore(source, &field);
                m.box_write(write);
            }
            BoxInput::Press {
                source,
                words,
                seen,
            } => {
                drop(m);
                self.box_press(visit, (source, words), How::Fresh(seen), route, now);
            }
            BoxInput::PressAgain {
                source,
                words,
                line,
                seen,
            } => {
                drop(m);
                self.box_press(visit, (source, words), How::Under(line, seen), route, now);
            }
            BoxInput::Resume {
                source,
                ticket,
                words,
            } => {
                drop(m);
                self.box_press(visit, (source, words), How::Resume(ticket), route, now);
            }
            BoxInput::Confirm {
                source,
                words,
                offer,
            } => {
                let boxed = route != Route::Box
                    || matches!(&m.compose.asking, Some((_, Question::Boxed(..))));
                drop(m);
                if boxed {
                    self.box_press(visit, (source, words), How::Confirm(offer), route, now);
                } else {
                    self.confirm_asked(visit, offer);
                }
            }
        }
    }

    fn box_press(
        &mut self,
        visit: &Visit,
        (source, words): (Source, String),
        how: How,
        route: Route,
        now: Instant,
    ) {
        let decided = self.box_decide(visit, source, words, how, route);
        self.box_went(decided, now);
    }

    fn box_went(&mut self, decided: Decided, now: Instant) {
        match decided {
            // A frame sent is the newest explicit input.
            Decided::Sent => self.typed_gave_way(now),
            Decided::Pictured(covering) => self.typed_screen_send(covering, now),
            Decided::Drains(send, run) => {
                let editor = send.source.editor;
                if !self.typed_wait(send, run, now) {
                    // Nothing to drain: the pair keeps turns out, refused busy at once as today.
                    (self.chat.0.borrow_mut()).keep(Route::Box, editor, Text::TurnBusy);
                }
            }
            Decided::Lent {
                thread,
                pressed,
                press,
                cut,
                screen,
            } => {
                let lent = self
                    .open_session()
                    .is_some_and(|pair| self.lend_task(thread, &pair));
                let mut m = self.chat.0.borrow_mut();
                let pressed = if lent {
                    pressed
                } else {
                    kept_busy(&mut m, pressed, press.source)
                };
                let decided = m.box_dispatch(self, pressed, press, cut, screen);
                drop(m);
                self.box_went(decided, now);
            }
            Decided::Nothing => {}
        }
    }

    /// A press's admission, and the speech it would cut. Speech alone never refuses a press (D2),
    /// so only a run's speech read now, or a drain already on the pair, admits it. A lent target
    /// cuts nothing.
    fn box_admission(
        &self,
        m: &Model,
        session: Option<&Session>,
    ) -> (Option<SpeechCut>, Admission) {
        let drains = |session: &Session| self.drains_on(session.generation());
        let cut = session.filter(|_| m.lent.is_none()).and_then(|session| {
            self.speech_cut(session)
                .filter(|cut| cut.0.is_some() || drains(session))
        });
        let admission = match cut {
            Some(_) => Admission::Proceed,
            None => typing::admit(&self.link, session),
        };
        (cut, admission)
    }

    /// What an attached image is checked against now. Only the box's own conversation has a model
    /// the shell keeps read, and a card's reply lends that read to its task meanwhile.
    pub(super) fn attach_now(&self, m: &Model) -> attach::Context {
        let shown = m.compose.boxes.custody.box_slot();
        let read = m.reads_box();
        attach::Context {
            pair: self.open_session().map(|session| session.generation()),
            account: self.link.account_revision(),
            key: self.accounts().saved_key(),
            shown,
            to: if read {
                Recipient::of(&m.runs, &self.prefs, self.accounts())
            } else {
                Recipient::Unknown
            },
        }
    }

    /// What a line calls `to`: the name its picker lists it under.
    pub(super) fn model_name(&self, to: &ScreenRecipient) -> String {
        (self.prefs.model_choices())
            .find(|(connection, model)| *connection == to.connection && model.slug == to.slug)
            .map_or_else(
                || to.slug.as_str().to_owned(),
                |(_, model)| model.display_name.as_str().to_owned(),
            )
    }

    /// Who a press on `route` goes to now. A card's task has no choice read by id, so its row
    /// says.
    pub(super) fn reader(&self, m: &Model, route: Route) -> Reader {
        match route {
            Route::Box if m.reads_box() => Reader::of(&m.runs, &self.prefs),
            Route::Box => Reader::unknown(&self.prefs),
            // The chip's own answer, or a pick not answered yet, is newer than the list's row.
            Route::Card(thread)
                if m.runs.thread() == Some(thread)
                    && (m.runs.model_choice() != Choice::Unknown
                        || m.runs.model_asked().is_some()) =>
            {
                Reader::of(&m.runs, &self.prefs)
            }
            Route::Card(thread) => (m.browse.row(thread).or_else(|| m.threads.row(thread)))
                .map_or_else(
                    || Reader::unknown(&self.prefs),
                    |row| Reader::of_row(row.choice.as_ref(), &self.prefs),
                ),
        }
    }

    /// Decides a press, then writes its frame or hands it to the pictured path or the drain.
    fn box_decide(
        &self,
        visit: &Visit,
        source: Source,
        words: String,
        how: How,
        route: Route,
    ) -> Decided {
        let session = self.open_session();
        let confirm = matches!(how, How::Confirm(_));
        let screen = self.screen_now();
        let mut m = self.chat.0.borrow_mut();
        let m = &mut *m;
        let (cut, admission) = match route {
            Route::Box => self.box_admission(m, session.as_ref()),
            // A card's reply cuts no speech, as a lent target doesn't.
            Route::Card(thread) => {
                let admission = typing::admit(&self.link, session.as_ref());
                if !confirm && let Err(text) = m.card_ready(visit, thread, &words) {
                    if let Some(text) = text {
                        m.keep(route, source.editor, text);
                    }
                    return Decided::Nothing;
                }
                (None, admission)
            }
        };
        // A press waits for the open question or cover, as today's send does; Confirm answers it.
        if !confirm && !m.compose.free() {
            return Decided::Nothing;
        }
        let seen = match how {
            How::Fresh(seen) | How::Under(_, seen) => Some(seen),
            How::Resume(_) | How::Confirm(_) => None,
        };
        let Some(kind) = m.press_kind(route, source.editor, seen, &self.attach_now(m)) else {
            return Decided::Nothing;
        };
        let needs_you: &[ThreadId] = match route {
            Route::Card(thread) if m.overview.needs_you(thread) => &[thread],
            _ => &[],
        };
        let mut facts = (m.runs).facts(admission, needs_you, self.reader(m, route), m.connected);
        if let Route::Card(thread) = route {
            // Read as input will target the card's task, which it lends only once custody decides.
            facts.working = m.runs.working_beside(Some(thread));
        }
        let custody = &mut m.compose.boxes.custody;
        let (pressed, consent) = match how {
            How::Fresh(_) => (custody.press(source, kind, &facts), None),
            How::Under(line, _) => (custody.press_under(source, Some(line), kind, &facts), None),
            How::Resume(ticket) => (custody.resume(source, ticket, kind, &facts), None),
            How::Confirm(offer) => {
                let Some((offer, replacement)) = m.answered(visit, source.editor, route, offer)
                else {
                    return Decided::Nothing;
                };
                let custody = &mut m.compose.boxes.custody;
                (
                    custody.confirm(source, &offer, kind, &facts),
                    Some(replacement),
                )
            }
        };
        // A replacement carries no image, so a press that would stop a task is refused.
        if let (Kind::Attached, Pressed::Asked(offer)) = (kind, &pressed) {
            m.compose.boxes.custody.decline(source, offer);
            m.keep(route, source.editor, Text::AttachWorking);
            return Decided::Nothing;
        }
        if kind == Kind::Pictured && matches!(pressed, Pressed::Send(_) | Pressed::Waiting) {
            let waited = m.compose.aim.take();
            m.compose.aim = seen.map_or_else(|| self.waited(waited), |seen| self.aim(seen));
        }
        // A lent target stays on its task until the brain answers the turn sent there, so only
        // the card that lent it presses meanwhile. A card lends it only once custody lets its
        // reply go or ask, so a reply custody keeps moves nothing.
        let lend = match route {
            // This card already lent the target: its question or send goes on.
            Route::Card(thread) if m.lent == Some(thread) => Some(false),
            Route::Card(thread) if matches!(pressed, Pressed::Send(_) | Pressed::Asked(_)) => {
                // Another loan, or the task already shown, is refused. A new loan waits for
                // the hold it retires to finish before the press is dispatched.
                if m.lent.is_some() || m.runs.target() == Target::Task(thread) {
                    Some(true)
                } else {
                    return Decided::Lent {
                        thread,
                        pressed,
                        press: Pressing {
                            visit: visit.clone(),
                            source,
                            words,
                            consent,
                            route,
                        },
                        cut,
                        screen,
                    };
                }
            }
            Route::Box | Route::Card(_) => None,
        };
        let busy = lend.unwrap_or_else(|| matches!(route, Route::Box) && m.lent.is_some());
        let pressed = if busy {
            kept_busy(m, pressed, source)
        } else {
            pressed
        };
        let press = Pressing {
            visit: visit.clone(),
            source,
            words,
            consent,
            route,
        };
        m.box_dispatch(self, pressed, press, cut, screen)
    }

    /// Whether a send waiting on the drain is still to go. A custody box's goes only on its own
    /// pair while input still targets its thread (D1) and its image is the one it was pressed
    /// with; its words are custody's, whatever shows.
    pub(in crate::platform::shell) fn typed_live(&self, send: &DrainSend) -> bool {
        !self.link.is_quitting()
            && !self.chat.0.borrow().recalled(&send.owed)
            && self
                .open_session()
                .is_some_and(|s| s.generation() == send.pair)
            && (send.owed.permit.as_ref())
                .is_some_and(|permit| self.chat.runs().thread() == permit.target())
    }

    /// The drain let the box's send go: it goes now, still only where it was pressed.
    pub(in crate::platform::shell) fn drained(&mut self, mut send: DrainSend, now: Instant) {
        send.aim = self.waited(send.aim);
        let screen = self.screen_now();
        let decided = self.chat.0.borrow_mut().box_send(self, send, screen);
        self.box_went(decided, now);
    }

    /// The drain let the box's send go no further: the slot frees, and the box says why unless
    /// the send merely gave way.
    pub(in crate::platform::shell) fn drain_dropped(
        &mut self,
        send: DrainSend,
        notice: Option<Text>,
    ) {
        let text = match notice {
            Some(Text::HoldCancelled) | None => None,
            Some(Text::AnotherTaskWorking) => Some(Text::AnotherTaskWorking),
            Some(Text::HoldFailed) => Some(Text::TurnNotSent),
            Some(_) => Some(Text::TurnBusy),
        };
        let editor = send.source.editor;
        self.chat.0.borrow_mut().unsent(send.owed, editor, text);
    }
}

/// A press custody decided, with what its dispatch needs. No `Debug`: it carries the words.
struct Pressing {
    visit: Visit,
    source: Source,
    words: String,
    consent: Option<TaskReplacement>,
    route: Route,
}

/// A pictured press custody let go, on its way to its cover. No `Debug`: it carries the words.
pub(super) struct Covering {
    pub(super) visit: Visit,
    pub(super) source: Source,
    pub(super) words: String,
    pub(super) owed: OwedPermit,
    pub(super) ticked: Ticked,
    pub(super) check: ScreenCheck,
    pub(super) aim: Option<Aim>,
}

/// Where a press went.
enum Decided {
    Sent,
    Pictured(Covering),
    Drains(DrainSend, Option<(RunId, bool)>),
    Nothing,
    /// A card press selected its task: the hold that switch retired finishes before the press
    /// is dispatched.
    Lent {
        thread: ThreadId,
        pressed: Pressed,
        press: Pressing,
        cut: Option<SpeechCut>,
        screen: Option<ScreenCheck>,
    },
}
