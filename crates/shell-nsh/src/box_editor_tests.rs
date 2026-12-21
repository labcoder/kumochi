//! The box's editor against custody itself, which stands in for the pump: when a box writes, what
//! it posts, and how it answers each write.

use std::cell::RefCell;
use std::rc::Rc;

use kumochi_protocol::message::ThreadId;
use kumochi_shell_core::custody::{
    Answer, Custody, Facts, Field, Heard, Host, Kind, Pressed, Shown, SlotKey, Told, Why,
};
use kumochi_shell_core::presence::typing::Admission;
use nsh_core::element::{Runtime, cleanup, create_root};

use super::*;

const PAIR: u64 = 1;

/// What a press reads; `admission` says whether the pair takes turns now.
fn facts(admission: Admission) -> Facts<'static> {
    Facts {
        pair: Some(PAIR),
        admission,
        main: Some(ThreadId(1)),
        turn: 1,
        working: None,
        needs_you: &[],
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

    /// The last press, decided with `admission`.
    fn decide(&mut self, admission: Admission) -> Pressed {
        let Some(BoxInput::Press { source, .. }) = self.pressed.pop() else {
            panic!("a box pressed");
        };
        self.custody.press(source, Kind::Plain, &facts(admission))
    }
}

/// A box writes nothing from the moment it enters until custody's takeover lands. Mutation: let a
/// waiting box count edits.
#[test]
fn a_box_writes_only_once_its_takeover_lands() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let mut desk = Desk::new();
    let field = desk.mount();
    field.follow(Some((SlotKey::Kumo, desk.custody.pane())));
    assert_eq!(field.phase.get_untracked(), Phase::Waiting);
    assert!(
        !field.edited("early"),
        "nothing for custody before the takeover"
    );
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
            assert_eq!(posted.len(), 1, "{retyped}: one answer");
            let BoxInput::Answered {
                answer: Answer::Applied(at),
                ..
            } = &posted[0]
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

/// A key typed after a pane change into the same slot, before the takeover lands, reaches the
/// draft: the field emptied as it entered again reports only the new keys, which follow the
/// takeover's words. Mutation: drop the key, or keep the takeover's words over it.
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
        !field.edited(", late"),
        "nothing for custody before the takeover"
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

/// Keys a box's field hears before its takeover lands come after the takeover's words, as if typed
/// once it landed: a window box never entered and then taking the dock's words, the dock taking
/// them back, a pane change into the same slot, and a box entering again after a stale entry. The
/// left draft is never replaced. Mutations: drop the keys a box hears before it writes; let them
/// replace the takeover's words; empty a field that never wrote when it enters.
#[test]
fn keys_before_a_takeover_lands_follow_its_words() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let mut desk = Desk::new();
    let panel = desk.mount();
    desk.show(panel, 0);
    assert!(panel.edited("kumo "));

    let window = desk.mount();
    assert!(!window.edited("a"), "never entered");
    desk.host = Host(1);
    window.follow(Some((SlotKey::Kumo, desk.custody.pane())));
    assert!(!window.edited("abc"), "nothing for custody yet");
    desk.settle();
    assert_eq!(window.phase.get_untracked(), Phase::Writes);
    assert_eq!(window.draft.get_untracked(), "kumo abc");

    desk.host = Host(0);
    panel.follow(Some((SlotKey::Kumo, desk.custody.pane())));
    assert!(!panel.edited("def"));
    desk.settle();
    assert_eq!(panel.draft.get_untracked(), "kumo abcdef");

    let stale = desk.custody.pane();
    let _ = desk.custody.intent(Shown::Overview);
    let _ = desk.custody.intent(Shown::Chat);
    panel.follow(Some((SlotKey::Kumo, desk.custody.pane())));
    assert!(!panel.edited("e"), "a pane change into the same slot");
    desk.settle();
    assert_eq!(panel.draft.get_untracked(), "kumo abcdefe");
    assert!(panel.edited("kumo abcdef"));

    panel.follow(Some((SlotKey::Kumo, stale)));
    assert!(!panel.edited("g"));
    desk.settle();
    assert_eq!(panel.phase.get_untracked(), Phase::Gone, "a stale entry");
    assert!(!panel.edited("gh"));
    desk.show(panel, 0);
    assert_eq!(panel.draft.get_untracked(), "kumo abcdefgh");
    assert!(panel.edited("kumo abcdefghi"), "it writes on from there");

    desk.show(window, 1);
    assert_eq!(window.draft.get_untracked(), "kumo abcdefghi");
}

/// Late words that reach custody while a takeover is out never replace keys the taker took before
/// it landed: those count as an edit past the takeover, so the late write declines. Mutation: count
/// no edit for the early keys.
#[test]
fn late_words_never_replace_keys_taken_before_the_takeover() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let mut desk = Desk::new();
    let panel = desk.mount();
    desk.show(panel, 0);
    assert!(panel.edited("hello"));
    let window = desk.mount();
    desk.host = Host(1);
    window.follow(Some((SlotKey::Kumo, desk.custody.pane())));
    assert!(!window.edited("X"));
    let Some(BoxInput::Enter { editor, slot, pane }) = desk.posted.borrow_mut().pop() else {
        panic!("the window entered");
    };
    let entered = desk
        .custody
        .enter(editor, desk.host, Field::Box, slot, pane);
    assert_eq!(
        desk.editors.told(BoxTold::Entered { editor, entered }),
        None
    );
    assert!(!panel.edited("hello, late"));
    let posted = std::mem::take(&mut *desk.posted.borrow_mut());
    let [
        BoxInput::Leave { source, words },
        BoxInput::Late {
            source: late,
            words: late_words,
        },
    ] = <[BoxInput; 2]>::try_from(posted).expect("the leave, then the late words")
    else {
        panic!("the dock left, then heard a key");
    };
    let takeover = desk.custody.leave(source, words);
    assert_eq!(
        desk.custody.late(late, late_words),
        None,
        "the takeover is out"
    );
    desk.write(takeover);
    desk.settle();
    assert_eq!(window.draft.get_untracked(), "helloX");
    assert_eq!(window.phase.get_untracked(), Phase::Writes);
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

/// A box that enters under a pane custody has moved past is told it is stale: it writes nothing,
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

/// An entry no route could carry is answered as stale: the box writes nothing, and the next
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
            assert_eq!(desk.custody.spoken_home(SlotKey::Kumo, parked.into()), None);
        }
        let field = desk.mount();
        desk.show(field, 0);
        if let Some(typed) = typed {
            assert!(field.edited(typed));
        }
        let fill = (desk.custody)
            .spoken_home(SlotKey::Kumo, "spoken".into())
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
