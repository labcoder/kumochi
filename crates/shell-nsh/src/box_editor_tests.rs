//! The box's editor against custody itself, which stands in for the pump: when a box writes, what
//! it posts, and how it answers each write.

use std::cell::RefCell;
use std::rc::Rc;

use kumochi_protocol::message::{ConnectionKind, ModelSlug, RunId, ScreenRecipient, ThreadId};
use kumochi_shell_core::custody::{
    Answer, Custody, Facts, Field, Heard, Host, Kind, Pressed, Reader, Shown, SlotKey, Told, Why,
};
use kumochi_shell_core::presence::typing::Admission;
use kumochi_shell_core::threads::chat::Connected;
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
        connected: Connected::Something,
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
        while self.round() {}
    }

    /// Decides what the boxes have posted so far, and not what they post in answer. False when
    /// they had posted nothing.
    fn round(&mut self) -> bool {
        let posted = std::mem::take(&mut *self.posted.borrow_mut());
        let any = !posted.is_empty();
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
                BoxInput::Late {
                    source,
                    words,
                    typed,
                } => {
                    let write = self.custody.late(source, words, typed);
                    self.write(write);
                }
                pressed => self.pressed.push(pressed),
            }
        }
        any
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
            [BoxInput::Press { source, words, .. }] => (
                self.custody.press(*source, Kind::Plain, &facts),
                words.clone(),
                source.editor,
            ),
            [
                BoxInput::PressAgain {
                    source,
                    words,
                    line,
                    ..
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

#[test]
fn dock_arrivals_do_not_edit_or_submit_the_departed_slot() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let task = SlotKey::Task(ThreadId(2));
    for (original, landing) in [(task, Some(SlotKey::Kumo)), (SlotKey::Kumo, None)] {
        let mut desk = Desk::new();
        if original == task {
            let _ = desk.custody.intent(Shown::Detail(task));
        }
        let dock = desk.mount();
        dock.follow(Some((original, desk.custody.pane())));
        desk.settle();
        assert!(dock.edited("old draft"));

        let window = desk.mount();
        let _ = desk.custody.intent(Shown::Chat);
        desk.show(window, 1);
        let old_stamp = dock.stamp();
        dock.dock_opening(landing);
        assert!(!dock.hears());
        assert!(!dock.edited_at("old draft stray", old_stamp));
        assert!(!dock.edited("old draft stray"));
        dock.submitted(dock.stamp(), Seen::default());
        desk.settle();
        assert_eq!(desk.pressed.len(), 0);

        if let Some(slot) = landing {
            dock.follow(Some((slot, desk.custody.pane())));
            desk.settle();
            dock.dock_admitted(landing);
            assert!(dock.dock_hears(slot));
            assert_eq!(dock.draft.get_untracked(), "");
            assert!(dock.edited("chat draft"));
            assert!(!dock.edited_at("old draft late", old_stamp));
            assert_eq!(dock.draft.get_untracked(), "chat draft");
        }
        if original == task {
            let _ = desk.custody.intent(Shown::Detail(task));
        }
        let returned = desk.mount();
        returned.follow(Some((original, desk.custody.pane())));
        desk.settle();
        assert_eq!(returned.draft.get_untracked(), "old draft");
    }
}

/// The window taking Kumo's slot from the dock moves the dock's words over once: the window
/// shows them, the dock's key is late words for the window's draft, and moving back brings them
/// back without doubling. Mutation: keep the dock writing after its handover.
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
    assert!(!panel.edited("late"), "the dock writes nothing now");
    assert!(window.edited("hello again"));
    desk.show(panel, 0);
    assert_eq!(panel.draft.get_untracked(), "late again");
    assert_eq!(window.phase.get_untracked(), Phase::Gone);
    assert_eq!(desk.editors.shown_for_tests(), "late again");
}

/// A sent press's clear lands as B8 says: on a field untouched since the press it empties it; on
/// one typed on after the sent words it keeps only what was typed, as one edit; on one changed
/// otherwise, or by an edit that didn't say what it replaced, it changes nothing. Each answers
/// once, with where the field stands. Mutation: apply a conditional clear whatever the field,
/// or count what it keeps as no edit.
#[test]
fn a_clear_takes_only_the_sent_words_off_the_field() {
    let after = |inserted| InputSplice {
        start: 5,
        end: 5,
        inserted,
    };
    for (typed, left, edits) in [
        (None, "", Some(0)),
        (Some(("hello there", Some(after(6)))), "there", Some(1)),
        (Some(("hello  ", Some(after(2)))), "", Some(0)),
        (Some(("bye", None)), "bye", None),
        (Some(("hello there", None)), "hello there", None),
    ] {
        let runtime = Runtime::default();
        let _entered = runtime.enter();
        let mut desk = Desk::new();
        let field = desk.mount();
        desk.show(field, 0);
        assert!(field.edited("hello"));
        field.press(Seen::default());
        desk.settle();
        let Pressed::Send(permit) = desk.decide(Admission::Proceed) else {
            panic!("the press sends");
        };
        if let Some((typed, splice)) = typed {
            assert!(field.edited_by(typed, field.stamp(), splice));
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
        field.press(Seen::default());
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
    field.press(Seen::default());
    desk.settle();
    let Pressed::Send(permit) = desk.decide(Admission::Proceed) else {
        panic!("the press sends");
    };
    let added = InputSplice {
        start: 1,
        end: 1,
        inserted: 4,
    };
    assert!(field.edited_by("apple", field.stamp(), Some(added)));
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

/// An erase stays known however many presses follow it: with the first send still out, the box
/// is emptied and then typed in and pressed again and again, each press from a new source that
/// custody refuses as busy. The first send's clear still keeps the new draft whole, though it
/// begins with the sent word. Mutation: keep what the field erased in a list that later presses
/// push it out of.
#[test]
fn a_clear_keeps_a_retyped_draft_after_many_later_presses() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let mut desk = Desk::new();
    let field = desk.mount();
    desk.show(field, 0);
    assert!(field.edited("a"));
    field.press(Seen::default());
    desk.settle();
    let Pressed::Send(permit) = desk.decide(Admission::Proceed) else {
        panic!("the press sends");
    };
    assert!(field.edited(""));
    for typed in [
        "a",
        "ap",
        "app",
        "appl",
        "apple",
        "apple ",
        "apple p",
        "apple pi",
        "apple pie",
    ] {
        assert!(field.edited(typed));
        field.press(Seen::default());
    }
    assert_eq!(desk.posted.borrow().len(), 10, "an erase and nine presses");
    let clear = desk.custody.sent(permit, 1, "a".into()).clear;
    let told = BoxTold::Clear {
        write: clear.expect("the field is cleared"),
        sent: "a".into(),
    };
    assert_eq!(desk.editors.told(told), None);
    assert_eq!(field.draft.get_untracked(), "apple pie");
}

/// Sent words the field erased stay gone for their clear when another write reaches the field
/// first: the words that write brought are kept whole, though they begin with the sent ones.
/// Mutation: forget what the field erased once a write lands.
#[test]
fn a_clear_keeps_words_written_after_an_erase() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let mut desk = Desk::new();
    let field = desk.mount();
    desk.show(field, 0);
    assert!(field.edited("a"));
    field.press(Seen::default());
    desk.settle();
    let Pressed::Send(permit) = desk.decide(Admission::Proceed) else {
        panic!("the press sends");
    };
    assert!(field.edited(""));
    let clear = desk.custody.sent(permit, 1, "a".into()).clear;
    let clear = clear.expect("the field is cleared");
    let write = Write {
        if_at: None,
        words: "apple".into(),
        ..clear
    };
    assert_eq!(desk.editors.told(BoxTold::Write(write)), None);
    assert_eq!(field.draft.get_untracked(), "apple");
    let told = BoxTold::Clear {
        write: clear,
        sent: "a".into(),
    };
    assert_eq!(desk.editors.told(told), None);
    assert_eq!(field.draft.get_untracked(), "apple");
}

/// A field's text after an edit, and the range the edit says it replaced: its start and end in
/// the text before, and how much it put there.
type Edit<'a> = (&'a str, Option<(u32, u32, u32)>);

/// The answer to the clear of `sent` once the field made `edits` after its press: the edits an
/// applied clear leaves counted, `None` when it declined, and what the field then holds.
fn cleared_after(sent: &str, edits: &[Edit<'_>]) -> (Option<u32>, String) {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let mut desk = Desk::new();
    let field = desk.mount();
    desk.show(field, 0);
    assert!(field.edited(sent));
    field.press(Seen::default());
    desk.settle();
    let Pressed::Send(permit) = desk.decide(Admission::Proceed) else {
        panic!("the press sends");
    };
    for &(text, splice) in edits {
        let splice = splice.map(|(start, end, inserted)| InputSplice {
            start,
            end,
            inserted,
        });
        field.edited_by(text, field.stamp(), splice);
    }
    desk.posted.borrow_mut().clear();
    let write = desk.custody.sent(permit, 1, sent.into()).clear;
    let told = BoxTold::Clear {
        write: write.expect("the field is cleared"),
        sent: sent.into(),
    };
    assert_eq!(desk.editors.told(told), None);
    let answer = match desk.posted.borrow().as_slice() {
        [
            BoxInput::Answered {
                answer: Answer::Applied(at),
                ..
            },
        ] => Some(at.edits),
        [
            BoxInput::Answered {
                answer: Answer::Declined(_),
                ..
            },
        ] => None,
        other => panic!("one answer: {other:?}"),
    };
    desk.settle();
    (answer, field.draft.get_untracked())
}

/// OSC-1852: a clear that lands after an edit takes off only the words its press sent. Typing
/// "apple" over a sent "a" and adding "pple" after it leave the same text, and typing "a" over
/// it leaves the text as it was; the range each edit replaced tells them apart. Mutation: decide
/// by whether the draft still begins with the sent words.
#[test]
fn a_late_clear_removes_only_the_original_sent_range() {
    let left = |start, insert: &str| {
        let mut input = nsh_core::text_edit::Model::default();
        input.set_text("a");
        input.select(start, 1);
        assert_eq!(input.insert(insert, None).as_deref(), Some(insert));
        let replaced = (u32::try_from(start).unwrap(), 1, units(insert));
        cleared_after("a", &[(input.text(), Some(replaced))]).1
    };
    assert_eq!(
        [left(1, "pple"), left(0, "apple"), left(0, "a")],
        ["pple", "apple", "a"]
    );
}

/// The sent words go only while every edit since the press left them whole at the start of the
/// field; replaced, the draft is new words and stays, counted as an edit; changed in part, or
/// after an edit that didn't say what it replaced, the clear declines and the box keeps every
/// word: it may repeat sent ones and never loses new ones (OSC-1852: sent "a", retyped as
/// "apple", kept "pple"). Ranges count UTF-16 units, so one emoji is two. Mutations: count
/// characters, take the last edit's range for all of them, strip a prefix a paste cut into,
/// forget what an edit showed when the next says nothing, or take a draft that begins with the
/// sent words for them and an append.
#[test]
fn a_clear_follows_what_each_edit_replaced() {
    let (grin, twice) = ("\u{1F600}", "\u{1F600}\u{1F600}");
    let rows: [(&str, &[Edit<'_>], Option<u32>, &str); 12] = [
        // An edit that says nothing, whether it added after the sent word or typed over it.
        ("a", &[("apple", None)], None, "apple"),
        // An append that said its range, then an edit that says nothing.
        ("a", &[("ab", Some((1, 1, 1))), ("abc", None)], None, "abc"),
        // An edit that says nothing, then an append that says its range.
        ("a", &[("ab", None), ("abc", Some((2, 2, 1)))], None, "abc"),
        // Added after an emoji, and the second of two emoji typed over itself.
        (grin, &[("\u{1F600}!", Some((2, 2, 1)))], Some(1), "!"),
        (twice, &[(twice, Some((2, 4, 2)))], None, twice),
        // Two edits before the clear: an append, then the sent word typed over.
        (
            "a",
            &[("ab", Some((1, 1, 1))), ("ab", Some((0, 1, 1)))],
            Some(1),
            "ab",
        ),
        // An append, then a Backspace inside it.
        (
            "a",
            &[("apple", Some((1, 1, 4))), ("appl", Some((4, 5, 0)))],
            Some(1),
            "ppl",
        ),
        // A paste over the end of the sent words that begins with the letters it covered.
        (
            "hello",
            &[("hello there", Some((3, 5, 8)))],
            None,
            "hello there",
        ),
        // The same letter put in before the sent one.
        ("a", &[("aa", Some((0, 0, 1)))], None, "aa"),
        // Part of them changed, then everything selected and retyped.
        (
            "hello",
            &[("help", Some((3, 5, 1))), ("hello", Some((0, 4, 5)))],
            Some(1),
            "hello",
        ),
        // Erased by an edit that said nothing of its range, then retyped.
        (
            "a",
            &[("", None), ("apple", Some((0, 0, 5)))],
            Some(1),
            "apple",
        ),
        // One letter of them typed over itself, then an append that said nothing: what the
        // first edit showed stays shown.
        ("ab", &[("ab", Some((0, 1, 1))), ("abc", None)], None, "abc"),
    ];
    for (row, (sent, edits, answer, left)) in rows.into_iter().enumerate() {
        assert_eq!(
            cleared_after(sent, edits),
            (answer, left.to_owned()),
            "row {row}"
        );
    }
}

/// Sent words an edit typed over stay gone for their clear when another write reaches the field
/// first: the words that write brought are kept whole, though they begin with the sent ones.
/// Mutation: forget what the edits replaced once a write lands.
#[test]
fn a_clear_keeps_words_written_after_the_sent_ones_were_typed_over() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let mut desk = Desk::new();
    let field = desk.mount();
    desk.show(field, 0);
    assert!(field.edited("a"));
    field.press(Seen::default());
    desk.settle();
    let Pressed::Send(permit) = desk.decide(Admission::Proceed) else {
        panic!("the press sends");
    };
    let over = InputSplice {
        start: 0,
        end: 1,
        inserted: 4,
    };
    assert!(field.edited_by("pear", field.stamp(), Some(over)));
    let clear = desk.custody.sent(permit, 1, "a".into()).clear;
    let clear = clear.expect("the field is cleared");
    let write = Write {
        if_at: None,
        words: "apple".into(),
        ..clear
    };
    assert_eq!(desk.editors.told(BoxTold::Write(write)), None);
    let told = BoxTold::Clear {
        write: clear,
        sent: "a".into(),
    };
    desk.posted.borrow_mut().clear();
    assert_eq!(desk.editors.told(told), None);
    assert_eq!(field.draft.get_untracked(), "apple");
    assert!(
        matches!(
            desk.posted.borrow().as_slice(),
            [BoxInput::Answered {
                answer: Answer::Applied(_),
                ..
            }]
        ),
        "the clear is answered as applied: the sent words are gone"
    );
}

/// A range that isn't the edit between the two texts says nothing, so the clear declines as it
/// does for an edit with no range. Mutation: trust a range that claims more than the text
/// changed.
#[test]
fn a_range_that_is_not_the_edit_says_nothing() {
    for wrong in [(0, 1, 4), (0, 2, 5), (1, 0, 4)] {
        let edits = [("apple", Some(wrong))];
        assert_eq!(
            cleared_after("a", &edits),
            (None, "apple".into()),
            "{wrong:?}"
        );
    }
}

/// The box follows the sent words of its last sixteen presses. A press custody refuses never
/// hears of a clear, so the oldest record goes when one more is made, and the clear of a press
/// the box no longer follows declines and keeps every word. Mutation: keep every record, or let
/// a clear with no record take a draft that begins with the sent words for them and an append.
#[test]
fn a_clear_declines_for_a_press_the_box_no_longer_follows() {
    for (later, kept) in [(15, ""), (16, "a")] {
        let runtime = Runtime::default();
        let _entered = runtime.enter();
        let mut desk = Desk::new();
        let field = desk.mount();
        desk.show(field, 0);
        assert!(field.edited("a"));
        field.press(Seen::default());
        desk.settle();
        let Pressed::Send(permit) = desk.decide(Admission::Proceed) else {
            panic!("the press sends");
        };
        // Each later press is from a new source: one more letter, added after the rest.
        let mut words = String::from("a");
        for at in 1..=later {
            words.push('b');
            let added = InputSplice {
                start: at,
                end: at,
                inserted: 1,
            };
            assert!(field.edited_by(&words, field.stamp(), Some(added)));
            field.press(Seen::default());
        }
        let clear = desk.custody.sent(permit, 1, "a".into()).clear;
        let told = BoxTold::Clear {
            write: clear.expect("the field is cleared"),
            sent: "a".into(),
        };
        assert_eq!(desk.editors.told(told), None);
        // The letters typed since stay; the sent one goes only while its press is followed.
        let left = format!("{kept}{}", &words[1..]);
        assert_eq!(field.draft.get_untracked(), left, "{later} later presses");
    }
}

/// A composition's edits reach the draft as one, with what they replaced between them: composed
/// after the sent words it stays an append, and composed over them the commit is new words
/// though it spells the same. Where one of them says no range and another does, they don't
/// join: the draft takes what came before as an edit of its own, there, so what each range showed
/// is kept, and words typed over themselves stay new though the composition ends on the same
/// text. After an edit that says nothing the clear declines, unless an edit showed the sent
/// words replaced, before it or after. Mutations: keep only the last marked edit's range, or
/// drop the ranges an edit that says nothing can't join.
#[test]
fn a_composition_says_what_all_its_edits_replaced() {
    const AT_END: [bool; 3] = [false, false, true];
    const SPLIT: [bool; 3] = [false, true, true];
    // Whether each row's clear is answered as applied: all but the three that decline.
    const APPLIED: [bool; 8] = [true, true, true, true, false, false, false, true];
    let rows = [
        (
            "sent",
            [
                ("sent\u{306B}", Some((4, 4, 1))),
                ("sent\u{65E5}\u{672C}", Some((4, 5, 2))),
            ],
            AT_END,
            "\u{65E5}\u{672C}",
        ),
        (
            "sent",
            [("\u{306B}", Some((0, 4, 1))), ("sent", Some((0, 1, 4)))],
            AT_END,
            "sent",
        ),
        // Typed over the sent letter, then an edit that says nothing.
        (
            "a",
            [("ap", Some((0, 1, 2))), ("apple", None)],
            SPLIT,
            "apple",
        ),
        // An edit that says nothing, then everything there replaced.
        (
            "a",
            [("ab", None), ("apple", Some((0, 2, 5)))],
            SPLIT,
            "apple",
        ),
        // One sent letter typed over itself, then an edit that says nothing: the clear declines.
        ("ab", [("ab", Some((0, 1, 1))), ("abc", None)], SPLIT, "abc"),
        // Added after the sent letter, then an edit that says nothing; and none saying anything.
        ("a", [("ab", Some((1, 1, 1))), ("abc", None)], SPLIT, "abc"),
        ("a", [("ap", None), ("apple", None)], AT_END, "apple"),
        // The sent letter typed over itself, then an edit that says nothing and leaves the same
        // text: the retyped letter is new, and the draft is told of it where the two part.
        (
            "a",
            [("a", Some((0, 1, 1))), ("a", None)],
            [false, true, false],
            "a",
        ),
    ];
    for (row, (sent, marks, told, left)) in rows.into_iter().enumerate() {
        let runtime = Runtime::default();
        let _entered = runtime.enter();
        let mut desk = Desk::new();
        let field = desk.mount();
        desk.show(field, 0);
        assert!(field.edited(sent));
        field.press(Seen::default());
        desk.settle();
        let Pressed::Send(permit) = desk.decide(Admission::Proceed) else {
            panic!("the press sends");
        };
        let stamp = field.stamp();
        field.begin_composition();
        let edits = marks.map(|(text, splice)| {
            field.native_edit(&nsh_core::StampedEdit {
                text: text.into(),
                stamp,
                splice: splice.map(|(start, end, inserted)| InputSplice {
                    start,
                    end,
                    inserted,
                }),
            })
        });
        let changed = [edits[0], edits[1], field.end_composition()];
        let write = desk.custody.sent(permit, 1, sent.into()).clear;
        desk.posted.borrow_mut().clear();
        desk.editors.told(BoxTold::Clear {
            write: write.expect("the field is cleared"),
            sent: sent.into(),
        });
        assert_eq!(field.draft.get_untracked(), left, "{sent}: {marks:?}");
        assert_eq!(changed, told, "{sent}: {marks:?}");
        let applied = matches!(
            desk.posted.borrow().as_slice(),
            [BoxInput::Answered {
                answer: Answer::Applied(_),
                ..
            }]
        );
        assert_eq!(applied, APPLIED[row], "{sent}: {marks:?}");
    }
}

/// What the field holds once the clear of `sent` lands after a composition. The field first adds
/// `tail` after the sent words, saying its range; the composition's one edit, which says no
/// range, then leaves `commit`.
fn composed_after(sent: &str, tail: &str, commit: &str) -> String {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let mut desk = Desk::new();
    let field = desk.mount();
    desk.show(field, 0);
    assert!(field.edited(sent));
    field.press(Seen::default());
    desk.settle();
    let Pressed::Send(permit) = desk.decide(Admission::Proceed) else {
        panic!("the press sends");
    };
    let stamp = field.stamp();
    if !tail.is_empty() {
        let added = InputSplice {
            start: units(sent),
            end: units(sent),
            inserted: units(tail),
        };
        assert!(field.edited_by(&format!("{sent}{tail}"), stamp, Some(added)));
    }
    field.begin_composition();
    field.native_edit(&nsh_core::StampedEdit {
        text: commit.into(),
        stamp,
        splice: None,
    });
    field.end_composition();
    let write = desk.custody.sent(permit, 1, sent.into()).clear;
    desk.editors.told(BoxTold::Clear {
        write: write.expect("the field is cleared"),
        sent: sent.into(),
    });
    desk.settle();
    field.draft.get_untracked()
}

/// Nothing is lost after a composition's commit, whatever the text suggests. `apple` composed
/// over a sent `a` begins with it and is kept whole. `ab` composed in front of a sent `a` and
/// a `b` typed after it reads as the two with `ab` added, and is kept whole too: taking the
/// first `a` off would leave `bab` where the words were `abb`. Words composed after the sent
/// ones are kept with them, and a cancelled composition leaves the clear to empty the field.
/// Mutations: leave the sent words whole after an edit that says no range, or take a draft
/// that begins with them for them and an addition.
#[test]
fn a_clear_after_a_commit_loses_nothing() {
    for (sent, tail, commit, left) in [
        ("a", "", "apple", "apple"),
        ("a", "b", "abab", "abab"),
        ("sent", "", "sent日本", "sent日本"),
        ("sent", "", "sent", ""),
    ] {
        assert_eq!(
            composed_after(sent, tail, commit),
            left,
            "{sent}{tail} then {commit}"
        );
    }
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
    field.press(Seen::default());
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

/// A key typed after a pane change's leave and before the field goes read-only, on the words it
/// left with, reaches the draft it left, here the same box's once its takeover lands. Mutation:
/// drop the edit, or keep the takeover's words over it.
#[test]
fn a_keystroke_after_a_pane_changes_leave_reaches_its_draft() {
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
    assert_eq!(field.phase.get_untracked(), Phase::Waiting);
    assert!(
        !field.edited_at("draft, late", shown),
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

/// The dock's key typed after its hand-over reaches the window that took its words, merged onto
/// what the window typed since. Mutation: write the late words unconditionally, or drop them.
#[test]
fn a_late_keystroke_after_a_handover_reaches_the_taker() {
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
        let shown = typed.map_or("hello, late", |_| "hello, late again");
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
    field.press(Seen::default());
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
        field.press(Seen::default());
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

#[test]
fn a_return_waits_for_the_field_before_spending_its_words() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let mut desk = Desk::new();
    let field = desk.mount();
    desk.show(field, 0);
    assert!(field.edited("earlier"));
    field.press(Seen::default());
    desk.settle();
    let Pressed::Send(permit) = desk.decide(Admission::Proceed) else {
        panic!()
    };
    let sent = desk.custody.sent(permit, 1, "earlier".into());
    desk.editors.told(BoxTold::Clear {
        write: sent.clear.unwrap(),
        sent: "earlier".into(),
    });
    desk.settle();
    let shown = field.stamp();
    field.delivery.with(|d| d.bound = true);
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
        panic!("one return")
    };
    desk.editors.told(BoxTold::Write(write.clone()));
    assert!(
        desk.posted.borrow().is_empty(),
        "the field has not answered"
    );
    assert_eq!(field.draft.get_untracked(), "");
    let staged = field.value()().stamp;
    field.begin_composition();
    assert!(!field.native_edit(&nsh_core::StampedEdit {
        text: "日本".into(),
        stamp: shown,
        splice: None,
    }));
    assert!(field.end_composition());
    assert!(!field.delivered(nsh_core::InputWrite {
        stamp: staged,
        shown: false
    }));
    desk.settle();
    assert_eq!(field.draft.get_untracked(), "日本");
    assert_eq!(desk.custody.held(SlotKey::Kumo), Some(Why::NotSent));
    assert_eq!(
        desk.custody
            .restore(field.at.get().unwrap(), "日本")
            .unwrap()
            .words
            .as_str(),
        "earlier\n\n日本"
    );
}

#[test]
fn conflicting_late_words_wait_behind_restore() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let mut desk = Desk::new();
    let dock = desk.mount();
    desk.show(dock, 0);
    assert!(dock.edited("abc"));
    let window = desk.mount();
    desk.show(window, 1);
    assert!(window.edited("a日本c"));
    assert!(!dock.edited("aBc"));
    desk.settle();
    assert_eq!(window.draft.get_untracked(), "a日本c");
    assert_eq!(desk.custody.held(SlotKey::Kumo), Some(Why::NotSent));
}

#[test]
fn leaving_settles_a_native_write_once_even_before_its_result_arrives() {
    for shown in [false, true] {
        let runtime = Runtime::default();
        let _entered = runtime.enter();
        let mut desk = Desk::new();
        let dock = desk.mount();
        desk.show(dock, 0);
        dock.delivery.with(|d| d.bound = true);
        let fill = desk
            .custody
            .spoken_home(SlotKey::Kumo, "earlier".into(), &Reader::Local)
            .unwrap();
        desk.editors.told(BoxTold::Fill(fill));
        let value = dock.value()();
        let stage = value.stage.unwrap();
        if shown {
            assert!(stage.claim());
        }
        dock.leave();
        assert!(!stage.claim());
        assert!(!dock.delivered(nsh_core::InputWrite {
            stamp: value.stamp,
            shown
        }));
        assert!(matches!(
            desk.posted.borrow().as_slice(),
            [BoxInput::Answered { .. }, BoxInput::Leave { .. }]
        ));
        desk.settle();
        let window = desk.mount();
        desk.show(window, 1);
        assert_eq!(
            window.draft.get_untracked(),
            if shown { "earlier" } else { "" }
        );
        assert_eq!(
            desk.custody.held(SlotKey::Kumo),
            (!shown).then_some(Why::NotSent)
        );
    }
}

/// A sent turn names its new task before or after the field shows the clear. Either way the task's
/// box opens without the sent words, and with whatever was typed since the press; words typed before
/// or into the sent ones keep the whole field. Mutation: decline a clear the field didn't show.
#[test]
fn a_new_tasks_box_opens_without_the_words_that_made_it() {
    let edits = [
        (None, ""),
        (Some(("a picnic with cake", 8, 10)), "with cake"),
        (Some(("my a picnic", 0, 3)), "my a picnic"),
        (Some(("a big picnic", 2, 4)), "a big picnic"),
    ];
    for shown_first in [true, false] {
        for (typed, left) in edits {
            let runtime = Runtime::default();
            let _entered = runtime.enter();
            let mut desk = Desk::new();
            let (field, new, clear) = new_task_sent(&mut desk, "a picnic", CLOUD);
            desk.editors.told(clear);
            if let Some((text, at, inserted)) = typed {
                assert!(field.native_edit(&nsh_core::StampedEdit {
                    text: text.into(),
                    stamp: field.stamp(),
                    splice: Some(InputSplice {
                        start: at,
                        end: at,
                        inserted,
                    }),
                }));
            }
            if shown_first {
                while let StampedValue {
                    stamp,
                    stage: Some(stage),
                    ..
                } = field.value()()
                {
                    let shown = stage.claim();
                    field.delivered(nsh_core::InputWrite { stamp, shown });
                }
                desk.settle();
                assert_eq!(field.draft.get_untracked(), left, "{typed:?}");
            }
            let task = named(&mut desk, new);
            field.follow(Some((task, desk.custody.pane())));
            desk.settle();
            assert_eq!(field.phase.get_untracked(), Phase::Writes);
            assert_eq!(
                field.draft.get_untracked(),
                left,
                "{typed:?}, the clear shown first: {shown_first}"
            );
            assert_eq!(desk.custody.held(task), None);
        }
    }
}

/// A key the New field hears after its box left, before it showed the clear, reaches the task's box
/// without the sent words, or with all of them where the edit doesn't show they're whole. Words sent
/// to the model on this computer then still ask before a cloud model gets them. Mutations: leave at a
/// stamp the field never showed; keep the sent words in every late text; take them off by the text
/// alone; let the clear end whose they were.
#[test]
fn a_late_key_brings_no_whole_sent_words_and_keeps_whose_the_rest_were() {
    let typed = |start, end, inserted| {
        Some(InputSplice {
            start,
            end,
            inserted,
        })
    };
    for (edits, left) in [
        (&[("a picnic!", typed(8, 8, 1))][..], "!"),
        (
            &[
                ("a picnic!", typed(8, 8, 1)),
                ("a picnic!?", typed(9, 9, 1)),
            ],
            "!?",
        ),
        (&[("a picnics", typed(0, 8, 9))], "a picnics"),
        (&[("a picnic!", None)], "a picnic!"),
        (&[("picnic", typed(0, 2, 0))], "picnic"),
    ] {
        let runtime = Runtime::default();
        let _entered = runtime.enter();
        let mut desk = Desk::new();
        let (field, new, clear) = new_task_sent(&mut desk, "a picnic", Reader::Local);
        desk.editors.told(clear);
        let shown = field.stamp();
        let task = named(&mut desk, new);
        field.hold();
        for (text, splice) in edits {
            assert!(!field.native_edit(&nsh_core::StampedEdit {
                text: (*text).into(),
                stamp: shown,
                splice: *splice,
            }));
        }
        desk.settle();
        field.release();
        field.follow(Some((task, desk.custody.pane())));
        desk.settle();
        assert_eq!(field.draft.get_untracked(), left, "{edits:?}");
        field.press(Seen::default());
        assert_eq!(desk.decide_for(&luna()), None, "{edits:?}: the line first");
    }
}

/// A clear that waited behind a composition as the box left takes the sent words too. What the
/// composition puts in after reaches the task's box: the field says no range for it, so the sent
/// words come with it, and still ask before a cloud model gets them. Mutation: decline the waiting
/// clear.
#[test]
fn a_clear_waiting_behind_a_composition_goes_with_the_box() {
    for (composed, left) in [(None, ""), (Some("a picnicにほん"), "a picnicにほん")] {
        let runtime = Runtime::default();
        let _entered = runtime.enter();
        let mut desk = Desk::new();
        let (field, new, clear) = new_task_sent(&mut desk, "a picnic", Reader::Local);
        field.begin_composition();
        desk.editors.told(clear);
        assert!(field.value()().stage.is_none(), "the clear waits");
        let shown = field.stamp();
        let task = named(&mut desk, new);
        field.follow(Some((task, desk.custody.pane())));
        desk.settle();
        assert_eq!(field.draft.get_untracked(), "", "{composed:?}");
        if let Some(text) = composed {
            assert!(!field.native_edit(&nsh_core::StampedEdit {
                text: text.into(),
                stamp: shown,
                splice: None,
            }));
        }
        assert!(!field.end_composition());
        desk.settle();
        while let StampedValue {
            stamp,
            stage: Some(stage),
            ..
        } = field.value()()
        {
            let shown = stage.claim();
            field.delivered(nsh_core::InputWrite { stamp, shown });
            desk.settle();
        }
        assert_eq!(field.phase.get_untracked(), Phase::Writes);
        assert_eq!(field.draft.get_untracked(), left);
        if composed.is_some() {
            field.press(Seen::default());
            assert_eq!(desk.decide_for(&luna()), None, "the line first");
        }
    }
}

/// The brain is lost before it saved the new task, whose name made the box's field again before or
/// after it showed the clear: New's box has the words once, nothing waits behind Restore, and they
/// send again. Mutation: decline a clear the field didn't show.
#[test]
fn a_field_made_again_before_its_clear_landed_keeps_no_second_copy_of_the_words() {
    for shown_first in [true, false] {
        let runtime = Runtime::default();
        let _entered = runtime.enter();
        let mut desk = Desk::new();
        let (field, new, clear) = new_task_sent(&mut desk, "plan the trip", CLOUD);
        desk.editors.told(clear);
        if shown_first {
            assert!(field.value()().stage.expect("staged").claim());
        }
        let task = named(&mut desk, new);
        field.follow(Some((task, desk.custody.pane())));
        desk.settle();
        let _ = desk.custody.intent(Shown::Chat);
        field.follow(Some((SlotKey::Kumo, desk.custody.pane())));
        desk.settle();
        let _ = desk.custody.lost(PAIR);
        let _ = desk.custody.intent(Shown::Detail(new));
        field.follow(Some((new, desk.custody.pane())));
        desk.settle();
        let case = format!("the clear shown first: {shown_first}");
        assert_eq!(field.draft.get_untracked(), "plan the trip", "{case}");
        assert_eq!(desk.custody.held(new), None, "{case}: only in the box");
        field.press(Seen::default());
        desk.settle();
        let pressed = desk.decide(Admission::Proceed);
        assert!(matches!(pressed, Pressed::Send(_)), "{case}: {pressed:?}");
    }
}

fn luna() -> Reader {
    Reader::Cloud(ScreenRecipient {
        connection: ConnectionKind::ChatGpt,
        slug: ModelSlug::new("luna").expect("a slug"),
    })
}

/// A New box that sent `words` to `to`, and the clear the pump would tell it.
fn new_task_sent(desk: &mut Desk, words: &str, to: Reader) -> (BoxEditor, SlotKey, BoxTold) {
    let field = desk.mount();
    let new = desk.custody.new_draft();
    let _ = desk.custody.intent(Shown::Detail(new));
    field.follow(Some((new, desk.custody.pane())));
    desk.settle();
    field.delivery.with(|d| d.bound = true);
    assert!(field.edited(words));
    field.press(Seen::default());
    desk.settle();
    let Some(BoxInput::Press { source, .. }) = desk.pressed.pop() else {
        panic!("a box pressed");
    };
    let facts = Facts {
        to,
        ..facts(Admission::Proceed)
    };
    let Pressed::Send(permit) = desk.custody.press(source, Kind::Plain, &facts) else {
        panic!("the press sends");
    };
    let write = desk.custody.sent(permit, 1, words.into()).clear.unwrap();
    let sent = words.into();
    (field, new, BoxTold::Clear { write, sent })
}

/// The brain names the task the turn from `new` made.
fn named(desk: &mut Desk, new: SlotKey) -> SlotKey {
    let task = SlotKey::Task(ThreadId(2));
    let told = desk.custody.heard(Heard::Named {
        pair: PAIR,
        turn: 1,
        run: RunId(2),
        thread: ThreadId(2),
    });
    assert_eq!(
        told,
        [Told::Moved {
            from: new,
            to: task
        }]
    );
    task
}

#[test]
fn a_clear_rejected_after_an_edit_or_cancelled_mark_is_decided_again() {
    for suffix in ["日本", ""] {
        let runtime = Runtime::default();
        let _entered = runtime.enter();
        let mut desk = Desk::new();
        let field = desk.mount();
        desk.show(field, 0);
        field.delivery.with(|d| d.bound = true);
        assert!(field.edited("sent"));
        field.press(Seen::default());
        desk.settle();
        let Pressed::Send(permit) = desk.decide(Admission::Proceed) else {
            panic!()
        };
        let write = desk.custody.sent(permit, 1, "sent".into()).clear.unwrap();
        let shown = field.stamp();
        desk.editors.told(BoxTold::Clear {
            write,
            sent: "sent".into(),
        });
        let first = field.value()();
        assert_eq!(first.text, "");
        field.press(Seen::default());
        assert!(desk.posted.borrow().is_empty());
        if suffix.is_empty() {
            field.begin_composition();
            assert!(!field.end_composition());
        } else {
            assert!(field.native_edit(&nsh_core::StampedEdit {
                text: format!("sent{suffix}"),
                stamp: shown,
                splice: Some(InputSplice {
                    start: 4,
                    end: 4,
                    inserted: 2,
                }),
            }));
        }
        assert!(!first.stage.unwrap().claim());
        assert!(!field.delivered(nsh_core::InputWrite {
            stamp: first.stamp,
            shown: false,
        }));
        assert!(desk.posted.borrow().is_empty());
        let retry = field.value()();
        assert_eq!(retry.stamp, first.stamp + 1);
        assert_eq!(retry.text, suffix);
        assert!(retry.stage.unwrap().claim());
        field.delivered(nsh_core::InputWrite {
            stamp: retry.stamp,
            shown: true,
        });
        assert_eq!(field.draft.get_untracked(), suffix);
        assert!(matches!(
            desk.posted.borrow().as_slice(),
            [BoxInput::Answered {
                answer: Answer::Applied(_),
                ..
            }]
        ));
        if !suffix.is_empty() {
            desk.settle();
            field.press(Seen::default());
            assert!(matches!(
                desk.posted.borrow().as_slice(),
                [BoxInput::Press { words, .. }] if words == suffix
            ));
        }
    }
}

#[test]
fn leaving_before_a_late_join_is_shown_keeps_the_late_version_for_restore() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let mut desk = Desk::new();
    let dock = desk.mount();
    desk.show(dock, 0);
    assert!(dock.edited("abc"));
    let window = desk.mount();
    desk.show(window, 1);
    window.delivery.with(|d| d.bound = true);
    assert!(window.edited("abcx"));
    assert!(!dock.edited("abc!"));
    desk.settle();
    let proposal = window.value()();
    assert_eq!(proposal.text, "abc!x");
    window.leave();
    assert!(!proposal.stage.unwrap().claim());
    desk.settle();
    assert_eq!(desk.custody.held(SlotKey::Kumo), Some(Why::NotSent));
    desk.show(dock, 0);
    assert_eq!(dock.draft.get_untracked(), "abcx");
    assert_eq!(
        desk.custody
            .restore(dock.at.get().unwrap(), "abcx")
            .unwrap()
            .words
            .as_str(),
        "abc!\n\nabcx"
    );
}

#[test]
fn a_link_loss_does_not_answer_a_clear_in_place_of_the_field() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let mut desk = Desk::new();
    let field = desk.mount();
    desk.show(field, 0);
    field.delivery.with(|d| d.bound = true);
    assert!(field.edited("sent"));
    field.press(Seen::default());
    desk.settle();
    let Pressed::Send(permit) = desk.decide(Admission::Proceed) else {
        panic!()
    };
    let write = desk.custody.sent(permit, 1, "sent".into()).clear.unwrap();
    desk.editors.told(BoxTold::Clear {
        write,
        sent: "sent".into(),
    });
    let value = field.value()();
    let (told, _) = desk.custody.lost(PAIR);
    assert!(matches!(
        told.as_slice(),
        [Told::Home {
            write: None,
            why: Why::DeliveryUnknown,
            ..
        }]
    ));
    assert!(value.stage.unwrap().claim());
    let result = nsh_core::InputWrite {
        stamp: value.stamp,
        shown: true,
    };
    assert!(field.delivered(result));
    assert!(!field.delivered(result));
    assert_eq!(desk.posted.borrow().len(), 1);
    desk.settle();
    assert_eq!(field.draft.get_untracked(), "");
    assert_eq!(desk.custody.held(SlotKey::Kumo), Some(Why::DeliveryUnknown));
}

#[test]
fn a_composition_finishing_after_handoff_goes_to_the_new_writer() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let mut desk = Desk::new();
    let dock = desk.mount();
    desk.show(dock, 0);
    dock.begin_composition();
    assert!(!dock.native_edit(&nsh_core::StampedEdit {
        stamp: dock.stamp(),
        text: "日本".into(),
        splice: None,
    }));
    let window = desk.mount();
    desk.show(window, 1);
    assert!(!dock.end_composition());
    desk.settle();
    assert_eq!(window.draft.get_untracked(), "日本");
}

/// A clear that lands during a conversion waits for it to end and is decided on what it left. A
/// commit says no range, so the clear declines and the box keeps the sent words with the new
/// ones: text alone can't tell words added after them from words composed over them. A
/// cancelled conversion left the text as it was, and the clear empties the field. Mutation:
/// take a commit that begins with the sent words for them and an addition.
#[test]
fn a_clear_during_conversion_is_decided_on_what_the_conversion_left() {
    for (commit, expected) in [(Some("sent日本"), "sent日本"), (None, "")] {
        let runtime = Runtime::default();
        let _entered = runtime.enter();
        let mut desk = Desk::new();
        let field = desk.mount();
        desk.show(field, 0);
        field.delivery.with(|d| d.bound = true);
        assert!(field.edited("sent"));
        field.press(Seen::default());
        desk.settle();
        let Pressed::Send(permit) = desk.decide(Admission::Proceed) else {
            panic!()
        };
        let write = desk.custody.sent(permit, 1, "sent".into()).clear.unwrap();
        let stamp = field.stamp();
        field.begin_composition();
        let marked = |text: &str| nsh_core::StampedEdit {
            text: text.into(),
            stamp,
            splice: None,
        };
        assert!(!field.native_edit(&marked("sentに")));
        desk.editors.told(BoxTold::Clear {
            write,
            sent: "sent".into(),
        });
        assert_eq!(field.value()().stamp, stamp);
        assert!(desk.posted.borrow().is_empty());
        assert!(!field.native_edit(&marked(commit.unwrap_or("sent"))));
        field.end_composition();
        if commit.is_some() {
            assert_eq!(field.draft.get_untracked(), expected);
            assert!(matches!(
                desk.posted.borrow().as_slice(),
                [BoxInput::Answered {
                    answer: Answer::Declined(_),
                    ..
                }]
            ));
            continue;
        }
        let value = field.value()();
        assert_eq!(value.text, expected);
        assert!(!field.delivered(nsh_core::InputWrite { stamp, shown: true }));
        assert!(desk.posted.borrow().is_empty());
        assert!(value.stage.unwrap().claim());
        field.delivered(nsh_core::InputWrite {
            stamp: value.stamp,
            shown: true,
        });
        assert_eq!(field.draft.get_untracked(), expected);
        assert!(matches!(
            desk.posted.borrow().as_slice(),
            [BoxInput::Answered {
                answer: Answer::Applied(_),
                ..
            }]
        ));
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
/// there, so its edit is made on the words the field showed before ("kumo a"). The key joins the
/// takeover's words, as a field edit that posts nothing, and the field is sent the draft under a
/// new stamp. Mutation: take an edit's text whatever its stamp, or drop an old-stamp edit.
#[test]
fn a_key_typed_before_a_takeover_shows_joins_the_takeovers_words() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let mut desk = Desk::new();
    let (panel, _, shown) = handed_back(&mut desk);
    let took = panel.stamp();
    assert!(panel.edited_at("kumo ad", shown));
    assert_eq!(panel.draft.get_untracked(), "kumo abcd");
    assert_eq!(panel.stamp(), took + 1, "the draft is sent");
    assert!(desk.posted.borrow().is_empty(), "nothing goes to custody");
    assert!(panel.edited_at("kumo abcde", took + 1));
    assert_eq!(panel.draft.get_untracked(), "kumo abcde");
}

/// An edit made on older words that changes nothing of them is sent the draft again, so the field
/// ends on the newest stamp. Mutation: check the text before the stamp.
#[test]
fn an_old_stamp_edit_that_changes_nothing_is_sent_again() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let mut desk = Desk::new();
    let (panel, _, shown) = handed_back(&mut desk);
    let took = panel.stamp();
    assert!(!panel.edited_at("kumo a", shown));
    assert_eq!(panel.draft.get_untracked(), "kumo abc");
    assert_eq!(panel.stamp(), took + 1);
}

/// The same holds for a late write and for a clear: a key the field took before either showed
/// joins the write's words. Mutation: take an edit's text whatever its stamp.
#[test]
fn a_key_typed_before_a_late_write_or_a_clear_shows_joins_its_words() {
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
    assert!(window.edited_at("hellox", shown));
    assert_eq!(window.draft.get_untracked(), "hello, latex", "a late write");
    drop(runtime);

    // A clear that keeps what was typed after the sent words.
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let mut desk = Desk::new();
    let field = desk.mount();
    desk.show(field, 0);
    assert!(field.edited("hello"));
    field.press(Seen::default());
    desk.settle();
    let Pressed::Send(permit) = desk.decide(Admission::Proceed) else {
        panic!("the press sends");
    };
    let added = InputSplice {
        start: 5,
        end: 5,
        inserted: 6,
    };
    assert!(field.edited_by("hello there", field.stamp(), Some(added)));
    let shown = field.stamp();
    let clear = desk.custody.sent(permit, 1, "hello".into()).clear;
    let told = BoxTold::Clear {
        write: clear.expect("the field is cleared"),
        sent: "hello".into(),
    };
    assert_eq!(desk.editors.told(told), None);
    assert_eq!(field.draft.get_untracked(), "there");
    assert!(field.edited_at("hello there!", shown));
    assert_eq!(field.draft.get_untracked(), "there!", "a clear");
}

/// M1: the box enters another conversation while a key made on the words it left with is on its
/// way. That key is late words for the draft it left, never the new conversation's, and the field
/// is sent the new draft again. Mutation: merge an edit made on the words it left whatever the
/// slot.
#[test]
fn a_key_made_on_another_conversations_words_is_late_words_for_it() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let mut desk = Desk::new();
    let field = desk.mount();
    desk.show(field, 0);
    assert!(field.edited("draft"));
    let shown = field.stamp();
    field.follow(Some((SlotKey::Task(ThreadId(2)), desk.custody.pane())));
    let emptied = field.stamp();
    assert!(!field.edited_at("draft, late", shown));
    assert_eq!(field.stamp(), emptied + 1, "the emptying is sent again");
    desk.settle();
    assert_eq!(
        field.draft.get_untracked(),
        "",
        "nothing reached the new conversation"
    );
    let again = desk.mount();
    desk.show(again, 1);
    assert_eq!(again.draft.get_untracked(), "draft, late");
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
    let luna = luna();
    let home = (desk.custody).spoken_home(SlotKey::Kumo, "mine".into(), &Reader::Local);
    assert_eq!(home, None, "parked");
    let field = desk.mount();
    desk.show(field, 0);
    assert_eq!(field.draft.get_untracked(), "mine");
    assert_eq!(field.reminded(), None);
    field.press(Seen::default());
    assert_eq!(desk.decide_for(&luna), None, "nothing goes");
    assert_eq!(field.draft.get_untracked(), "mine", "the words stay");
    (field, luna)
}

const LINE: &str =
    "You wrote this for the model on this computer. Press Send again to send it to Luna.";

#[test]
fn a_stamped_late_join_keeps_the_departed_fields_local_mark() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let mut desk = Desk::new();
    let (dock, luna) = under_the_line(&mut desk);
    let window = desk.mount();
    desk.show(window, 1);
    window.delivery.with(|d| d.bound = true);
    assert!(window.edited(""));
    assert!(!dock.edited("mine again"));
    desk.settle();
    let value = window.value()();
    assert_eq!(value.text, " again");
    assert!(value.stage.unwrap().claim());
    window.delivered(nsh_core::InputWrite {
        stamp: value.stamp,
        shown: true,
    });
    window.press(Seen::default());
    assert_eq!(desk.decide_for(&luna), None);
    assert_eq!(window.reminded().as_deref(), Some(LINE));
}

#[test]
fn a_press_during_composition_does_not_consume_the_local_reminder() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let mut desk = Desk::new();
    let (field, luna) = under_the_line(&mut desk);
    field.begin_composition();
    field.press(Seen::default());
    assert!(desk.posted.borrow().is_empty());
    assert_eq!(field.reminded().as_deref(), Some(LINE));
    assert!(!field.end_composition());
    field.press(Seen::default());
    assert_eq!(desk.decide_for(&luna).as_deref(), Some("mine"));
}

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
        field.press(Seen::default());
        assert_eq!(
            desk.decide_for(&luna).as_deref(),
            Some(edit.unwrap_or("mine"))
        );
        assert_eq!(field.reminded(), None);
    }
}

/// The field reports a held Enter's repeats as presses, so none it reports answers the line; Send
/// does at once. Mutation: let the field's Enter answer it.
#[test]
fn an_enter_the_field_reports_never_answers_the_line() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let mut desk = Desk::new();
    let (field, _) = under_the_line(&mut desk);
    for _ in 0..3 {
        field.submitted(field.stamp(), Seen::default());
    }
    desk.settle();
    assert!(desk.pressed.is_empty(), "{:?}", desk.pressed);
    assert_eq!(field.reminded().as_deref(), Some(LINE));
    field.press(Seen::default());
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
    field.press(Seen::default());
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

/// The dock wrote "kumo abc" and the window took it; back to the dock, whose field still shows
/// those words under the stamp it left with. Returns the dock's box, now waiting for its
/// takeover, and that stamp.
fn back_to_the_dock(desk: &mut Desk) -> (BoxEditor, BoxEditor, u64) {
    let panel = desk.mount();
    desk.show(panel, 0);
    assert!(panel.edited("kumo abc"));
    let window = desk.mount();
    desk.show(window, 1);
    let left = panel.stamp();
    desk.host = Host(0);
    panel.follow(Some((SlotKey::Kumo, desk.custody.pane())));
    (panel, window, left)
}

/// Types each letter of `plan` on the field as it shows `field` under `stamp`, and lets custody
/// decide what the boxes posted at each '.'.
fn typed_on(desk: &mut Desk, editor: BoxEditor, field: &str, stamp: u64, plan: &str) {
    let mut text = field.to_owned();
    for c in plan.chars() {
        if c == '.' {
            desk.settle();
        } else {
            text.push(c);
            let _ = editor.edited_at(&text, stamp);
        }
    }
    desk.settle();
}

/// OSC-939 B2 instant: three keys reach the dock's field before the takeover of the window's
/// words shows there, in every order against custody's steps. Each lands in the draft once and in
/// order. Mutation: drop an old-stamp edit, or hold only the first key made while waiting.
#[test]
fn keys_typed_before_a_takeover_shows_all_reach_the_draft() {
    for plan in ["def", "d.e.f", ".def", "d.ef", "de.f", ".d.e.f"] {
        let runtime = Runtime::default();
        let _entered = runtime.enter();
        let mut desk = Desk::new();
        let (panel, window, left) = back_to_the_dock(&mut desk);
        typed_on(&mut desk, panel, "kumo abc", left, plan);
        assert_eq!(panel.draft.get_untracked(), "kumo abcdef", "{plan}");
        assert_eq!(panel.phase.get_untracked(), Phase::Writes, "{plan}");
        assert_eq!(window.phase.get_untracked(), Phase::Gone, "{plan}");
        let shows = panel.stamp();
        assert!(panel.edited_at("kumo abcdefg", shows), "{plan}");
        assert_eq!(panel.draft.get_untracked(), "kumo abcdefg", "{plan}");
    }
}

/// More keys reach the field before a re-send shows than the box remembers writes: each re-send
/// is one more write, yet the words the field last reported stay known, so every key lands. The
/// Mac reports each step of a composition the same way. Mutation: forget the field's last report
/// with the oldest write.
#[test]
fn more_keys_than_remembered_writes_all_reach_the_draft() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let mut desk = Desk::new();
    let (panel, _, left) = back_to_the_dock(&mut desk);
    typed_on(&mut desk, panel, "kumo abc", left, ".defghijklmnop");
    assert_eq!(panel.draft.get_untracked(), "kumo abcdefghijklmnop");
}

/// A deletion and a paste made on the words the dock left with reach the draft as made, before
/// and after the takeover lands. Mutation: append an old-stamp edit's new text instead of
/// merging it.
#[test]
fn a_deletion_and_a_paste_on_old_words_reach_the_draft() {
    for settle in [false, true] {
        let runtime = Runtime::default();
        let _entered = runtime.enter();
        let mut desk = Desk::new();
        let (panel, _, left) = back_to_the_dock(&mut desk);
        if settle {
            desk.settle();
        }
        let _ = panel.edited_at("kumo ab", left);
        let _ = panel.edited_at("kumo ab, pasted words", left);
        desk.settle();
        assert_eq!(
            panel.draft.get_untracked(),
            "kumo ab, pasted words",
            "{settle}"
        );
    }
}

/// Words written over the field's and the field's own keys on the words it showed both stay: at
/// one place the write's go first, elsewhere each keeps its place, and two changes to the same
/// words keep the write's. Mutation: put the field's first at one place, or take either whole.
#[test]
fn an_old_edit_is_merged_with_the_words_written_since() {
    for (base, ours, theirs, merged) in [
        ("hello", "hello, late", "hellox", Some("hello, latex")),
        ("hello", "hello, late", "hell", Some("hell, late")),
        ("hello", "hello, late", "say hello", Some("say hello, late")),
        ("hello there", "there", "hello there!", Some("there!")),
        ("kumo a", "kumo abc", "kumo ad", Some("kumo abcd")),
        ("", "kumo", "d", Some("kumod")),
        ("héllo", "héllo wörld", "hé", Some("hé wörld")),
        ("hello", "help", "hellx", None),
    ] {
        assert_eq!(
            super::merged(base, ours, theirs).as_deref(),
            merged,
            "{base:?} {ours:?} {theirs:?}"
        );
    }
}

/// Enter made on older words sends nothing: the draft holds words the field doesn't show yet, and
/// they are on their way. Enter on the newest presses. Mutation: press whatever the stamp.
#[test]
fn an_enter_on_older_words_sends_nothing() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let mut desk = Desk::new();
    let (panel, _, shown) = handed_back(&mut desk);
    panel.submitted(shown, Seen::default());
    desk.settle();
    assert!(desk.pressed.is_empty(), "{:?}", desk.pressed.len());
    panel.submitted(panel.stamp(), Seen::default());
    desk.settle();
    assert!(
        matches!(desk.pressed.as_slice(), [BoxInput::Press { words, .. }] if words == "kumo abc")
    );
}

/// The dock's field shows `shown`, the window takes it and writes `written`, and the dock takes it
/// back. Returns the dock's box and the stamp its field still shows.
fn handed_back_with(desk: &mut Desk, shown: &str, written: &str) -> (BoxEditor, u64) {
    let panel = desk.mount();
    desk.show(panel, 0);
    assert!(panel.edited(shown));
    let window = desk.mount();
    desk.show(window, 1);
    assert!(window.edited(written));
    let stamp = panel.stamp();
    desk.show(panel, 0);
    assert_eq!(panel.draft.get_untracked(), written);
    (panel, stamp)
}

/// Several keys on the same old words, a Backspace among them, or each step of a Mac composition:
/// every one is merged from the words the field showed and the words written over them, so the
/// written words stay whole. Mutation: merge each key against the field's previous text and the
/// draft it already merged.
#[test]
fn a_second_key_on_old_words_keeps_the_written_words() {
    for (shown, written, keys, merged) in [
        ("hi", "hi there", &["hi ", "hi"][..], "hi there"),
        ("hel", "hello", &["hell", "hel"], "hello"),
        ("kumo a", "kumo abc", &["kumo ab", "kumo a"], "kumo abc"),
        ("x ", "x nice", &["x n", "x ni", "x 你"], "x nice你"),
    ] {
        let runtime = Runtime::default();
        let _entered = runtime.enter();
        let mut desk = Desk::new();
        let (panel, stamp) = handed_back_with(&mut desk, shown, written);
        for key in keys {
            let _ = panel.edited_at(key, stamp);
        }
        assert_eq!(panel.draft.get_untracked(), merged, "{keys:?}");
    }
}

/// A box that left was sent its own words again under a new stamp, then enters another task: a
/// key made on those re-sent words is the old conversation's and never reaches the task's draft.
/// Mutation: count only stamps up to the one it left with as another slot's.
#[test]
fn a_key_on_re_sent_words_never_reaches_another_tasks_draft() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let mut desk = Desk::new();
    let (panel, window, shown) = handed_back(&mut desk);
    desk.show(window, 1);
    assert!(!panel.edited_at("kumo ad", shown));
    desk.settle();
    let resent = panel.stamp();
    let task = SlotKey::Task(ThreadId(2));
    let _ = desk.custody.intent(Shown::Detail(task));
    desk.host = Host(0);
    panel.follow(Some((task, desk.custody.pane())));
    desk.settle();
    assert_eq!(panel.phase.get_untracked(), Phase::Writes);
    let _ = panel.edited_at("kumo abc secret", resent);
    desk.settle();
    assert_eq!(panel.draft.get_untracked(), "");
}

/// A key held while the box waits for one conversation's takeover is dropped when it enters
/// another before that lands: it never joins the other's words. Mutation: keep held keys across
/// an entry.
#[test]
fn keys_held_for_one_conversation_never_reach_the_next() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let mut desk = Desk::new();
    let (panel, _, left) = back_to_the_dock(&mut desk);
    assert!(!panel.edited_at("kumo abcd", left));
    let task = SlotKey::Task(ThreadId(2));
    let _ = desk.custody.intent(Shown::Detail(task));
    panel.follow(Some((task, desk.custody.pane())));
    desk.settle();
    assert_eq!(panel.phase.get_untracked(), Phase::Writes);
    assert_eq!(panel.draft.get_untracked(), "");
}

/// A takeover that held keys is answered as edited, so custody knows its field holds more than
/// the takeover's words: the window's late key after that never replaces the merged one, even when
/// the box leaves before that late write reaches it. Mutation: answer the takeover as untouched.
#[test]
fn a_takeover_with_held_keys_is_answered_as_edited() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let mut desk = Desk::new();
    let (panel, window, left) = back_to_the_dock(&mut desk);
    assert!(!panel.edited_at("kumo abcd", left));
    desk.settle();
    assert_eq!(panel.draft.get_untracked(), "kumo abcd");
    assert!(!window.edited_at("kumo abcx", window.stamp()));
    let Some(BoxInput::Late {
        source,
        words,
        typed,
    }) = desk.posted.borrow_mut().pop()
    else {
        panic!("the window posts late words");
    };
    assert!(
        desk.custody.late(source, words, typed).is_some(),
        "a late write"
    );
    panel.leave();
    desk.settle();
    desk.show(panel, 0);
    assert_eq!(panel.draft.get_untracked(), "kumo abcd");
}

/// The box enters a task, then enters it again under a new pane, before a key made on the
/// conversation it first left arrives. The key is that conversation's and never reaches the
/// task's draft, though the box last left the task. Mutation: judge whose words an edit was made
/// on by the box's last leave.
#[test]
fn a_key_on_the_first_conversations_words_never_reaches_a_task_entered_twice() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let mut desk = Desk::new();
    let field = desk.mount();
    desk.show(field, 0);
    assert!(field.edited("draft"));
    let shown = field.stamp();
    let task = SlotKey::Task(ThreadId(2));
    for _ in 0..2 {
        let _ = desk.custody.intent(Shown::Overview);
        let _ = desk.custody.intent(Shown::Detail(task));
        field.follow(Some((task, desk.custody.pane())));
        desk.settle();
    }
    assert_eq!(field.phase.get_untracked(), Phase::Writes);
    let _ = field.edited_at("draftx", shown);
    desk.settle();
    assert_eq!(field.draft.get_untracked(), "");
}

/// Keys held for a takeover are spent by it: a send's clear afterwards empties the draft, and the
/// keys don't come back. Mutation: keep held keys after the takeover.
#[test]
fn held_keys_are_spent_by_their_takeover() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let mut desk = Desk::new();
    let (panel, _, left) = back_to_the_dock(&mut desk);
    typed_on(&mut desk, panel, "kumo abc", left, "def");
    assert_eq!(panel.draft.get_untracked(), "kumo abcdef");
    panel.press(Seen::default());
    desk.settle();
    let Pressed::Send(permit) = desk.decide(Admission::Proceed) else {
        panic!("the press sends");
    };
    let clear = desk.custody.sent(permit, 1, "kumo abcdef".into()).clear;
    let told = BoxTold::Clear {
        write: clear.expect("the field is cleared"),
        sent: "kumo abcdef".into(),
    };
    assert_eq!(desk.editors.told(told), None);
    desk.settle();
    assert_eq!(panel.draft.get_untracked(), "");
}

/// A write the box applies ends the words old-stamp keys are merged from: after a send's clear, a
/// later key on the same old stamp joins the cleared draft, and the sent words never come back.
/// Mutation: keep the anchor across an applied write.
#[test]
fn an_applied_write_ends_the_words_old_keys_merge_from() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let mut desk = Desk::new();
    let (panel, stamp) = handed_back_with(&mut desk, "kumo a", "kumo abc");
    assert!(panel.edited_at("kumo ad", stamp));
    assert_eq!(panel.draft.get_untracked(), "kumo abcd");
    panel.press(Seen::default());
    desk.settle();
    let Pressed::Send(permit) = desk.decide(Admission::Proceed) else {
        panic!("the press sends");
    };
    let clear = desk.custody.sent(permit, 1, "kumo abcd".into()).clear;
    let told = BoxTold::Clear {
        write: clear.expect("the field is cleared"),
        sent: "kumo abcd".into(),
    };
    assert_eq!(desk.editors.told(told), None);
    desk.settle();
    assert_eq!(panel.draft.get_untracked(), "");
    let _ = panel.edited_at("kumo ade", stamp);
    assert!(!panel.draft.get_untracked().contains("kumo"));
}

/// A gone box's keys reach a taker that typed: the dock leaves "Kumo abc", the window takes it and
/// types "d", then the dock's field hears "f" and "g" before the first is answered, and "h" once
/// the window typed "x". Every key stays, once (OSC-1875 B2(2)), the dock's in front, as they were
/// pressed first (OSC-2172). Mutation: decline late words over typing, merge them from the draft, or
/// drop the keys heard while a late write is out.
#[test]
fn a_late_key_joins_a_taker_that_typed() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let mut desk = Desk::new();
    let panel = desk.mount();
    desk.show(panel, 0);
    assert!(panel.edited("Kumo abc"));
    let window = desk.mount();
    desk.show(window, 1);
    assert!(window.edited("Kumo abcd"));
    let stamp = panel.stamp();
    assert!(!panel.edited_at("Kumo abcf", stamp));
    assert!(!panel.edited_at("Kumo abcfg", stamp));
    desk.settle();
    assert_eq!(window.draft.get_untracked(), "Kumo abcfgd");
    assert!(window.edited("Kumo abcfgdx"));
    assert!(!panel.edited_at("Kumo abcfgh", stamp));
    desk.settle();
    assert_eq!(window.draft.get_untracked(), "Kumo abcfghdx");
    assert_eq!(desk.pressed.len(), 0, "late words press nothing");
}

/// A taker that typed and then entered a task before the dock's late key came: the key reaches
/// neither the task's draft nor the one the taker left. Mutation: merge late words whatever slot
/// or source the write names.
#[test]
fn a_late_key_never_reaches_another_conversation() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let mut desk = Desk::new();
    let panel = desk.mount();
    desk.show(panel, 0);
    assert!(panel.edited("Kumo abc"));
    let window = desk.mount();
    desk.show(window, 1);
    assert!(window.edited("Kumo abcd"));
    window.follow(Some((SlotKey::Task(ThreadId(2)), desk.custody.pane())));
    desk.settle();
    assert_eq!(window.draft.get_untracked(), "");
    assert!(!panel.edited_at("Kumo abcf", panel.stamp()));
    desk.settle();
    assert_eq!(window.draft.get_untracked(), "");
    desk.show(window, 1);
    assert_eq!(window.draft.get_untracked(), "Kumo abcd");
}

/// Late words land only at the generation their write names: one naming another, though it names
/// the box itself, is declined and changes nothing. Mutation: merge late words whatever generation
/// the write names.
#[test]
fn a_late_write_lands_only_at_the_generation_it_names() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let mut desk = Desk::new();
    let panel = desk.mount();
    desk.show(panel, 0);
    assert!(panel.edited("Kumo abc"));
    let window = desk.mount();
    desk.show(window, 1);
    assert!(window.edited("Kumo abcd"));
    assert!(!panel.edited_at("Kumo abcf", panel.stamp()));
    let Some(BoxInput::Late {
        source,
        words,
        typed,
    }) = desk.posted.borrow_mut().pop()
    else {
        panic!("the dock posts late words");
    };
    let mut write = desk
        .custody
        .late(source, words, typed)
        .expect("a late write");
    let elsewhere = write.generation;
    write.if_at = write.if_at.map(|at| Source {
        basis: elsewhere,
        ..at
    });
    assert_eq!(desk.editors.told(BoxTold::Write(write)), None);
    assert_eq!(window.draft.get_untracked(), "Kumo abcd");
    assert!(matches!(
        desk.posted.borrow().as_slice(),
        [BoxInput::Answered {
            answer: Answer::Declined(_),
            ..
        }]
    ));
}

/// The taker's native field for a late join that changes its text, which both desktops show the
/// same way: the selection mapped through the join, then keys typed over the selection. ASCII.
/// It says nothing of where a takeover leaves the caret, which the desktops differ on: each case
/// names its own.
struct Native {
    editor: BoxEditor,
    text: String,
    selection: (u32, u32),
}

impl Native {
    /// The field of a box that took its words, with `selection`.
    fn of(editor: BoxEditor, selection: (u32, u32)) -> Self {
        editor.delivery.with(|d| d.bound = true);
        Self {
            editor,
            text: editor.draft.get_untracked(),
            selection,
        }
    }

    /// Shows the box's staged write, as the field does at its turn.
    fn show(&mut self) {
        let value = self.editor.value()();
        let stage = value.stage.clone().expect("a staged write");
        assert!(stage.claim());
        self.selection = stage.join.expect("a join").selection(self.selection);
        self.text.clone_from(&value.text);
        self.editor.delivered(nsh_core::InputWrite {
            stamp: value.stamp,
            shown: true,
        });
    }

    fn types(&mut self, keys: &str) {
        for key in keys.chars() {
            let (start, end) = self.selection;
            let at = |unit: u32| usize::try_from(unit).unwrap();
            self.text
                .replace_range(at(start)..at(end), &key.to_string());
            self.selection = (start + 1, start + 1);
            let edit = nsh_core::StampedEdit {
                text: self.text.clone(),
                stamp: self.editor.stamp(),
                splice: Some(InputSplice {
                    start,
                    end,
                    inserted: 1,
                }),
            };
            assert!(self.editor.native_edit(&edit), "{key:?}");
        }
    }
}

/// The panel leaves `base` and the window takes it. The window's field, its caret at `caret`,
/// types `first`, then the panel's late texts arrive one by one and are shown, then the field
/// types `then`.
fn typed_across_a_move(base: &str, caret: u32, first: &str, late: &[&str], then: &str) -> String {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let mut desk = Desk::new();
    let panel = desk.mount();
    desk.show(panel, 0);
    assert!(panel.edited(base));
    let window = desk.mount();
    desk.show(window, 1);
    let left = panel.stamp();
    let mut field = Native::of(window, (caret, caret));
    field.types(first);
    for text in late {
        assert!(!panel.edited_at(text, left));
        desk.settle();
        field.show();
        desk.settle();
    }
    field.types(then);
    assert_eq!(
        window.draft.get_untracked(),
        field.text,
        "the box and its field agree"
    );
    field.text
}

/// A key the panel heard after it left was pressed before any key of the window's, so the
/// window's next keys go behind it: a caret where late words go in ends past them (OSC-2171: on
/// the Windows desk a "9" pressed 5 ms after the click read 13 places late, "006 0070 0071
/// 00972"). Mutation: leave the caret in front of a late key that lands at it.
#[test]
fn a_late_key_reads_before_what_the_taker_types_next() {
    // The caret at the end, nothing typed yet: the case seen.
    assert_eq!(
        typed_across_a_move("006", 3, "", &["0069"], " 0070"),
        "0069 0070"
    );
    // Two late keys.
    assert_eq!(
        typed_across_a_move("006", 3, "", &["0069", "0069 "], "0070"),
        "0069 0070"
    );
    // A late Backspace takes its letter, and the caret follows the text.
    assert_eq!(typed_across_a_move("0069", 4, "", &["006"], "8"), "0068");
    assert_eq!(typed_across_a_move("0069", 4, " ", &["006"], "0"), "006 0");
}

/// The window may type before a key from before the move arrives: the key still reads first, as it
/// was pressed first (OSC-2172). Mutation: put every late word behind the window's ("006 00970").
#[test]
fn a_late_key_reads_before_what_the_taker_already_typed() {
    assert_eq!(
        typed_across_a_move("006", 3, " 00", &["0069"], "70"),
        "0069 0070"
    );
    // Two late keys.
    assert_eq!(
        typed_across_a_move("006", 3, "00", &["0069", "0069 "], "70"),
        "0069 0070"
    );
    // Both in front of words that stay.
    assert_eq!(
        typed_across_a_move("00 70", 2, "8", &["006 70"], "9"),
        "00689 70"
    );
}

/// Late words that replace others aren't typed at a place, so a caret in front of the replaced
/// words stays in front of the new ones and the window's own run of keys stays whole, whenever
/// the late words arrive. Mutation: move a caret past a replacement that starts at it ("aXyzc",
/// "ayXzc").
#[test]
fn a_late_replacement_leaves_the_takers_keys_together() {
    // The panel's "b" became "X"; the window, its caret in front of "b", types "yz".
    for (first, then) in [("", "yz"), ("y", "z"), ("yz", "")] {
        assert_eq!(
            typed_across_a_move("abc", 1, first, &["aXc"], then),
            "ayzXc",
            "{first:?}"
        );
    }
}

/// Chat comes back to the dock it left for the window. The dock's field takes keys at once, on
/// the words it left with, before its box takes the draft back. They reach the window as late
/// words but were pressed after the window's own, so they stay behind them, also when one arrives
/// just after the dock is admitted. Mutations: put late words in front of the taker's at the same
/// place ("acb"); call them the dock's own only until it is admitted.
#[test]
fn a_key_on_the_returning_dock_follows_the_windows_words() {
    for admitted in [false, true] {
        let runtime = Runtime::default();
        let _entered = runtime.enter();
        let mut desk = Desk::new();
        let panel = desk.mount();
        desk.show(panel, 0);
        assert!(panel.edited("a"));
        let window = desk.mount();
        desk.show(window, 1);
        let mut field = Native::of(window, (1, 1));
        field.types("b");
        panel.dock_opening(Some(SlotKey::Kumo));
        if admitted {
            panel.dock_admitted(Some(SlotKey::Kumo));
        }
        assert!(panel.dock_hears(SlotKey::Kumo));
        assert!(!panel.edited("ac"));
        desk.settle();
        field.show();
        desk.settle();
        assert_eq!(window.draft.get_untracked(), "abc", "{admitted}");
        desk.show(panel, 0);
        assert_eq!(panel.draft.get_untracked(), "abc", "{admitted}");
    }
}

/// The dock's return is refused as its pane changes, with a key heard while it waited. The key
/// arrives again in the field's next words and reads once. Mutation: keep the refused entry's key
/// for the next one ("kumo abcded").
#[test]
fn a_key_heard_through_a_refused_return_reads_once() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let mut desk = Desk::new();
    let panel = desk.mount();
    desk.show(panel, 0);
    assert!(panel.edited("kumo abc"));
    let window = desk.mount();
    desk.show(window, 1);
    let left = panel.stamp();
    panel.dock_opening(Some(SlotKey::Kumo));
    let stale = desk.custody.pane();
    let _ = desk.custody.intent(Shown::Overview);
    let _ = desk.custody.intent(Shown::Chat);
    desk.host = Host(0);
    panel.follow(Some((SlotKey::Kumo, stale)));
    assert!(!panel.edited_at("kumo abcd", left));
    desk.settle();
    assert_eq!(panel.phase.get_untracked(), Phase::Gone, "refused");
    assert!(!panel.edited_at("kumo abcde", left));
    desk.settle();
    desk.show(panel, 0);
    assert_eq!(panel.draft.get_untracked(), "kumo abcde");
}

/// The key the dock heard while it waited is the last one, and its return is refused, once or
/// twice. Chat has it when the dock does come back, behind the window's own and once (OSC-2182),
/// also when the panel opened on another tab before, which sends its field the words again.
/// Mutations: drop it with the refused entry ("kumo abcX"); hold it for the next one too ("kumo
/// abcXdd"); know the words only by the stamp they were left at.
#[test]
fn the_last_key_before_a_refused_return_stays_in_chat() {
    for (resent, heard, left) in [
        (false, &[Some("kumo abcd")][..], "kumo abcXd"),
        (false, &[Some("kumo abcd"), None], "kumo abcXd"),
        (
            false,
            &[Some("kumo abcd"), Some("kumo abcde")],
            "kumo abcXde",
        ),
        (true, &[Some("kumo abcd")], "kumo abcXd"),
        (
            true,
            &[Some("kumo abcd"), Some("kumo abcde")],
            "kumo abcXde",
        ),
    ] {
        let runtime = Runtime::default();
        let _entered = runtime.enter();
        let mut desk = Desk::new();
        let panel = desk.mount();
        desk.show(panel, 0);
        assert!(panel.edited("kumo abc"));
        let window = desk.mount();
        desk.show(window, 1);
        assert!(window.edited("kumo abcX"));
        if resent {
            // The panel opened on another tab meanwhile.
            panel.dock_opening(None);
        }
        let shown = panel.stamp();
        panel.dock_opening(Some(SlotKey::Kumo));
        desk.host = Host(0);
        for text in heard {
            let stale = desk.custody.pane();
            let _ = desk.custody.intent(Shown::Overview);
            let _ = desk.custody.intent(Shown::Chat);
            panel.follow(Some((SlotKey::Kumo, stale)));
            if let Some(text) = text {
                assert!(!panel.edited_at(text, shown));
            }
            desk.settle();
            assert_eq!(panel.phase.get_untracked(), Phase::Gone, "refused");
        }
        desk.show(panel, 0);
        assert_eq!(panel.draft.get_untracked(), left, "{resent} {heard:?}");
    }
}

/// A key on the field the entry emptied isn't an edit of the words it left, and never replaces them,
/// before the refusal or after. Mutation: forward every key the wait held.
#[test]
fn a_refused_return_forwards_nothing_typed_on_its_emptied_field() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let mut desk = Desk::new();
    let (panel, window, _) = back_to_the_dock(&mut desk);
    let _ = desk.custody.intent(Shown::Overview);
    let _ = desk.custody.intent(Shown::Chat);
    for phase in [Phase::Waiting, Phase::Gone] {
        assert_eq!(panel.phase.get_untracked(), phase);
        assert!(!panel.edited("x"));
        desk.settle();
        assert_eq!(window.draft.get_untracked(), "kumo abc", "{phase:?}");
    }
}

/// The dock left a task, whose words its field is sent again as it opens on Chat. A key on them
/// while the entry waits reaches neither draft. Mutation: count any stamp since the leave as Chat's.
#[test]
fn a_refused_return_forwards_nothing_typed_on_a_tasks_words() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let mut desk = Desk::new();
    let task = SlotKey::Task(ThreadId(2));
    let _ = desk.custody.intent(Shown::Detail(task));
    let panel = desk.mount();
    panel.follow(Some((task, desk.custody.pane())));
    desk.settle();
    assert!(panel.edited("task"));
    let _ = desk.custody.intent(Shown::Chat);
    let window = desk.mount();
    desk.show(window, 1);
    assert!(window.edited("kumo abc"));
    panel.follow(None);
    panel.dock_opening(Some(SlotKey::Kumo));
    let resent = panel.stamp();
    let stale = desk.custody.pane();
    let _ = desk.custody.intent(Shown::Overview);
    let _ = desk.custody.intent(Shown::Chat);
    panel.follow(Some((SlotKey::Kumo, stale)));
    assert!(!panel.edited_at("task secret", resent));
    desk.settle();
    assert_eq!(panel.phase.get_untracked(), Phase::Gone, "refused");
    assert_eq!(window.draft.get_untracked(), "kumo abc");
    let _ = desk.custody.intent(Shown::Detail(task));
    panel.follow(Some((task, desk.custody.pane())));
    desk.settle();
    assert_eq!(panel.draft.get_untracked(), "task");
}

/// The same with a field that still shows the words it sent: they don't come back with the key,
/// unless an edit typed them again. Mutation: forward the key without what it replaced.
#[test]
fn a_key_kept_through_a_refused_entry_brings_no_sent_words() {
    let cases = [("a picnic!", 8, 1, "!"), ("a picnics", 0, 9, "a picnics")];
    for (text, start, inserted, left) in cases {
        let runtime = Runtime::default();
        let _entered = runtime.enter();
        let mut desk = Desk::new();
        let (field, new, clear) = new_task_sent(&mut desk, "a picnic", CLOUD);
        desk.editors.told(clear);
        let shown = field.stamp();
        let _ = desk.custody.intent(Shown::Overview);
        let stale = desk.custody.pane();
        let _ = desk.custody.intent(Shown::Detail(new));
        field.follow(Some((new, stale)));
        assert!(!field.native_edit(&nsh_core::StampedEdit {
            text: text.into(),
            stamp: shown,
            splice: Some(InputSplice {
                start,
                end: 8,
                inserted,
            }),
        }));
        desk.settle();
        assert_eq!(field.phase.get_untracked(), Phase::Gone, "refused");
        field.follow(Some((new, desk.custody.pane())));
        desk.settle();
        assert_eq!(field.draft.get_untracked(), left);
    }
}

/// The box left before its field showed a clear. The words it's sent again are already without the
/// sent ones, so a key on those takes nothing more off; a key queued from the stamp it left at still
/// has them, and leaves them behind. Mutations: take the sent words off every late text ("pple!");
/// forget them once the words are sent again ("a apple").
#[test]
fn sent_words_come_off_only_the_stamp_that_still_shows_them() {
    for (queued, waits) in [(false, true), (false, false), (true, true), (true, false)] {
        let runtime = Runtime::default();
        let _entered = runtime.enter();
        let mut desk = Desk::new();
        let (panel, older) = handed_back_with(&mut desk, "b", "a");
        let shown = panel.stamp();
        panel.delivery.with(|d| d.bound = true);
        panel.press(Seen::default());
        desk.settle();
        let Pressed::Send(permit) = desk.decide(Admission::Proceed) else {
            panic!("the press sends");
        };
        let write = desk.custody.sent(permit, 1, "a".into()).clear.unwrap();
        let sent = "a".into();
        desk.editors.told(BoxTold::Clear { write, sent });
        let typed = |stamp, text: &str, at, inserted| {
            panel.native_edit(&nsh_core::StampedEdit {
                text: text.into(),
                stamp,
                splice: Some(InputSplice {
                    start: at,
                    end: at,
                    inserted,
                }),
            })
        };
        assert!(queued || typed(shown, "a apple", 1, 6));
        let window = desk.mount();
        desk.show(window, 1);
        desk.host = Host(0);
        if queued {
            assert!(!typed(older, "bc", 1, 1));
        } else {
            panel.dock_opening(None);
        }
        let resent = panel.stamp();
        assert!(resent > shown, "sent the words again");
        if !queued {
            panel.dock_opening(Some(SlotKey::Kumo));
        }
        if waits {
            let stale = desk.custody.pane();
            let _ = desk.custody.intent(Shown::Overview);
            let _ = desk.custody.intent(Shown::Chat);
            panel.follow(Some((SlotKey::Kumo, stale)));
        }
        let left = if queued {
            assert!(!typed(shown, "a apple", 1, 6));
            "apple"
        } else {
            assert!(!typed(resent, "apple!", 5, 1));
            "apple!"
        };
        desk.settle();
        assert_eq!(panel.phase.get_untracked(), Phase::Gone, "refused");
        assert_eq!(window.draft.get_untracked(), left, "{queued} {waits}");
    }
}

/// The returning dock hears a key, then opens a task instead, before its entry, before the answer
/// or once the window has been asked for the draft. Chat keeps the key, behind the window's.
/// Mutations: hold the key for the dock's own takeover; drop it with the entry it waited on.
#[test]
fn a_returning_docks_key_stays_in_chat_when_it_opens_a_task() {
    for (waits, asked) in [(false, false), (false, true), (true, false)] {
        let runtime = Runtime::default();
        let _entered = runtime.enter();
        let mut desk = Desk::new();
        let panel = desk.mount();
        desk.show(panel, 0);
        assert!(panel.edited("a"));
        let window = desk.mount();
        desk.show(window, 1);
        assert!(window.edited("ab"));
        panel.dock_opening(Some(SlotKey::Kumo));
        let shown = panel.stamp();
        desk.host = Host(0);
        if waits {
            panel.follow(Some((SlotKey::Kumo, desk.custody.pane())));
        }
        assert!(!panel.edited_at("ac", shown));
        if asked {
            panel.follow(Some((SlotKey::Kumo, desk.custody.pane())));
            assert!(desk.round());
            assert_eq!(window.phase.get_untracked(), Phase::Gone);
        }
        let task = SlotKey::Task(ThreadId(2));
        let _ = desk.custody.intent(Shown::Detail(task));
        panel.follow(Some((task, desk.custody.pane())));
        desk.settle();
        assert_eq!(panel.draft.get_untracked(), "", "{waits} {asked}");
        let _ = desk.custody.intent(Shown::Chat);
        let chat = desk.mount();
        desk.show(chat, 1);
        assert_eq!(chat.draft.get_untracked(), "abc", "{waits} {asked}");
    }
}

/// The window and the returning dock change the same letter. The window's stays and the dock's
/// whole version waits behind Restore. Mutation: drop the dock's version.
#[test]
fn a_returning_docks_conflict_waits_behind_restore() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let mut desk = Desk::new();
    let panel = desk.mount();
    desk.show(panel, 0);
    assert!(panel.edited("abc"));
    let window = desk.mount();
    desk.show(window, 1);
    assert!(window.edited("aYc"));
    panel.dock_opening(Some(SlotKey::Kumo));
    assert!(!panel.edited("aXc"));
    desk.settle();
    assert_eq!(window.draft.get_untracked(), "aYc");
    let restored = (desk.custody)
        .restore(window.at.get().unwrap(), "aYc")
        .expect("the dock's version waits");
    assert_eq!(restored.words.as_str(), "aXc\n\naYc");
}

/// The same with the caret away from the end. A late key at the caret, with text after it, still
/// goes in front of the next key; one elsewhere leaves the caret on its letters; and a selection
/// that ends where late words go in doesn't grow to take them. Mutation: as the first.
#[test]
fn a_late_key_keeps_the_takers_caret_and_selection_on_their_letters() {
    let moved = |base: &str, selection, late: &str| {
        let runtime = Runtime::default();
        let _entered = runtime.enter();
        let mut desk = Desk::new();
        let panel = desk.mount();
        desk.show(panel, 0);
        assert!(panel.edited(base));
        let window = desk.mount();
        desk.show(window, 1);
        let mut field = Native::of(window, selection);
        assert!(!panel.edited_at(late, panel.stamp()));
        desk.settle();
        field.show();
        desk.settle();
        let selection = field.selection;
        field.types("9");
        (selection, field.text)
    };
    // The panel's caret was after "00", and so is the window's.
    assert_eq!(
        moved("00 0070", (2, 2), "006 0070"),
        ((3, 3), "0069 0070".to_owned())
    );
    // The window's caret is in front of where the late key goes.
    assert_eq!(moved("06", (1, 1), "060"), ((1, 1), "0960".to_owned()));
    // A selection up to the late key's place stays as it is, and typing replaces only it.
    assert_eq!(moved("006", (0, 3), "0060"), ((0, 3), "90".to_owned()));
    // One that starts there keeps its letters.
    assert_eq!(
        moved("00 70", (2, 5), "006 70"),
        ((3, 6), "0069".to_owned())
    );
}

/// The window composes as the late key is on its way: the late write waits for the composition to
/// end and touches nothing until then. The key was pressed first, so it then goes in front of what
/// the composition left at the same place, and the caret stays behind both. Mutations: join while
/// the window composes; leave the key behind ("006x90").
#[test]
fn a_late_key_that_waited_for_a_composition_leaves_the_caret_past_it() {
    let runtime = Runtime::default();
    let _entered = runtime.enter();
    let mut desk = Desk::new();
    let panel = desk.mount();
    desk.show(panel, 0);
    assert!(panel.edited("006"));
    let window = desk.mount();
    desk.show(window, 1);
    let mut field = Native::of(window, (3, 3));
    window.begin_composition();
    assert!(!panel.edited_at("0069", panel.stamp()));
    desk.settle();
    assert!(window.value()().stage.is_none(), "nothing lands meanwhile");
    assert_eq!(window.draft.get_untracked(), "006");
    // Neither desktop's field says what a composition replaced.
    field.text.push('x');
    field.selection = (4, 4);
    assert!(!window.native_edit(&nsh_core::StampedEdit {
        text: field.text.clone(),
        stamp: window.stamp(),
        splice: None,
    }));
    assert!(window.end_composition());
    field.show();
    desk.settle();
    field.types("0");
    assert_eq!(field.text, "0069x0");
    assert_eq!(window.draft.get_untracked(), "0069x0");
}
