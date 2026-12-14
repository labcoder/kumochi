//! The message box as an input custody editor (custody.md, "The view's duties"). Each host's box
//! writes only once custody hands it its slot, answers every write once, and posts each press with
//! the source it was made at; the pump decides where the words go.

use std::rc::Rc;

use kumochi_protocol::message::Content;
use kumochi_shell_core::custody::{Answer, EditorId, Entered, Field, Pane, SlotKey, Source, Write};
use kumochi_shell_core::presence::typing::{self, Submission};
use kumochi_shell_core::runs::Target;
use kumochi_shell_core::strings::Text;
use nsh_core::element::{Owner, Signal, Stored, create_root, signal, stored, untracked};

use crate::platform::shell::chat::boxed::{BoxInput, BoxTold};
use crate::platform::shell::chat::compose;

type Post = Rc<dyn Fn(compose::Input)>;

/// Whether a box's field may be typed in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Phase {
    /// Entered, until custody's takeover lands: read-only.
    Waiting,
    Writes,
    /// Handed over, refused, or not entered: read-only until it enters again.
    Gone,
}

/// One host's box: what its field shows and the source custody knows it at. Its state lives
/// under its own owner, so it outlives the field that shows it long enough to leave (`unmount`).
#[derive(Clone, Copy)]
pub(crate) struct BoxEditor {
    pub(crate) draft: Signal<String>,
    pub(crate) phase: Signal<Phase>,
    id: Stored<Option<EditorId>>,
    /// Custody's source for the field, once `Entered` said it.
    at: Stored<Option<Source>>,
    /// The slot and pane the current editor entered with.
    entered: Stored<Option<(SlotKey, Pane)>>,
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
            BoxTold::Entered { editor, .. } => Some(*editor),
            BoxTold::Write(write) | BoxTold::Clear { write, .. } => Some(write.editor),
            BoxTold::Resume(_) => self.pressed.get(),
            BoxTold::Kept { .. } => return Field::Box,
            BoxTold::Unsent { .. } => return Field::Card,
        };
        self.mounted.with(|all| {
            (all.iter())
                .find(|m| Some(m.id) == editor)
                .map_or(Field::Box, |m| m.editor.field)
        })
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
                    editor.apply(&write, None);
                }
            }
            BoxTold::Clear { write, sent } => {
                if let Some(editor) = self.find(write.editor) {
                    editor.apply(&write, Some(&sent));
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
                editor.apply(&write, None);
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
            }
        }
    }

    /// An `Enter` no route could carry, answered as custody answers a stale one.
    pub(crate) fn unrouted(self, editor: EditorId) {
        self.entered(editor, Entered::Stale);
    }

    /// A Carry on's answer, from the pump's own path: the box that shows `to` settles it as
    /// today's box did, which counts as an edit.
    pub(crate) fn answered(self, to: Target, sent: &str, submission: Submission) {
        self.rewrite(to, |draft| typing::settle(draft, sent, submission));
    }

    /// Words the pump's own path gives back, into `to`'s box while it is empty.
    pub(crate) fn restore(self, to: Target, words: Content) {
        self.rewrite(to, |draft| {
            if let Some(words) = typing::restore(draft, words) {
                words.as_str().clone_into(draft);
            }
        });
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

    fn rewrite(self, to: Target, change: impl FnOnce(&mut String)) {
        let shown = self.mounted.with(|all| {
            (all.iter().filter(|m| !m.left))
                .map(|m| m.editor)
                .find(|e| e.phase.get_untracked() == Phase::Writes && e.shows(to))
        });
        if let Some(editor) = shown {
            let mut draft = editor.draft.get_untracked();
            change(&mut draft);
            editor.edited(&draft);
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
                stored(None),
                stored(None),
                stored(None),
                stored(None),
            )
        });
        let (draft, phase, id, at, entered, post) = make;
        Self {
            draft,
            phase,
            id,
            at,
            entered,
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
        let at = self
            .at
            .get()
            .filter(|_| self.phase.get_untracked() == Phase::Writes);
        if let Some(at) = at {
            self.post(input(at, self.draft.get_untracked()));
        }
        at.is_some()
    }

    fn shows(self, to: Target) -> bool {
        matches!(
            (self.entered.get().map(|(slot, _)| slot), to),
            (Some(SlotKey::Kumo), Target::Kumo) | (Some(SlotKey::New(_)), Target::New)
        ) || matches!(self.entered.get(), Some((SlotKey::Task(t), _)) if to == Target::Task(t))
    }

    /// The pump's projection for a shown box: it enters `slot` unless it already writes there. A
    /// hidden host never enters, and hiding one changes nothing (B2).
    pub(crate) fn follow(self, slot: Option<(SlotKey, Pane)>) {
        if self.entered.get() == slot && self.phase.get_untracked() != Phase::Gone {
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
        self.draft.set(String::new());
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
        // shortcut: a field that leaves typed on between a press and its clear parks the sent
        // words with the rest; take them off in the slot if that bites.
        let Some(Some(id)) = self.id.try_with(Option::take) else {
            return;
        };
        let at = self.at.get();
        let words = untracked(|| self.draft.try_get()).unwrap_or_default();
        match at {
            Some(at) if self.phase.get_untracked() != Phase::Gone => {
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

    /// The field that shows the box is torn down: it leaves while its state still lives, then
    /// lets that state go.
    pub(crate) fn unmount(self) {
        self.leave();
        self.owner.dispose();
    }

    fn leave_as(self, id: EditorId, source: Source, words: Content) {
        self.editors.forget(id);
        self.post(BoxInput::Leave { source, words });
    }

    /// Another host's box arrived on this slot: this one leaves and stays read-only until its
    /// host is activated again.
    fn hand_over(self) {
        self.leave();
    }

    /// Custody's write for this field. A conditional one lands only while the field is still at
    /// its source; a clear also takes just the sent words off a field typed on since (B8).
    fn apply(self, write: &Write, sent: Option<&str>) {
        let Some(at) = self.at.get() else {
            return;
        };
        let fresh = Source {
            editor: write.editor,
            basis: write.generation,
            edits: 0,
        };
        let answer = match (write.if_at, sent) {
            (Some(cond), Some(sent)) if cond != at => {
                // shortcut: a rewrite that begins with the sent words loses them (sent "a", the
                // field retyped as "apple" keeps "pple"); track the edit's span if that bites.
                match self
                    .draft
                    .with_untracked(|d| d.strip_prefix(sent).map(str::to_owned))
                {
                    Some(rest) => {
                        let rest = rest.trim_start().to_owned();
                        let edits = u32::from(!rest.is_empty());
                        self.draft.set(rest);
                        Answer::Applied(Source { edits, ..fresh })
                    }
                    None => Answer::Declined(at),
                }
            }
            (Some(cond), None) if cond != at => Answer::Declined(at),
            _ => {
                self.draft.set(write.words.as_str().to_owned());
                Answer::Applied(fresh)
            }
        };
        if let Answer::Applied(source) = answer {
            self.at.replace(Some(source));
            self.phase.set(Phase::Writes);
        }
        self.post(BoxInput::Answered {
            id: write.id,
            answer,
        });
    }

    /// The field's words changed; false when it can't be typed in or nothing changed.
    pub(crate) fn edited(self, text: &str) -> bool {
        if self.phase.get_untracked() != Phase::Writes || self.draft.with_untracked(|d| d == text) {
            return false;
        }
        self.at.with(|at| {
            if let Some(at) = at {
                at.edits += 1;
            }
        });
        self.draft.set(text.to_owned());
        true
    }

    /// Enter or Send, with words.
    pub(crate) fn press(self) {
        if self.draft.with_untracked(|d| d.trim().is_empty()) {
            return;
        }
        if self.post_at(|source, words| BoxInput::Press { source, words }) {
            self.editors.pressed.replace(self.id.get());
        }
    }

    pub(crate) fn not_now(self) {
        self.post_at(|source, _| BoxInput::NotNow { source });
    }

    /// Send and stop it.
    pub(crate) fn confirm(self) {
        self.post_at(|source, words| BoxInput::Confirm { source, words });
    }

    /// Restore: the slot's unsent item goes first in the field.
    pub(crate) fn restore(self) {
        self.post_at(|source, field| BoxInput::Restore { source, field });
    }
}

#[cfg(test)]
#[path = "box_editor_tests.rs"]
mod tests;
