//! The box's editor against custody itself, which stands in for the pump: when a box writes, what
//! it posts, and how it answers each write.

use std::cell::RefCell;
use std::rc::Rc;

use kumochi_protocol::message::{ConnectionKind, ModelSlug, ScreenRecipient, ThreadId};
use kumochi_shell_core::custody::{
    Answer, Custody, Facts, Field, Heard, Host, Kind, Pressed, Reader, Shown, SlotKey, Told, Why,
};
use kumochi_shell_core::presence::typing::Admission;
use nsh_core::element::{Runtime, cleanup, create_root};

use super::*;

const PAIR: u64 = 1;
const CLOUD: Reader = Reader::Unknown { local: false };

/// What a press reads; `admission` says whether the pair takes turns now.
fn facts(admission: Admission) -> Facts<'static> {
    Facts {
        pair: Some(PAIR),
        admission,
        main: Some(ThreadId(1)),
        turn: 1,
        working: None,
        needs_you: &[],
        to: CLOUD,
    }
}

/// Custody where the pump would be: it takes what the boxes post and tells them its answers.
struct Desk {
    custody: Custody,
    posted: Rc<RefCell<Vec<BoxInput>>>,
    editors: Editors,
    host: Host,
    /// Presses and resumes, in the order the boxes posted them.
    pressed: Vec<BoxInput>,
}

impl Desk {
    fn new() -> Self {
        Self {
            custody: Custody::default(),
            posted: Rc::default(),
            editors: Editors::new(),
            host: Host(0),
            pressed: Vec::new(),
        }
    }

    /// A box that posts to this desk.
    fn mount(&self) -> BoxEditor {
        let editor = BoxEditor::new(self.editors);
        let posted = Rc::clone(&self.posted);
        editor.connect(move |input| {
            if let compose::Input::Box(input) = input {
                posted.borrow_mut().push(input);
            }
        });
        editor
    }

    /// `editor`'s host shows Kumo's slot.
    fn show(&mut self, editor: BoxEditor, host: u64) {
        self.host = Host(host);
        editor.follow(Some((SlotKey::Kumo, self.custody.pane())));
        self.settle();
    }

    /// Decides everything the boxes posted, as the pump does, until they post nothing more.
    fn settle(&mut self) {
        loop {
            let posted = std::mem::take(&mut *self.posted.borrow_mut());
            if posted.is_empty() {
                return;
            }
            for input in posted {
                match input {
                    BoxInput::Enter { editor, slot, pane } => {
                        let entered = self
                            .custody
                            .enter(editor, self.host, Field::Box, slot, pane);
                        assert_eq!(
                            self.editors.told(BoxTold::Entered { editor, entered }),
                            None
                        );
                    }
                    BoxInput::Leave { source, words } => {
                        let write = self.custody.leave(source, words);
                        self.write(write);
                    }
                    BoxInput::Answered { id, answer } => {
                        let write = self.custody.answered(id, answer);
                        self.write(write);
                    }
                    BoxInput::Emptied { source } => self.custody.emptied(source),
                    BoxInput::Late { source, words } => {
                        let write = self.custody.late(source, words);
                        self.write(write);
                    }
                    pressed => self.pressed.push(pressed),
                }
            }
        }
    }

    fn write(&self, write: Option<Write>) {
        if let Some(write) = write {
            assert_eq!(self.editors.told(BoxTold::Write(write)), None);
        }
    }

    /// The one press since the last look, decided for `to`: the words that went, or none under the
    /// line.
    fn decide_for(&mut self, to: &Reader) -> Option<String> {
        self.settle();
        let facts = Facts {
            to: to.clone(),
            ..facts(Admission::Proceed)
        };
        let (pressed, words, editor) = match self.pressed.as_slice() {
            [BoxInput::Press { source, words }] => (
                self.custody.press(*source, Kind::Plain, &facts),
                words.clone(),
                source.editor,
            ),
            [
                BoxInput::PressAgain {
                    source,
                    words,
                    line,
                },
            ] => (
                (self.custody).press_under(*source, Some(*line), Kind::Plain, &facts),
                words.clone(),
                source.editor,
            ),
            other => panic!("one press: {other:?}"),
        };
        self.pressed.clear();
        match pressed {
            Pressed::Reminded(line) => {
                let model = "Luna".to_owned();
                let told = BoxTold::Remind {
                    editor,
                    line,
                    model,
                };
                assert_eq!(self.editors.told(told), None);
                None
            }
            Pressed::Send(permit) => {
                drop(self.custody.sent(permit, 1, words.as_str().into()));
                Some(words)
            }
            other => panic!("{other:?}"),
        }
    }

    /// The last press, decided with `admission`.
    fn decide(&mut self, admission: Admission) -> Pressed {
        let Some(BoxInput::Press { source, .. }) = self.pressed.pop() else {
            panic!("a box pressed");
        };
        self.custody.press(source, Kind::Plain, &facts(admission))
    }
}

/// A box is read-only from the moment it enters until custody's takeover lands. Mutation: let a
/// waiting box take edits.
#[test]
fn a_box_writes_only_once_its_takeover_lands() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let mut desk = Desk::new();
    let field = desk.mount();
    field.follow(Some((SlotKey::Kumo, desk.custody.pane())));
    assert_eq!(field.phase.get_untracked(), Phase::Waiting);
    assert!(!field.edited("early"), "read-only before the takeover");
    desk.settle();
    assert_eq!(field.phase.get_untracked(), Phase::Writes);
    assert!(field.edited("hello"));
    assert_eq!(field.draft.get_untracked(), "hello");
}

/// The window taking Kumo's slot from the dock moves the dock's words over once: the window
/// shows them, the dock types nowhere, and moving back brings them back without doubling.
/// Mutation: keep the dock writing after its handover.
#[test]
fn a_handover_between_hosts_moves_the_words_once() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let mut desk = Desk::new();
    let panel = desk.mount();
    desk.show(panel, 0);
    assert!(panel.edited("hello"));
    let window = desk.mount();
    desk.show(window, 1);
    assert_eq!(window.draft.get_untracked(), "hello");
    assert_eq!(window.phase.get_untracked(), Phase::Writes);
    assert_eq!(panel.phase.get_untracked(), Phase::Gone);
    assert!(!panel.edited("late"), "the dock types nowhere now");
    assert!(window.edited("hello again"));
    desk.show(panel, 0);
    assert_eq!(panel.draft.get_untracked(), "hello again");
    assert_eq!(window.phase.get_untracked(), Phase::Gone);
    assert_eq!(desk.editors.shown_for_tests(), "hello again");
}

/// A sent press's clear lands as B8 says: on a field untouched since the press it empties it; on
/// one typed on after the sent words it keeps only what was typed, as one edit; on one changed
/// otherwise it changes nothing. Each answers once, with where the field stands. Mutation: apply a
/// conditional clear whatever the field, or count what it keeps as no edit.
#[test]
fn a_clear_takes_only_the_sent_words_off_the_field() {
    for (typed, left, edits) in [
        (None, "", Some(0)),
        (Some("hello there"), "there", Some(1)),
        (Some("hello  "), "", Some(0)),
        (Some("bye"), "bye", None),
    ] {
        let runtime = Runtime::default();
        let _entered = runtime.enter();
        let mut desk = Desk::new();
        let field = desk.mount();
        desk.show(field, 0);
        assert!(field.edited("hello"));
        field.press();
        desk.settle();
        let Pressed::Send(permit) = desk.decide(Admission::Proceed) else {
            panic!("the press sends");
        };
        if let Some(typed) = typed {
            assert!(field.edited(typed));
        }
        let clear = desk.custody.sent(permit, 1, "hello".into()).clear;
        let write = clear.expect("the field is cleared");
        let told = BoxTold::Clear {
            write,
            sent: "hello".into(),
        };
        assert_eq!(desk.editors.told(told), None);
        assert_eq!(field.draft.get_untracked(), left, "{typed:?}");
        let answered: Vec<_> = (desk.posted.borrow().iter())
            .map(|input| match input {
                BoxInput::Answered {
                    answer: Answer::Applied(at),
                    ..
                } => Some(at.edits),
                BoxInput::Answered {
                    answer: Answer::Declined(_),
                    ..
                } => None,
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(answered, [edits], "{typed:?}: one answer");
        desk.settle();
    }
}

/// A draft erased and retyped before the sent clear lands is kept whole, whether or not it still
/// begins with the sent words: the clear takes off sent words, not the new draft. A refusal's
/// refill then declines, and the sent words wait as the slot's unsent item. Mutation: strip the
/// sent prefix whatever the field did before it.
#[test]
fn a_clear_keeps_a_draft_retyped_after_an_erase() {
    for retyped in ["apple", "a"] {
        let runtime = Runtime::default();
        let _entered = runtime.enter();
        let mut desk = Desk::new();
        let field = desk.mount();
        desk.show(field, 0);
        assert!(field.edited("a"));
        field.press();
        desk.settle();
        let Pressed::Send(permit) = desk.decide(Admission::Proceed) else {
            panic!("the press sends");
        };
        assert!(field.edited(""));
        assert!(field.edited(retyped));
        let clear = desk
            .custody
            .sent(permit, 1, "a".into())
            .clear
            .expect("the field is cleared");
        let basis = clear.generation;
        let told = BoxTold::Clear {
            write: clear,
            sent: "a".into(),
        };
        assert_eq!(desk.editors.told(told), None);
        assert_eq!(field.draft.get_untracked(), retyped, "{retyped}");
        {
            let posted = desk.posted.borrow();
            let answers: Vec<_> = (posted.iter())
                .filter(|input| !matches!(input, BoxInput::Emptied { .. }))
                .collect();
            assert_eq!(answers.len(), 1, "{retyped}: one answer");
            let BoxInput::Answered {
                answer: Answer::Applied(at),
                ..
            } = answers[0]
            else {
                panic!("{retyped}: applied: {posted:?}");
            };
            assert_eq!((at.basis, at.edits), (basis, 1), "{retyped}");
        }
        assert!(desk.pressed.is_empty(), "{retyped}: no automatic press");
        desk.settle();
        let home = desk.custody.heard(Heard::Refused {
            pair: PAIR,
            turn: 1,
            target: Some(ThreadId(1)),
        });
        let [
            Told::Home {
                write: Some(write), ..
            },
        ] = home.as_slice()
        else {
            panic!("{retyped}: the words come home through the field: {home:?}");
        };
        assert_eq!(desk.editors.told(BoxTold::Write(write.clone())), None);
        assert_eq!(field.draft.get_untracked(), retyped, "{retyped}");
        desk.settle();
        assert_eq!(desk.custody.held(SlotKey::Kumo), Some(Why::NotSent));
    }
}

/// An erase before the press is no proof the draft after it was retyped: the clear still takes
/// only the sent words off an append. Mutation: read any earlier erase as a rewrite.
#[test]
fn an_erase_before_the_press_leaves_an_appended_draft_to_the_clear() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let mut desk = Desk::new();
    let field = desk.mount();
    desk.show(field, 0);
    assert!(field.edited("a"));
    assert!(field.edited(""));
    assert!(field.edited("a"));
    field.press();
    desk.settle();
    let Pressed::Send(permit) = desk.decide(Admission::Proceed) else {
        panic!("the press sends");
    };
    assert!(field.edited("apple"));
    let clear = desk
        .custody
        .sent(permit, 1, "a".into())
        .clear
        .expect("the field is cleared");
    let told = BoxTold::Clear {
        write: clear,
        sent: "a".into(),
    };
    assert_eq!(desk.editors.told(told), None);
    assert_eq!(field.draft.get_untracked(), "pple");
}

/// A ticket resumes the box that pressed and no other: a box that mounted since posts nothing.
/// Mutation: resume whichever box writes.
#[test]
fn a_resume_goes_only_to_the_box_that_pressed() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let mut desk = Desk::new();
    let field = desk.mount();
    desk.show(field, 0);
    assert!(field.edited("hello"));
    field.press();
    desk.settle();
    assert_eq!(desk.decide(Admission::Wait), Pressed::Waiting);
    let other = desk.mount();
    desk.host = Host(1);
    let new = desk.custody.new_draft();
    let _ = desk.custody.intent(Shown::Detail(new));
    other.follow(Some((new, desk.custody.pane())));
    desk.settle();
    assert!(other.edited("other words"));
    let [Told::Resume(ticket)] =
        <[Told; 1]>::try_from(desk.custody.heard(Heard::Ready { pair: PAIR })).expect("one resume")
    else {
        panic!("the pair opened");
    };
    assert_eq!(desk.editors.told(BoxTold::Resume(ticket)), None);
    desk.settle();
    let [BoxInput::Resume { source, words, .. }] = desk.pressed.as_slice() else {
        panic!("the pressing box resumes");
    };
    assert_eq!((source.edits, words.as_str()), (1, "hello"));
}

/// A box that left takes no late edit itself: its field's late words go to the draft it left,
/// whose next box writes them. Mutation: let a box that left take edits, or drop its late edit.
#[test]
fn a_box_that_left_takes_no_late_edit() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let mut desk = Desk::new();
    let field = desk.mount();
    desk.show(field, 0);
    assert!(field.edited("draft"));
    field.leave();
    desk.settle();
    assert!(!field.edited("late"));
    assert_eq!(field.draft.get_untracked(), "draft");
    let again = desk.mount();
    desk.show(again, 0);
    assert_eq!(again.draft.get_untracked(), "late");
}

/// A key typed after a pane change's leave and before the field goes read-only reaches the draft
/// it left, here the same box's once its takeover lands. Mutation: drop the late edit, or keep
/// the takeover's words over it.
#[test]
fn a_keystroke_after_a_pane_changes_leave_reaches_its_draft() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let mut desk = Desk::new();
    let field = desk.mount();
    desk.show(field, 0);
    assert!(field.edited("draft"));
    let _ = desk.custody.intent(Shown::Overview);
    let _ = desk.custody.intent(Shown::Chat);
    field.follow(Some((SlotKey::Kumo, desk.custody.pane())));
    assert_eq!(field.phase.get_untracked(), Phase::Waiting);
    assert!(
        !field.edited("draft, late"),
        "the box takes no late edit itself"
    );
    desk.settle();
    assert_eq!(field.phase.get_untracked(), Phase::Writes);
    assert_eq!(field.draft.get_untracked(), "draft, late");
    assert!(field.edited("draft, late, on"));
    let again = desk.mount();
    desk.show(again, 1);
    assert_eq!(again.draft.get_untracked(), "draft, late, on");
}

/// The dock's key typed after its hand-over reaches the window that took its words, while the
/// window is untouched since; once the window types, the late words go nowhere. Mutation: write
/// the late words unconditionally, or drop them.
#[test]
fn a_late_keystroke_after_a_handover_reaches_only_an_untouched_taker() {
    for typed in [None, Some("hello again")] {
        let runtime = Runtime::default();
        let _entered = runtime.enter();
        let mut desk = Desk::new();
        let panel = desk.mount();
        desk.show(panel, 0);
        assert!(panel.edited("hello"));
        let window = desk.mount();
        desk.show(window, 1);
        assert_eq!(window.draft.get_untracked(), "hello");
        if let Some(typed) = typed {
            assert!(window.edited(typed));
        }
        assert!(!panel.edited("hello, late"));
        desk.settle();
        let shown = typed.unwrap_or("hello, late");
        assert_eq!(window.draft.get_untracked(), shown, "{typed:?}");
        assert_eq!(panel.draft.get_untracked(), "hello", "{typed:?}");
        assert_eq!(panel.phase.get_untracked(), Phase::Gone);
        assert_eq!(desk.pressed.len(), 0, "late words press nothing");
        desk.show(panel, 0);
        assert_eq!(panel.draft.get_untracked(), shown, "{typed:?}");
    }
}

/// A box's field takes keys only while they reach a draft: while it writes, and after a leave while
/// it still shows the words it left with. Once it enters again its field is emptied, so a key there
/// would replace the draft it left: never entered, a pane change into the same slot, the dock
/// entering again after a hand-over, and a stale entry all stay read-only until the takeover.
/// Mutations: let a box that left hear while it waits, or once it is stale.
#[test]
fn a_box_hears_keys_only_while_they_reach_a_draft() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let mut desk = Desk::new();
    let panel = desk.mount();
    assert!(!panel.hears(), "never entered");
    desk.show(panel, 0);
    assert!(panel.hears());
    assert!(panel.edited("draft"));
    let stale = desk.custody.pane();

    let _ = desk.custody.intent(Shown::Overview);
    let _ = desk.custody.intent(Shown::Chat);
    panel.follow(Some((SlotKey::Kumo, desk.custody.pane())));
    assert_eq!(panel.phase.get_untracked(), Phase::Waiting);
    assert!(!panel.hears(), "a pane change into the same slot");
    desk.settle();
    assert_eq!(panel.draft.get_untracked(), "draft");
    assert!(panel.hears());

    let window = desk.mount();
    desk.show(window, 1);
    assert!(
        panel.hears(),
        "handed over, it still shows the words it left with"
    );
    desk.host = Host(0);
    panel.follow(Some((SlotKey::Kumo, desk.custody.pane())));
    assert!(!panel.hears(), "the dock entering again");
    desk.settle();
    assert_eq!(panel.draft.get_untracked(), "draft");

    panel.follow(Some((SlotKey::Kumo, stale)));
    desk.settle();
    assert_eq!(panel.phase.get_untracked(), Phase::Gone);
    assert!(!panel.hears(), "a stale entry");
    desk.show(window, 1);
    assert_eq!(window.draft.get_untracked(), "draft");
}

/// A box gone before custody says its source leaves once it does, so it holds no slot: the next
/// box takes the slot outright. Mutation: let a box that left before its takeover apply it.
#[test]
fn a_box_gone_before_its_takeover_leaves_the_slot_to_the_next() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let mut desk = Desk::new();
    let field = desk.mount();
    field.follow(Some((SlotKey::Kumo, desk.custody.pane())));
    field.leave();
    desk.settle();
    let again = desk.mount();
    desk.show(again, 0);
    assert_eq!(again.phase.get_untracked(), Phase::Writes);
    assert!(again.edited("words"));
}

/// A box gone before custody defers it takes nothing from the box that writes: that one keeps
/// its words and writes on, and hands them over only to a box that stays. Mutation: hand over
/// to a box that left.
#[test]
fn a_box_gone_before_its_deferral_takes_nothing_from_the_writer() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let mut desk = Desk::new();
    let panel = desk.mount();
    desk.show(panel, 0);
    assert!(panel.edited("words"));
    let window = desk.mount();
    desk.host = Host(1);
    window.follow(Some((SlotKey::Kumo, desk.custody.pane())));
    window.leave();
    desk.settle();
    assert_eq!(panel.phase.get_untracked(), Phase::Writes);
    assert!(panel.edited("more words"));
    let again = desk.mount();
    desk.show(again, 1);
    assert_eq!(again.draft.get_untracked(), "more words");
    assert_eq!(panel.phase.get_untracked(), Phase::Gone);
}

/// A box that enters under a pane custody has moved past is told it is stale: it is read-only,
/// and the next projection enters it afresh. Mutation: leave a stale box waiting.
#[test]
fn a_stale_entry_leaves_the_box_read_only_until_the_next_projection() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let mut desk = Desk::new();
    let field = desk.mount();
    let old = desk.custody.pane();
    let _ = desk.custody.intent(Shown::Overview);
    let _ = desk.custody.intent(Shown::Chat);
    field.follow(Some((SlotKey::Kumo, old)));
    desk.settle();
    assert_eq!(field.phase.get_untracked(), Phase::Gone);
    assert!(!field.edited("early"));
    desk.show(field, 0);
    assert_eq!(field.phase.get_untracked(), Phase::Writes);
    assert!(field.edited("words"));
}

/// A box made under its host's content and torn down with it still leaves with its words, so
/// the next box on the slot writes them. Mutation: make the editor's state under the content.
#[test]
fn a_box_torn_down_with_its_content_leaves_its_words_to_the_next() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let mut desk = Desk::new();
    let (content, field) = create_root(|| {
        let field = desk.mount();
        cleanup(move || field.unmount());
        field
    });
    desk.show(field, 0);
    assert!(field.edited("draft"));
    content.dispose();
    desk.settle();
    let again = desk.mount();
    desk.show(again, 0);
    assert_eq!(again.phase.get_untracked(), Phase::Writes);
    assert_eq!(again.draft.get_untracked(), "draft");
}

/// An entry no route could carry is answered as stale: the box is read-only, and the next
/// projection of the same slot enters it again. Mutation: leave an unrouted entry unanswered.
#[test]
fn an_unrouted_entry_is_answered_and_the_box_enters_again() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let mut desk = Desk::new();
    let field = desk.mount();
    let slot = Some((SlotKey::Kumo, desk.custody.pane()));
    field.follow(slot);
    let Some(BoxInput::Enter { editor, .. }) = desk.posted.borrow_mut().pop() else {
        panic!("the box entered");
    };
    desk.editors.unrouted(editor);
    assert_eq!(field.phase.get_untracked(), Phase::Gone);
    assert!(!field.edited("early"));
    field.follow(slot);
    desk.settle();
    assert_eq!(field.phase.get_untracked(), Phase::Writes);
    assert!(field.edited("words"));
}

/// Words a refusal brings home refill only a field untouched since its clear: one typed on since
/// declines, keeps what was typed, and the words become the slot's unsent item. Mutation: apply a
/// conditional write to a field that moved on.
#[test]
fn a_refill_declines_a_field_typed_on_since_its_clear() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let mut desk = Desk::new();
    let field = desk.mount();
    desk.show(field, 0);
    assert!(field.edited("hello"));
    field.press();
    desk.settle();
    let Pressed::Send(permit) = desk.decide(Admission::Proceed) else {
        panic!("the press sends");
    };
    let clear = desk.custody.sent(permit, 1, "hello".into()).clear;
    let told = BoxTold::Clear {
        write: clear.expect("the field is cleared"),
        sent: "hello".into(),
    };
    assert_eq!(desk.editors.told(told), None);
    desk.settle();
    assert!(field.edited("new words"));
    let refused = Heard::Refused {
        pair: PAIR,
        turn: 1,
        target: Some(ThreadId(1)),
    };
    let home = desk.custody.heard(refused);
    let [
        Told::Home {
            write: Some(write), ..
        },
    ] = home.as_slice()
    else {
        panic!("the words come home through the field: {home:?}");
    };
    assert_eq!(desk.editors.told(BoxTold::Write(write.clone())), None);
    assert_eq!(field.draft.get_untracked(), "new words");
    desk.settle();
    assert_eq!(desk.custody.held(SlotKey::Kumo), Some(Why::NotSent));
}

/// Only a write that sets the draft stamps it for the field: a clear that takes the sent words off
/// does; edits, a clear that keeps a retyped draft and a declined refill don't. Mutation: stamp
/// every applied answer, or every answer.
#[test]
fn only_a_write_that_sets_the_draft_stamps_the_field() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let stamp = |field: BoxEditor| field.value()().stamp;
    let sent = |desk: &mut Desk, field: BoxEditor, words: &str| {
        assert!(field.edited(words));
        field.press();
        desk.settle();
        let Pressed::Send(permit) = desk.decide(Admission::Proceed) else {
            panic!("the press sends");
        };
        permit
    };

    let mut desk = Desk::new();
    let field = desk.mount();
    desk.show(field, 0);
    let took = stamp(field);
    let permit = sent(&mut desk, field, "a");
    assert!(field.edited(""));
    assert!(field.edited("apple"));
    assert_eq!(stamp(field), took, "edits");
    let clear = desk.custody.sent(permit, 1, "a".into()).clear;
    let told = BoxTold::Clear {
        write: clear.expect("the field is cleared"),
        sent: "a".into(),
    };
    assert_eq!(desk.editors.told(told), None);
    assert_eq!(field.draft.get_untracked(), "apple");
    assert_eq!(stamp(field), took, "a clear that keeps the retyped draft");
    desk.settle();
    let home = desk.custody.heard(Heard::Refused {
        pair: PAIR,
        turn: 1,
        target: Some(ThreadId(1)),
    });
    let [
        Told::Home {
            write: Some(write), ..
        },
    ] = home.as_slice()
    else {
        panic!("the words come home through the field: {home:?}");
    };
    assert_eq!(desk.editors.told(BoxTold::Write(write.clone())), None);
    assert_eq!(field.draft.get_untracked(), "apple");
    assert_eq!(stamp(field), took, "a declined refill");

    let mut desk = Desk::new();
    let field = desk.mount();
    desk.show(field, 0);
    let took = stamp(field);
    let permit = sent(&mut desk, field, "hello");
    let clear = desk.custody.sent(permit, 1, "hello".into()).clear;
    let told = BoxTold::Clear {
        write: clear.expect("the field is cleared"),
        sent: "hello".into(),
    };
    assert_eq!(desk.editors.told(told), None);
    assert_eq!(field.draft.get_untracked(), "");
    assert_eq!(stamp(field), took + 1, "a clear that empties the field");
}

/// A lost brain's spoken words fill a field only while it is empty: one that took parked words,
/// or was typed in, keeps its own and the spoken words stay the slot's item. Mutation: fill
/// whatever the field holds.
#[test]
fn spoken_words_fill_only_an_empty_field() {
    for (parked, typed, shown, held) in [
        (None, None, "spoken", None),
        (Some("mine"), None, "mine", Some(Why::NotSent)),
        (None, Some("typed"), "typed", Some(Why::NotSent)),
    ] {
        let runtime = Runtime::default();
        let _entered = runtime.enter();
        let mut desk = Desk::new();
        if let Some(parked) = parked {
            assert_eq!(
                desk.custody
                    .spoken_home(SlotKey::Kumo, parked.into(), &CLOUD),
                None
            );
        }
        let field = desk.mount();
        desk.show(field, 0);
        if let Some(typed) = typed {
            assert!(field.edited(typed));
        }
        let fill = (desk.custody)
            .spoken_home(SlotKey::Kumo, "spoken".into(), &CLOUD)
            .expect("a quiet writer's field is offered the words");
        assert_eq!(desk.editors.told(BoxTold::Fill(fill)), None);
        desk.settle();
        assert_eq!(field.draft.get_untracked(), shown, "{parked:?} {typed:?}");
        assert_eq!(
            desk.custody.held(SlotKey::Kumo),
            held,
            "{parked:?} {typed:?}"
        );
    }
}

/// The dock and the window hand the words back and forth: the dock writes "kumo a", the window
/// takes it and types "kumo abc", and the dock takes "kumo abc" back. Returns both boxes and the
/// stamp the dock's field showed before that last takeover.
fn handed_back(desk: &mut Desk) -> (BoxEditor, BoxEditor, u64) {
    let panel = desk.mount();
    desk.show(panel, 0);
    assert!(panel.edited("kumo a"));
    let window = desk.mount();
    desk.show(window, 1);
    assert!(window.edited("kumo abc"));
    let shown = panel.stamp();
    desk.show(panel, 0);
    assert_eq!(panel.draft.get_untracked(), "kumo abc");
    (panel, window, shown)
}

/// OSC-939 B2: a key reaches the dock's field before the takeover of the window's words shows
/// there, so its edit is made on the words the field showed before. The takeover's words stay the
/// draft, the edit counts for nothing and posts nothing, and the field is sent the draft again
/// under a new stamp. Mutation: take an edit whatever its stamp.
#[test]
fn a_key_typed_before_a_takeover_shows_keeps_the_takeovers_words() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let mut desk = Desk::new();
    let (panel, _, shown) = handed_back(&mut desk);
    let took = panel.stamp();
    assert!(!panel.edited_at("kumo ad", shown));
    assert_eq!(panel.draft.get_untracked(), "kumo abc");
    assert_eq!(panel.stamp(), took + 1, "the draft is sent again");
    assert!(desk.posted.borrow().is_empty(), "nothing goes to custody");
    assert!(panel.edited_at("kumo abcd", took + 1));
    assert_eq!(panel.draft.get_untracked(), "kumo abcd");
}

/// An edit made on older words is sent the draft again even when its text equals the draft, so
/// the field ends on the newest stamp. Mutation: check the text before the stamp.
#[test]
fn an_old_stamp_edit_equal_to_the_draft_is_sent_again() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let mut desk = Desk::new();
    let (panel, _, shown) = handed_back(&mut desk);
    let took = panel.stamp();
    assert!(!panel.edited_at("kumo abc", shown));
    assert_eq!(panel.stamp(), took + 1);
}

/// The same holds for a late write and for a clear: a key the field took before either showed
/// leaves the write's words as the draft. Mutation: take an edit whatever its stamp.
#[test]
fn a_key_typed_before_a_late_write_or_a_clear_shows_keeps_its_words() {
    // A late write: the dock's late words reach the untouched window.
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let mut desk = Desk::new();
    let panel = desk.mount();
    desk.show(panel, 0);
    assert!(panel.edited("hello"));
    let window = desk.mount();
    desk.show(window, 1);
    let shown = window.stamp();
    assert!(!panel.edited("hello, late"));
    desk.settle();
    assert_eq!(window.draft.get_untracked(), "hello, late");
    assert!(!window.edited_at("hellox", shown));
    assert_eq!(window.draft.get_untracked(), "hello, late", "a late write");
    drop(runtime);

    // A clear that keeps what was typed after the sent words.
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let mut desk = Desk::new();
    let field = desk.mount();
    desk.show(field, 0);
    assert!(field.edited("hello"));
    field.press();
    desk.settle();
    let Pressed::Send(permit) = desk.decide(Admission::Proceed) else {
        panic!("the press sends");
    };
    assert!(field.edited("hello there"));
    let shown = field.stamp();
    let clear = desk.custody.sent(permit, 1, "hello".into()).clear;
    let told = BoxTold::Clear {
        write: clear.expect("the field is cleared"),
        sent: "hello".into(),
    };
    assert_eq!(desk.editors.told(told), None);
    assert_eq!(field.draft.get_untracked(), "there");
    assert!(!field.edited_at("hello there!", shown));
    assert_eq!(field.draft.get_untracked(), "there", "a clear");
}

/// M1: a pane change empties the field under a new stamp, and a key already on its way carries
/// the stamp the field showed as the box left. It is late words for the draft it left, as on a
/// field that never re-entered, and the field is sent its emptying again. Mutation: drop an old-
/// stamp edit in a box that doesn't write.
#[test]
fn a_key_made_on_the_words_a_box_left_with_is_late_words() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let mut desk = Desk::new();
    let field = desk.mount();
    desk.show(field, 0);
    assert!(field.edited("draft"));
    let shown = field.stamp();
    let _ = desk.custody.intent(Shown::Overview);
    let _ = desk.custody.intent(Shown::Chat);
    field.follow(Some((SlotKey::Kumo, desk.custody.pane())));
    let emptied = field.stamp();
    assert!(!field.edited_at("draft, late", shown));
    assert_eq!(field.stamp(), emptied + 1, "the emptying is sent again");
    desk.settle();
    assert_eq!(field.phase.get_untracked(), Phase::Writes);
    assert_eq!(field.draft.get_untracked(), "draft, late");
}

/// M2: the dock takes the window's words back, a key reaches its field before they show, and
/// the dock hands over again before that edit arrives. The edit is sent the draft again, so the
/// field shows the words it left with and the next key is late words on them, reaching the
/// untouched window. Mutation: send nothing again for a box that left.
#[test]
fn a_box_that_left_is_sent_its_words_again_over_an_old_edit() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let mut desk = Desk::new();
    let (panel, window, shown) = handed_back(&mut desk);
    desk.show(window, 1);
    assert_eq!(window.draft.get_untracked(), "kumo abc");
    let left = panel.stamp();
    for text in ["kumo ad", "kumo ade"] {
        assert!(!panel.edited_at(text, shown));
        desk.settle();
    }
    assert_eq!(
        panel.stamp(),
        left + 2,
        "each old edit sends the words again"
    );
    assert_eq!(
        window.draft.get_untracked(),
        "kumo abc",
        "nothing reached the window"
    );
    assert!(!panel.edited_at("kumo abcx", panel.stamp()));
    desk.settle();
    assert_eq!(window.draft.get_untracked(), "kumo abcx");
}

/// A box made for a new field starts at stamp 1, so its first value always carries a stamp the
/// new field takes before any key (M4). Mutation: start at 0, the stamp of a plain value.
#[test]
fn a_box_starts_on_a_stamp() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let desk = Desk::new();
    let field = desk.mount();
    assert_eq!(field.value()().stamp, 1);
}

/// A field with words that were for the model on this computer, sent to Luna once: the line shows.
fn under_the_line(desk: &mut Desk) -> (BoxEditor, Reader) {
    let luna = Reader::Cloud(ScreenRecipient {
        connection: ConnectionKind::ChatGpt,
        slug: ModelSlug::new("luna").expect("a slug"),
    });
    let home = (desk.custody).spoken_home(SlotKey::Kumo, "mine".into(), &Reader::Local);
    assert_eq!(home, None, "parked");
    let field = desk.mount();
    desk.show(field, 0);
    assert_eq!(field.draft.get_untracked(), "mine");
    assert_eq!(field.reminded(), None);
    field.press();
    assert_eq!(desk.decide_for(&luna), None, "nothing goes");
    assert_eq!(field.draft.get_untracked(), "mine", "the words stay");
    (field, luna)
}

const LINE: &str =
    "You wrote this for the model on this computer. Press Send again to send it to Luna.";

/// The press under the line sends, an edit made since included. Mutation: post it as a first press,
/// or take the line down on an edit.
#[test]
fn a_press_under_the_line_sends_local_words_on() {
    for edit in [None, Some("mine, changed")] {
        let runtime = Runtime::default();
        let _entered = runtime.enter();
        let mut desk = Desk::new();
        let (field, luna) = under_the_line(&mut desk);
        if let Some(edit) = edit {
            assert!(field.edited(edit));
        }
        assert_eq!(field.reminded().as_deref(), Some(LINE), "{edit:?}");
        field.read_for_tests();
        field.press();
        assert_eq!(
            desk.decide_for(&luna).as_deref(),
            Some(edit.unwrap_or("mine"))
        );
        assert_eq!(field.reminded(), None);
    }
}

/// Enter held down repeats its press, and none of the repeats answers the line. Mutation: answer it
/// with any press, or count from the line alone.
#[test]
fn a_held_enter_never_answers_the_line() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let mut desk = Desk::new();
    let (field, _) = under_the_line(&mut desk);
    field.press();
    let ago = |field: BoxEditor, by| {
        let at = Instant::now().checked_sub(by).expect("a running clock");
        field.reminded_at.replace(Some(at));
    };
    ago(field, HELD_ENTER.mul_f32(0.9));
    field.press();
    let at = field.reminded_at.get().expect("noted");
    assert!(
        at.elapsed() < HELD_ENTER / 2,
        "each repeat starts the wait again"
    );
    desk.settle();
    assert!(desk.pressed.is_empty(), "{:?}", desk.pressed);
    assert_eq!(field.reminded().as_deref(), Some(LINE));
    ago(field, HELD_ENTER);
    field.press();
    desk.settle();
    assert!(matches!(
        desk.pressed.as_slice(),
        [BoxInput::PressAgain { .. }]
    ));
}

/// Emptying the field drops the line, and what is typed next is the person's own. Mutation: post no
/// `Emptied`, or keep the line.
#[test]
fn an_emptied_field_takes_the_line_down() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let mut desk = Desk::new();
    let (field, luna) = under_the_line(&mut desk);
    assert!(field.edited(""));
    assert_eq!(field.reminded(), None);
    assert!(field.edited("new"));
    field.press();
    assert_eq!(desk.decide_for(&luna).as_deref(), Some("new"));
}

/// The line stands for words the field shows now: other words from custody take it down.
#[test]
fn a_write_takes_the_line_down() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let mut desk = Desk::new();
    let (field, _) = under_the_line(&mut desk);
    let window = desk.mount();
    desk.show(window, 1);
    assert_eq!(window.draft.get_untracked(), "mine");
    assert_eq!((field.reminded(), window.reminded()), (None, None));
}
