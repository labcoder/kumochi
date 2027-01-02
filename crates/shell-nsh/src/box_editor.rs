//! The message box as an input custody editor (custody.md, "The view's duties"). Each host's box
//! writes only once custody hands it its slot, answers every write once, and posts each press with
//! the source it was made at; the pump decides where the words go.

use std::rc::Rc;

use kumochi_protocol::message::Content;
use kumochi_shell_core::custody::{
    Answer, EditorId, Entered, Field, Offer, Pane, Reminder, SlotKey, Source, Typed, Write,
};
use kumochi_shell_core::strings::Text;
use nsh_core::element::{
    ElementRef, IntoElement, KeyOptions, Owner, Signal, Stored, Styled, create_root, on_key_with,
    signal, stored, untracked, view, when,
};
use nsh_core::keymap::When;
use nsh_core::{InputSplice, StampedValue};

use crate::platform::shell::chat::attach::Seen;
use crate::platform::shell::chat::boxed::{BoxInput, BoxTold};
use crate::platform::shell::chat::compose;
use crate::words::catalog;

type Post = Rc<dyn Fn(compose::Input)>;

#[path = "box_delivery.rs"]
mod delivery;
use delivery::{Delivery, Request};

#[path = "box_sent.rs"]
mod sent;
use sent::{Sent, fits, units};

/// The line that says the field's words were for the model on this computer, and the cloud model
/// Send would take them to. Edits keep it; an emptied field ends it.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct ReminderLine {
    line: Reminder,
    model: String,
}

/// Writes a box remembers the words of until its field reports a stamp, besides the field's last
/// edit: an edit made on an older one is sent the draft again, unmerged.
const UNSEEN: usize = 8;
/// How many presses' sent words the box follows at once.
const POSTED: usize = 16;

/// Whether a box's field may be typed in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Phase {
    /// Entered, until custody's takeover lands: read-only.
    Waiting,
    Writes,
    /// Handed over, refused, or not entered: read-only until it enters again, unless its field
    /// still shows the words it left with (`BoxEditor::hears`).
    Gone,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DockKeys {
    Unrestricted,
    Landing(Option<SlotKey>),
}

/// One host's box: what its field shows and the source custody knows it at. Its state lives
/// under its own owner, so it outlives the field that shows it long enough to leave (`unmount`).
#[derive(Clone, Copy)]
pub(crate) struct BoxEditor {
    pub(crate) draft: Signal<String>,
    pub(crate) phase: Signal<Phase>,
    /// The draft was edited since the write that set it.
    pub(crate) edited: Signal<bool>,
    /// How many writes set the draft, from 1: the stamp that sends each one to its field, which
    /// reports with each edit the stamp it showed then (custody.md, "The write handshake").
    written: Signal<u64>,
    requested: Signal<u64>,
    delivery: Stored<Delivery>,
    dock_keys: Signal<DockKeys>,
    first_dock_stamp: Stored<u64>,
    /// The words of each write since the field's last edit, by stamp: an edit made on an older
    /// stamp is merged from there onto the draft (`edited_at`).
    shown: Stored<Vec<(u64, String)>>,
    /// The field's last edit: its stamp and text, which the field's next edit under that stamp
    /// was made on.
    seen: Stored<(u64, String)>,
    /// Edits the field made while the box waited for its takeover: each stamp's words before the
    /// first and after the last, merged onto the takeover's words when it lands. With no takeover
    /// they go to the draft the field left (`forward_waited`).
    waited: Stored<Vec<(u64, String, String)>>,
    /// The words the field's edits under an old stamp are merged from: what it showed there, and
    /// the draft the first of them was merged onto, until a write sets the draft. Each later edit
    /// under that stamp is merged from these again, so a key never moves the written words.
    anchor: Stored<Option<(u64, String, String)>>,
    /// The words of the write the box applied last: late words are merged from them.
    took: Stored<String>,
    id: Stored<Option<EditorId>>,
    /// Custody's source for the field, once `Entered` said it.
    at: Stored<Option<Source>>,
    /// The source of the last edit that emptied the field: an erase after a clear's `if_at` and
    /// before a new draft proves that draft a rewrite, not the sent words plus an append.
    erased: Stored<Option<Source>>,
    /// The sources the field sent from, and what its edits since made of the words it held at
    /// each: a clear names the one its press was made at. A write keeps only those whose words
    /// were gone before it.
    posted: Stored<Vec<(Source, Sent)>>,
    /// The slot and pane the current editor entered with.
    entered: Stored<Option<(SlotKey, Pane)>>,
    /// The source the field last left at, counting the edits made since, until a write lands: a
    /// field still shown hears keys until it goes read-only, and those go to the draft it left.
    /// Beside it, whether they were typed before the keys of the box that took the draft.
    left: Stored<Option<(Source, Typed)>>,
    /// The stamp the field showed as it left, the one that then emptied it, and the slot it left.
    /// Those between sent the same words again: an edit on any is late words for that draft.
    left_stamp: Stored<(u64, u64, Option<SlotKey>)>,
    /// The sent words a clear took off the draft as the box left, which its field still shows, and
    /// what the field's edits since made of them.
    unshown: Stored<Option<(String, Sent)>>,
    /// The first stamp whose words are the entered slot's: an edit on an older one was made on
    /// another conversation's words and never reaches this draft.
    own_from: Stored<u64>,
    /// The field still shows the words it left with, from a leave until it enters again or a write
    /// lands: its keys are late words for the draft it left.
    shows_left: Signal<bool>,
    /// Its field is about to be made again for another conversation: it enters nothing until then.
    held: Stored<bool>,
    /// The line over the field, while it shows.
    reminder: Signal<Option<ReminderLine>>,
    post: Stored<Option<Post>>,
    editors: Editors,
    owner: Owner,
    /// A host's message box, or a Needs you card's reply field.
    field: Field,
}

/// The boxes mounted now, by editor: a tell reaches its box whichever host shows it.
#[derive(Clone, Copy)]
pub(crate) struct Editors {
    mounted: Stored<Vec<Mounted>>,
    next: Stored<u64>,
    /// The editor whose press a ticket answers.
    pressed: Stored<Option<EditorId>>,
}

struct Mounted {
    id: EditorId,
    /// Gone before its `Entered` came: it leaves as soon as custody names its source.
    left: bool,
    /// Where its leave goes, which outlives an editor already unmounted.
    post: Option<Post>,
    editor: BoxEditor,
}

impl Editors {
    pub(crate) fn new() -> Self {
        Self {
            mounted: stored(Vec::new()),
            next: stored(0),
            pressed: stored(None),
        }
    }

    fn find(self, id: EditorId) -> Option<BoxEditor> {
        self.mounted
            .with(|all| all.iter().find(|m| m.id == id && !m.left).map(|m| m.editor))
    }

    fn forget(self, id: EditorId) {
        self.mounted.with(|all| all.retain(|m| m.id != id));
    }

    /// Which field a tell is for: a card's reply, or the box's, also once its editor is gone.
    pub(crate) fn field(self, told: &BoxTold) -> Field {
        let editor = match told {
            BoxTold::Entered { editor, .. } | BoxTold::Remind { editor, .. } => Some(*editor),
            BoxTold::Write(write) | BoxTold::Fill(write) | BoxTold::Clear { write, .. } => {
                Some(write.editor)
            }
            BoxTold::Resume(_) => self.pressed.get(),
            BoxTold::Kept { .. } | BoxTold::Over(_) => return Field::Box,
            BoxTold::Unsent { .. } => return Field::Card,
        };
        self.mounted.with(|all| {
            (all.iter())
                .find(|m| Some(m.id) == editor)
                .map_or(Field::Box, |m| m.editor.field)
        })
    }

    /// The draft `editor` is on.
    pub(crate) fn slot(self, editor: EditorId) -> Option<SlotKey> {
        (self.find(editor)?.entered.get()).map(|(slot, _)| slot)
    }

    /// Whether `editor`'s field holds nothing.
    pub(crate) fn emptied(self, editor: EditorId) -> bool {
        self.find(editor)
            .is_some_and(|editor| editor.draft.with_untracked(String::is_empty))
    }

    /// The pump's tell for one box; the refusal the boxes show, if it says one.
    pub(crate) fn told(self, told: BoxTold) -> Option<Text> {
        match told {
            BoxTold::Entered { editor, entered } => self.entered(editor, entered),
            BoxTold::Write(write) => {
                if let Some(editor) = self.find(write.editor) {
                    editor.receive(Request::Write(write));
                }
            }
            BoxTold::Fill(write) => {
                if let Some(editor) = self.find(write.editor) {
                    editor.receive(Request::Fill(write));
                }
            }
            BoxTold::Clear { write, sent } => {
                if let Some(editor) = self.find(write.editor) {
                    editor.receive(Request::Clear(write, sent));
                }
            }
            BoxTold::Remind {
                editor,
                line,
                model,
            } => {
                if let Some(editor) = self.find(editor) {
                    editor.reminder.set(Some(ReminderLine { line, model }));
                }
            }
            BoxTold::Resume(ticket) => {
                if let Some(editor) = self.pressed.get().and_then(|id| self.find(id)) {
                    editor.post_at(|source, words| BoxInput::Resume {
                        source,
                        ticket,
                        words,
                    });
                }
            }
            BoxTold::Kept { text, .. } | BoxTold::Unsent { text, .. } => return Some(text),
            BoxTold::Over(_) => {}
        }
        None
    }

    fn entered(self, id: EditorId, entered: Entered) {
        let found = self.mounted.with(|all| {
            (all.iter().find(|m| m.id == id)).map(|m| (m.left.then(|| m.post.clone()), m.editor))
        });
        let Some((left, editor)) = found else {
            return;
        };
        if let Some(post) = left {
            self.forget(id);
            if let (Entered::Took { source, .. } | Entered::Deferred { source, .. }, Some(post)) =
                (entered, post)
            {
                let words = Content::default();
                post(compose::Input::Box(BoxInput::Leave { source, words }));
            }
            return;
        }
        match entered {
            Entered::Took { write, source } => {
                editor.at.replace(Some(source));
                editor.receive(Request::Write(write));
            }
            Entered::Deferred { writer, source } => {
                editor.at.replace(Some(source));
                if let Some(writer) = self.find(writer) {
                    writer.hand_over();
                }
            }
            Entered::Stale => {
                self.forget(id);
                editor.phase.set(Phase::Gone);
                editor.forward_waited();
            }
        }
    }

    /// An `Enter` no route could carry, answered as custody answers a stale one.
    pub(crate) fn unrouted(self, editor: EditorId) {
        self.entered(editor, Entered::Stale);
    }

    /// The words of the box that writes now, as a person reads them; empty when none writes.
    #[cfg(test)]
    pub(crate) fn shown_for_tests(self) -> String {
        self.writing_for_tests(Field::Box)
            .map_or_else(String::new, |(_, words)| words)
    }

    /// Where the newest `field` that writes now stands, and its words.
    #[cfg(test)]
    pub(crate) fn writing_for_tests(self, field: Field) -> Option<(Source, String)> {
        self.mounted.with(|all| {
            (all.iter().rev())
                .map(|m| m.editor)
                .filter(|e| e.field == field && e.phase.get_untracked() == Phase::Writes)
                .find_map(|e| Some((e.at.get()?, e.draft.get_untracked())))
        })
    }

    /// The takeover the pump would answer each waiting box with, carrying `words`.
    #[cfg(test)]
    pub(crate) fn took_for_tests(self, words: &str) {
        use kumochi_shell_core::custody::{Custody, EditorId, Field, Host};
        let mut custody = Custody::default();
        let pane = custody.pane();
        let parker = EditorId(u64::MAX);
        if let Entered::Took { write, .. } =
            custody.enter(parker, Host(0), Field::Box, SlotKey::Kumo, pane)
        {
            let at = Source {
                editor: parker,
                basis: write.generation,
                edits: 0,
            };
            let _ = custody.answered(write.id, Answer::Applied(at));
            let _ = custody.leave(Source { edits: 1, ..at }, words.into());
        }
        let waiting: Vec<EditorId> = self.mounted.with(|all| {
            (all.iter())
                .filter(|m| !m.left && m.editor.phase.get_untracked() == Phase::Waiting)
                .map(|m| m.id)
                .collect()
        });
        for editor in waiting {
            let entered = custody.enter(editor, Host(0), Field::Box, SlotKey::Kumo, pane);
            let _ = self.told(BoxTold::Entered { editor, entered });
        }
    }
}

impl BoxEditor {
    pub(crate) fn new(editors: Editors) -> Self {
        Self::of(editors, Field::Box)
    }

    /// A Needs you card's reply field, whose refusals its card shows.
    pub(crate) fn card(editors: Editors) -> Self {
        Self::of(editors, Field::Card)
    }

    fn of(editors: Editors, field: Field) -> Self {
        let (owner, make) = create_root(|| {
            (
                signal(String::new()),
                signal(Phase::Gone),
                signal(1),
                stored(None),
                stored(None),
                stored(None),
                stored(Vec::new()),
                stored(None),
                stored(None),
                stored(None),
                stored(false),
                signal(false),
                stored((0, 0, None)),
                stored(Vec::new()),
                stored(Vec::new()),
                stored((0, String::new())),
                stored(None),
                stored(0),
                stored(String::new()),
                signal(None),
            )
        });
        let (dock_keys, first_dock_stamp, edited) =
            owner.run(|| (signal(DockKeys::Unrestricted), stored(0), signal(false)));
        let (requested, delivery) = owner.run(|| (signal(1), stored(Delivery::default())));
        let unshown = owner.run(|| stored(None));
        let (
            draft,
            phase,
            written,
            id,
            at,
            erased,
            posted,
            entered,
            left,
            post,
            held,
            shows_left,
            left_stamp,
            shown,
            waited,
            seen,
            anchor,
            own_from,
            took,
            reminder,
        ) = make;
        Self {
            draft,
            phase,
            edited,
            written,
            requested,
            delivery,
            dock_keys,
            first_dock_stamp,
            shown,
            seen,
            waited,
            anchor,
            took,
            id,
            at,
            erased,
            posted,
            entered,
            left,
            left_stamp,
            unshown,
            own_from,
            shows_left,
            held,
            reminder,
            post,
            editors,
            owner,
            field,
        }
    }

    /// A box that already writes `draft`, as editor 1 at a takeover custody never sent.
    #[cfg(test)]
    pub(crate) fn fixture(draft: &str, at: Source) -> Self {
        // As the view state's, the boxes outlive the field.
        let (_, editors) = create_root(Editors::new);
        let editor = Self::new(editors);
        editor.draft.set(draft.to_owned());
        editor.phase.set(Phase::Writes);
        editor.id.replace(Some(at.editor));
        editor.at.replace(Some(at));
        editor
    }

    /// What the field shows: the draft as the last write set it, stamped with that write, so each
    /// write reaches the field even when its words are unchanged or empty. An edit changes no
    /// stamp and sends nothing: the field already shows it.
    pub(crate) fn value(self) -> impl Fn() -> StampedValue + Copy + 'static {
        move || {
            self.requested.get();
            self.delivery
                .with(|d| d.value())
                .unwrap_or_else(|| StampedValue {
                    stamp: self.written.get_untracked(),
                    text: self.draft.get_untracked(),
                    stage: None,
                })
        }
    }

    /// Where the box's events go: its host's route to the pump.
    pub(crate) fn connect(self, post: impl Fn(compose::Input) + 'static) {
        self.post.replace(Some(Rc::new(post)));
    }

    fn post(self, input: BoxInput) {
        if let Some(post) = self.post.try_with(|post| post.clone()).flatten() {
            post(compose::Input::Box(input));
        }
    }

    /// Posts `input` made at the field's source and with its words, while it writes.
    fn post_at(self, input: impl FnOnce(Source, String) -> BoxInput) -> bool {
        let at = self.at.get().filter(|_| {
            self.phase.get_untracked() == Phase::Writes
                && !self.delivery.with(|d| d.busy())
                && self.dock_allows(self.stamp(), Phase::Writes)
        });
        if let Some(at) = at {
            let words = self.draft.get_untracked();
            let sent = Sent::Whole(units(&words));
            let input = input(at, words);
            // Only these send words a clear then takes off.
            let sends = matches!(
                input,
                BoxInput::Press { .. }
                    | BoxInput::PressAgain { .. }
                    | BoxInput::Resume { .. }
                    | BoxInput::Confirm { .. }
            );
            self.posted.with(|posted| {
                if sends && posted.iter().all(|(source, _)| *source != at) {
                    // A press custody refuses never hears of a clear, so the oldest record
                    // goes past the limit: a clear with no record declines.
                    if posted.len() == POSTED {
                        posted.remove(0);
                    }
                    posted.push((at, sent));
                }
            });
            self.post(input);
        }
        at.is_some()
    }

    /// The pump's projection for a shown box: it enters `slot` unless it already writes there. A
    /// hidden host never enters, and hiding one changes nothing (B2).
    pub(crate) fn follow(self, slot: Option<(SlotKey, Pane)>) {
        if self.held.get()
            || self.entered.get() == slot && self.phase.get_untracked() != Phase::Gone
        {
            return;
        }
        self.leave();
        self.entered.replace(slot);
        let Some((slot, pane)) = slot else {
            return;
        };
        let id = self.editors.next.with(|next| {
            *next += 1;
            EditorId(*next)
        });
        self.id.replace(Some(id));
        self.at.replace(None);
        self.erased.replace(None);
        self.posted.with(Vec::clear);
        self.reminder.set(None);
        if self.shows_left.get_untracked() {
            self.left_stamp
                .with(|(_, end, _)| *end = self.written.get_untracked() + 1);
        }
        self.shows_left.set(false);
        if self.left_stamp.get().2 != Some(slot) {
            self.own_from.replace(self.written.get_untracked() + 1);
        }
        self.anchor.replace(None);
        self.draft.set(String::new());
        self.write();
        self.phase.set(Phase::Waiting);
        let post = self.post.with(|post| post.clone());
        self.editors.mounted.with(|all| {
            all.push(Mounted {
                id,
                left: false,
                post,
                editor: self,
            });
        });
        self.post(BoxInput::Enter {
            editor: id,
            slot,
            pane,
        });
    }

    /// The field unmounts, or enters elsewhere: it stops writing and hands custody its words.
    pub(crate) fn leave(self) {
        let unshown = self.finish_delivery();
        // shortcut: a field that leaves typed on between a press and its clear parks the sent
        // words with the rest; take them off in the slot if that bites.
        let Some(Some(id)) = self.id.try_with(Option::take) else {
            return;
        };
        self.forward_waited();
        let at = self.at.get();
        let words = untracked(|| self.draft.try_get()).unwrap_or_default();
        match at {
            Some(at) if self.phase.get_untracked() != Phase::Gone => {
                self.unshown.replace(unshown);
                self.leave_as(id, at, words.as_str().into());
            }
            Some(_) => self.editors.forget(id),
            // Custody hasn't said its source yet: it leaves once `Entered` does.
            None => self.editors.mounted.with(|all| {
                for m in all.iter_mut().filter(|m| m.id == id) {
                    m.left = true;
                }
            }),
        }
        self.phase.try_set(Phase::Gone);
    }

    /// Its field is to be made again for another conversation: the box leaves now, so a key the
    /// field still hears is late words for the draft it left, and enters nothing until `release`.
    pub(crate) fn hold(self) {
        self.leave();
        self.held.replace(true);
    }

    /// The field was made again, or the move undone: the box follows the pump's projection again.
    /// Whether it was held.
    pub(crate) fn release(self) -> bool {
        self.held.replace(false)
    }

    /// Whether its field is about to be made again.
    pub(crate) fn held(self) -> bool {
        self.held.get()
    }

    /// The field that shows the box is torn down: it leaves while its state still lives, then
    /// lets that state go.
    pub(crate) fn unmount(self) {
        self.leave();
        self.owner.dispose();
    }

    fn leave_as(self, id: EditorId, source: Source, words: Content) {
        self.editors.forget(id);
        self.left.replace(Some((source, Typed::Before)));
        let slot = self.entered.get().map(|(slot, _)| slot);
        self.left_stamp
            .replace((self.written.get_untracked(), u64::MAX, slot));
        self.shows_left.set(true);
        self.post(BoxInput::Leave { source, words });
    }

    /// Another host's box arrived on this slot: this one leaves, and its field's keys are late
    /// words until its host is activated again.
    fn hand_over(self) {
        self.leave();
    }

    /// Custody's write for this field. A conditional one lands only while the field is still at
    /// its source; a clear also takes just the sent words off a field typed on since (B8), and late
    /// words join what was typed since the write they name.
    fn decide(self, request: Request) {
        let Some(at) = self.at.get() else {
            return;
        };
        let (write, sent) = request.parts();
        let fresh = Source {
            editor: write.editor,
            basis: write.generation,
            edits: 0,
        };
        let mut anchor = None;
        let mut change = None;
        let answer = match (write.if_at, sent, write.late) {
            _ if matches!(request, Request::Fill(_))
                && !self.draft.with_untracked(String::is_empty) =>
            {
                Answer::Declined(at)
            }
            (Some(cond), Some(sent), _) if cond != at => {
                let fate = self.posted.with(|posted| {
                    let found = posted.iter().find(|(source, _)| *source == cond);
                    found.map(|(_, fate)| *fate)
                });
                let rewritten = fate == Some(Sent::Replaced) || self.rewritten_since(cond);
                self.draft.with_untracked(|draft| match fate {
                    _ if rewritten && !draft.is_empty() => {
                        Answer::Applied(Source { edits: 1, ..fresh })
                    }
                    // Only sent words every edit since left whole come off. With no word of
                    // that (an edit said no range, a write landed since, or the press's record
                    // is gone) the box is kept whole: it may repeat sent words, never lose new
                    // ones.
                    Some(Sent::Whole(_)) => match draft.strip_prefix(sent) {
                        Some(rest) => {
                            let rest = rest.trim_start().to_owned();
                            let edits = u32::from(!rest.is_empty());
                            change = Some((rest, None));
                            Answer::Applied(Source { edits, ..fresh })
                        }
                        None => Answer::Declined(at),
                    },
                    _ => Answer::Declined(at),
                })
            }
            (Some(cond), None, Some(typed)) => {
                if cond.editor != at.editor || cond.basis != at.basis {
                    Answer::Declined(at)
                } else if let Some((words, splice)) = self.took.with(|took| {
                    self.draft
                        .with_untracked(|ours| join(took, ours, &write.words, typed))
                }) {
                    let edits = u32::from(words != write.words.as_str());
                    change = Some((words, Some(splice)));
                    Answer::Applied(Source { edits, ..fresh })
                } else {
                    Answer::Conflict(at)
                }
            }
            (Some(cond), None, None) if cond != at => Answer::Declined(at),
            _ => {
                let words = self.waited.with(std::mem::take).into_iter().fold(
                    write.words.as_str().to_owned(),
                    |draft, (stamp, base, text)| {
                        let words = merged(&base, &draft, &text).unwrap_or_else(|| draft.clone());
                        anchor = Some((stamp, base, draft));
                        words
                    },
                );
                let edits = u32::from(words != write.words.as_str());
                change = Some((words, None));
                Answer::Applied(Source { edits, ..fresh })
            }
        };
        if let Some((words, splice)) = change {
            if write.if_at.is_some() && self.delivery.with(|d| d.bound) {
                self.stage(request, words, splice, answer);
                return;
            }
            self.draft.set(words);
            self.write();
        }
        self.answer(write, answer, anchor);
    }

    fn answer(self, write: &Write, answer: Answer, anchor: Option<(u64, String, String)>) {
        if let Answer::Applied(source) = answer {
            self.took.replace(write.words.as_str().to_owned());
            // A write changes the words under every range; that the sent ones were gone stays so.
            self.posted
                .with(|posted| posted.retain(|(_, sent)| *sent == Sent::Replaced));
            self.anchor.replace(anchor);
            self.left.replace(None);
            self.reminder.set(None);
            self.shows_left.set(false);
            self.at.replace(Some(source));
            self.edited.set(source.edits > 0);
            self.phase.set(Phase::Writes);
        }
        self.post(BoxInput::Answered {
            id: write.id,
            answer,
        });
    }

    /// Whether the field takes keys: while it writes, and after a leave while it still shows the
    /// words it left with, when each is late words for that draft. Once it enters again its field
    /// is emptied and read-only until its takeover lands; a key already on its way is merged onto
    /// the takeover's words (`edited_at`).
    // shortcut: a key that reaches the field after it turned read-only and before its takeover
    // lands is dropped by the field; on a tab switch the desk lost one only when keys shared an
    // input batch with the click. Upgrade: let a waiting field take keys, which `edited_at`
    // already merges onto the takeover.
    pub(crate) fn hears(self) -> bool {
        let editable = self.phase.get() == Phase::Writes || self.shows_left.get();
        editable
            && match self.dock_keys.get() {
                DockKeys::Unrestricted => true,
                DockKeys::Landing(slot) => slot.is_some_and(|slot| {
                    self.slot_at(self.written.get(), self.phase.get()) == Some(slot)
                }),
            }
    }

    /// The field's host opens again: the keys it hears before its box has the draft back follow
    /// those of the box that took it.
    pub(crate) fn reopened(self) {
        self.left.with(|left| {
            if let Some((_, typed)) = left {
                *typed = Typed::After;
            }
        });
    }

    pub(crate) fn dock_opening(self, slot: Option<SlotKey>) {
        self.reopened();
        self.dock_keys.set(DockKeys::Landing(slot));
        if !untracked(|| self.hears()) {
            self.write();
        }
        self.first_dock_stamp.replace(self.stamp());
    }

    pub(crate) fn dock_hears(self, slot: SlotKey) -> bool {
        self.hears() && self.slot_at(self.stamp(), self.phase.get_untracked()) == Some(slot)
    }

    pub(crate) fn dock_admitted(self, slot: Option<SlotKey>) {
        let DockKeys::Landing(landing) = self.dock_keys.get() else {
            return;
        };
        if slot != landing {
            self.dock_opening(slot);
        }
        if self.hears() {
            let minimum = self.first_dock_stamp.get().max(self.own_from.get());
            self.first_dock_stamp.replace(minimum);
            self.dock_keys.set(DockKeys::Unrestricted);
        }
    }

    fn slot_at(self, stamp: u64, phase: Phase) -> Option<SlotKey> {
        if phase == Phase::Gone || stamp < self.own_from.get() {
            let (.., slot) = self.left_stamp.get();
            slot.filter(|_| self.on_left(stamp))
        } else if stamp <= self.stamp() {
            self.entered.get().map(|(slot, _)| slot)
        } else {
            None
        }
    }

    /// Whether `stamp` is one of the words the field left with.
    fn on_left(self, stamp: u64) -> bool {
        let (from, end, _) = self.left_stamp.get();
        (from..end).contains(&stamp)
    }

    fn dock_allows(self, stamp: u64, phase: Phase) -> bool {
        stamp >= self.first_dock_stamp.get()
            && match self.dock_keys.get_untracked() {
                DockKeys::Unrestricted => true,
                DockKeys::Landing(slot) => slot.is_some() && self.slot_at(stamp, phase) == slot,
            }
    }

    /// The field's words changed, made on the write `stamp` names, by `splice` if the field said
    /// what the edit replaced; false when it can't be typed in or nothing changed. An edit that
    /// puts the same words over a range is a change. An edit made on older words is merged onto
    /// the draft from the words that stamp showed, with the field's earlier edits on it, and the
    /// field is sent the draft again; while the box waits, it is held for the takeover's words. A
    /// field that left, or whose words were another slot's, sends its whole text to the draft it
    /// left as late words.
    // shortcut: two changes to the same words, the field's and a write's, keep the write's and
    // drop the field's; merge within the words if that bites.
    pub(crate) fn edited_by(self, text: &str, stamp: u64, splice: Option<InputSplice>) -> bool {
        let newest = stamp == self.written.get_untracked();
        let phase = self.phase.get_untracked();
        if !self.dock_allows(stamp, phase) {
            if newest {
                self.write();
            }
            return false;
        }
        let base = self.saw(stamp, text);
        if stamp == self.left_stamp.get().0 {
            self.unshown_edited(base.as_deref(), text, splice);
        }
        if phase == Phase::Gone || stamp < self.own_from.get() {
            if self.on_left(stamp) {
                self.late(stamp, text);
            }
            if !newest {
                self.write();
            }
            return false;
        }
        if phase == Phase::Waiting {
            if let Some(base) = base {
                self.waited.with(|waited| match waited.last_mut() {
                    Some((at, _, words)) if *at == stamp => text.clone_into(words),
                    _ => waited.push((stamp, base, text.to_owned())),
                });
            }
            return false;
        }
        if newest {
            self.anchor.replace(None);
            return self.take(text, splice);
        }
        let draft = self.draft.get_untracked();
        let anchor = self.anchor.with(|anchor| {
            if anchor.as_ref().is_none_or(|(at, ..)| *at != stamp) {
                *anchor = base.map(|base| (stamp, base, draft));
            }
            anchor.clone()
        });
        let words = anchor.and_then(|(_, base, ours)| merged(&base, &ours, text));
        let took = words.is_some_and(|words| self.take(&words, None));
        self.write();
        took
    }

    /// The draft becomes `text`, as an edit of the field's; false when it already was and no
    /// range of it was replaced. A `splice` that isn't the edit between the two texts says nothing.
    fn take(self, text: &str, splice: Option<InputSplice>) -> bool {
        if !(self.draft).with_untracked(|draft| self.replaced(draft, text, splice)) {
            return false;
        }
        let at = self.at.with(|at| {
            if let Some(at) = at {
                at.edits += 1;
            }
            *at
        });
        if text.is_empty()
            && let Some(at) = at
        {
            self.erased.replace(Some(at));
            self.reminder.set(None);
            self.post(BoxInput::Emptied { source: at });
        }
        self.edited.set(true);
        self.draft.set(text.to_owned());
        true
    }

    /// Each press's words after an edit made `after` of `before`, by `splice` if it is the edit
    /// between the two; false when it said no range and changed nothing.
    fn replaced(self, before: &str, after: &str, splice: Option<InputSplice>) -> bool {
        let splice = splice.filter(|edit| {
            (edit.end > edit.start || edit.inserted > 0) && fits(before, after, *edit)
        });
        if splice.is_none() && before == after {
            return false;
        }
        let before = units(before);
        self.posted.with(|posted| {
            for (_, sent) in posted {
                *sent = sent.after(before, splice);
            }
        });
        true
    }

    /// The field reported `text` under `stamp`: the words it showed there before, if known.
    fn saw(self, stamp: u64, text: &str) -> Option<String> {
        let (at, words) = self.seen.replace((stamp, text.to_owned()));
        self.shown.with(|shown| {
            let written = shown.iter().find(|(at, _)| *at == stamp);
            let base = (at == stamp)
                .then_some(words)
                .or_else(|| written.map(|(_, w)| w.clone()));
            shown.retain(|(at, _)| *at > stamp);
            base
        })
    }

    /// The draft goes to the field under a new stamp.
    fn write(self) {
        let stamp = self.requested.get_untracked() + 1;
        self.remember(stamp);
        self.requested.set(stamp);
    }

    fn remember(self, stamp: u64) {
        self.written.set(stamp);
        let words = self.draft.get_untracked();
        self.shown.with(|shown| {
            shown.push((stamp, words));
            if shown.len() > UNSEEN {
                shown.remove(0);
            }
        });
    }

    /// Enter, as the field reports it, made on the write `stamp` names: a press only on the newest,
    /// so it never sends words the field didn't show; the field is being sent them. A held Enter's
    /// repeats look like presses here, so none answers the line ([`answers`] does).
    pub(crate) fn submitted(self, stamp: u64, seen: Seen) {
        if stamp == self.written.get_untracked() && self.reminder.with_untracked(Option::is_none) {
            self.press(seen);
        }
    }

    /// An edit on the field as it shows the box's newest write.
    #[cfg(test)]
    pub(crate) fn edited(self, text: &str) -> bool {
        self.edited_at(text, self.written.get_untracked())
    }

    /// An edit made on the write `stamp` names, by a field that doesn't say what it replaced.
    #[cfg(test)]
    pub(crate) fn edited_at(self, text: &str, stamp: u64) -> bool {
        self.edited_by(text, stamp, None)
    }

    /// The stamp of the box's newest write.
    pub(crate) fn stamp(self) -> u64 {
        self.written.get_untracked()
    }

    /// The wait for a takeover ended without one: what the field it left heard meanwhile goes to
    /// the draft it left, once.
    fn forward_waited(self) {
        for (stamp, _, text) in self.waited.with(std::mem::take) {
            if self.on_left(stamp) {
                self.late(stamp, &text);
            }
        }
    }

    /// The field made `text` of `before`, still showing the sent words a clear took as it left.
    fn unshown_edited(self, before: Option<&str>, text: &str, splice: Option<InputSplice>) {
        self.unshown.with(|unshown| {
            let before = before.unwrap_or_default();
            if let Some((_, fate)) = unshown
                && (splice.is_some() || before != text)
            {
                let splice = splice.filter(|edit| fits(before, text, *edit));
                *fate = fate.after(units(before), splice);
            }
        });
    }

    /// The field's whole text, heard after the editor left: late words for the draft it left. Sent
    /// words the box's clear took come off while they're still whole, as any clear takes them;
    /// changed in part, they stay with the rest. Words sent again after the leave are without them.
    fn late(self, stamp: u64, text: &str) {
        let first = stamp == self.left_stamp.get().0;
        let rest = self.unshown.with(|unshown| {
            let (sent, fate) = unshown.as_ref().filter(|_| first)?;
            let rest = text.strip_prefix(sent.as_str())?.trim_start();
            matches!(fate, Sent::Whole(_)).then_some(rest)
        });
        let text = rest.unwrap_or(text);
        let left = self.left.with(|left| {
            if let Some((source, _)) = left {
                source.edits += 1;
            }
            *left
        });
        if let Some((source, typed)) = left {
            self.post(BoxInput::Late {
                source,
                words: text.into(),
                typed,
            });
        }
    }

    /// Whether the field was emptied after `clear`'s source and filled since, so it holds a
    /// replacement draft rather than the sent words with an append.
    fn rewritten_since(self, clear: Source) -> bool {
        self.erased.get().is_some_and(|erased| {
            erased.editor == clear.editor
                && erased.basis == clear.basis
                && erased.edits > clear.edits
        })
    }

    /// Send, or an Enter that went down anew ([`answers`]), with words, on the image the box
    /// shows. Under the line it's the
    /// second press, which sends them on.
    pub(crate) fn press(self, seen: Seen) {
        if self.draft.with_untracked(|d| d.trim().is_empty()) {
            return;
        }
        let line = self.reminder.with_untracked(|r| r.as_ref().map(|r| r.line));
        if self.post_at(|source, words| match line {
            Some(line) => BoxInput::PressAgain {
                source,
                words,
                line,
                seen,
            },
            None => BoxInput::Press {
                source,
                words,
                seen,
            },
        }) {
            if line.is_some() {
                self.reminder.set(None);
            }
            self.editors.pressed.replace(self.id.get());
        }
    }

    /// The line over the field, as the person reads it, while the box writes.
    pub(crate) fn reminded(self) -> Option<String> {
        if self.phase.get() != Phase::Writes {
            return None;
        }
        let model = self
            .reminder
            .with(|line| line.as_ref().map(|line| line.model.clone()))?;
        Some(catalog().with_model(Text::TurnWrittenForLocal, &model))
    }

    pub(crate) fn not_now(self, offer: Option<Offer>) {
        self.post_at(|source, _| BoxInput::NotNow { source, offer });
    }

    /// Send and stop it, for the question `offer` was shown with.
    pub(crate) fn confirm(self, offer: Option<Offer>) {
        self.post_at(|source, words| BoxInput::Confirm {
            source,
            words,
            offer,
        });
    }

    /// Restore: the slot's unsent item goes first in the field.
    pub(crate) fn restore(self) {
        self.post_at(|source, field| BoxInput::Restore { source, field });
    }
}

/// Under the line, an Enter that goes down anew in `editor`'s `field` runs `press`. The window's
/// keys come before the field and know a held key's repeats, which they drop; the field reports
/// each repeat as another Enter ([`BoxEditor::submitted`]).
pub(crate) fn answers(
    editor: BoxEditor,
    field: ElementRef,
    press: impl Fn() + Clone + 'static,
) -> impl IntoElement {
    let focused = signal(false);
    field.on_focus_in(move || focused.set(true));
    field.on_focus_out(move || focused.set(false));
    when(
        move || focused.get() && editor.reminded().is_some(),
        move || {
            let press = press.clone();
            let options = KeyOptions {
                when: When::Always,
                ..KeyOptions::default()
            };
            on_key_with("enter", options, move |_| press());
            view().absolute()
        },
    )
}

/// The edit that makes `new` of `base`: the byte range of `base` it replaces, and what it puts
/// there.
fn splice<'a>(base: &str, new: &'a str) -> (usize, usize, &'a str) {
    let start: usize = (base.chars().zip(new.chars()))
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a.len_utf8())
        .sum();
    let tail: usize = (base[start..].chars().rev())
        .zip(new[start..].chars().rev())
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a.len_utf8())
        .sum();
    (start, base.len() - tail, &new[start..new.len() - tail])
}

/// `base` with both `ours` and `theirs`' changes to it, when they change different words; at the
/// same place ours goes first, as the write was made before the key that didn't show it yet.
fn merged(base: &str, ours: &str, theirs: &str) -> Option<String> {
    let (start, end, inserted) = joining(base, ours, theirs, Typed::After)?;
    Some([&ours[..start], inserted, &ours[end..]].concat())
}

// shortcut: the places come from comparing texts, so a letter typed in front of the same letter
// reads as typed behind it and can tie with what the other side typed there, which splits the
// pair if it goes first ("ax", the taker's "x" before the "x", a late "!" at the end: "ax!x"). Join
// by the fields' edit ranges if a late key, a moved caret and a repeated letter ever meet on the desk.
fn join(base: &str, ours: &str, theirs: &str, typed: Typed) -> Option<(String, InputSplice)> {
    let (start, end, inserted) = joining(base, ours, theirs, typed)?;
    let units = |s: &str| u32::try_from(s.encode_utf16().count()).ok();
    let splice = InputSplice {
        start: units(&ours[..start])?,
        end: units(&ours[..end])?,
        inserted: units(inserted)?,
    };
    Some(([&ours[..start], inserted, &ours[end..]].concat(), splice))
}

/// Where `theirs`' change goes in `ours`, and what it puts there; none when both changed the same
/// words. Words both only added at one place go in the order they were `typed`.
fn joining<'a>(
    base: &str,
    ours: &str,
    theirs: &'a str,
    typed: Typed,
) -> Option<(usize, usize, &'a str)> {
    let (ts, te, ti) = splice(base, theirs);
    let (os, oe, oi) = splice(base, ours);
    if oe <= ts && (typed == Typed::After || os < te) {
        let start = os + oi.len() + (ts - oe);
        Some((start, start + (te - ts), ti))
    } else if te <= os {
        Some((ts, te, ti))
    } else {
        None
    }
}

#[cfg(test)]
#[path = "box_editor_tests.rs"]
mod tests;
