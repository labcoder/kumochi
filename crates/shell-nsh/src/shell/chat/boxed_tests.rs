//! The message box through input custody, driven at the pump: a box mounts as an editor, its
//! press sends a claimed turn, and the words come home by custody's rules alone.

use kumochi_protocol::message::{
    AccountView, AppName, ClaudeCodeView, ConnectionKind, ConnectionsView, ErrorKey, KeyView,
    LocalModelId, LocalServer, LocalServerState, LocalServerView, LoopbackAddress, UserError,
};
use kumochi_shell_core::custody::{
    Answer, EditorId, Entered, Facts, Kind, Offer, Pane, Pressed, Reader, Source, Typed, Why, Write,
};

use super::stop::typed_state;
use super::*;
use crate::platform::shell::chat::TasksInput;
use crate::platform::shell::chat::attach::Seen;
use crate::platform::shell::chat::boxed::{BoxInput, BoxTold};

#[path = "interruption_tests.rs"]
mod interruptions;

const MARK: &str = "kumochi-box-sentinel";

impl Opened {
    pub(super) fn boxed(&mut self, input: BoxInput) -> Vec<BoxTold> {
        self.ask(Input::Box(input));
        self.box_told()
    }

    /// The offer of the question shown now, which its buttons answer.
    pub(super) fn offer(&self) -> Option<Offer> {
        self.shell.asking_offer_for_tests()
    }

    pub(super) fn box_told(&mut self) -> Vec<BoxTold> {
        self.step()
            .1
            .into_iter()
            .map(|Told::Box(told)| told)
            .collect()
    }

    /// Mounts box `editor` on the slot the pump projects and applies its takeover.
    pub(super) fn mount(&mut self, editor: u64) -> (Source, String) {
        let (slot, pane) = self.projected().expect("a box shows");
        let editor = EditorId(editor);
        let told = self.boxed(BoxInput::Enter { editor, slot, pane });
        let [
            BoxTold::Entered {
                entered: Entered::Took { write, .. },
                ..
            },
        ] = told.as_slice()
        else {
            panic!("the box takes its slot: {told:?}");
        };
        (self.apply(write), write.words.as_str().to_owned())
    }

    fn projected(&mut self) -> Option<(SlotKey, Pane)> {
        drop(self.step());
        self.shell.box_slot_for_tests()
    }

    /// The field applies `write` and says so.
    pub(super) fn apply(&mut self, write: &Write) -> Source {
        let at = Source {
            editor: write.editor,
            basis: write.generation,
            edits: 0,
        };
        assert!(
            self.boxed(BoxInput::Answered {
                id: write.id,
                answer: Answer::Applied(at),
            })
            .is_empty()
        );
        at
    }

    /// Types `words` into an empty field at `source` and presses Enter; returns the sent words'
    /// clear, applied.
    fn sent(&mut self, source: Source, words: &str) -> Source {
        let typed = Source {
            edits: source.edits + 1,
            ..source
        };
        let told = self.boxed(BoxInput::Press {
            seen: Seen::default(),
            source: typed,
            words: words.into(),
        });
        let [BoxTold::Clear { write, sent }] = told.as_slice() else {
            panic!("a sent press clears its field: {told:?}");
        };
        assert_eq!(sent, words);
        assert_eq!(write.if_at, Some(typed));
        self.apply(write)
    }
}

fn texts(frames: &[DataToBrain]) -> Vec<(u32, &str)> {
    frames
        .iter()
        .map(|frame| match frame {
            DataToBrain::TextSubmit { turn, text, .. }
            | DataToBrain::ReplaceTask { turn, text, .. } => (*turn, text.as_str()),
            other => panic!("{other:?}"),
        })
        .collect()
}

fn refused(chat: &mut Opened, turn: u32, thread: u64) {
    let _ = chat.shell.apply(LinkEvent::TurnRefused {
        generation: 1,
        turn,
        thread: Some(ThreadId(thread)),
        reason: None,
    });
}

#[test]
fn a_press_sends_a_claimed_turn_and_a_refusal_refills_the_untouched_field_once() {
    let mut chat = chat_open();
    let (field, draft) = chat.mount(1);
    assert_eq!(draft, "");
    let cleared = chat.sent(field, "hello");
    assert_eq!(texts(&chat.turns()), [(1, "hello")]);
    refused(&mut chat, 1, 1);
    let (_, told) = chat.step();
    let [Told::Box(BoxTold::Write(write))] = told.as_slice() else {
        panic!("only custody gives the words back: {told:?}");
    };
    assert_eq!(write.words.as_str(), "hello");
    assert_eq!(write.if_at, Some(cleared));
}

#[test]
fn a_refusal_after_a_switch_still_comes_home_to_kumos_box() {
    let mut chat = chat_open();
    let (field, _) = chat.mount(1);
    let cleared = chat.sent(field, "for kumo");
    assert!(chat.shell.chat.runs_mut().select_thread(Some(ThreadId(9))));
    refused(&mut chat, 1, 1);
    let told = chat.box_told();
    let [BoxTold::Write(write)] = told.as_slice() else {
        panic!("{told:?}");
    };
    assert_eq!(
        (write.editor, write.words.as_str()),
        (cleared.editor, "for kumo")
    );
}

#[test]
fn a_new_pair_with_no_close_heard_brings_the_old_pairs_turn_home_and_the_next_press_sends() {
    let mut chat = chat_open();
    let (field, _) = chat.mount(1);
    let cleared = chat.sent(field, "lost");
    drop(chat.turns());
    let _ = chat.shell.apply(LinkEvent::Connected(session(2)));
    let _ = chat.shell.apply(settings_at(2, DockPosition::Center));
    let told = chat.box_told();
    let [BoxTold::Write(write)] = told.as_slice() else {
        panic!("delivery unknown, back in the untouched field: {told:?}");
    };
    assert_eq!(write.words.as_str(), "lost");
    assert_eq!(write.if_at, Some(cleared));
    let restored = chat.apply(write);
    let told = chat.boxed(BoxInput::Press {
        seen: Seen::default(),
        source: restored,
        words: "lost".into(),
    });
    assert!(
        matches!(told.as_slice(), [BoxTold::Clear { .. }]),
        "the new pair takes a press: {told:?}"
    );
}

/// Words a lost brain never answered for, back in a box left alone, say their delivery is unknown,
/// whether that box was up or not, until they are edited. Mutation: give them back with no reason.
#[test]
fn untouched_words_back_from_a_lost_brain_say_their_delivery_is_unknown() {
    for away in [false, true] {
        let mut chat = chat_open();
        let (field, _) = chat.mount(1);
        let cleared = chat.sent(field, "hello");
        if away {
            let words = String::new().into();
            let source = cleared;
            assert!(chat.boxed(BoxInput::Leave { source, words }).is_empty());
        }
        let _ = chat.shell.apply(LinkEvent::State(LinkState::Reconnecting));
        let told = chat.box_told();
        let source = if away {
            assert!(told.is_empty(), "no box to write to: {told:?}");
            let (source, words) = chat.mount(2);
            assert_eq!(words, "hello");
            source
        } else {
            assert_eq!(written(&told), ["hello"]);
            let [BoxTold::Write(write)] = told.as_slice() else {
                panic!("{told:?}");
            };
            chat.apply(write)
        };
        let unknown = Some(Text::TurnDeliveryUnknown.into());
        let says = chat.shell.box_says_for_tests();
        assert_eq!(says, (unknown, None), "away {away}: no Restore too");
        let source = Source { edits: 1, ..source };
        let words = "hello again".into();
        assert!(chat.boxed(BoxInput::Leave { source, words }).is_empty());
        assert_eq!(chat.mount(3).1, "hello again");
        let says = chat.shell.box_says_for_tests();
        assert_eq!(says, (None, None), "away {away}: edited");
    }
}

/// The pipes are read apart, so an answer may be read before its run's name. It isn't counted then, and
/// with the rest lost the saved words come back once, saying their delivery is unknown: never that they
/// weren't sent, nor nothing at all.
#[test]
fn words_answered_before_their_run_is_named_come_back_as_delivery_unknown() {
    let mut chat = chat_open();
    let (field, _) = chat.mount(1);
    let _ = chat.sent(field, MARK);
    chat.shell.session.as_ref().expect("pair 1 is up").close();
    let _ = chat.shell.native(NativeEvent::Tick, Instant::now());
    let _ = chat.shell.apply(data(DataToShell::AssistantText {
        run: RunId(5),
        delta: "an answer".into(),
    }));
    let _ = chat.shell.apply(typed_state(5, 1, Phase::Thinking));
    let _ = chat.shell.apply(LinkEvent::State(LinkState::Reconnecting));
    let told = chat.box_told();
    assert_eq!(times_back(&told), 1, "{told:?}");
    let [BoxTold::Write(write)] = told.as_slice() else {
        panic!("the words come back: {told:?}");
    };
    chat.apply(write);
    let unknown = Some(Text::TurnDeliveryUnknown.into());
    assert_eq!(chat.shell.box_says_for_tests(), (unknown, None));
    assert_eq!(
        texts(&chat.turns()),
        [(1, MARK)],
        "nothing is sent by itself"
    );
}

/// The brain's word that it didn't keep a typed turn outlives the brain: lost before the failure that
/// goes with it, the words come back once as not sent, whether their box is up, away or its pair closed
/// first, and after a clear the brain refused. An unanswered clear may have happened, so it still takes
/// them. Mutations: wait for the failure; bring back words an unanswered clear took.
#[test]
fn words_the_brain_never_kept_come_back_as_not_sent_when_it_is_lost_before_the_failure() {
    use kumochi_protocol::message::ClearChatOutcome;

    for (away, closed, clear) in [
        (false, false, None),
        (true, false, None),
        (false, true, None),
        (false, false, Some(Some(ClearChatOutcome::Busy))),
        (false, false, Some(None)),
    ] {
        let case = format!("away {away}, closed {closed}, clear {clear:?}");
        let mut chat = chat_open();
        let (field, _) = chat.mount(1);
        let source = chat.sent(field, "hello");
        assert_eq!(texts(&chat.turns()), [(1, "hello")], "{case}");
        let _ = chat.shell.apply(typed_state(5, 1, Phase::Thinking));
        if away {
            let words = String::new().into();
            assert!(chat.boxed(BoxInput::Leave { source, words }).is_empty());
        }
        if closed {
            chat.shell.session.as_ref().expect("pair 1 is up").close();
            let _ = chat.shell.native(NativeEvent::Tick, Instant::now());
        }
        if let Some(outcome) = clear {
            let asked = chat.shell.chat.runs_mut().confirm_clear_main_chat(|_| true);
            assert_eq!(asked, Ok(()), "{case}");
            if let Some(outcome) = outcome {
                let _ = chat.shell.apply(LinkEvent::MainChatCleared {
                    generation: 1,
                    request: 1,
                    thread: ThreadId(1),
                    outcome,
                });
            }
        }
        let _ = chat.shell.apply(LinkEvent::TurnKept {
            generation: 1,
            run: RunId(5),
            kept: false,
        });
        let told = chat.box_told();
        assert!(told.is_empty(), "{case}: the failure says why: {told:?}");
        let _ = chat.shell.apply(LinkEvent::State(LinkState::Reconnecting));
        let told = chat.box_told();
        if clear == Some(None) {
            assert!(told.is_empty(), "{case}: {told:?}");
            assert_eq!(chat.shell.box_says_for_tests(), (None, None), "{case}");
            continue;
        }
        if away {
            assert!(told.is_empty(), "{case}: no box to write to: {told:?}");
            assert_eq!(chat.mount(2).1, "hello", "{case}");
        } else {
            let [BoxTold::Write(write)] = told.as_slice() else {
                panic!("{case}: the words come back: {told:?}");
            };
            assert_eq!(write.words.as_str(), "hello", "{case}");
            chat.apply(write);
        }
        let says = chat.shell.box_says_for_tests();
        assert_eq!(says, (Some(Text::TurnNotSent.into()), None), "{case}");
        let _ = chat.shell.apply(LinkEvent::Connected(session(2)));
        let _ = chat.shell.apply(settings_at(2, DockPosition::Center));
        assert_eq!(written(&chat.box_told()), [""; 0], "{case}: only once");
        assert_eq!(texts(&chat.turns()), [], "{case}: nothing sent by itself");
    }
}

/// A hold the brain said it didn't keep, then lost before the failure, says it wasn't sent too: once in
/// the peek, and in the box its words came back to.
#[test]
fn held_words_the_brain_never_kept_say_not_sent_when_it_is_lost_before_the_failure() {
    let mut chat = chat_open();
    let _ = chat.mount(1);
    hold_tests::thinking_in_chat(&mut chat.shell);
    held_words(&mut chat, MARK);
    let _ = chat.shell.apply(LinkEvent::TurnKept {
        generation: 1,
        run: RunId(5),
        kept: false,
    });
    let _ = chat.shell.apply(LinkEvent::State(LinkState::Reconnecting));
    let told = chat.box_told();
    let [BoxTold::Fill(write)] = told.as_slice() else {
        panic!("the words come home as one fill: {told:?}");
    };
    assert_eq!(write.words.as_str(), MARK);
    chat.apply(write);
    assert_eq!(hold_says(&chat), Some(Text::HoldLostRestored));
    let says = chat.shell.box_says_for_tests();
    assert_eq!(says, (Some(Text::HoldLostRestored.into()), None));
}

/// Words that may be delivered say so once restored too, though a lost hold's picture went with words
/// that joined them behind Restore. Mutation: say only that the picture wasn't kept.
#[test]
fn restored_words_that_may_be_delivered_say_so_over_a_lost_picture() {
    let mut chat = chat_open();
    let (field, _) = chat.mount(1);
    let cleared = chat.sent(field, "hello");
    let _ = chat.shell.apply(LinkEvent::State(LinkState::Reconnecting));
    let told = chat.box_told();
    let [BoxTold::Write(write)] = told.as_slice() else {
        panic!("the words come back: {told:?}");
    };
    let source = Source {
        edits: 1,
        ..cleared
    };
    let (id, answer) = (write.id, Answer::Declined(source));
    assert!(chat.boxed(BoxInput::Answered { id, answer }).is_empty());
    (chat.shell.chat).custody(|custody| custody.picture_lost(SlotKey::Kumo));
    let field = "typed".into();
    let told = chat.boxed(BoxInput::Restore { source, field });
    let [BoxTold::Write(write)] = told.as_slice() else {
        panic!("the item goes into the field: {told:?}");
    };
    chat.apply(write);
    let unknown = Some(Text::TurnDeliveryUnknown.into());
    assert_eq!(chat.shell.box_says_for_tests(), (unknown, None));
}

/// Clearing Kumo's chat keeps words a lost brain gave back, but no longer sends the person to check a
/// history that is gone. A clear the brain refused leaves the line. Mutations: leave the line; take it
/// at a refusal.
#[test]
fn a_cleared_chat_no_longer_says_to_check_its_history() {
    use kumochi_protocol::message::ClearChatOutcome;

    for (outcome, stays) in [
        (ClearChatOutcome::Busy, true),
        (ClearChatOutcome::CleanupPending { last_run: None }, false),
    ] {
        let mut chat = chat_open();
        let (field, _) = chat.mount(1);
        let _ = chat.sent(field, "hello");
        let _ = chat.shell.apply(LinkEvent::State(LinkState::Reconnecting));
        let told = chat.box_told();
        let [BoxTold::Write(write)] = told.as_slice() else {
            panic!("the words come back: {told:?}");
        };
        let source = chat.apply(write);
        let _ = chat.shell.apply(LinkEvent::Connected(session(2)));
        let _ = chat.shell.apply(settings_at(2, DockPosition::Center));
        let unknown = Some(Text::TurnDeliveryUnknown.into());
        assert_eq!(chat.shell.box_says_for_tests(), (unknown, None));
        let asked = chat.shell.chat.runs_mut().confirm_clear_main_chat(|_| true);
        assert_eq!(asked, Ok(()));
        let _ = chat.shell.apply(LinkEvent::MainChatCleared {
            generation: 2,
            request: 1,
            thread: ThreadId(1),
            outcome,
        });
        drop(chat.step());
        let says = chat.shell.box_says_for_tests();
        assert_eq!(says, (unknown.filter(|_| stays), None), "stays {stays}");
        let words = "hello".into();
        assert!(chat.boxed(BoxInput::Leave { source, words }).is_empty());
        assert_eq!(chat.mount(2).1, "hello", "the words stay");
    }
}

/// The words `told` writes into a field.
fn written(told: &[BoxTold]) -> Vec<&str> {
    (told.iter())
        .filter_map(|told| match told {
            BoxTold::Write(write) => Some(write.words.as_str()),
            _ => None,
        })
        .collect()
}

/// Says whether the brain kept run 5's turn; one it didn't keep then fails.
#[expect(clippy::fn_params_excessive_bools, reason = "the wire's own flag")]
fn settled(chat: &mut Opened, kept: bool) {
    let _ = chat.shell.apply(LinkEvent::TurnKept {
        generation: 1,
        run: RunId(5),
        kept,
    });
    if !kept {
        let _ = chat.shell.apply(typed_state(5, 1, Phase::Failed));
    }
}

/// Esc never throws a sent message away: its words come back if the brain refuses it, never kept it
/// or is lost before it says, and stay in the chat once it did. Mutation: end the claim at Esc.
#[test]
fn a_stopped_messages_words_come_back_unless_the_brain_kept_it() {
    for (named, kept) in [
        (false, Some(false)),
        (false, None),
        (true, Some(false)),
        (true, Some(true)),
        (true, None),
    ] {
        let case = format!("named {named}, kept {kept:?}");
        let mut chat = chat_open();
        let (field, _) = chat.mount(1);
        let _ = chat.sent(field, "stopped");
        if named {
            let _ = chat.shell.apply(typed_state(5, 1, Phase::Thinking));
        }
        chat.ask(chat.shell.stop_for_tests());
        if named {
            let _ = chat.shell.apply(typed_state(5, 1, Phase::Interrupted));
        }
        assert_eq!(written(&chat.box_told()), [""; 0], "{case}: not said yet");
        match kept {
            Some(kept) if named => settled(&mut chat, kept),
            Some(_) => refused(&mut chat, 1, 1),
            None => {}
        }
        if kept != Some(false) {
            let _ = chat.shell.apply(LinkEvent::State(LinkState::Reconnecting));
        }
        let expected: &[&str] = if kept == Some(true) {
            &[]
        } else {
            &["stopped"]
        };
        assert_eq!(written(&chat.box_told()), expected, "{case}");
    }
}

/// What another connection's brain kept or didn't says nothing of this one's run of the same number.
/// Mutation: take the word from any connection.
#[test]
fn a_kept_word_from_another_connection_settles_nothing() {
    for kept in [true, false] {
        let mut chat = chat_open();
        let (field, _) = chat.mount(1);
        let _ = chat.sent(field, "mine");
        let _ = chat.shell.apply(typed_state(5, 1, Phase::Thinking));
        let _ = chat.shell.apply(LinkEvent::TurnKept {
            generation: 2,
            run: RunId(5),
            kept,
        });
        let _ = chat.shell.apply(typed_state(5, 1, Phase::Failed));
        assert_eq!(written(&chat.box_told()), [""; 0], "kept {kept}");
        let _ = chat.shell.apply(LinkEvent::State(LinkState::Reconnecting));
        assert_eq!(written(&chat.box_told()), ["mine"], "kept {kept}");
    }
}

/// A second message sent before the brain saved the first leaves the first one's words to the
/// brain's word: never kept, or the brain lost before it said, they wait behind Restore. Mutation:
/// end the first claim as the second is sent.
#[test]
fn a_replaced_messages_words_wait_behind_restore_unless_the_brain_kept_it() {
    for kept in [Some(false), Some(true), None] {
        let mut chat = chat_open();
        let (field, _) = chat.mount(1);
        let field = chat.sent(field, "first");
        let _ = chat.shell.apply(typed_state(5, 1, Phase::Thinking));
        let field = chat.sent(field, "second");
        let _ = chat.shell.apply(typed_state(5, 1, Phase::Interrupted));
        let _ = chat.shell.apply(typed_state(6, 2, Phase::Thinking));
        if let Some(kept) = kept {
            settled(&mut chat, kept);
        }
        let _ = chat.shell.apply(LinkEvent::TurnKept {
            generation: 1,
            run: RunId(6),
            kept: true,
        });
        if kept.is_none() {
            let _ = chat.shell.apply(LinkEvent::State(LinkState::Reconnecting));
        }
        assert_eq!(
            written(&chat.box_told()),
            [""; 0],
            "{kept:?}: not over the field"
        );
        let held = chat.shell.box_says_for_tests().1.is_some();
        assert_eq!(held, kept != Some(true), "{kept:?}");
        let told = chat.boxed(BoxInput::Restore {
            source: field,
            field: String::new(),
        });
        let expected: &[&str] = if held { &["first"] } else { &[] };
        assert_eq!(written(&told), expected, "{kept:?}");
    }
}

/// A second message the brain didn't keep, then lost, joins the first one's words behind Restore and
/// leaves the brain's own reason. If either may be delivered, both say their delivery is unknown, once
/// restored too. Mutations: say "Not sent" of both; say only what the first one does.
#[test]
fn an_unkept_message_that_joins_a_first_leaves_what_that_one_says() {
    let reason = ErrorKey::ModelUnavailable;
    for (known, first, second) in [
        (true, false, true),
        (false, false, true),
        (false, true, false),
    ] {
        let case = format!("reason {known}, unkept {first} and {second}");
        let mut chat = chat_open();
        let (field, _) = chat.mount(1);
        let field = chat.sent(field, "first");
        let _ = chat.shell.apply(typed_state(5, 1, Phase::Thinking));
        let field = chat.sent(field, "second");
        let _ = chat.shell.apply(typed_state(5, 1, Phase::Interrupted));
        let _ = chat.shell.apply(typed_state(6, 2, Phase::Thinking));
        if known {
            unkept(&mut chat, ThreadId(1), Some(reason));
        }
        for (run, unkept) in [(5, first), (6, second)] {
            if unkept {
                let _ = chat.shell.apply(LinkEvent::TurnKept {
                    generation: 1,
                    run: RunId(run),
                    kept: false,
                });
            }
        }
        let _ = chat.shell.apply(LinkEvent::State(LinkState::Reconnecting));
        let told = chat.box_told();
        assert_eq!(written(&told), [""; 0], "{case}: {told:?}");
        let (why, held_for) = if known {
            (Why::NotSent, Some(reason))
        } else {
            (Why::DeliveryUnknown, None)
        };
        let says = chat.shell.box_says_for_tests();
        assert_eq!(says, (None, Some(why)), "{case}");
        let told_for = (chat.shell.chat).custody(|custody| custody.held_for(SlotKey::Kumo));
        assert_eq!(told_for, held_for, "{case}");
        let told = chat.boxed(BoxInput::Restore {
            source: field,
            field: String::new(),
        });
        let [BoxTold::Write(write)] = told.as_slice() else {
            panic!("{case}: {told:?}");
        };
        assert_eq!(write.words.as_str(), "first\n\nsecond", "{case}");
        chat.apply(write);
        let restored = held_for.map_or(Text::TurnDeliveryUnknown.into(), Said::Error);
        let says = chat.shell.box_says_for_tests();
        assert_eq!(says, (Some(restored), None), "{case}: restored");
    }
}

#[test]
fn a_leave_after_the_visit_ended_still_parks_its_words() {
    let mut chat = chat_open();
    let (field, _) = chat.mount(1);
    let visit = chat.visit.clone();
    let _ = chat.shell.native(
        NativeEvent::Chat(visit.clone(), chat::Input::Leave),
        Instant::now(),
    );
    let typed = Source { edits: 1, ..field };
    assert!(
        chat.boxed(BoxInput::Leave {
            source: typed,
            words: "draft".into(),
        })
        .is_empty()
    );
    let _ = chat
        .shell
        .native(NativeEvent::Chat(visit, chat::Input::Enter), Instant::now());
    assert_eq!(chat.mount(2).1, "draft");
}

#[test]
fn a_press_that_would_stop_a_task_asks_and_its_confirm_sends_the_replacement() {
    let mut chat = chat_open();
    let (field, _) = chat.mount(1);
    let _ = chat
        .shell
        .apply(run_state(TASK.thread.0, TASK.run.0, Phase::Thinking));
    drop(chat.step());
    let typed = Source { edits: 1, ..field };
    let told = chat.boxed(BoxInput::Press {
        seen: Seen::default(),
        source: typed,
        words: "stop it".into(),
    });
    assert!(told.is_empty(), "{told:?}");
    assert_eq!(chat.turns(), [], "nothing goes before the answer");
    assert!(chat.shell.asking());
    let told = chat.boxed(BoxInput::Confirm {
        source: typed,
        words: "stop it".into(),
        offer: chat.offer(),
    });
    assert!(
        matches!(told.as_slice(), [BoxTold::Clear { .. }]),
        "{told:?}"
    );
    let frames = chat.turns();
    assert!(
        matches!(&frames[..], [DataToBrain::ReplaceTask { turn: 1, working, text, .. }] if *working == TASK && text.as_str() == "stop it"),
        "{frames:?}"
    );
    assert!(!chat.shell.asking());
}

#[test]
fn a_held_item_shows_on_the_projection_and_restore_brings_it_first() {
    let mut chat = chat_open();
    let (field, _) = chat.mount(1);
    let cleared = chat.sent(field, "first");
    let typed = Source {
        edits: cleared.edits + 1,
        ..cleared
    };
    assert!(
        chat.boxed(BoxInput::Leave {
            source: typed,
            words: "second".into(),
        })
        .is_empty()
    );
    refused(&mut chat, 1, 1);
    let (composer, told) = chat.step();
    assert!(told.is_empty(), "{told:?}");
    assert_eq!(
        composer.and_then(|c| c.held),
        Some(kumochi_shell_core::custody::Why::NotSent)
    );
    let (fresh, draft) = chat.mount(2);
    assert_eq!(draft, "second");
    let told = chat.boxed(BoxInput::Press {
        seen: Seen::default(),
        source: fresh,
        words: draft.clone(),
    });
    assert!(
        matches!(
            told.as_slice(),
            [BoxTold::Kept {
                text: Text::TurnUnsentHeld,
                ..
            }]
        ),
        "{told:?}"
    );
    let told = chat.boxed(BoxInput::Restore {
        source: fresh,
        field: draft,
    });
    let [BoxTold::Write(write)] = told.as_slice() else {
        panic!("{told:?}");
    };
    assert_eq!(write.words.as_str(), "first\n\nsecond");
}

#[test]
fn box_inputs_and_tells_print_no_words() {
    let mut chat = chat_open();
    let (field, _) = chat.mount(1);
    let typed = Source { edits: 1, ..field };
    let press = BoxInput::Press {
        seen: Seen::default(),
        source: typed,
        words: MARK.into(),
    };
    let printed = format!("{:?}", Input::Box(press));
    let told = chat.boxed(BoxInput::Press {
        seen: Seen::default(),
        source: typed,
        words: MARK.into(),
    });
    let restore = BoxInput::Restore {
        source: typed,
        field: MARK.into(),
    };
    let leave = BoxInput::Leave {
        source: typed,
        words: MARK.into(),
    };
    let late = BoxInput::Late {
        source: typed,
        words: MARK.into(),
        typed: Typed::Before,
    };
    let printed = format!(
        "{printed} {:?} {:?} {:?} {:?}",
        told.into_iter().map(Told::Box).collect::<Vec<_>>(),
        Input::Box(restore),
        Input::Box(leave),
        Input::Box(late),
    );
    assert!(printed.contains("Clear"), "{printed}");
    assert!(!printed.contains(MARK), "{printed}");
    let bytes = format!("{:?}", MARK.as_bytes());
    assert!(!printed.contains(&bytes[1..bytes.len() - 1]));
}

/// The brain's word, never the error alone, says whether a failed turn's words come home. Mutation:
/// bring them home by the error.
#[test]
fn only_a_failure_the_brain_says_it_never_kept_brings_a_named_turns_words_home() {
    for (run, key, home) in [
        (5, Some(ErrorKey::LocalOff), true),
        (5, None, true),
        (6, Some(ErrorKey::LocalOff), false),
        (6, Some(ErrorKey::SignInNeeded), false),
        (6, Some(ErrorKey::LocalMoved), false),
        (6, None, false),
    ] {
        let mut chat = chat_open();
        let (field, _) = chat.mount(1);
        let cleared = chat.sent(field, "named");
        let state = |phase, error| LinkEvent::RunState {
            generation: 1,
            run: RunId(run),
            thread: ThreadId(1),
            phase,
            error,
            origin: Some(RunOrigin::Typed { turn: 1 }),
        };
        let _ = chat.shell.apply(state(Phase::Thinking, None));
        assert!(chat.box_told().is_empty());
        let error = key.map(|key| UserError::new(key, Vec::new(), Vec::new()).expect("bounded"));
        let _ = chat.shell.apply(LinkEvent::TurnKept {
            generation: 1,
            run: RunId(run),
            kept: !home,
        });
        let _ = chat.shell.apply(state(Phase::Failed, error));
        let told = chat.box_told();
        if home {
            let [BoxTold::Write(write)] = told.as_slice() else {
                panic!("{told:?}");
            };
            assert_eq!(
                (write.words.as_str(), write.if_at),
                ("named", Some(cleared))
            );
        } else {
            assert!(told.is_empty(), "the run keeps them: {told:?}");
        }
    }
}

#[test]
fn a_press_decided_for_a_target_the_pump_has_left_sends_nothing() {
    let mut chat = chat_open();
    let (field, _) = chat.mount(1);
    assert!(chat.shell.chat.runs_mut().select_thread(Some(ThreadId(9))));
    let told = chat.boxed(BoxInput::Press {
        source: Source { edits: 1, ..field },
        words: "for kumo".into(),
        seen: Seen::default(),
    });
    assert!(
        matches!(
            told.as_slice(),
            [BoxTold::Kept {
                text: Text::TurnNotSent,
                ..
            }]
        ),
        "{told:?}"
    );
    assert_eq!(chat.turns(), []);
}

#[test]
fn a_committed_main_clear_ends_the_claim_so_its_refusal_brings_nothing_home() {
    use kumochi_protocol::message::{ClearChatOutcome, ControlToBrain};

    let mut chat = chat_open();
    let (field, _) = chat.mount(1);
    let _ = chat.sent(field, "cleared");
    let asked = chat
        .shell
        .chat
        .runs_mut()
        .confirm_clear_main_chat(|message| {
            matches!(message, ControlToBrain::ClearMainChat { request: 1, .. })
        });
    assert_eq!(asked, Ok(()));
    let _ = chat.shell.apply(LinkEvent::MainChatCleared {
        generation: 1,
        request: 1,
        thread: ThreadId(1),
        outcome: ClearChatOutcome::CleanupPending { last_run: None },
    });
    drop(chat.step());
    refused(&mut chat, 1, 1);
    let (composer, told) = chat.step();
    assert!(told.is_empty(), "{told:?}");
    assert_eq!(composer.and_then(|c| c.held), None);
}

#[test]
fn not_now_closes_the_question_and_sends_nothing() {
    let mut chat = chat_open();
    let (field, _) = chat.mount(1);
    let _ = chat
        .shell
        .apply(run_state(TASK.thread.0, TASK.run.0, Phase::Thinking));
    drop(chat.step());
    let typed = Source { edits: 1, ..field };
    assert!(
        chat.boxed(BoxInput::Press {
            seen: Seen::default(),
            source: typed,
            words: "not yet".into(),
        })
        .is_empty()
    );
    assert!(chat.shell.asking());
    assert!(
        chat.boxed(BoxInput::NotNow {
            source: typed,
            offer: chat.offer()
        })
        .is_empty()
    );
    assert!(!chat.shell.asking());
    let told = chat.boxed(BoxInput::Confirm {
        source: typed,
        words: "not yet".into(),
        offer: chat.offer(),
    });
    assert!(
        told.is_empty(),
        "a closed question confirms nothing: {told:?}"
    );
    assert_eq!(chat.turns(), []);
}

fn named(chat: &mut Opened, run: u64, thread: u64, turn: u32, failed: Option<ErrorKey>) {
    let (phase, error) = match failed {
        Some(key) => (
            Phase::Failed,
            Some(UserError::new(key, Vec::new(), Vec::new()).expect("bounded")),
        ),
        None => (Phase::Thinking, None),
    };
    if failed.is_some() {
        let _ = chat.shell.apply(LinkEvent::TurnKept {
            generation: 1,
            run: RunId(run),
            kept: false,
        });
    }
    let _ = chat.shell.apply(LinkEvent::RunState {
        generation: 1,
        run: RunId(run),
        thread: ThreadId(thread),
        phase,
        error,
        origin: Some(RunOrigin::Typed { turn }),
    });
}

/// D4: a New draft promoted by its name and rolled back by an unkept end waits behind the New
/// draft typed since, and comes back once that one is named in turn.
#[test]
fn a_rolled_back_new_draft_waits_behind_the_one_typed_since_and_both_survive() {
    let mut chat = chat_open();
    assert!(chat.shell.chat.runs_mut().select_thread(None));
    let (field, _) = chat.mount(1);
    let cleared = chat.sent(field, "first");
    named(&mut chat, 5, 7, 1, None);
    assert!(chat.box_told().is_empty());
    assert!(
        chat.boxed(BoxInput::Leave {
            source: cleared,
            words: "".into(),
        })
        .is_empty()
    );
    assert!(chat.shell.chat.runs_mut().select_thread(None));
    let (field, draft) = chat.mount(2);
    assert_eq!(draft, "", "opening New again shows a fresh draft");
    assert!(
        chat.boxed(BoxInput::Leave {
            source: Source { edits: 1, ..field },
            words: "second".into(),
        })
        .is_empty()
    );
    named(&mut chat, 5, 7, 1, Some(ErrorKey::LocalOff));
    assert!(
        chat.box_told().is_empty(),
        "no editor: the words are parked"
    );
    let (field, draft) = chat.mount(3);
    assert_eq!(draft, "second", "New keeps showing the newer draft");
    let cleared = chat.sent(field, "second");
    named(&mut chat, 6, 8, 2, None);
    assert!(
        chat.boxed(BoxInput::Leave {
            source: cleared,
            words: "".into(),
        })
        .is_empty()
    );
    assert!(chat.shell.chat.runs_mut().select_thread(None));
    assert_eq!(chat.mount(4).1, "first", "then the rolled-back draft shows");
}

#[test]
fn a_hiding_delete_ends_its_tasks_claim_so_a_refusal_brings_nothing_home() {
    let mut chat = chat_open();
    assert!(chat.shell.chat.runs_mut().select_thread(Some(ThreadId(9))));
    let (field, _) = chat.mount(1);
    let _ = chat.sent(field, "deleted");
    let _ = chat.shell.apply(LinkEvent::ThreadDeleted {
        generation: 1,
        thread: ThreadId(9),
        outcome: Deleted::Hidden,
        last_run: None,
    });
    drop(chat.step());
    refused(&mut chat, 1, 9);
    let (composer, told) = chat.step();
    assert!(told.is_empty(), "{told:?}");
    assert_eq!(composer.and_then(|c| c.held), None);
}

#[test]
fn an_erase_that_restarts_ends_the_claim_so_a_refusal_brings_nothing_home() {
    use kumochi_protocol::message::EraseState;
    use kumochi_shell_core::key_paste::KeyPaste;
    use kumochi_shell_core::runs::Models;

    let mut chat = chat_open();
    let (field, _) = chat.mount(1);
    let _ = chat.sent(field, "erased");
    let asked =
        (chat.shell.chat.runs_mut()).confirm_erase(Models::Keep, &KeyPaste::default(), |_| true);
    assert_eq!(asked, Ok(()));
    let _ = chat.shell.apply(LinkEvent::ProfileErase {
        generation: 1,
        request: Some(1),
        state: EraseState::Restarting,
        maintenance: false,
    });
    drop(chat.step());
    refused(&mut chat, 1, 1);
    let (composer, told) = chat.step();
    assert!(told.is_empty(), "{told:?}");
    assert_eq!(composer.and_then(|c| c.held), None);
}

#[test]
fn clear_and_erase_leave_no_held_words_to_recover_on_loss() {
    use kumochi_protocol::message::{ClearChatOutcome, EraseState};
    use kumochi_shell_core::key_paste::KeyPaste;
    use kumochi_shell_core::runs::Models;

    let cases = [(false, false), (false, true), (true, false), (true, true)];
    let observed = cases.map(|(erase, replied)| {
        let mut chat = chat_open();
        assert_eq!(chat.mount(1).1, "");
        hold_tests::thinking_in_chat(&mut chat.shell);
        held_words(&mut chat, MARK);

        if erase {
            let asked = chat.shell.chat.runs_mut().confirm_erase(
                Models::Keep,
                &KeyPaste::default(),
                |message| matches!(message, ControlToBrain::EraseProfile { request: 1, .. }),
            );
            assert_eq!(asked, Ok(()));
            if replied {
                let _ = chat.shell.apply(LinkEvent::ProfileErase {
                    generation: 1,
                    request: Some(1),
                    state: EraseState::Restarting,
                    maintenance: false,
                });
            }
        } else {
            let asked = chat
                .shell
                .chat
                .runs_mut()
                .confirm_clear_main_chat(|message| {
                    matches!(message, ControlToBrain::ClearMainChat { request: 1, .. })
                });
            assert_eq!(asked, Ok(()));
            if replied {
                let _ = chat.shell.apply(LinkEvent::MainChatCleared {
                    generation: 1,
                    request: 1,
                    thread: ThreadId(1),
                    outcome: ClearChatOutcome::CleanupPending {
                        last_run: Some(RunId(5)),
                    },
                });
            }
        }
        let state = if erase {
            LinkState::Restarting
        } else {
            LinkState::Reconnecting
        };
        let _ = chat.shell.apply(LinkEvent::State(state));
        let restored = chat.box_told().into_iter().find_map(|told| match told {
            BoxTold::Fill(write) => Some(write.words.as_str().to_owned()),
            _ => None,
        });
        let held = chat
            .shell
            .chat
            .custody(|custody| custody.held(SlotKey::Kumo));
        (restored, held)
    });
    assert_eq!(
        observed,
        [const { (None, None) }; 4],
        "no words filled or held for (erase, replied) {cases:?}"
    );
}

/// A clear or an erase that lost its answer with the brain may have happened, so the typed words it
/// covered stay gone, however the pair ended; a task's words outlive a clear, and a refused clear
/// or erase gives them back. Mutations: skip either pair's end; forget every slot on a clear, or
/// none; ignore the erase; forget after a refusal.
#[test]
fn an_unanswered_clear_or_erase_keeps_typed_words_gone_when_the_brain_is_lost() {
    use kumochi_protocol::message::{ClearChatOutcome, EraseState};
    use kumochi_shell_core::key_paste::KeyPaste;
    use kumochi_shell_core::runs::Models;

    for (task, erase, refused, ended_here) in [
        (false, false, false, false),
        (false, true, false, false),
        (true, true, false, false),
        (false, false, false, true),
        (false, true, false, true),
        (true, false, false, false),
        (false, false, true, false),
        (false, true, true, false),
    ] {
        let case = format!("task {task}, erase {erase}, refused {refused}, here {ended_here}");
        let mut chat = chat_open();
        if task {
            assert!(chat.shell.chat.runs_mut().select_thread(Some(TASK.thread)));
        }
        let (field, _) = chat.mount(1);
        let _ = chat.sent(field, MARK);
        if erase {
            let mut runs = chat.shell.chat.runs_mut();
            let asked = runs.confirm_erase(Models::Keep, &KeyPaste::default(), |_| true);
            assert_eq!(asked, Ok(()), "{case}");
        } else {
            let mut runs = chat.shell.chat.runs_mut();
            assert_eq!(runs.confirm_clear_main_chat(|_| true), Ok(()), "{case}");
        }
        if refused {
            let _ = chat.shell.apply(if erase {
                LinkEvent::ProfileErase {
                    generation: 1,
                    request: Some(1),
                    state: EraseState::Busy,
                    maintenance: false,
                }
            } else {
                LinkEvent::MainChatCleared {
                    generation: 1,
                    request: 1,
                    thread: ThreadId(1),
                    outcome: ClearChatOutcome::Busy,
                }
            });
        }
        let mut told = Vec::new();
        if ended_here {
            let _ = chat.shell.end_session();
            told = chat.box_told();
        }
        let _ = chat.shell.apply(LinkEvent::State(LinkState::Reconnecting));
        told.extend(chat.box_told());
        let back = told
            .iter()
            .any(|told| matches!(told, BoxTold::Write(write) if write.words.as_str() == MARK));
        let slot = if task {
            SlotKey::Task(TASK.thread)
        } else {
            SlotKey::Kumo
        };
        let held = chat
            .shell
            .chat
            .custody(|custody| custody.held(slot))
            .is_some();
        let kept = refused || (task && !erase);
        assert_eq!(back || held, kept, "{case}");
    }
}

/// A stopped or replaced message still waiting for the brain's word goes with the clear or erase that
/// covers it, whether that was answered, the brain was lost first, or it says meanwhile that it never
/// kept the message. A task's message outlives a clear of Kumo's chat. Mutations: leave a stopped or
/// replaced claim out; bring the words home while the request is unanswered; cover a task on a clear.
#[test]
fn a_confirmed_clear_or_erase_takes_stopped_and_replaced_words_it_covers() {
    use kumochi_protocol::message::{ClearChatOutcome, EraseState};
    use kumochi_shell_core::key_paste::KeyPaste;
    use kumochi_shell_core::runs::Models;

    for replaced in [false, true] {
        for (task, erase) in [(false, false), (false, true), (true, false), (true, true)] {
            for end in ["answered", "lost", "unkept"] {
                let case = format!("replaced {replaced}, task {task}, erase {erase}, {end}");
                let mut chat = chat_open();
                let thread = if task { TASK.thread } else { ThreadId(1) };
                if task {
                    assert!(chat.shell.chat.runs_mut().select_thread(Some(thread)));
                }
                let state = |phase| LinkEvent::RunState {
                    generation: 1,
                    run: RunId(5),
                    thread,
                    phase,
                    error: None,
                    origin: Some(RunOrigin::Typed { turn: 1 }),
                };
                let (field, _) = chat.mount(1);
                let field = chat.sent(field, MARK);
                let _ = chat.shell.apply(state(Phase::Thinking));
                if replaced {
                    let _ = chat.sent(field, "second");
                } else {
                    chat.ask(chat.shell.stop_for_tests());
                }
                let _ = chat.shell.apply(state(Phase::Interrupted));
                let asked = if erase {
                    let mut runs = chat.shell.chat.runs_mut();
                    runs.confirm_erase(Models::Keep, &KeyPaste::default(), |_| true)
                        .is_ok()
                } else {
                    let mut runs = chat.shell.chat.runs_mut();
                    runs.confirm_clear_main_chat(|_| true).is_ok()
                };
                assert!(asked, "{case}");
                if end == "answered" {
                    let _ = chat.shell.apply(if erase {
                        LinkEvent::ProfileErase {
                            generation: 1,
                            request: Some(1),
                            state: EraseState::Restarting,
                            maintenance: false,
                        }
                    } else {
                        LinkEvent::MainChatCleared {
                            generation: 1,
                            request: 1,
                            thread: ThreadId(1),
                            outcome: ClearChatOutcome::CleanupPending {
                                last_run: Some(RunId(5)),
                            },
                        }
                    });
                }
                if end == "unkept" {
                    let _ = chat.shell.apply(LinkEvent::TurnKept {
                        generation: 1,
                        run: RunId(5),
                        kept: false,
                    });
                    let _ = chat.shell.apply(state(Phase::Failed));
                } else {
                    let _ = chat.shell.apply(LinkEvent::State(LinkState::Reconnecting));
                }
                let told = chat.box_told();
                let written = written(&told).iter().any(|words| words.contains(MARK));
                let slot = if task {
                    SlotKey::Task(thread)
                } else {
                    SlotKey::Kumo
                };
                let held = (chat.shell.chat).custody(|custody| custody.held(slot).is_some());
                assert_eq!(written || held, task && !erase, "{case}: {told:?}");
            }
        }
    }
}

/// How often `told` puts [`MARK`] back in a box.
fn times_back(told: &[BoxTold]) -> usize {
    (told.iter())
        .filter(|told| {
            matches!(told, BoxTold::Write(write) | BoxTold::Fill(write) if write.words.as_str() == MARK)
        })
        .count()
}

/// Words the brain turned down while a clear or erase of them is unanswered wait for that answer, on
/// an open pair or behind its close: refused, they come home once; granted, or lost with the brain,
/// they stay gone. Mutations: drop them as they are turned down; bring them home before the answer.
#[test]
fn words_turned_down_under_an_unanswered_clear_or_erase_wait_for_its_answer() {
    use kumochi_protocol::message::{ClearChatOutcome, EraseState};
    use kumochi_shell_core::key_paste::KeyPaste;
    use kumochi_shell_core::runs::Models;

    for (open, erase) in [(true, false), (true, true), (false, false), (false, true)] {
        for down in ["refused", "unkept", "spoken"] {
            for answer in ["refused", "granted", "lost"] {
                let case = format!("open {open}, erase {erase}, {down}, then {answer}");
                let mut chat = chat_open();
                let (field, _) = chat.mount(1);
                if down == "spoken" {
                    hold_tests::thinking_in_chat(&mut chat.shell);
                    held_words(&mut chat, MARK);
                } else {
                    let _ = chat.sent(field, MARK);
                }
                if down == "unkept" {
                    let _ = chat.shell.apply(typed_state(5, 1, Phase::Thinking));
                }
                let asked = {
                    let mut runs = chat.shell.chat.runs_mut();
                    if erase {
                        (runs.confirm_erase(Models::Keep, &KeyPaste::default(), |_| true)).is_ok()
                    } else {
                        runs.confirm_clear_main_chat(|_| true).is_ok()
                    }
                };
                assert!(asked, "{case}");
                if !open {
                    chat.shell.session.as_ref().expect("pair 1 is up").close();
                    let _ = chat.shell.native(NativeEvent::Tick, Instant::now());
                }
                match down {
                    "refused" => refused(&mut chat, 1, 1),
                    "unkept" => settled(&mut chat, false),
                    _ => unkept(&mut chat, ThreadId(1), None),
                }
                let mut told = chat.box_told();
                assert_eq!(times_back(&told), 0, "{case}: before the answer");
                let granted = answer == "granted";
                if answer != "lost" {
                    let _ = chat.shell.apply(if erase {
                        LinkEvent::ProfileErase {
                            generation: 1,
                            request: Some(1),
                            state: if granted {
                                EraseState::Restarting
                            } else {
                                EraseState::Busy
                            },
                            maintenance: false,
                        }
                    } else {
                        LinkEvent::MainChatCleared {
                            generation: 1,
                            request: 1,
                            thread: ThreadId(1),
                            outcome: if granted {
                                ClearChatOutcome::CleanupPending { last_run: None }
                            } else {
                                ClearChatOutcome::Busy
                            },
                        }
                    });
                    told.extend(chat.box_told());
                }
                let back = usize::from(answer == "refused");
                assert_eq!(times_back(&told), back, "{case}: at the answer");
                let _ = chat.shell.apply(LinkEvent::State(LinkState::Reconnecting));
                told.extend(chat.box_told());
                assert_eq!(times_back(&told), back, "{case}: at the loss");
            }
        }
    }
}

/// A task works, so a press of `words` at the field's first edit asks; returns that source.
fn asking(chat: &mut Opened, words: &str) -> Source {
    let (field, _) = chat.mount(1);
    let _ = chat
        .shell
        .apply(run_state(TASK.thread.0, TASK.run.0, Phase::Thinking));
    drop(chat.step());
    let typed = Source { edits: 1, ..field };
    assert!(
        chat.boxed(BoxInput::Press {
            seen: Seen::default(),
            source: typed,
            words: words.into(),
        })
        .is_empty()
    );
    assert!(chat.shell.asking());
    typed
}

#[test]
fn typing_on_closes_the_boxs_question_and_its_answers_still_find_it() {
    let mut chat = chat_open();
    let _ = asking(&mut chat, "one");
    chat.ask(Input::Edited);
    drop(chat.step());
    assert!(!chat.shell.asking(), "an edit closes it");

    let mut chat = chat_open();
    let typed_on = Source {
        edits: 2,
        ..asking(&mut chat, "one")
    };
    assert!(
        chat.boxed(BoxInput::NotNow {
            source: typed_on,
            offer: chat.offer()
        })
        .is_empty()
    );
    assert!(!chat.shell.asking(), "Not now after a keystroke closes it");

    let mut chat = chat_open();
    let typed_on = Source {
        edits: 2,
        ..asking(&mut chat, "one")
    };
    let told = chat.boxed(BoxInput::Confirm {
        source: typed_on,
        words: "one two".into(),
        offer: chat.offer(),
    });
    assert!(told.is_empty(), "{told:?}");
    assert!(!chat.shell.asking(), "a Confirm of other words closes it");
    assert_eq!(chat.turns(), [], "and sends nothing");
    assert!(
        chat.boxed(BoxInput::Press {
            seen: Seen::default(),
            source: typed_on,
            words: "one two".into(),
        })
        .is_empty()
    );
    assert!(chat.shell.asking(), "the next press asks afresh");
}

#[test]
fn a_press_while_a_question_stands_waits_for_it() {
    let mut chat = chat_open();
    let typed = asking(&mut chat, "one");
    let again = Source { edits: 2, ..typed };
    assert!(
        chat.boxed(BoxInput::Press {
            seen: Seen::default(),
            source: again,
            words: "one two".into(),
        })
        .is_empty()
    );
    let told = chat.boxed(BoxInput::Confirm {
        source: typed,
        words: "one".into(),
        offer: chat.offer(),
    });
    assert!(
        matches!(told.as_slice(), [BoxTold::Clear { .. }]),
        "{told:?}"
    );
    assert!(matches!(
        &chat.turns()[..],
        [DataToBrain::ReplaceTask { text, .. }] if text.as_str() == "one"
    ));
}

#[test]
fn a_box_press_leaves_a_repeats_question_to_the_repeat() {
    let mut chat = chat_open();
    chat.stored(PageEventKind::FailedUser);
    let (field, _) = chat.mount(1);
    let _ = chat
        .shell
        .apply(run_state(TASK.thread.0, TASK.run.0, Phase::Thinking));
    chat.repeat();
    drop(chat.step());
    assert!(chat.shell.asking(), "the repeat asks");
    assert!(
        chat.boxed(BoxInput::Press {
            source: Source { edits: 1, ..field },
            words: "hello".into(),
            seen: Seen::default(),
        })
        .is_empty()
    );
    chat.ask(Input::Box(BoxInput::Confirm {
        source: Source { edits: 1, ..field },
        words: "hello".into(),
        offer: chat.offer(),
    }));
    drop(chat.step());
    assert_eq!(
        chat.repeats().len(),
        1,
        "the repeat's own answer still goes"
    );
}

#[test]
fn a_send_the_runs_refuse_frees_the_slot_for_the_next_press() {
    use kumochi_protocol::message::{ClearChatOutcome, ControlToBrain};

    let mut chat = chat_open();
    let (field, _) = chat.mount(1);
    let asked = (chat.shell.chat.runs_mut())
        .confirm_clear_main_chat(|message| matches!(message, ControlToBrain::ClearMainChat { .. }));
    assert_eq!(asked, Ok(()));
    let typed = Source { edits: 1, ..field };
    let told = chat.boxed(BoxInput::Press {
        seen: Seen::default(),
        source: typed,
        words: "later".into(),
    });
    assert!(
        matches!(
            told.as_slice(),
            [BoxTold::Kept {
                text: Text::TurnBusy,
                ..
            }]
        ),
        "{told:?}"
    );
    let _ = chat.shell.apply(LinkEvent::MainChatCleared {
        generation: 1,
        request: 1,
        thread: ThreadId(1),
        outcome: ClearChatOutcome::Busy,
    });
    drop(chat.step());
    let told = chat.boxed(BoxInput::Press {
        seen: Seen::default(),
        source: typed,
        words: "later".into(),
    });
    assert!(
        matches!(told.as_slice(), [BoxTold::Clear { .. }]),
        "{told:?}"
    );
    assert!(matches!(
        &chat.turns()[..],
        [DataToBrain::TextSubmit { text, .. }] if text.as_str() == "later"
    ));
}

#[test]
fn a_press_while_a_carry_on_holds_the_target_frees_the_slot_for_after() {
    let mut chat = chat_open();
    let (field, _) = chat.mount(1);
    chat.noted();
    assert!(chat.listed(&[stopped_row("Pricing notes", STOPPED.1)]));
    chat.carry_on();
    drop(chat.turns());
    let typed = Source { edits: 1, ..field };
    let told = chat.boxed(BoxInput::Press {
        seen: Seen::default(),
        source: typed,
        words: "after".into(),
    });
    assert!(
        matches!(
            told.as_slice(),
            [BoxTold::Kept {
                text: Text::TurnBusy,
                ..
            }]
        ),
        "{told:?}"
    );
    named(&mut chat, 6, STOPPED.0.0, 1, None);
    let _ = chat.shell.apply(run_state(STOPPED.0.0, 6, Phase::Done));
    drop(chat.step());
    let told = chat.boxed(BoxInput::Press {
        seen: Seen::default(),
        source: typed,
        words: "after".into(),
    });
    assert!(
        matches!(told.as_slice(), [BoxTold::Clear { .. }]),
        "{told:?}"
    );
    assert!(matches!(
        &chat.turns()[..],
        [DataToBrain::TextSubmit { text, thread: Some(ThreadId(1)), .. }] if text.as_str() == "after"
    ));
}

#[test]
fn a_press_with_no_brain_keeps_its_words_as_offline() {
    let mut chat = chat_open();
    let (field, _) = chat.mount(1);
    let _ = chat.shell.apply(LinkEvent::State(LinkState::Connecting));
    let told = chat.boxed(BoxInput::Press {
        source: Source { edits: 1, ..field },
        words: "later".into(),
        seen: Seen::default(),
    });
    assert!(
        matches!(
            told.as_slice(),
            [BoxTold::Kept {
                text: Text::TurnOffline,
                ..
            }]
        ),
        "{told:?}"
    );
}

/// Nothing is connected that could answer, but for a key that is as `anthropic` says.
fn accounts(chat: &mut Opened, anthropic: KeyView) {
    let generation = chat.shell.session.as_ref().expect("connected").generation();
    let _ = chat.shell.apply(LinkEvent::Account {
        generation,
        view: AccountView::SignedOut {
            revocation_unconfirmed: false,
        },
    });
    let _ = chat.shell.apply(LinkEvent::Connections {
        generation,
        view: ConnectionsView {
            anthropic,
            anthropic_revision: None,
            claude_code: ClaudeCodeView::NotFound,
        },
    });
}

fn enter(field: Source, words: &str) -> BoxInput {
    BoxInput::Press {
        source: Source { edits: 1, ..field },
        words: words.into(),
        seen: Seen::default(),
    }
}

/// One draft goes once however often its Enter comes, as a held key's repeats or a second confirm
/// do: the press made on the sent words is stale while their clear is on its way and after it
/// lands. Mutation: take a press made on words whose clear is out, or on a spent generation.
#[test]
fn a_second_enter_on_one_draft_sends_nothing() {
    let mut chat = chat_open();
    let (field, _) = chat.mount(1);
    let told = chat.boxed(enter(field, "hello"));
    let [BoxTold::Clear { write, .. }] = told.as_slice() else {
        panic!("a sent press clears its field: {told:?}");
    };
    let write = write.clone();
    let told = chat.boxed(enter(field, "hello"));
    assert!(told.is_empty(), "under its clear: {told:?}");
    chat.apply(&write);
    let told = chat.boxed(enter(field, "hello"));
    assert!(told.is_empty(), "after it: {told:?}");
    assert_eq!(texts(&chat.turns()), [(1, "hello")]);
}

/// With no model, Enter sends nothing and says so; a model that comes takes the line away and
/// sends nothing by itself, and the next Enter goes. Mutations: decide the press as any other;
/// leave the line to an edit.
#[test]
fn enter_with_no_model_keeps_the_words_until_one_is_connected() {
    let mut chat = chat_open();
    let (field, _) = chat.mount(1);
    accounts(&mut chat, KeyView::Missing);
    let told = chat.boxed(enter(field, "hello"));
    assert!(
        matches!(
            told.as_slice(),
            [BoxTold::Kept {
                slot: Some(SlotKey::Kumo),
                text: Text::ChatNoModelTitle,
                ..
            }]
        ),
        "{told:?}"
    );
    accounts(&mut chat, KeyView::Missing);
    let told = chat.box_told();
    assert!(told.is_empty(), "still no model: {told:?}");
    accounts(&mut chat, KeyView::Ready);
    let told = chat.box_told();
    assert!(
        matches!(told.as_slice(), [BoxTold::Over(Text::ChatNoModelTitle)]),
        "{told:?}"
    );
    assert_eq!(chat.turns(), [], "nothing went by itself");
    let told = chat.boxed(enter(field, "hello"));
    assert!(
        matches!(told.as_slice(), [BoxTold::Clear { .. }]),
        "{told:?}"
    );
    assert_eq!(texts(&chat.turns()), [(1, "hello")]);
}

#[cfg(debug_assertions)]
#[test]
fn only_the_pair_that_announced_its_fixture_takes_a_send_without_an_account() {
    let mut chat = chat_open();
    let (field, _) = chat.mount(1);
    let no_model = |chat: &mut Opened, field| {
        let told = chat.boxed(enter(field, "hello"));
        assert!(matches!(
            told.as_slice(),
            [BoxTold::Kept {
                text: Text::ChatNoModelTitle,
                ..
            }]
        ));
        assert_eq!(chat.turns(), []);
    };
    accounts(&mut chat, KeyView::Missing);
    no_model(&mut chat, field);
    let _ = chat
        .shell
        .apply(LinkEvent::FixtureEngineActive { generation: 1 });
    accounts(&mut chat, KeyView::Missing);
    drop(chat.box_told());
    chat.sent(field, "hello");
    assert_eq!(texts(&chat.turns()), [(1, "hello")]);

    let _ = chat.shell.apply(LinkEvent::Connected(session(2)));
    let _ = chat.shell.apply(settings_at(2, DockPosition::Center));
    accounts(&mut chat, KeyView::Missing);
    let _ = chat
        .shell
        .apply(LinkEvent::FixtureEngineActive { generation: 1 });
    let told = chat.box_told();
    let [BoxTold::Write(write)] = told.as_slice() else {
        panic!("the first pair's unconfirmed words come back: {told:?}");
    };
    let restored = chat.apply(write);
    no_model(&mut chat, restored);
}

/// A model saved on this computer can answer before its list arrives and while its server doesn't.
/// Mutation: wait for the list.
#[test]
fn enter_sends_to_a_saved_local_model_whose_list_has_not_come() {
    let mut chat = chat_open();
    let (field, _) = chat.mount(1);
    let _ = chat.shell.apply(LinkEvent::LocalServer {
        generation: 1,
        saved: Some(LocalServerView {
            server: LocalServer {
                address: LoopbackAddress::OLLAMA,
                model: LocalModelId::new("qwen3:4b").expect("an id"),
                pictures: false,
            },
            state: LocalServerState::Checking,
        }),
    });
    accounts(&mut chat, KeyView::Missing);
    chat.sent(field, "hello");
    assert_eq!(texts(&chat.turns()), [(1, "hello")]);
}

/// Saving or removing the only model there is counts at once, in either order its list and its
/// server come: the press right after goes by it. Mutation: read what is connected before the
/// event's own facts are kept.
#[test]
fn a_press_right_after_a_local_model_is_saved_or_removed_goes_by_it() {
    let server = |saved: bool| LinkEvent::LocalServer {
        generation: 1,
        saved: saved.then(|| LocalServerView {
            server: LocalServer {
                address: LoopbackAddress::OLLAMA,
                model: LocalModelId::new("qwen3:4b").expect("an id"),
                pictures: false,
            },
            state: LocalServerState::Checking,
        }),
    };
    let no_models = || LinkEvent::Data {
        generation: 1,
        bytes: 20,
        message: DataToShell::Models {
            connection: ConnectionKind::LocalChat,
            models: Vec::new(),
            images: None,
        },
    };
    let mut chat = chat_open();
    let (field, _) = chat.mount(1);
    accounts(&mut chat, KeyView::Missing);
    let _ = chat.shell.apply(server(true));
    chat.sent(field, "hello");
    for removed in [[no_models(), server(false)], [server(false), no_models()]] {
        let mut chat = chat_open();
        let (field, _) = chat.mount(1);
        let _ = chat.shell.apply(server(true));
        accounts(&mut chat, KeyView::Missing);
        for event in removed {
            let _ = chat.shell.apply(event);
        }
        let told = chat.boxed(enter(field, "hello"));
        assert!(
            matches!(
                told.as_slice(),
                [BoxTold::Kept {
                    text: Text::ChatNoModelTitle,
                    ..
                }]
            ),
            "{told:?}"
        );
    }
}

/// With no model, a message's repeat and Kumo's note's Carry on say so through Kumo's box, whose
/// line is read out and shows the card, and send nothing. Mutation: say it on the control.
#[test]
fn a_control_pressed_with_no_model_says_so_in_the_box_that_shows() {
    use kumochi_shell_core::runs::Asking;
    let says = |told: &[BoxTold]| {
        assert!(
            matches!(
                told,
                [BoxTold::Kept {
                    slot: Some(SlotKey::Kumo),
                    text: Text::ChatNoModelTitle,
                }]
            ),
            "{told:?}"
        );
    };
    let mut chat = chat_open();
    let _ = chat.field();
    chat.stored(PageEventKind::FailedUser);
    accounts(&mut chat, KeyView::Missing);
    chat.repeat();
    says(&chat.box_told());
    assert_eq!(chat.repeats(), []);
    assert_eq!(chat.shell.chat.runs().asking(EventId(1)), Asking::Idle);

    let mut chat = chat_open();
    let _ = chat.field();
    chat.noted();
    chat.listed(&[stopped_row("Pricing notes", STOPPED.1)]);
    accounts(&mut chat, KeyView::Missing);
    let told = chat.carry_on().1;
    says(&Vec::from_iter(
        told.into_iter().map(|Told::Box(told)| told),
    ));
    assert_eq!(chat.turns(), []);
    assert_eq!(chat.note_refused(), None);
}

/// A repeat refused after the brain was lost stops saying so once it is back. Mutation: clear it
/// only as the pair is lost.
#[test]
fn an_offline_repeats_reason_ends_with_the_reconnect() {
    use kumochi_shell_core::runs::{Asking, RepeatRefusal};
    let mut chat = chat_open();
    let _ = chat.field();
    chat.stored(PageEventKind::FailedUser);
    let _ = chat.shell.apply(LinkEvent::State(LinkState::Reconnecting));
    drop(chat.step());
    chat.repeat();
    drop(chat.step());
    let asking = |chat: &Opened| chat.shell.chat.runs().asking(EventId(1));
    assert_eq!(asking(&chat), Asking::Refused(RepeatRefusal::Offline));
    let _ = chat.shell.apply(LinkEvent::Connected(session(2)));
    let _ = chat.shell.apply(settings_at(2, DockPosition::Center));
    drop(chat.step());
    assert_eq!(asking(&chat), Asking::Idle);
}

/// The reason a press was kept offline ends as the brain is back, and the words wait for another
/// Enter. Mutations: leave the reason to an edit; send the words on reconnect.
#[test]
fn an_offline_refusal_ends_with_the_reconnect_and_nothing_goes() {
    let mut chat = chat_open();
    let (field, _) = chat.mount(1);
    let _ = chat.shell.apply(LinkEvent::State(LinkState::Connecting));
    let told = chat.boxed(enter(field, "later"));
    assert!(
        matches!(
            told.as_slice(),
            [BoxTold::Kept {
                slot: Some(SlotKey::Kumo),
                text: Text::TurnOffline,
                ..
            }]
        ),
        "{told:?}"
    );
    let _ = chat.shell.apply(LinkEvent::Connected(session(2)));
    let _ = chat.shell.apply(settings_at(2, DockPosition::Center));
    let told = chat.box_told();
    assert!(
        matches!(told.as_slice(), [BoxTold::Over(Text::TurnOffline)]),
        "{told:?}"
    );
    assert_eq!(chat.turns(), []);
}

#[test]
fn esc_on_a_drawing_shell_leaves_the_words_to_the_brains_word_too() {
    let (painter, _stage) = stage::painter();
    let mut chat = chat_open_with(|link| {
        Shell::drawing(
            link,
            Drawings::new(staged(), painter, Box::new(|_| {}), system_dark),
        )
    });
    assert!(matches!(chat.shell.scenes, Scenes::Drawn(_)));
    let (field, _) = chat.mount(1);
    let _ = chat.sent(field, "stopped");
    chat.ask(chat.shell.stop_for_tests());
    drop(chat.step());
    refused(&mut chat, 1, 1);
    assert_eq!(written(&chat.box_told()), ["stopped"]);
}

/// Kumo's box over run 7's queued speech, with "over speech" pressed at its first edit.
fn pressed_over_speech(t0: Instant) -> (Opened, Source) {
    let mut chat = speaking_box(t0);
    let (field, _) = chat.mount(1);
    let typed = Source { edits: 1, ..field };
    chat.ask_at(
        Input::Box(BoxInput::Press {
            seen: Seen::default(),
            source: typed,
            words: "over speech".into(),
        }),
        t0,
    );
    (chat, typed)
}

#[test]
fn a_press_over_queued_speech_cuts_it_once_and_sends_when_the_pair_takes_turns() {
    let t0 = Instant::now();
    let (mut chat, typed) = pressed_over_speech(t0);
    assert!(chat.box_told().is_empty(), "the words wait in the field");
    assert_eq!(chat.turns(), []);
    assert_eq!(speaker_stops(&chat.shell), [(RunId(7), true)]);
    tick(&mut chat.shell, t0 + RECHECK);
    assert!(chat.box_told().is_empty(), "its speech still keeps it out");
    pair_reads(&chat, TurnBlock::Open, None);
    tick(&mut chat.shell, t0 + RECHECK * 2);
    let told = chat.box_told();
    let [BoxTold::Clear { write, sent }] = told.as_slice() else {
        panic!("{told:?}");
    };
    assert_eq!((sent.as_str(), write.if_at), ("over speech", Some(typed)));
    assert_eq!(texts(&chat.turns()), [(1, "over speech")]);
    assert_eq!(speaker_stops(&chat.shell), [], "stopped once");
}

#[test]
fn a_drained_press_goes_nowhere_once_input_left_its_target() {
    let t0 = Instant::now();
    let (mut chat, typed) = pressed_over_speech(t0);
    drop(chat.box_told());
    assert!(chat.shell.chat.runs_mut().select_thread(Some(ThreadId(9))));
    pair_reads(&chat, TurnBlock::Open, None);
    tick(&mut chat.shell, t0 + RECHECK);
    assert!(chat.box_told().is_empty(), "{:?}", chat.turns());
    assert_eq!(chat.turns(), []);
    assert!(chat.shell.chat.runs_mut().select_thread(Some(ThreadId(1))));
    speak(&chat.shell, None);
    assert!(
        chat.box_told().is_empty(),
        "nothing comes back to a field that kept its words"
    );
    let told = chat.boxed(BoxInput::Press {
        seen: Seen::default(),
        source: typed,
        words: "over speech".into(),
    });
    assert!(
        matches!(told.as_slice(), [BoxTold::Clear { .. }]),
        "the slot is free: {told:?}"
    );
}

/// An image that comes to a conversation while its Send waits for speech to end takes that Send
/// back: the words stay with the image and the slot is free. Another conversation's leaves it.
/// Mutation: withdraw only a press custody hasn't decided.
#[test]
fn an_image_attached_while_a_send_waits_for_speech_takes_that_send_back() {
    use kumochi_shell_core::attach::{self, Press};
    use kumochi_shell_core::custody::SlotKey;

    let to = kumochi_protocol::message::ScreenRecipient {
        connection: kumochi_protocol::message::ConnectionKind::ChatGpt,
        slug: kumochi_protocol::message::ModelSlug::new("gpt-a").expect("slug"),
    };
    for (slot, sent) in [(SlotKey::Kumo, false), (SlotKey::Task(ThreadId(9)), true)] {
        for image in [None, Some(Ok(attach::sealed_for_tests()))] {
            let t0 = Instant::now();
            let (mut chat, typed) = pressed_over_speech(t0);
            drop(chat.box_told());
            chat.shell.attach_for_tests(slot, &to, image);
            pair_reads(&chat, TurnBlock::Open, None);
            tick(&mut chat.shell, t0 + RECHECK);
            let told = chat.box_told();
            if sent {
                assert!(
                    matches!(told.as_slice(), [BoxTold::Clear { .. }]),
                    "{told:?}"
                );
                assert_eq!(texts(&chat.turns()), [(1, "over speech")]);
                continue;
            }
            assert!(told.is_empty(), "the words stay in the field: {told:?}");
            assert_eq!(chat.turns(), []);
            assert_ne!(chat.shell.attached_for_tests(slot), Press::Plain);
            chat.shell.remove_attached_for_tests(slot);
            let told = chat.boxed(BoxInput::Press {
                seen: Seen::default(),
                source: typed,
                words: "over speech".into(),
            });
            assert!(
                matches!(told.as_slice(), [BoxTold::Clear { .. }]),
                "the slot is free: {told:?}"
            );
        }
    }
}

/// An entry posted for a visit that already ended is answered as stale, so its box never waits
/// on it. Mutation: drop an entry for a visit that isn't current, unanswered.
#[test]
fn an_entry_for_an_ended_visit_is_answered_stale() {
    let mut chat = chat_open();
    let (slot, pane) = chat.projected().expect("a box shows");
    let leave = NativeEvent::Chat(chat.visit.clone(), chat::Input::Leave);
    assert!(chat.shell.native(leave, Instant::now()).is_none());
    let editor = EditorId(1);
    let told = chat.boxed(BoxInput::Enter { editor, slot, pane });
    assert!(
        matches!(
            told.as_slice(),
            [BoxTold::Entered {
                editor: EditorId(1),
                entered: Entered::Stale
            }]
        ),
        "{told:?}"
    );
}

/// Holds `pair` before its registration receipt, so a press waits for `TextReady`; `None` lets
/// it go.
fn registering(chat: &Opened, pair: Option<u64>) {
    (chat.shell.link.output()).speech_for_tests(|speech| speech.registering = pair);
}

/// The ticket a `TextReady` told the pressing box, if it told exactly one.
fn resumed(told: Vec<BoxTold>) -> kumochi_shell_core::custody::Ticket {
    let mut told = told;
    match (told.pop(), told.is_empty()) {
        (Some(BoxTold::Resume(ticket)), true) => ticket,
        _ => panic!("one resume"),
    }
}

/// A repeat pressed before its pair takes turns waits and tells no box; another pair's
/// `TextReady` sends nothing, and its own pair's sends it once. Mutation: drop the canned
/// press's resume at `TextReady`.
#[test]
fn a_repeat_waits_for_its_pairs_text_ready_and_goes_once() {
    let mut chat = chat_open();
    let _ = chat.field();
    chat.stored(PageEventKind::FailedUser);
    registering(&chat, Some(1));
    chat.repeat();
    assert!(chat.box_told().is_empty());
    assert_eq!(chat.repeats(), []);
    registering(&chat, None);
    let _ = chat.shell.apply(LinkEvent::TextReady { generation: 2 });
    assert_eq!(chat.repeats(), []);
    let _ = chat.shell.apply(LinkEvent::TextReady { generation: 1 });
    let told = chat.box_told();
    assert!(
        told.is_empty(),
        "a repeat's resume is the pump's own: {told:?}"
    );
    assert_eq!(
        chat.repeats(),
        [DataToBrain::Repeat {
            turn: 1,
            thread: ThreadId(1),
            event: EventId(1),
            how: RepeatHow::AskAgain,
            working: None,
        }]
    );
    let _ = chat.shell.apply(LinkEvent::TextReady { generation: 1 });
    assert_eq!(chat.repeats(), []);
}

/// What waits for its pair in [`a_waiting_canned_press_is_taken_back`].
#[derive(Clone, Copy, Debug)]
enum Canned {
    Repeat,
    CarryOn,
}

/// What takes it back.
#[derive(Clone, Copy, Debug)]
enum Back {
    Esc,
    Stop,
    Clear,
    LostPair,
    Delete,
    Erase,
}

/// Esc, Stop, a committed main clear, a lost pair, the task's delete or an erase takes back a
/// repeat or a Carry on waiting for its pair: its ready sends nothing, the repeat's row is idle again, the Carry on's lend goes
/// back to Kumo, and a box press after it goes as the box's. Mutation: drop `canned_settle`.
#[test]
fn a_waiting_canned_press_is_taken_back() {
    use kumochi_protocol::message::{ClearChatOutcome, ControlToBrain};
    use kumochi_shell_core::runs::Asking;

    for canned in [Canned::Repeat, Canned::CarryOn] {
        let backs = [
            Back::Esc,
            Back::Stop,
            Back::Clear,
            Back::LostPair,
            Back::Delete,
        ];
        for back in backs.into_iter().chain([Back::Erase]) {
            if let (Canned::Repeat, Back::Delete) = (canned, back) {
                continue;
            }
            let mut chat = chat_open();
            let (field, _) = chat.mount(1);
            match canned {
                Canned::Repeat => chat.stored(PageEventKind::FailedUser),
                Canned::CarryOn => {
                    chat.noted();
                    assert!(chat.listed(&[stopped_row("Pricing notes", STOPPED.1)]));
                }
            }
            registering(&chat, Some(1));
            match canned {
                Canned::Repeat => chat.repeat(),
                Canned::CarryOn => drop(chat.carry_on()),
            }
            assert_eq!(chat.repeats(), [], "{canned:?} {back:?}: it waits");
            match back {
                Back::Esc => {
                    let closed = kumochi_shell_core::escape::Panel::Closed;
                    let _ = chat.shell.escape(closed, Instant::now());
                }
                Back::Stop => chat.ask(chat.shell.stop_for_tests()),
                Back::Clear => {
                    let asked = (chat.shell.chat.runs_mut()).confirm_clear_main_chat(|message| {
                        matches!(message, ControlToBrain::ClearMainChat { .. })
                    });
                    assert_eq!(asked, Ok(()));
                    let _ = chat.shell.apply(LinkEvent::MainChatCleared {
                        generation: 1,
                        request: 1,
                        thread: ThreadId(1),
                        outcome: ClearChatOutcome::CleanupPending { last_run: None },
                    });
                }
                Back::LostPair => {
                    let _ = chat.shell.apply(LinkEvent::State(LinkState::Reconnecting));
                }
                Back::Delete => {
                    let _ = chat.shell.apply(LinkEvent::ThreadDeleted {
                        generation: 1,
                        thread: STOPPED.0,
                        outcome: Deleted::Hidden,
                        last_run: None,
                    });
                }
                Back::Erase => chat
                    .shell
                    .chat
                    .veto(kumochi_shell_core::custody::Veto::Erase),
            }
            chat.step();
            registering(&chat, None);
            let _ = chat.shell.apply(LinkEvent::TextReady { generation: 1 });
            chat.step();
            assert_eq!(chat.repeats(), [], "{canned:?} {back:?}: nothing goes");
            assert_eq!(chat.turns(), [], "{canned:?} {back:?}: nothing goes");
            let asking = chat.shell.chat.runs_mut().asking(EventId(1));
            assert_eq!(asking, Asking::Idle, "{canned:?} {back:?}");
            assert_eq!(chat.target(), Target::Kumo, "{canned:?} {back:?}");
            if let Back::LostPair | Back::Erase = back {
                continue;
            }
            let told = chat.boxed(BoxInput::Press {
                source: Source { edits: 1, ..field },
                words: "after".into(),
                seen: Seen::default(),
            });
            assert!(
                matches!(told.as_slice(), [BoxTold::Clear { .. }]),
                "{canned:?} {back:?}: {told:?}"
            );
        }
    }
}

/// A press before the pair takes turns waits; another pair's `TextReady` resumes nothing, the
/// pair's own resumes the box that pressed once, and its `Resume` sends one frame and clears the
/// field once. Mutation: answer a `TextReady` on any pair.
#[test]
fn a_waiting_press_resumes_at_its_pairs_text_ready_and_sends_once() {
    let mut chat = chat_open();
    let (field, _) = chat.mount(1);
    registering(&chat, Some(1));
    let typed = Source { edits: 1, ..field };
    let press = BoxInput::Press {
        seen: Seen::default(),
        source: typed,
        words: "held".into(),
    };
    assert!(chat.boxed(press).is_empty(), "the press waits");
    assert_eq!(chat.turns(), []);
    registering(&chat, None);
    let _ = chat.shell.apply(LinkEvent::TextReady { generation: 2 });
    assert!(
        chat.box_told().is_empty(),
        "another pair's ready resumes nothing"
    );
    let _ = chat.shell.apply(LinkEvent::TextReady { generation: 1 });
    let ticket = resumed(chat.box_told());
    let told = chat.boxed(BoxInput::Resume {
        source: typed,
        ticket,
        words: "held".into(),
    });
    let [BoxTold::Clear { write, sent }] = told.as_slice() else {
        panic!("{told:?}");
    };
    assert_eq!((sent.as_str(), write.if_at), ("held", Some(typed)));
    assert_eq!(texts(&chat.turns()), [(1, "held")]);
    let _ = chat.shell.apply(LinkEvent::TextReady { generation: 1 });
    assert!(chat.box_told().is_empty(), "resumed once");
    assert_eq!(chat.turns(), []);
}

/// A waiting press resumes only on the pane it was typed on: once input has moved to another
/// task, its `Resume` sends nothing, and back on Kumo's chat the words are still the slot's and a
/// fresh press sends them. Mutation: resume a press whatever its slot shows.
#[test]
fn a_waiting_press_resumes_only_on_its_own_pane() {
    let mut chat = chat_open();
    let (field, _) = chat.mount(1);
    registering(&chat, Some(1));
    let typed = Source { edits: 1, ..field };
    let press = BoxInput::Press {
        seen: Seen::default(),
        source: typed,
        words: "held".into(),
    };
    assert!(chat.boxed(press).is_empty(), "the press waits");
    assert!(chat.shell.chat.runs_mut().select_thread(Some(ThreadId(9))));
    registering(&chat, None);
    let _ = chat.shell.apply(LinkEvent::TextReady { generation: 1 });
    let ticket = resumed(chat.box_told());
    let told = chat.boxed(BoxInput::Resume {
        source: typed,
        ticket,
        words: "held".into(),
    });
    assert!(told.is_empty(), "{told:?}");
    assert_eq!(chat.turns(), [], "nothing goes from another pane");
    assert!(chat.shell.chat.runs_mut().select_thread(Some(ThreadId(1))));
    // As the view does on a new projection: the old editor leaves with its words, a fresh one
    // enters.
    let left = BoxInput::Leave {
        source: typed,
        words: "held".into(),
    };
    assert!(chat.boxed(left).is_empty());
    let (field, words) = chat.mount(2);
    assert_eq!(words, "held", "the words stayed with the slot");
    let told = chat.boxed(BoxInput::Press {
        source: Source { edits: 1, ..field },
        words: "held".into(),
        seen: Seen::default(),
    });
    assert!(
        matches!(told.as_slice(), [BoxTold::Clear { .. }]),
        "{told:?}"
    );
    assert_eq!(texts(&chat.turns()), [(1, "held")]);
}

/// After a cancel the user saw, the pair taking turns sends nothing, and the press's words stayed
/// in its untouched box, so the same press sends once pressed again.
fn taken_back(chat: &mut Opened, typed: Source, t0: Instant) {
    speak(&chat.shell, None);
    pair_reads(chat, TurnBlock::Open, None);
    tick(&mut chat.shell, t0 + RECHECK);
    assert_eq!(chat.turns(), [], "no send follows the cancel");
    drop(chat.box_told());
    let told = chat.boxed(BoxInput::Press {
        seen: Seen::default(),
        source: typed,
        words: "over speech".into(),
    });
    assert!(
        matches!(told.as_slice(), [BoxTold::Clear { .. }]),
        "the slot is free: {told:?}"
    );
}

/// F4: Esc takes back a press waiting on the drain. Mutation: leave the drain to Esc's decision.
#[test]
fn esc_takes_back_a_drained_press() {
    let t0 = Instant::now();
    let (mut chat, typed) = pressed_over_speech(t0);
    drop(chat.box_told());
    let _ = chat
        .shell
        .escape(kumochi_shell_core::escape::Panel::Open, t0);
    taken_back(&mut chat, typed, t0);
}

/// F4: the box's Stop takes back a press waiting on the drain. Mutation: Stop vetoes custody's
/// claims only.
#[test]
fn the_boxs_stop_takes_back_a_drained_press() {
    let t0 = Instant::now();
    let (mut chat, typed) = pressed_over_speech(t0);
    drop(chat.box_told());
    chat.ask(chat.shell.stop_for_tests());
    taken_back(&mut chat, typed, t0);
}

/// F4: a committed clear of Kumo's chat takes back a press waiting on the drain. Mutation: the
/// clear vetoes custody's claims only.
#[test]
fn a_committed_main_clear_takes_back_a_drained_press() {
    use kumochi_protocol::message::{ClearChatOutcome, ControlToBrain};

    let t0 = Instant::now();
    let (mut chat, typed) = pressed_over_speech(t0);
    drop(chat.box_told());
    let asked = (chat.shell.chat.runs_mut())
        .confirm_clear_main_chat(|message| matches!(message, ControlToBrain::ClearMainChat { .. }));
    assert_eq!(asked, Ok(()));
    let _ = chat.shell.apply(LinkEvent::MainChatCleared {
        generation: 1,
        request: 1,
        thread: ThreadId(1),
        outcome: ClearChatOutcome::CleanupPending { last_run: None },
    });
    taken_back(&mut chat, typed, t0);
}

/// F7: a task that starts working while a press waits on the drain refuses it, saying so, and
/// nothing goes when the pair opens. Mutation: tell the busy notice for every refusal.
#[test]
fn a_drained_press_a_working_task_refuses_says_so() {
    use kumochi_protocol::message::Phase;

    let t0 = Instant::now();
    let (mut chat, _) = pressed_over_speech(t0);
    drop(chat.box_told());
    (chat.shell.chat.runs_mut()).apply_state(RunId(9), ThreadId(8), Phase::Thinking, None);
    tick(&mut chat.shell, t0 + RECHECK);
    let told = chat.box_told();
    assert!(
        matches!(
            told.as_slice(),
            [BoxTold::Kept {
                text: Text::AnotherTaskWorking,
                ..
            }]
        ),
        "{told:?}"
    );
    speak(&chat.shell, None);
    pair_reads(&chat, TurnBlock::Open, None);
    tick(&mut chat.shell, t0 + RECHECK * 2);
    assert_eq!(chat.turns(), []);
}

#[test]
fn a_drained_press_refused_at_its_deadline_frees_the_slot_and_says_so() {
    let t0 = Instant::now();
    let (mut chat, typed) = pressed_over_speech(t0);
    drop(chat.box_told());
    tick(&mut chat.shell, t0 + WAIT);
    let told = chat.box_told();
    assert!(
        matches!(
            told.as_slice(),
            [BoxTold::Kept {
                text: Text::TurnBusy,
                ..
            }]
        ),
        "{told:?}"
    );
    speak(&chat.shell, None);
    pair_reads(&chat, TurnBlock::Open, None);
    let told = chat.boxed(BoxInput::Press {
        seen: Seen::default(),
        source: typed,
        words: "over speech".into(),
    });
    assert!(
        matches!(told.as_slice(), [BoxTold::Clear { .. }]),
        "{told:?}"
    );
}

/// A press that would stop another task asks and cuts nothing; once confirmed, the replacement
/// waits on the speech's drain like any send. Mutation: write a confirmed replacement at once.
#[test]
fn a_press_that_asks_over_speech_cuts_nothing() {
    let t0 = Instant::now();
    let mut chat = speaking_box(t0);
    let (field, _) = chat.mount(1);
    let _ = chat
        .shell
        .apply(run_state(TASK.thread.0, TASK.run.0, Phase::Thinking));
    drop(chat.step());
    chat.ask_at(
        Input::Box(BoxInput::Press {
            source: Source { edits: 1, ..field },
            words: "stop it".into(),
            seen: Seen::default(),
        }),
        t0,
    );
    assert!(chat.shell.asking());
    assert_eq!(speaker_stops(&chat.shell), []);
    chat.ask_at(
        Input::Box(BoxInput::Confirm {
            source: Source { edits: 1, ..field },
            words: "stop it".into(),
            offer: chat.offer(),
        }),
        t0,
    );
    assert_eq!(chat.turns(), [], "it waits on the drain");
    assert_eq!(speaker_stops(&chat.shell), [(RunId(7), true)]);
    pair_reads(&chat, TurnBlock::Open, None);
    tick(&mut chat.shell, t0 + RECHECK);
    assert!(
        matches!(
            chat.turns().as_slice(),
            [DataToBrain::ReplaceTask { text, .. }] if text == "stop it"
        ),
        "{:?}",
        chat.turns()
    );
}

/// F2: on a queued pair, which refuses a turn until its speech is quiet, a confirmed replacement
/// over speech still goes once the pair takes turns, and nothing says offline. Mutation: write a
/// confirmed replacement at once.
#[test]
fn a_confirmed_replacement_over_queued_speech_goes_once_the_pair_takes_turns() {
    let t0 = Instant::now();
    let mut chat = chat_open_on(Shell::new, Session::detached_queued(1, Incarnation(1)));
    speak(&chat.shell, Some((7, t0 + NEVER)));
    pair_reads(&chat, TurnBlock::Speech, Some(ActiveRun::Ended(RunId(7))));
    let (field, _) = chat.mount(1);
    let _ = chat
        .shell
        .apply(run_state(TASK.thread.0, TASK.run.0, Phase::Thinking));
    drop(chat.step());
    let typed = Source { edits: 1, ..field };
    let told = chat.boxed(BoxInput::Press {
        seen: Seen::default(),
        source: typed,
        words: "stop it".into(),
    });
    assert!(told.is_empty() && chat.shell.asking(), "{told:?}");
    let told = chat.boxed(BoxInput::Confirm {
        source: typed,
        words: "stop it".into(),
        offer: chat.offer(),
    });
    assert!(told.is_empty(), "nothing is refused: {told:?}");
    pair_reads(&chat, TurnBlock::Open, None);
    tick(&mut chat.shell, t0 + RECHECK);
    let told = chat.box_told();
    assert!(
        matches!(told.as_slice(), [BoxTold::Clear { .. }]),
        "{told:?}"
    );
    assert!(
        matches!(
            chat.turns().as_slice(),
            [DataToBrain::ReplaceTask { text, .. }] if text == "stop it"
        ),
        "{:?}",
        chat.turns()
    );
}

/// F1: a press the runs would refuse stops no speech: it is kept at once with their refusal.
/// Mutation: drain whatever custody sends.
#[test]
fn a_press_the_runs_refuse_stops_no_speech() {
    let t0 = Instant::now();
    let mut chat = speaking_box(t0);
    let (field, _) = chat.mount(1);
    let too_long = "x".repeat(300 * 1024);
    let told = chat.boxed(BoxInput::Press {
        source: Source { edits: 1, ..field },
        words: too_long,
        seen: Seen::default(),
    });
    assert!(
        matches!(
            told.as_slice(),
            [BoxTold::Kept {
                text: Text::TurnTooLong,
                ..
            }]
        ),
        "{told:?}"
    );
    assert_eq!(speaker_stops(&chat.shell), []);
    let told = chat.boxed(BoxInput::Press {
        source: Source { edits: 2, ..field },
        words: "  ".into(),
        seen: Seen::default(),
    });
    assert!(told.is_empty(), "a blank press says nothing: {told:?}");
    assert_eq!(speaker_stops(&chat.shell), []);
}

/// D2: a box press once the speech is gone but its pair still keeps turns out joins the drain
/// already on its pair: the first press's place is given up quietly, nothing is stopped twice,
/// and only the second goes, when the pair takes turns. Mutation: admit it the ordinary way,
/// which refuses it busy.
#[test]
fn a_press_while_stopped_speech_drains_joins_the_drain() {
    let t0 = Instant::now();
    let mut chat = speaking_box(t0);
    let (kumo, _) = chat.mount(1);
    let first = chat.boxed(BoxInput::Press {
        source: Source { edits: 1, ..kumo },
        words: "first".into(),
        seen: Seen::default(),
    });
    assert!(first.is_empty(), "{first:?}");
    assert_eq!(speaker_stops(&chat.shell), [(RunId(7), true)]);
    speak(&chat.shell, None);
    pair_reads(&chat, TurnBlock::Other, None);
    assert!(chat.shell.chat.runs_mut().select_thread(Some(ThreadId(9))));
    let (field, _) = chat.mount(2);
    let typed = Source { edits: 1, ..field };
    let told = chat.boxed(BoxInput::Press {
        seen: Seen::default(),
        source: typed,
        words: "second".into(),
    });
    assert!(told.is_empty(), "the press waits on the drain: {told:?}");
    assert_eq!(speaker_stops(&chat.shell), [], "stopped once");
    pair_reads(&chat, TurnBlock::Open, None);
    tick(&mut chat.shell, t0 + RECHECK);
    let told = chat.box_told();
    let [BoxTold::Clear { write, sent }] = told.as_slice() else {
        panic!("{told:?}");
    };
    assert_eq!((sent.as_str(), write.if_at), ("second", Some(typed)));
    assert_eq!(texts(&chat.turns()), [(1, "second")]);
}

#[test]
fn a_drained_press_the_pump_forgot_frees_its_slot_at_the_next_settle_and_fails_in_debug() {
    let t0 = Instant::now();
    let (mut chat, typed) = pressed_over_speech(t0);
    drop(chat.box_told());
    chat.shell.forget_drain_for_tests();
    let settled = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| chat.step()));
    assert_eq!(settled.is_err(), cfg!(debug_assertions));
    chat.shell.owed.clear();
    speak(&chat.shell, None);
    pair_reads(&chat, TurnBlock::Open, None);
    let told = chat.boxed(BoxInput::Press {
        seen: Seen::default(),
        source: typed,
        words: "over speech".into(),
    });
    assert!(
        matches!(told.as_slice(), [BoxTold::Clear { .. }]),
        "{told:?}"
    );
}

/// R1: a New draft rolled back with nothing typed since shows its words when New opens again.
#[test]
fn a_rolled_back_new_draft_shows_again_when_new_holds_nothing() {
    let mut chat = chat_open();
    assert!(chat.shell.chat.runs_mut().select_thread(None));
    let (field, _) = chat.mount(1);
    let cleared = chat.sent(field, "first");
    named(&mut chat, 5, 7, 1, None);
    assert!(
        chat.boxed(BoxInput::Leave {
            source: cleared,
            words: "".into(),
        })
        .is_empty()
    );
    named(&mut chat, 5, 7, 1, Some(ErrorKey::LocalOff));
    assert!(chat.shell.chat.runs_mut().select_thread(None));
    assert_eq!(chat.mount(2).1, "first");
}

/// R2: a press of words whose clear the field declined says they were already sent.
#[test]
fn a_press_of_words_already_sent_says_so() {
    let mut chat = chat_open();
    let (field, _) = chat.mount(1);
    let typed = Source { edits: 1, ..field };
    let told = chat.boxed(BoxInput::Press {
        seen: Seen::default(),
        source: typed,
        words: "once".into(),
    });
    let [BoxTold::Clear { write, .. }] = told.as_slice() else {
        panic!("{told:?}");
    };
    let declined = chat.boxed(BoxInput::Answered {
        id: write.id,
        answer: Answer::Declined(Source { edits: 2, ..field }),
    });
    assert!(declined.is_empty(), "{declined:?}");
    let told = chat.boxed(BoxInput::Press {
        source: Source { edits: 2, ..field },
        words: "once".into(),
        seen: Seen::default(),
    });
    assert!(
        matches!(
            told.as_slice(),
            [BoxTold::Kept {
                text: Text::TurnAlreadySent,
                ..
            }]
        ),
        "{told:?}"
    );
}

/// R3: the box's question closes once the task it would stop stops on its own.
#[test]
fn the_boxs_question_closes_once_its_task_stops() {
    let mut chat = chat_open();
    let _ = asking(&mut chat, "one");
    let _ = chat
        .shell
        .apply(run_state(TASK.thread.0, TASK.run.0, Phase::Done));
    drop(chat.step());
    assert!(!chat.shell.asking());
}

/// P3: while Carry on lends input's target to a stopped task, a box press that would ask to stop
/// another working task is kept busy, and no question is left behind. Mutation: drop the lent
/// check's `Asked` arm.
#[test]
fn a_press_that_would_ask_while_input_is_lent_is_kept_busy() {
    let mut chat = chat_open();
    chat.noted();
    assert!(chat.listed(&[stopped_row("Pricing notes", STOPPED.1)]));
    chat.carry_on();
    let _ = chat
        .shell
        .apply(run_state(TASK.thread.0, TASK.run.0, Phase::Thinking));
    let (field, _) = chat.mount(1);
    let told = chat.boxed(BoxInput::Press {
        source: Source { edits: 1, ..field },
        words: "stop it".into(),
        seen: Seen::default(),
    });
    assert!(
        matches!(
            told.as_slice(),
            [BoxTold::Kept {
                text: Text::TurnBusy,
                ..
            }]
        ),
        "{told:?}"
    );
    assert!(!chat.shell.asking());
    assert_eq!(texts(&chat.turns()), [(1, "Carry on.")]);
}

/// F5: only speech admits a press the pair refuses; a pair blocked by anything else keeps a press
/// that would ask busy, and asks nothing. Mutation: admit whatever the pair refuses.
#[test]
fn a_pair_blocked_by_other_than_speech_keeps_a_press_busy() {
    let mut chat = chat_open();
    let (field, _) = chat.mount(1);
    let _ = chat
        .shell
        .apply(run_state(TASK.thread.0, TASK.run.0, Phase::Thinking));
    drop(chat.step());
    pair_reads(&chat, TurnBlock::Other, None);
    let told = chat.boxed(BoxInput::Press {
        source: Source { edits: 1, ..field },
        words: "replace".into(),
        seen: Seen::default(),
    });
    assert!(!chat.shell.asking(), "nothing asks");
    assert!(
        matches!(
            told.as_slice(),
            [BoxTold::Kept {
                text: Text::TurnBusy,
                ..
            }]
        ),
        "{told:?}"
    );
}

/// A repeat that waited for a pair that was then lost leaves no copy behind, so the next repeat
/// press, offline or on the new pair, is its own. Mutation: drop `canned_settle`.
#[test]
fn a_repeat_whose_wait_lost_its_pair_does_not_swallow_the_next_repeat() {
    use kumochi_shell_core::runs::{Asking, RepeatRefusal};
    let page = |request, generation| LinkEvent::Data {
        generation,
        bytes: 40,
        message: DataToShell::Page {
            request,
            thread: ThreadId(1),
            next: None,
            events: vec![PageEvent {
                id: EventId(1),
                created_ms: 0,
                run: None,
                kind: PageEventKind::FailedUser,
                text: "my words".into(),
                cut: false,
                written: false,
            }],
        },
    };
    let run = |waited: bool, reconnects: bool| {
        let mut chat = chat_open();
        let _ = chat.field();
        chat.stored(PageEventKind::FailedUser);
        if waited {
            registering(&chat, Some(1));
            chat.repeat();
            assert_eq!(chat.repeats(), [], "it waits for its pair");
            registering(&chat, None);
        }
        let _ = chat.shell.apply(LinkEvent::State(LinkState::Reconnecting));
        drop(chat.step());
        assert_eq!(chat.shell.chat.runs().asking(EventId(1)), Asking::Idle);
        if reconnects {
            let _ = chat.shell.apply(LinkEvent::Connected(session(2)));
            let _ = chat.shell.apply(settings_at(2, DockPosition::Center));
            for _ in 0..3 {
                drop(chat.step());
                let read =
                    std::iter::from_fn(|| chat.sent.try_recv().ok()).find_map(
                        |frame| match frame {
                            DataToBrain::PageRequest {
                                request,
                                page: PageOf::Events { .. },
                            } => Some(request),
                            _ => None,
                        },
                    );
                if let Some(request) = read {
                    let _ = chat.shell.apply(page(request, 2));
                }
            }
            drop(chat.step());
        }
        chat.repeat();
        drop(chat.step());
        (
            chat.repeats().len(),
            chat.shell.chat.runs().asking(EventId(1)),
        )
    };
    let offline = Asking::Refused(RepeatRefusal::Offline);
    assert_eq!(
        run(false, false),
        (0, offline),
        "control: an offline press says so"
    );
    assert_eq!(
        run(false, true),
        (1, Asking::Sending),
        "control: the new pair takes it"
    );
    assert_eq!(run(true, false), (0, offline));
    assert_eq!(run(true, true), (1, Asking::Sending));
}

/// A Stop delivered twice, pressed for a send waiting on the drain, leaves that same
/// send pressed again from the same unchanged field: each press waits by its own permit.
/// Mutation: match the waiting send by its pair alone.
#[test]
fn a_duplicate_stop_leaves_a_send_pressed_again_on_the_drain() {
    let t0 = Instant::now();
    let (mut chat, typed) = pressed_over_speech(t0);
    drop(chat.box_told());
    let Input::Stop(first) = chat.shell.stop_for_tests() else {
        unreachable!("a Stop");
    };
    assert!(first.drain.is_some(), "the press waits on the drain");
    chat.ask_at(Input::Stop(first), t0);
    drop(chat.box_told());
    chat.ask_at(
        Input::Box(BoxInput::Press {
            seen: Seen::default(),
            source: typed,
            words: "over speech".into(),
        }),
        t0,
    );
    assert!(
        chat.box_told().is_empty(),
        "the words wait in the field again"
    );
    assert_eq!(chat.turns(), []);

    chat.ask_at(Input::Stop(first), t0);
    pair_reads(&chat, TurnBlock::Open, None);
    tick(&mut chat.shell, t0 + RECHECK);
    assert_eq!(
        texts(&chat.turns()),
        [(1, "over speech")],
        "the second press goes"
    );
}

/// The thinking hold's words, as the brain tells them on pair 1.
pub(super) fn held_words(chat: &mut Opened, words: &str) {
    let _ = chat.shell.apply(LinkEvent::Data {
        generation: 1,
        message: DataToShell::HoldWords {
            gesture: GestureId(1),
            words: words.into(),
        },
        bytes: 40,
    });
}

/// The brain stored the thinking hold's turn, as it tells pair 1.
fn held_stored(chat: &mut Opened) {
    let _ = chat.shell.apply(LinkEvent::Data {
        generation: 1,
        message: DataToShell::HoldStored {
            gesture: GestureId(1),
        },
        bytes: 6,
    });
}

/// What the peek says of the hold now.
fn hold_says(chat: &Opened) -> Option<Text> {
    chat.shell.hold.failed(Instant::now()).map(|(_, text)| text)
}

/// The brain lost after a thinking hold's words and before it stored the turn: the exact words
/// fill Kumo's empty box once, and the peek says they are in the box. Mutations: drop the
/// `HoldWords` route; restore nothing; show the status instead of what the loss did.
#[test]
fn a_brain_lost_before_it_stores_a_held_turn_fills_the_empty_box_with_its_words() {
    let mut chat = chat_open();
    let (field, _) = chat.mount(1);
    hold_tests::thinking_in_chat(&mut chat.shell);
    held_words(&mut chat, MARK);
    let _ = chat.shell.apply(LinkEvent::State(LinkState::Reconnecting));
    let told = chat.box_told();
    let [BoxTold::Fill(write)] = told.as_slice() else {
        panic!("the words come home as one fill: {told:?}");
    };
    assert_eq!((write.if_at, write.words.as_str()), (Some(field), MARK));
    let printed = format!("{told:?}");
    assert!(!printed.contains(MARK), "{printed}");
    assert_eq!(hold_says(&chat), Some(Text::HoldLostRestored));
    chat.apply(write);
    let _ = chat.shell.apply(LinkEvent::State(LinkState::Reconnecting));
    let told = chat.box_told();
    assert!(
        told.is_empty(),
        "a second loss gives nothing back: {told:?}"
    );
}

/// While a box holds a lost hold's words untouched, the composer says of them what the peek
/// did, wherever the box went meanwhile, and stops once they are edited or sent. Mutations: never
/// project it; say it of another conversation's box; keep it past an edit or a send.
#[test]
fn a_box_says_its_words_came_back_unsent_until_they_are_edited_or_sent() {
    let says = |chat: &mut Opened| {
        drop(chat.step());
        chat.shell.box_says_for_tests()
    };
    let task = ThreadId(9);
    let go = |chat: &mut Opened, thread| {
        assert!(chat.shell.chat.runs_mut().select_thread(Some(thread)));
    };
    let given_back = || {
        let mut chat = chat_open();
        go(&mut chat, task);
        let _ = chat.mount(1);
        hold_tests::thinking_in(&mut chat.shell, task);
        held_words(&mut chat, MARK);
        assert_eq!(says(&mut chat), (None, None), "not before the loss");
        let _ = chat.shell.apply(LinkEvent::State(LinkState::Reconnecting));
        let told = chat.box_told();
        let [BoxTold::Fill(write)] = told.as_slice() else {
            panic!("the words come home as one fill: {told:?}");
        };
        let field = chat.apply(write);
        assert_eq!(says(&mut chat), (Some(Text::HoldLostRestored.into()), None));
        let _ = chat.shell.apply(LinkEvent::Connected(session(2)));
        assert_eq!(says(&mut chat), (Some(Text::HoldLostRestored.into()), None));
        (chat, field)
    };
    let leave = |chat: &mut Opened, source, words: &str| {
        let words = words.into();
        assert!(chat.boxed(BoxInput::Leave { source, words }).is_empty());
    };

    let (mut chat, field) = given_back();
    leave(&mut chat, field, MARK);
    go(&mut chat, ThreadId(10));
    let (other, words) = chat.mount(2);
    assert_eq!((words.as_str(), says(&mut chat)), ("", (None, None)));
    leave(&mut chat, other, "");
    go(&mut chat, task);
    let (field, words) = chat.mount(3);
    assert_eq!(words, MARK);
    assert_eq!(says(&mut chat), (Some(Text::HoldLostRestored.into()), None));
    leave(&mut chat, Source { edits: 1, ..field }, "edited");
    assert_eq!(says(&mut chat), (None, None), "edited");

    let (mut chat, field) = given_back();
    let _ = chat.shell.chat.custody(|custody| {
        let facts = Facts {
            pair: Some(2),
            admission: kumochi_shell_core::presence::typing::Admission::Proceed,
            main: Some(ThreadId(1)),
            turn: 1,
            working: None,
            connected: kumochi_shell_core::threads::chat::Connected::Something,
            needs_you: &[],
            to: Reader::Unknown { local: false },
        };
        let Pressed::Send(permit) = custody.press(field, Kind::Plain, &facts) else {
            panic!("the untouched words can be sent");
        };
        custody.sent(permit, 1, MARK.into())
    });
    assert_eq!(says(&mut chat), (None, None), "sent as they were");
}

/// A lost hold's words that wait behind Restore are the item's to tell of, not the draft's, and a
/// lost picture is told of with words that reached the box, alone once the person restored them.
/// Mutations: say the words are in a box that kept its own; drop the picture's loss; say again after a
/// Restore where the words are.
#[test]
fn given_back_words_behind_restore_or_with_a_lost_picture_say_so() {
    for pictured in [true, false] {
        let mut chat = chat_open();
        let (field, _) = chat.mount(1);
        hold_tests::thinking_in_chat(&mut chat.shell);
        held_words(&mut chat, MARK);
        let _ = chat.shell.apply(LinkEvent::State(LinkState::Reconnecting));
        let told = chat.box_told();
        let [BoxTold::Fill(write)] = told.as_slice() else {
            panic!("the words come home as one fill: {told:?}");
        };
        let source = Source { edits: 1, ..field };
        let answer = Answer::Declined(source);
        let id = write.id;
        assert!(chat.boxed(BoxInput::Answered { id, answer }).is_empty());
        let says = chat.shell.box_says_for_tests();
        assert_eq!(says, (None, Some(Why::NotSent)));

        if pictured {
            (chat.shell.chat).custody(|custody| custody.picture_lost(SlotKey::Kumo));
        }
        let field = "typed".into();
        let told = chat.boxed(BoxInput::Restore { source, field });
        let [BoxTold::Write(write)] = told.as_slice() else {
            panic!("the item goes into the field: {told:?}");
        };
        let answer = Answer::Applied(Source {
            editor: write.editor,
            basis: write.generation,
            edits: 0,
        });
        let id = write.id;
        assert!(chat.boxed(BoxInput::Answered { id, answer }).is_empty());
        let line = pictured.then(|| Text::PictureNotKept.into());
        assert_eq!(chat.shell.box_says_for_tests(), (line, None), "restored");
    }

    let mut chat = chat_open();
    let says = Text::HoldLostRestoredPictured;
    let to = Reader::Unknown { local: false };
    let words = MARK.into();
    chat.shell.chat.hold_home(Target::Kumo, words, &to, says);
    drop(chat.step());
    assert_eq!(chat.shell.box_says_for_tests(), (Some(says.into()), None));
}

/// A lost picture stays told of beside its own words: after a later loss in another conversation, and
/// behind Restore, and once the brain turned them down, with a reason or without. Mutations: remember
/// the newest loss alone; leave the picture out of the item's line, a reason's or the plain one.
#[test]
fn a_lost_picture_is_told_of_after_a_later_loss_and_behind_restore() {
    let to = Reader::Unknown { local: false };
    let (plain, pictured) = (Text::HoldLostRestored, Text::HoldLostRestoredPictured);
    let mut chat = chat_open();
    let home = |chat: &mut Opened, target, says| {
        chat.shell.chat.hold_home(target, MARK.into(), &to, says);
        chat.step().0
    };
    let _ = home(&mut chat, Target::Kumo, pictured);
    let _ = home(&mut chat, Target::Task(ThreadId(9)), plain);
    let says = chat.shell.box_says_for_tests();
    assert_eq!(says, (Some(pictured.into()), None));

    let reason = ErrorKey::ModelUnavailable;
    for (reason, line) in [
        (Some(reason), Said::ErrorPictured(reason)),
        (None, Text::TurnNotSentPictured.into()),
    ] {
        chat.shell.chat.custody(|custody| {
            custody.turned_down(SlotKey::Kumo, reason);
            custody.picture_lost(SlotKey::Kumo);
        });
        let _ = home(&mut chat, Target::Task(ThreadId(9)), plain);
        let says = chat.shell.box_says_for_tests();
        assert_eq!(says, (Some(line), None), "turned down for {reason:?}");
    }

    for (says, pictured) in [(plain, false), (pictured, true)] {
        let shown = home(&mut chat, Target::Kumo, says).expect("the item's line changed");
        let held = (shown.held, shown.held_pictured);
        assert_eq!(held, (Some(Why::NotSent), pictured), "behind Restore");
    }
}

/// A dead pair wakes the pump with a `Tick` before the link says it is lost, and the brain's last
/// frames can still be queued behind that wake. The hold waits for the loss itself: its words come
/// home once, whether they were heard before the wake or after it and whether or not a run was named,
/// and a receipt heard after it still keeps them out of the box. Mutation: settle custody on the
/// open pair, not the held one.
#[test]
fn a_wake_between_the_pairs_end_and_its_loss_keeps_the_held_words() {
    for (named, late, stored) in [
        (false, false, false),
        (false, true, false),
        (true, false, false),
        (true, false, true),
    ] {
        let case = format!("named {named}, late {late}, stored {stored}");
        let mut chat = chat_open();
        let (field, _) = chat.mount(1);
        if named {
            hold_tests::thinking_in_chat(&mut chat.shell);
        } else {
            hold_tests::sent(&mut chat.shell);
        }
        if !late {
            held_words(&mut chat, MARK);
        }
        chat.shell.session.as_ref().expect("pair 1 is up").close();
        let _ = chat.shell.native(NativeEvent::Tick, Instant::now());
        let told = chat.box_told();
        assert!(told.is_empty(), "{case}: nothing before the loss: {told:?}");
        if late {
            held_words(&mut chat, MARK);
        }
        if stored {
            held_stored(&mut chat);
        }
        let _ = chat.shell.apply(LinkEvent::State(LinkState::Reconnecting));
        let told = chat.box_told();
        if stored {
            assert!(told.is_empty(), "{case}: {told:?}");
            assert_eq!(hold_says(&chat), None, "{case}");
            continue;
        }
        let [BoxTold::Fill(write)] = told.as_slice() else {
            panic!("{case}: the words come home as one fill: {told:?}");
        };
        assert_eq!((write.if_at, write.words.as_str()), (Some(field), MARK));
        assert_eq!(hold_says(&chat), Some(Text::HoldLostRestored), "{case}");
        chat.apply(write);
        let _ = chat.shell.apply(LinkEvent::Connected(session(2)));
        let told = chat.box_told();
        assert!(told.is_empty(), "{case}: only once: {told:?}");
    }
}

/// What the brain said of the sent turn before it was lost, still queued as its pair closed.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Queued {
    Kept,
    Unkept,
    Refused,
    /// Another pair's receipt for a run of the same number.
    Stale,
    Nothing,
}

/// A pair closes before the link says it is lost, with the brain's last frames still queued. A
/// receipt among them settles its own turn, whether its run was named before the close or behind it:
/// a kept turn stays in the chat, one turned down comes home as not sent, and one with no receipt of
/// its own comes home once at the loss. Nothing is sent. Mutation: hear a receipt only on an open
/// pair.
#[test]
fn a_receipt_queued_behind_the_pairs_close_settles_its_own_turn() {
    for (named, queued) in [
        (true, Queued::Kept),
        (false, Queued::Kept),
        (true, Queued::Unkept),
        (false, Queued::Unkept),
        (false, Queued::Refused),
        (true, Queued::Stale),
        (true, Queued::Nothing),
        (false, Queued::Nothing),
    ] {
        let case = format!("named {named}, {queued:?}");
        let mut chat = chat_open();
        let (field, _) = chat.mount(1);
        let _ = chat.sent(field, "hello");
        assert_eq!(texts(&chat.turns()), [(1, "hello")], "{case}");
        let name = || typed_state(5, 1, Phase::Thinking);
        if named {
            let _ = chat.shell.apply(name());
        }
        chat.shell.session.as_ref().expect("pair 1 is up").close();
        let _ = chat.shell.native(NativeEvent::Tick, Instant::now());
        assert_eq!(written(&chat.box_told()), [""; 0], "{case}: no loss yet");
        if !named && queued != Queued::Refused {
            let _ = chat.shell.apply(name());
        }
        match queued {
            Queued::Kept => settled(&mut chat, true),
            Queued::Unkept => settled(&mut chat, false),
            Queued::Refused => refused(&mut chat, 1, 1),
            Queued::Stale => {
                let _ = chat.shell.apply(LinkEvent::TurnKept {
                    generation: 2,
                    run: RunId(5),
                    kept: true,
                });
            }
            Queued::Nothing => {}
        }
        let mut told = chat.box_told();
        let turned_down = matches!(queued, Queued::Unkept | Queued::Refused);
        let early: &[&str] = if turned_down { &["hello"] } else { &[] };
        assert_eq!(written(&told), early, "{case}: at the receipt");
        let _ = chat.shell.apply(LinkEvent::State(LinkState::Reconnecting));
        told.extend(chat.box_told());
        let home: &[&str] = if queued == Queued::Kept {
            &[]
        } else {
            &["hello"]
        };
        assert_eq!(written(&told), home, "{case}: at the loss");
        for told in &told {
            if let BoxTold::Write(write) = told {
                chat.apply(write);
            }
        }
        if turned_down {
            let says = chat.shell.box_says_for_tests();
            assert_eq!(says, (Some(Text::TurnNotSent.into()), None), "{case}");
        }
        let _ = chat.shell.apply(LinkEvent::Connected(session(2)));
        let _ = chat.shell.apply(settings_at(2, DockPosition::Center));
        assert_eq!(written(&chat.box_told()), [""; 0], "{case}: only once");
        assert_eq!(texts(&chat.turns()), [], "{case}: nothing sent by itself");
    }
}

/// A hold's run named behind its pair's close settles its words too: an answer proves the brain stored
/// them, though `HoldStored` went down with the data pipe, and one it never kept gives them back as
/// not sent. Only named, they come home at the loss. New makes no task of it. Mutation: name a hold's
/// run only on an open pair.
#[test]
fn a_held_run_named_behind_the_pairs_close_settles_its_words() {
    for (aimed, thread) in [(Some(ThreadId(1)), ThreadId(1)), (None, ThreadId(7))] {
        for proof in [
            Some(Phase::Answering),
            Some(Phase::Done),
            Some(Phase::Failed),
            None,
        ] {
            let case = format!("{aimed:?}, {proof:?}");
            let mut chat = chat_open();
            assert!(chat.shell.chat.runs_mut().select_thread(aimed), "{case}");
            drop(chat.step());
            let _ = chat.mount(1);
            let before = chat.shell.box_slot_for_tests().map(|(slot, _)| slot);
            hold_tests::sent(&mut chat.shell);
            held_words(&mut chat, MARK);
            chat.shell.session.as_ref().expect("pair 1 is up").close();
            let _ = chat.shell.native(NativeEvent::Tick, Instant::now());
            let state = |phase, origin| LinkEvent::RunState {
                generation: 1,
                run: RunId(5),
                thread,
                phase,
                error: None,
                origin,
            };
            let gesture = GestureId(1);
            let named = state(Phase::Thinking, Some(RunOrigin::Hold { gesture }));
            let _ = chat.shell.apply(named);
            match proof {
                Some(Phase::Failed) => unkept(&mut chat, thread, None),
                Some(phase) => drop(chat.shell.apply(state(phase, None))),
                None => {}
            }
            let mut told = chat.box_told();
            let early = usize::from(proof == Some(Phase::Failed));
            assert_eq!(times_back(&told), early, "{case}: {told:?}");
            let _ = chat.shell.apply(LinkEvent::State(LinkState::Reconnecting));
            told.extend(chat.box_told());
            let back = matches!(proof, Some(Phase::Failed) | None);
            assert_eq!(times_back(&told), usize::from(back), "{case}: {told:?}");
            let says = back.then_some(Text::HoldLostRestored);
            assert_eq!(hold_says(&chat), says, "{case}");
            let slot = chat.shell.box_slot_for_tests().map(|(slot, _)| slot);
            assert_eq!(slot, before, "{case}");
        }
    }
}

/// A data frame from pair 1's brain.
fn data(message: DataToShell) -> LinkEvent {
    LinkEvent::Data {
        generation: 1,
        message,
        bytes: 8,
    }
}

/// What the brain puts out of a run comes only once the run's turn is stored, so any of it queued
/// behind a close settles the turn though its receipt went down with the other pipe: nothing comes home
/// and nothing is said to be lost. The end of a run's data and what a hold's screen carried come for a
/// turn never stored too, so they settle nothing. Mutations: hear only a receipt; settle on a run's end;
/// settle another run's.
#[test]
fn a_runs_output_queued_behind_the_pairs_close_proves_its_turn_was_stored() {
    use kumochi_protocol::message::{HeldScreen, ModelName, ReplyMood};

    let page = |run| {
        data(DataToShell::Page {
            request: 90,
            thread: ThreadId(1),
            next: None,
            events: vec![PageEvent {
                id: EventId(1),
                created_ms: 0,
                run: Some(RunId(run)),
                kind: PageEventKind::User,
                text: MARK.into(),
                cut: false,
                written: true,
            }],
        })
    };
    let said = |run| {
        data(DataToShell::AssistantText {
            run: RunId(run),
            delta: "an answer".into(),
        })
    };
    let moved = || LinkEvent::MovedToLocal {
        generation: 1,
        run: RunId(5),
        model: ModelName::new("Qwen").expect("a name"),
    };
    let slow = || LinkEvent::LocalSlow {
        generation: 1,
        run: RunId(5),
    };
    let undrawn = || LinkEvent::DrawingNotice {
        generation: 1,
        key: ErrorKey::DrawingNotReturned,
        thread: ThreadId(1),
        run: RunId(5),
    };
    let ended = || data(DataToShell::RunEnd { run: RunId(5) });
    let screen = || LinkEvent::HoldScreen {
        generation: 1,
        gesture: GestureId(1),
        outcome: HeldScreen::Unsent,
    };
    let gesture = GestureId(1);
    let mood = || {
        data(DataToShell::ReplyMood {
            run: RunId(5),
            mood: ReplyMood::Happy,
        })
    };
    let events: [(&str, &dyn Fn() -> LinkEvent, bool); 10] = [
        ("reply mood", &mood, true),
        ("moved to local", &moved, true),
        ("local slow", &slow, true),
        ("not drawn", &undrawn, true),
        ("answer text", &|| said(5), true),
        ("history", &|| page(5), true),
        ("another run's text", &|| said(4), false),
        ("another run's history", &|| page(4), false),
        ("run end", &ended, false),
        ("hold screen", &screen, false),
    ];
    for spoken in [true, false] {
        for (name, event, stored) in events {
            let event = event();
            // A hold's receipt goes ahead of its run's data on the same pipe.
            if spoken && stored && matches!(event, LinkEvent::Data { .. }) {
                continue;
            }
            let case = format!("{name}, spoken {spoken}");
            let mut chat = chat_open();
            let (field, _) = chat.mount(1);
            let origin = if spoken {
                hold_tests::sent(&mut chat.shell);
                held_words(&mut chat, MARK);
                RunOrigin::Hold { gesture }
            } else {
                let _ = chat.sent(field, MARK);
                RunOrigin::Typed { turn: 1 }
            };
            chat.shell.session.as_ref().expect("pair 1 is up").close();
            let _ = chat.shell.native(NativeEvent::Tick, Instant::now());
            let _ = chat.shell.apply(LinkEvent::RunState {
                generation: 1,
                run: RunId(5),
                thread: ThreadId(1),
                phase: Phase::Thinking,
                error: None,
                origin: Some(origin),
            });
            let _ = chat.shell.apply(event);
            let _ = chat.shell.apply(LinkEvent::State(LinkState::Reconnecting));
            let told = chat.box_told();
            assert_eq!(times_back(&told), usize::from(!stored), "{case}: {told:?}");
            let says = (spoken && !stored).then_some(Text::HoldLostRestored);
            assert_eq!(hold_says(&chat), says, "{case}");
        }
    }
}

/// A hold's run that ends behind its pair's close, its words lost with the data pipe, still says it
/// wasn't sent, since there is nothing to give back. Its words heard after all come home once, and the
/// peek says that instead. Mutations: drop the notice at any end of the run; keep it once the words are
/// home.
#[test]
fn a_hold_whose_words_never_came_still_says_it_was_not_sent() {
    let gesture = GestureId(1);
    for kept in [Some(false), None] {
        for heard in [false, true] {
            let case = format!("kept {kept:?}, heard {heard}");
            let mut chat = chat_open();
            let _ = chat.mount(1);
            hold_tests::sent(&mut chat.shell);
            chat.shell.session.as_ref().expect("pair 1 is up").close();
            let _ = chat.shell.native(NativeEvent::Tick, Instant::now());
            let state = |phase, origin| LinkEvent::RunState {
                generation: 1,
                run: RunId(5),
                thread: ThreadId(1),
                phase,
                error: None,
                origin,
            };
            let named = state(Phase::Thinking, Some(RunOrigin::Hold { gesture }));
            let _ = chat.shell.apply(named);
            if kept.is_some() {
                unkept(&mut chat, ThreadId(1), None);
            } else {
                let _ = chat.shell.apply(state(Phase::Interrupted, None));
            }
            if heard {
                held_words(&mut chat, MARK);
            }
            let _ = chat.shell.apply(LinkEvent::State(LinkState::Reconnecting));
            let told = chat.box_told();
            assert_eq!(times_back(&told), usize::from(heard), "{case}: {told:?}");
            let says = if heard {
                Text::HoldLostRestored
            } else {
                Text::HoldLost
            };
            assert_eq!(hold_says(&chat), Some(says), "{case}");
        }
    }
}

/// Once the brain says it stored the held turn, a loss gives nothing back and says nothing was
/// lost. Mutation: drop the `HoldStored` route.
#[test]
fn a_brain_lost_after_it_stored_the_held_turn_gives_nothing_back() {
    let mut chat = chat_open();
    let _ = chat.mount(1);
    hold_tests::thinking_in_chat(&mut chat.shell);
    held_words(&mut chat, MARK);
    held_stored(&mut chat);
    let _ = chat.shell.apply(LinkEvent::State(LinkState::Reconnecting));
    let told = chat.box_told();
    assert!(told.is_empty(), "{told:?}");
    assert_eq!(hold_says(&chat), None);
}

/// The thinking hold's run on `thread` fails, its turn never kept, for `error`.
fn unkept(chat: &mut Opened, thread: ThreadId, error: Option<ErrorKey>) {
    let _ = chat.shell.apply(LinkEvent::TurnKept {
        generation: 1,
        run: RunId(5),
        kept: false,
    });
    held_failed(chat, thread, error);
}

/// The thinking hold's run on `thread` fails for `error`.
fn held_failed(chat: &mut Opened, thread: ThreadId, error: Option<ErrorKey>) {
    let _ = chat.shell.apply(LinkEvent::RunState {
        generation: 1,
        run: RunId(5),
        thread,
        phase: Phase::Failed,
        error: error.map(Into::into),
        origin: None,
    });
}

/// Spoken words the brain never kept come home to the conversation they were for, New included,
/// whether they or the failure is heard first: the peek says they are in the box, and the box gives
/// the brain's reason, or says the same as the peek when it gave none. Mutations: drop them at the
/// failure; take only words heard before it; leave New's in a task that was never made.
#[test]
fn a_hold_the_brain_never_kept_gives_its_words_back() {
    let plain = Said::Text(Text::HoldLostRestored);
    let reason = ErrorKey::ModelUnavailable;
    for (aimed, thread) in [
        (Some(ThreadId(1)), ThreadId(1)),
        (Some(ThreadId(9)), ThreadId(9)),
        (None, ThreadId(7)),
    ] {
        for (error, line) in [(None, plain), (Some(reason), Said::Error(reason))] {
            for late in [false, true] {
                let case = format!("{aimed:?}, {error:?}, late {late}");
                let mut chat = chat_open();
                assert!(chat.shell.chat.runs_mut().select_thread(aimed), "{case}");
                drop(chat.step());
                let _ = chat.mount(1);
                let before = chat.shell.box_slot_for_tests().map(|(slot, _)| slot);
                hold_tests::thinking_in(&mut chat.shell, thread);
                if !late {
                    held_words(&mut chat, MARK);
                }
                unkept(&mut chat, thread, error);
                if late {
                    let told = chat.box_told();
                    assert!(told.is_empty(), "{case}: no words yet: {told:?}");
                    held_words(&mut chat, MARK);
                }
                let told = chat.box_told();
                let [BoxTold::Fill(write)] = told.as_slice() else {
                    panic!("{case}: the words come home as one fill: {told:?}");
                };
                assert_eq!(write.words.as_str(), MARK, "{case}");
                assert_eq!(hold_says(&chat), Some(Text::HoldLostRestored), "{case}");
                chat.apply(write);
                drop(chat.step());
                let slot = chat.shell.box_slot_for_tests().map(|(slot, _)| slot);
                assert_eq!(slot, before, "{case}");
                assert_eq!(
                    chat.shell.box_says_for_tests(),
                    (Some(line), None),
                    "{case}"
                );
                let _ = chat.shell.apply(LinkEvent::State(LinkState::Reconnecting));
                let told = chat.box_told();
                assert!(told.is_empty(), "{case}: only once: {told:?}");
            }
        }
    }
}

/// A hold the brain refuses after it recognized the words, before any run, gives them back the same
/// way, whichever is heard first. One refused with no words says only why, and a later loss of the
/// brain adds nothing. Mutations: drop the words at the refusal; tell a refused hold's loss.
#[test]
fn a_hold_refused_before_any_run_gives_its_words_back() {
    use kumochi_protocol::message::{HoldFailure, HoldStatus};
    for aimed in [Some(ThreadId(1)), Some(ThreadId(9)), None] {
        for reason in [HoldFailure::Busy, HoldFailure::ChoiceChanged] {
            for words in [Some(false), Some(true), None] {
                let case = format!("{aimed:?}, {reason:?}, late {words:?}");
                let mut chat = chat_open();
                assert!(chat.shell.chat.runs_mut().select_thread(aimed), "{case}");
                drop(chat.step());
                let _ = chat.mount(1);
                hold_tests::sent(&mut chat.shell);
                if words == Some(false) {
                    held_words(&mut chat, MARK);
                }
                let _ = chat.shell.apply(LinkEvent::VoiceHold {
                    generation: 1,
                    gesture: GestureId(1),
                    status: HoldStatus::Failed(reason),
                });
                if words == Some(true) {
                    held_words(&mut chat, MARK);
                }
                let told = chat.box_told();
                if words.is_some() {
                    let [BoxTold::Fill(write)] = told.as_slice() else {
                        panic!("{case}: the words come home as one fill: {told:?}");
                    };
                    assert_eq!(write.words.as_str(), MARK, "{case}");
                    chat.apply(write);
                    drop(chat.step());
                    let says = Text::HoldLostRestored;
                    assert_eq!(hold_says(&chat), Some(says), "{case}");
                    let line = chat.shell.box_says_for_tests();
                    assert_eq!(line, (Some(says.into()), None), "{case}");
                } else {
                    assert!(told.is_empty(), "{case}: {told:?}");
                }
                let before = hold_says(&chat);
                let _ = chat.shell.apply(LinkEvent::State(LinkState::Reconnecting));
                let told = chat.box_told();
                assert!(told.is_empty(), "{case}: only once: {told:?}");
                assert_eq!(hold_says(&chat), before, "{case}: the loss adds nothing");
            }
        }
    }
}

/// A hold that an unanswered clear or Delete everything may cover gives no words back when the brain
/// never kept it; one whose input was only revoked, as an Esc does, gives them back. Mutations: skip
/// the privacy request; drop a revoked hold's words.
#[test]
fn an_erased_hold_the_brain_never_kept_gives_nothing_back() {
    use kumochi_shell_core::key_paste::KeyPaste;
    use kumochi_shell_core::runs::Models;
    for by in ["nothing", "revoke", "clear", "erase"] {
        let mut chat = chat_open();
        let _ = chat.mount(1);
        hold_tests::thinking_in_chat(&mut chat.shell);
        held_words(&mut chat, MARK);
        match by {
            "revoke" => assert!(chat.shell.link.revoke_input_of(GestureId(1))),
            "clear" => {
                let mut runs = chat.shell.chat.runs_mut();
                assert!(runs.confirm_clear_main_chat(|_| true).is_ok());
            }
            "erase" => {
                let mut runs = chat.shell.chat.runs_mut();
                let asked = runs.confirm_erase(Models::Keep, &KeyPaste::default(), |_| true);
                assert!(asked.is_ok());
            }
            _ => {}
        }
        unkept(&mut chat, ThreadId(1), None);
        let fills = chat.box_told().len();
        assert_eq!(
            fills,
            usize::from(matches!(by, "nothing" | "revoke")),
            "{by}"
        );
    }
}

/// While a clear is unanswered, a refused hold's words stay gone, told before the refusal or after it,
/// and a loss, the link's or the shell's own, says nothing of them. Mutations: skip the clear at a
/// hold's status, or at its words; tell the peek before the clear's words are dropped, at either loss.
#[test]
fn an_unanswered_clear_keeps_a_refused_or_lost_holds_words_gone() {
    use kumochi_protocol::message::{HoldFailure, HoldStatus};
    let says = Some(Text::HoldLostRestored);
    for cleared in [true, false] {
        for end in ["refused", "refused first", "lost", "ended here"] {
            let case = format!("cleared {cleared}, {end}");
            let mut chat = chat_open();
            let _ = chat.mount(1);
            hold_tests::sent(&mut chat.shell);
            if end != "refused first" {
                held_words(&mut chat, MARK);
            }
            if cleared {
                let mut runs = chat.shell.chat.runs_mut();
                assert!(runs.confirm_clear_main_chat(|_| true).is_ok(), "{case}");
            }
            match end {
                "lost" => drop(chat.shell.apply(LinkEvent::State(LinkState::Reconnecting))),
                "ended here" => drop(chat.shell.end_session()),
                _ => drop(chat.shell.apply(LinkEvent::VoiceHold {
                    generation: 1,
                    gesture: GestureId(1),
                    status: HoldStatus::Failed(HoldFailure::ChoiceChanged),
                })),
            }
            if end == "refused first" {
                held_words(&mut chat, MARK);
            }
            assert_eq!(chat.box_told().is_empty(), cleared, "{case}");
            assert_eq!(hold_says(&chat) == says, !cleared, "{case}");
        }
    }
}

/// A hold's words stay out of the box when its answer fails, stored or with no word on it yet.
/// Mutation: bring back every failed hold's words.
#[test]
fn a_kept_holds_failure_gives_nothing_back() {
    let kumo = ThreadId(1);
    for stored in [true, false] {
        let mut chat = chat_open();
        let _ = chat.mount(1);
        hold_tests::thinking_in_chat(&mut chat.shell);
        held_words(&mut chat, MARK);
        if stored {
            held_stored(&mut chat);
        }
        held_failed(&mut chat, kumo, Some(ErrorKey::ModelUnavailable));
        let told = chat.box_told();
        assert!(told.is_empty(), "stored {stored}: {told:?}");
        assert_eq!(hold_says(&chat), None, "stored {stored}");
    }
}

/// Stop or Esc on a hold whose words were heard, before the brain named its run or after, gives them
/// back once the brain says it won't keep them, also when it names the run only then, and the peek says
/// where they are. Mutations: drop them at the press; take only a named run's word; miss the run named
/// late.
#[test]
fn a_stopped_hold_the_brain_never_kept_gives_its_words_back() {
    use kumochi_protocol::message::HoldStatus;
    for named in ["before", "late", "never"] {
        for esc in [true, false] {
            let case = format!("named {named}, esc {esc}");
            let mut chat = chat_open();
            let _ = chat.mount(1);
            if named == "before" {
                hold_tests::thinking_in_chat(&mut chat.shell);
            } else {
                hold_tests::sent(&mut chat.shell);
            }
            held_words(&mut chat, MARK);
            if esc {
                let panel = kumochi_shell_core::escape::Panel::Open;
                let _ = chat.shell.escape(panel, Instant::now());
            } else {
                chat.ask(chat.shell.stop_for_tests());
            }
            let told = chat.box_told();
            assert!(told.is_empty(), "{case}: before the word: {told:?}");
            if named == "late" {
                let _ = chat.shell.apply(LinkEvent::RunState {
                    generation: 1,
                    run: RunId(5),
                    thread: ThreadId(1),
                    phase: Phase::Thinking,
                    error: None,
                    origin: Some(RunOrigin::Hold {
                        gesture: GestureId(1),
                    }),
                });
            }
            if named == "never" {
                let _ = chat.shell.apply(LinkEvent::VoiceHold {
                    generation: 1,
                    gesture: GestureId(1),
                    status: HoldStatus::Cancelled,
                });
            } else {
                unkept(&mut chat, ThreadId(1), None);
            }
            let told = chat.box_told();
            let [BoxTold::Fill(write)] = told.as_slice() else {
                panic!("{case}: the words come home as one fill: {told:?}");
            };
            assert_eq!(write.words.as_str(), MARK, "{case}");
            assert_eq!(hold_says(&chat), Some(Text::HoldLostRestored), "{case}");
        }
    }
}

/// Words from an older pair, or for another hold, are not kept for this one's loss; its own words,
/// told after them, are. Mutations: drop the `HoldWords` route; ignore the frame's pair or gesture.
#[test]
fn held_words_from_another_pair_or_hold_are_not_kept() {
    let mut chat = chat_open();
    let (field, _) = chat.mount(1);
    hold_tests::thinking_in_chat(&mut chat.shell);
    for (generation, gesture) in [(2, 1), (1, 2)] {
        let _ = chat.shell.apply(LinkEvent::Data {
            generation,
            message: DataToShell::HoldWords {
                gesture: GestureId(gesture),
                words: MARK.into(),
            },
            bytes: 40,
        });
    }
    held_words(&mut chat, "its own words");
    let _ = chat.shell.apply(LinkEvent::State(LinkState::Reconnecting));
    let told = chat.box_told();
    let [BoxTold::Fill(write)] = told.as_slice() else {
        panic!("only the hold's own words come home: {told:?}");
    };
    assert_eq!(
        (write.if_at, write.words.as_str()),
        (Some(field), "its own words")
    );
}

/// A task's hold gives its words back to that task's box, also once the box shows another
/// conversation, when the peek says nothing of a box that hasn't got them. Mutations: send every
/// hold's words to Kumo's slot; tell the peek wherever they went.
#[test]
fn a_lost_task_holds_words_go_only_to_that_tasks_box() {
    let task = ThreadId(9);
    let mut chat = chat_open();
    assert!(chat.shell.chat.runs_mut().select_thread(Some(task)));
    let (field, _) = chat.mount(1);
    assert_eq!(
        chat.shell.box_slot_for_tests().map(|(slot, _)| slot),
        Some(SlotKey::Task(task))
    );
    hold_tests::thinking_in(&mut chat.shell, task);
    held_words(&mut chat, MARK);
    let _ = chat.shell.apply(LinkEvent::State(LinkState::Reconnecting));
    let told = chat.box_told();
    let [BoxTold::Fill(write)] = told.as_slice() else {
        panic!("the words come home to the task's box: {told:?}");
    };
    assert_eq!((write.if_at, write.words.as_str()), (Some(field), MARK));
    assert_eq!(chat.shell.chat.custody(|c| c.held(SlotKey::Kumo)), None);
    assert_eq!(hold_says(&chat), Some(Text::HoldLostRestored));

    let mut chat = chat_open();
    assert!(chat.shell.chat.runs_mut().select_thread(Some(task)));
    let (field, _) = chat.mount(1);
    hold_tests::thinking_in(&mut chat.shell, task);
    held_words(&mut chat, MARK);
    // Moving the box ends the hold, and its words stay the task's.
    assert!(chat.shell.chat.runs_mut().select_thread(Some(ThreadId(1))));
    drop(chat.step());
    let _ = chat.shell.apply(LinkEvent::State(LinkState::Reconnecting));
    let told = chat.box_told();
    let [BoxTold::Fill(write)] = told.as_slice() else {
        panic!("the words come home to the task's box: {told:?}");
    };
    assert_eq!((write.if_at, write.words.as_str()), (Some(field), MARK));
    assert_eq!(chat.shell.chat.custody(|c| c.held(SlotKey::Kumo)), None);
    assert_eq!(hold_says(&chat), None);

    let mut chat = chat_open();
    assert!(chat.shell.chat.runs_mut().select_thread(Some(task)));
    let _ = chat.mount(1);
    hold_tests::thinking_in(&mut chat.shell, task);
    held_words(&mut chat, MARK);
    assert!(chat.shell.chat.runs_mut().select_thread(Some(ThreadId(1))));
    drop(chat.step());
    unkept(&mut chat, task, None);
    assert_eq!(chat.box_told().len(), 1, "the task's box gets them");
    assert_eq!(hold_says(&chat), None);
}

/// A pair the shell ends itself still gives the hold's words back, before the chat forgets it.
/// Mutation: forget the pair's chat before the hold's loss.
#[test]
fn a_pair_the_shell_ends_still_gives_the_held_words_back() {
    let mut chat = chat_open();
    let (field, _) = chat.mount(1);
    hold_tests::thinking_in_chat(&mut chat.shell);
    held_words(&mut chat, MARK);
    assert!(chat.shell.end_session().is_some());
    let _ = chat.shell.apply(LinkEvent::State(LinkState::Reconnecting));
    let told = chat.box_told();
    let [BoxTold::Fill(write)] = told.as_slice() else {
        panic!("the words come home as one fill: {told:?}");
    };
    assert_eq!((write.if_at, write.words.as_str()), (Some(field), MARK));
    assert_eq!(hold_says(&chat), Some(Text::HoldLostRestored));
}

/// The lost notice shows once: neither a failed reconnect attempt nor the next pair's connect
/// shows it again. Mutation: read the loss without taking it where the refresh shows it.
#[test]
fn a_reconnect_does_not_show_the_lost_notice_again() {
    for next in [
        LinkEvent::State(LinkState::Failed),
        LinkEvent::Connected(session(2)),
    ] {
        let mut chat = chat_open();
        let _ = chat.mount(1);
        hold_tests::thinking_in_chat(&mut chat.shell);
        held_words(&mut chat, MARK);
        let _ = chat.shell.apply(LinkEvent::State(LinkState::Reconnecting));
        let shown = chat.shell.hold.failed(Instant::now());
        assert_eq!(shown.map(|(_, text)| text), Some(Text::HoldLostRestored));
        let _ = chat.shell.apply(next);
        assert_eq!(chat.shell.hold.failed(Instant::now()), shown);
    }
}

impl Opened {
    /// Links the New draft to the app `name`.
    pub(super) fn link(&mut self, name: &str) {
        let app = AppName::new(name).expect("a name");
        self.shell.chat.link_new(app);
        drop(self.step());
    }

    /// The app the box shows.
    fn linked(&mut self) -> Option<String> {
        drop(self.step());
        let shown = self.shell.composer_for_tests().expect("the box shows");
        shown.app.map(String::from)
    }

    /// The names and typed words sent since, each with its turn.
    fn linked_turns(&self) -> Vec<(u32, String)> {
        std::iter::from_fn(|| self.sent.try_recv().ok())
            .filter_map(|frame| match frame {
                DataToBrain::TaskApp { turn, app } => {
                    Some((turn, format!("from {}", app.as_str())))
                }
                DataToBrain::TextSubmit { turn, text, .. } => Some((turn, text.as_str().into())),
                _ => None,
            })
            .collect()
    }

    /// New's box, linked to Notes, and its empty field.
    fn new_from_notes(&mut self) -> Source {
        assert!(self.shell.chat.runs_mut().select_thread(None));
        let (field, _) = self.mount(1);
        self.link("Notes");
        assert_eq!(self.linked().as_deref(), Some("Notes"));
        field
    }
}

fn turns<const N: usize>(turns: [(u32, &str); N]) -> Vec<(u32, String)> {
    turns.map(|(turn, said)| (turn, said.to_owned())).into()
}

/// The link goes with the first message, and its box shows none from then on, nor does the task or
/// the next new one. Mutations: keep showing it once sent; leave it on New.
#[test]
fn a_link_goes_with_its_drafts_first_message_only() {
    let mut chat = chat_open();
    let field = chat.new_from_notes();
    let cleared = chat.sent(field, "first");
    assert_eq!(
        chat.linked_turns(),
        turns([(1, "from Notes"), (1, "first")])
    );
    assert_eq!(chat.linked(), None);
    named(&mut chat, 5, 7, 1, None);
    assert_eq!(chat.linked(), None);
    let _ = chat.shell.apply(LinkEvent::RunState {
        generation: 1,
        run: RunId(5),
        thread: ThreadId(7),
        phase: Phase::Done,
        error: None,
        origin: Some(RunOrigin::Typed { turn: 1 }),
    });
    let _ = chat.boxed(BoxInput::Leave {
        source: cleared,
        words: "".into(),
    });
    assert!(chat.shell.chat.runs_mut().select_thread(None));
    let (field, _) = chat.mount(2);
    assert_eq!(chat.linked(), None);
    let _ = chat.sent(field, "another");
    assert_eq!(chat.linked_turns(), turns([(2, "another")]));
}

/// Mutation: keep the first link when a second app comes.
#[test]
fn a_second_app_replaces_the_first() {
    let mut chat = chat_open();
    let field = chat.new_from_notes();
    chat.link("Mail");
    assert_eq!(chat.linked().as_deref(), Some("Mail"));
    let _ = chat.sent(field, "first");
    assert_eq!(chat.linked_turns(), turns([(1, "from Mail"), (1, "first")]));
}

/// Mutations: ignore the button; take the words with the link.
#[test]
fn a_removed_link_leaves_the_words_and_goes_nowhere() {
    let mut chat = chat_open();
    let field = chat.new_from_notes();
    let (slot, _) = chat.shell.box_slot_for_tests().expect("a box");
    chat.ask(Input::Unlink(SlotKey::Kumo));
    assert_eq!(chat.linked().as_deref(), Some("Notes"), "another box's");
    chat.ask(Input::Unlink(slot));
    assert_eq!(chat.linked(), None);
    let _ = chat.sent(field, "first");
    assert_eq!(chat.linked_turns(), turns([(1, "first")]));
}

/// Words that come home, whether refused or rolled back after their task was named, bring their link
/// back, and it goes with them again. Mutations: forget it as it goes; leave it with the task.
#[test]
fn a_link_comes_back_with_its_words() {
    for rolls_back in [false, true] {
        let mut chat = chat_open();
        let field = chat.new_from_notes();
        let _ = chat.sent(field, "first");
        if rolls_back {
            named(&mut chat, 5, 7, 1, None);
            assert_eq!(chat.linked(), None);
            named(&mut chat, 5, 7, 1, Some(ErrorKey::LocalOff));
        } else {
            let _ = chat.shell.apply(LinkEvent::TurnRefused {
                generation: 1,
                turn: 1,
                thread: None,
                reason: None,
            });
        }
        let (composer, told) = chat.step();
        assert_eq!(
            composer.and_then(|c| c.app).as_ref().map(AppName::as_str),
            Some("Notes"),
            "{rolls_back}"
        );
        let [Told::Box(BoxTold::Write(write))] = told.as_slice() else {
            panic!("the words come home: {told:?}");
        };
        let at = chat.apply(write);
        drop(chat.linked_turns());
        let _ = chat.sent(at, "first");
        assert_eq!(
            chat.linked_turns(),
            turns([(2, "from Notes"), (2, "first")])
        );
    }
}

/// A linked message that an unanswered erase may have taken never comes home, so its link doesn't
/// either, also when the same box's next words do. Mutation: only mark a link sent, again and again.
#[test]
fn a_link_whose_words_stay_gone_never_joins_later_words() {
    use kumochi_shell_core::key_paste::KeyPaste;
    use kumochi_shell_core::runs::Models;

    let mut chat = chat_open();
    let field = chat.new_from_notes();
    let field = chat.sent(field, "first");
    let asked =
        (chat.shell.chat.runs_mut()).confirm_erase(Models::Keep, &KeyPaste::default(), |_| true);
    assert_eq!(asked, Ok(()));
    let _ = chat.shell.apply(LinkEvent::State(LinkState::Reconnecting));
    drop(chat.box_told());
    let _ = chat.shell.apply(LinkEvent::Connected(session(2)));
    let _ = chat.shell.apply(settings_at(2, DockPosition::Center));
    assert!(chat.shell.chat.runs_mut().select_thread(None));
    assert_eq!(chat.linked(), None);
    drop(chat.linked_turns());
    let _ = chat.sent(field, "second");
    let [(turn, words)] = &chat.linked_turns()[..] else {
        panic!("the words alone");
    };
    assert_eq!(words, "second");
    let _ = chat.shell.apply(LinkEvent::TurnRefused {
        generation: 2,
        turn: *turn,
        thread: None,
        reason: None,
    });
    assert_eq!(written(&chat.box_told()), ["second"]);
    assert_eq!(chat.linked(), None);
}

/// The apps told for holds, and the releases that sent their words, in order.
fn told_of_holds(chat: &Opened) -> Vec<String> {
    controls_of(&chat.controls)
        .into_iter()
        .filter_map(|told| match told {
            ControlToBrain::HoldApp { gesture, app } => {
                Some(format!("{} from {}", gesture.0, app.as_str()))
            }
            ControlToBrain::KeyUp { gesture, .. } => Some(format!("{} up", gesture.0)),
            _ => None,
        })
        .collect()
}

/// The brain named hold 1's run as task 7's.
fn hold_named(chat: &mut Opened) {
    let _ = chat.shell.apply(LinkEvent::RunState {
        generation: 1,
        run: RunId(5),
        thread: ThreadId(7),
        phase: Phase::Thinking,
        error: None,
        origin: Some(RunOrigin::Hold {
            gesture: GestureId(1),
        }),
    });
}

/// A held new task's app is told before the release that sends its words, and the box shows no link
/// from then on, nor does the next new one. Mutations: tell it after the release, or not at all; keep
/// showing it once released.
#[test]
fn a_link_goes_with_its_drafts_hold() {
    let mut chat = chat_open();
    let field = chat.new_from_notes();
    hold_tests::sent(&mut chat.shell);
    assert_eq!(told_of_holds(&chat), ["1 from Notes", "1 up"]);
    assert_eq!(chat.linked(), None);
    hold_named(&mut chat);
    held_words(&mut chat, MARK);
    held_stored(&mut chat);
    assert_eq!(chat.linked(), None);
    let words = "".into();
    let _ = chat.boxed(BoxInput::Leave {
        source: field,
        words,
    });
    assert!(chat.shell.chat.runs_mut().select_thread(None));
    let (field, _) = chat.mount(2);
    assert_eq!(chat.linked(), None);
    let _ = chat.sent(field, "another");
    assert_eq!(chat.linked_turns(), turns([(1, "another")]));
}

/// A released hold stopped before its run is named gives the link back to the box, until the brain
/// names a task for it after all: the link went there. Mutation: leave it on the draft.
#[test]
fn a_stopped_holds_link_goes_if_its_task_is_named_late() {
    let mut chat = chat_open();
    let field = chat.new_from_notes();
    hold_tests::sent(&mut chat.shell);
    let panel = kumochi_shell_core::escape::Panel::Open;
    let _ = chat.shell.escape(panel, Instant::now());
    assert_eq!(chat.linked().as_deref(), Some("Notes"));
    hold_named(&mut chat);
    held_words(&mut chat, MARK);
    held_stored(&mut chat);
    assert_eq!(chat.linked(), None);
    let _ = chat.sent(field, "another");
    assert_eq!(chat.linked_turns(), turns([(1, "another")]));
}

/// What the box shows as the keys come up is what goes: a link removed or replaced while the hold
/// listens, and none for a cancelled hold or an open task's. Mutations: read the link as the hold
/// begins; tell it for a cancelled hold.
#[test]
fn a_hold_takes_the_link_its_box_shows_as_the_keys_come_up() {
    let gesture = GestureId(1);
    for (case, told, shown) in [
        ("removed", &["1 up"][..], None),
        ("replaced", &["1 from Mail", "1 up"], None),
        ("cancelled", &[], Some("Notes")),
        ("a task", &["1 up"], None),
    ] {
        let mut chat = chat_open();
        let field = chat.new_from_notes();
        let now = Instant::now();
        if case == "a task" {
            let words = "".into();
            let _ = chat.boxed(BoxInput::Leave {
                source: field,
                words,
            });
            assert!(chat.shell.chat.runs_mut().select_thread(Some(ThreadId(9))));
            let _ = chat.mount(2);
        }
        let join = hold_tests::listening(&mut chat.shell, gesture, now);
        assert_eq!(told_of_holds(&chat), [""; 0], "{case}: nothing yet");
        match case {
            "removed" => {
                let (slot, _) = chat.shell.box_slot_for_tests().expect("a box");
                chat.ask(Input::Unlink(slot));
            }
            "replaced" => chat.link("Mail"),
            _ => {}
        }
        if case == "cancelled" {
            hold_tests::cancel(&mut chat.shell, join, now);
        } else {
            hold_tests::let_go(&mut chat.shell, join, now);
        }
        assert_eq!(told_of_holds(&chat), told, "{case}");
        assert_eq!(chat.linked().as_deref(), shown, "{case}");
    }
}

/// A name the brain's queue won't take fails its hold as the keys come up: the words' release never
/// goes, also once there is room again, and the draft keeps its link. The hold's cancel doesn't fit
/// either, which ends the pair as it does for any hold. Mutation: go on without the name.
#[test]
fn a_hold_whose_link_cant_be_told_fails_and_sends_nothing() {
    let now = Instant::now();
    let mut chat = chat_open();
    let _ = chat.new_from_notes();
    let join = hold_tests::listening(&mut chat.shell, GestureId(1), now);
    chat.controls = chat.shell.link.record_controls_bounded();
    let pair = chat.shell.session.clone().expect("pair 1 is up");
    while chat.shell.link.send_control(&pair, ControlToBrain::Pong) {}
    hold_tests::keys_up(&mut chat.shell, now);
    assert_eq!(told_of_holds(&chat), [""; 0]);
    hold_tests::collected(&mut chat.shell, join, now);
    assert_eq!(told_of_holds(&chat), [""; 0], "nor with room again");
    assert_eq!(hold_says(&chat), Some(Text::HoldFailed));
    assert!(!pair.open());
    let _ = chat.shell.apply(LinkEvent::State(LinkState::Reconnecting));
    assert_eq!(chat.linked().as_deref(), Some("Notes"));
}

/// A released hold that starts no task leaves its link on the draft, whether it heard nothing, was
/// refused, lost its brain or was rolled back after its task was named, and the next words take it.
/// Mutations: forget it at the release; leave it with a named task whose words came home.
#[test]
fn a_link_comes_back_from_a_hold_that_starts_no_task() {
    use kumochi_protocol::message::{HoldFailure, HoldStatus};
    for end in ["empty", "refused", "lost", "rolled back"] {
        let mut chat = chat_open();
        let field = chat.new_from_notes();
        hold_tests::sent(&mut chat.shell);
        assert_eq!(chat.linked(), None, "{end}");
        let status = |status| LinkEvent::VoiceHold {
            generation: 1,
            gesture: GestureId(1),
            status,
        };
        if end != "empty" {
            held_words(&mut chat, MARK);
        }
        match end {
            "empty" => drop(chat.shell.apply(status(HoldStatus::Empty))),
            "refused" => {
                let failed = HoldStatus::Failed(HoldFailure::Busy);
                drop(chat.shell.apply(status(failed)));
            }
            "lost" => drop(chat.shell.apply(LinkEvent::State(LinkState::Reconnecting))),
            _ => {
                hold_named(&mut chat);
                assert_eq!(chat.linked(), None);
                unkept(&mut chat, ThreadId(7), None);
            }
        }
        let (composer, told) = chat.step();
        let app = composer.and_then(|c| c.app);
        assert_eq!(app.as_ref().map(AppName::as_str), Some("Notes"), "{end}");
        if matches!(end, "empty" | "refused") {
            let at = told.iter().find_map(|Told::Box(told)| match told {
                BoxTold::Fill(write) => Some(chat.apply(write)),
                _ => None,
            });
            drop(chat.linked_turns());
            let _ = chat.sent(at.unwrap_or(field), MARK);
            assert_eq!(
                chat.linked_turns(),
                turns([(1, "from Notes"), (1, MARK)]),
                "{end}"
            );
        }
    }
}

/// Typed turn `turn`'s run is over, so nothing asks before the next new task.
fn answered(chat: &mut Opened, run: u64, thread: u64, turn: u32) {
    let _ = chat.shell.apply(LinkEvent::RunState {
        generation: 1,
        run: RunId(run),
        thread: ThreadId(thread),
        phase: Phase::Done,
        error: None,
        origin: Some(RunOrigin::Typed { turn }),
    });
}

/// An app linked on New once its words have gone, but before their task is named, is for the next new
/// task: the named one shows no link, and New's next box has it. Mutation: leave it with the draft
/// that became the task.
#[test]
fn a_link_set_before_the_last_words_task_is_named_waits_for_the_next_new_task() {
    for held in [false, true] {
        let mut chat = chat_open();
        let mut source = chat.new_from_notes();
        if held {
            hold_tests::sent(&mut chat.shell);
        } else {
            source = chat.sent(source, "first");
        }
        chat.link("Mail");
        assert_eq!(chat.linked().as_deref(), Some("Mail"), "{held}");
        if held {
            hold_named(&mut chat);
            held_words(&mut chat, MARK);
            held_stored(&mut chat);
        } else {
            named(&mut chat, 5, 7, 1, None);
            answered(&mut chat, 5, 7, 1);
        }
        assert_eq!(chat.linked(), None, "{held}: the task's box");
        let words = "".into();
        let _ = chat.boxed(BoxInput::Leave { source, words });
        assert!(chat.shell.chat.runs_mut().select_thread(None));
        let (field, _) = chat.mount(2);
        assert_eq!(chat.linked().as_deref(), Some("Mail"), "{held}: New's box");
        drop(chat.linked_turns());
        let _ = chat.sent(field, "next");
        let went = chat.linked_turns();
        let said: Vec<_> = went.iter().map(|(_, said)| said.as_str()).collect();
        assert_eq!(said, ["from Mail", "next"], "{held}");
    }
}

/// Such a link never joins words that came back to New: it has the next box to itself, and they show
/// after it. Mutation: put it on the draft that waits.
#[test]
fn a_link_that_waits_for_the_next_new_task_never_joins_words_that_came_back() {
    let mut chat = chat_open();
    assert!(chat.shell.chat.runs_mut().select_thread(None));
    let (field, _) = chat.mount(1);
    let source = chat.sent(field, "came back");
    named(&mut chat, 5, 7, 1, None);
    let words = "".into();
    let _ = chat.boxed(BoxInput::Leave { source, words });
    assert!(chat.shell.chat.runs_mut().select_thread(None));
    let (field, _) = chat.mount(2);
    chat.link("Notes");
    named(&mut chat, 5, 7, 1, Some(ErrorKey::LocalOff));
    let source = chat.sent(field, "second");
    chat.link("Mail");
    named(&mut chat, 6, 8, 2, None);
    answered(&mut chat, 6, 8, 2);
    let words = "".into();
    let _ = chat.boxed(BoxInput::Leave { source, words });
    assert!(chat.shell.chat.runs_mut().select_thread(None));
    let (field, words) = chat.mount(3);
    assert_eq!((chat.linked().as_deref(), &*words), (Some("Mail"), ""));
    let source = chat.sent(field, "third");
    named(&mut chat, 9, 10, 3, None);
    let words = "".into();
    let _ = chat.boxed(BoxInput::Leave { source, words });
    assert!(chat.shell.chat.runs_mut().select_thread(None));
    assert_eq!(chat.mount(4).1, "came back");
    assert_eq!(chat.linked(), None);
}

/// "came back" waits behind New's draft, whose link was removed and whose box, at the source, left.
fn behind_a_removed_link() -> (Opened, Source) {
    let mut chat = chat_open();
    assert!(chat.shell.chat.runs_mut().select_thread(None));
    let (field, _) = chat.mount(1);
    let source = chat.sent(field, "came back");
    named(&mut chat, 5, 7, 1, None);
    let words = "".into();
    let _ = chat.boxed(BoxInput::Leave { source, words });
    assert!(chat.shell.chat.runs_mut().select_thread(None));
    let (source, _) = chat.mount(2);
    chat.link("Notes");
    named(&mut chat, 5, 7, 1, Some(ErrorKey::LocalOff));
    let (slot, _) = chat.shell.box_slot_for_tests().expect("a box");
    chat.ask(Input::Unlink(slot));
    drop(chat.step());
    let open = chat.shell.box_slot_for_tests().map(|(slot, _)| slot);
    assert_eq!(open, Some(slot), "its field is still there");
    let words = "".into();
    let _ = chat.boxed(BoxInput::Leave { source, words });
    (chat, source)
}

impl Opened {
    fn on_tasks(&mut self, input: TasksInput) {
        let event = NativeEvent::Tasks(self.visit.clone(), input);
        let _ = self.shell.native(event, Instant::now());
        drop(self.step());
    }

    /// Panel opening 1 closes, and its box stays mounted.
    fn close_panel(&mut self) {
        let now = Instant::now();
        self.on_tasks(TasksInput::Leave);
        let left = NativeEvent::Chat(self.visit.clone(), chat::Input::Leave);
        let _ = self.shell.native(left, now);
        // The first Esc can go to something the panel shows.
        for _ in 0..2 {
            let closed = NativeEvent::Typing(TypingEvent::Escape(1));
            let _ = self.shell.native(closed, now);
        }
        drop(self.step());
        assert!(self.shell.panel().is_none());
        assert!(self.shell.composer_for_tests().is_none(), "no box shows");
    }

    /// The panel opens again, on the Tasks tab as it was left.
    fn reopen_panel(&mut self) {
        let effect = KeyEffect::OpenInput;
        let keys = NativeEvent::Keys { stamp: 1, effect };
        let _ = self.shell.native(keys, Instant::now());
        for shown in [TypingEvent::Shown(2), TypingEvent::Activated(2)] {
            let _ = (self.shell).native(NativeEvent::Typing(shown), Instant::now());
        }
        self.visit = Visit::new(Host::Panel(2));
        self.on_tasks(TasksInput::Enter(String::new()));
        let entered = NativeEvent::Chat(self.visit.clone(), chat::Input::Enter);
        let _ = self.shell.native(entered, Instant::now());
        drop(self.step());
    }
}

/// With the panel closed nobody sees New's draft, so a hold is for Kumo's chat: it tells no app, and
/// the link is still on New when the panel opens again. Mutation: keep New the target of a closed
/// panel.
#[test]
fn a_hold_with_the_panel_closed_leaves_news_link_alone() {
    let mut chat = chat_open();
    chat.on_tasks(TasksInput::Enter(String::new()));
    chat.on_tasks(TasksInput::Open(Open::New));
    let _ = chat.mount(1);
    chat.link("Notes");
    assert_eq!(chat.linked().as_deref(), Some("Notes"));
    chat.close_panel();
    drop(controls_of(&chat.controls));
    hold_tests::sent(&mut chat.shell);
    let told: Vec<_> = (controls_of(&chat.controls).into_iter())
        .filter_map(|told| match told {
            ControlToBrain::VoiceHoldRecognized { thread, .. } => Some(format!("{thread:?}")),
            ControlToBrain::HoldApp { app, .. } => Some(app.as_str().to_owned()),
            ControlToBrain::KeyUp { .. } => Some("up".to_owned()),
            _ => None,
        })
        .collect();
    assert_eq!(told, ["Some(ThreadId(1))", "up"]);
    chat.reopen_panel();
    assert_eq!(chat.linked().as_deref(), Some("Notes"));
}

/// A closed panel's box stays mounted. New opened in it again is another pane, which that box leaves
/// its draft to enter, so the words that waited show. Mutation: keep the draft of a box that left.
#[test]
fn words_that_waited_show_when_new_opens_after_the_panel_closed() {
    let mut chat = chat_open();
    chat.on_tasks(TasksInput::Enter(String::new()));
    chat.on_tasks(TasksInput::Open(Open::New));
    let (field, _) = chat.mount(1);
    let source = chat.sent(field, "came back");
    named(&mut chat, 5, 7, 1, None);
    let words = "".into();
    let _ = chat.boxed(BoxInput::Leave { source, words });
    chat.on_tasks(TasksInput::Open(Open::New));
    let (source, _) = chat.mount(2);
    chat.link("Notes");
    let (slot, pane) = chat.projected().expect("New's box");
    named(&mut chat, 5, 7, 1, Some(ErrorKey::LocalOff));
    chat.ask(Input::Unlink(slot));
    chat.close_panel();
    chat.reopen_panel();
    chat.on_tasks(TasksInput::Open(Open::New));
    let (still, again) = chat.projected().expect("New's box");
    assert_eq!(still, slot);
    assert_ne!(again, pane, "so its box leaves and enters again");
    let words = "".into();
    let _ = chat.boxed(BoxInput::Leave { source, words });
    assert_eq!(chat.mount(3).1, "came back");
}

/// Of two drafts that wait with words, the one that came back first shows first. Mutation: the last.
#[test]
fn the_oldest_words_that_waited_show_first() {
    let mut chat = chat_open();
    assert!(chat.shell.chat.runs_mut().select_thread(None));
    let (field, _) = chat.mount(1);
    let source = chat.sent(field, "older");
    named(&mut chat, 5, 7, 1, None);
    let words = "".into();
    let _ = chat.boxed(BoxInput::Leave { source, words });
    assert!(chat.shell.chat.runs_mut().select_thread(None));
    let (field, _) = chat.mount(2);
    chat.link("Notes");
    named(&mut chat, 5, 7, 1, Some(ErrorKey::LocalOff));
    let source = chat.sent(field, "newer");
    chat.link("Mail");
    named(&mut chat, 6, 8, 2, None);
    let words = "".into();
    let _ = chat.boxed(BoxInput::Leave { source, words });
    assert!(chat.shell.chat.runs_mut().select_thread(None));
    let (source, _) = chat.mount(3);
    named(&mut chat, 6, 8, 2, Some(ErrorKey::LocalOff));
    let (slot, _) = chat.projected().expect("New's box");
    chat.ask(Input::Unlink(slot));
    let words = "".into();
    let _ = chat.boxed(BoxInput::Leave { source, words });
    assert_eq!(chat.mount(4).1, "older");
}

/// With nothing left in any New draft, New stays on the one it shows. Mutation: go to any that waits.
#[test]
fn an_empty_new_draft_never_gives_way_to_another() {
    let (mut chat, _) = behind_a_removed_link();
    let (field, _) = chat.mount(3);
    let shown = chat.projected().map(|(slot, _)| slot);
    let source = Source { edits: 1, ..field };
    let words = "".into();
    let _ = chat.boxed(BoxInput::Leave { source, words });
    for _ in 0..2 {
        assert_eq!(chat.projected().map(|(slot, _)| slot), shown);
    }
}

/// Words that came back behind New's linked draft show once its link is off and its box has left; an
/// open box keeps its draft. Mutations: leave them waiting; change the draft under the open box; forget
/// the empty draft, and a key that comes late for it.
#[test]
fn words_that_waited_behind_a_link_show_once_it_is_removed() {
    let (mut chat, source) = behind_a_removed_link();
    let (field, words) = chat.mount(3);
    assert_eq!(words, "came back");
    // The box before took one more key as it left: the draft it was for waits in turn.
    let source = Source { edits: 1, ..source };
    let words = "x".into();
    let _ = chat.boxed(BoxInput::Late {
        source,
        words,
        typed: Typed::Before,
    });
    let source = chat.sent(field, "came back");
    named(&mut chat, 6, 8, 2, None);
    let words = "".into();
    let _ = chat.boxed(BoxInput::Leave { source, words });
    assert!(chat.shell.chat.runs_mut().select_thread(None));
    assert_eq!(chat.mount(4).1, "x");
}

/// Words that waited bring their own link when New's draft before them becomes a task. Mutation: take
/// any draft's link for the one set on New.
#[test]
fn words_that_waited_keep_their_own_link() {
    let mut chat = chat_open();
    let field = chat.new_from_notes();
    let source = chat.sent(field, "first");
    named(&mut chat, 5, 7, 1, None);
    let words = "".into();
    let _ = chat.boxed(BoxInput::Leave { source, words });
    assert!(chat.shell.chat.runs_mut().select_thread(None));
    let (field, _) = chat.mount(2);
    let source = Source { edits: 1, ..field };
    let words = "second".into();
    let _ = chat.boxed(BoxInput::Leave { source, words });
    named(&mut chat, 5, 7, 1, Some(ErrorKey::LocalOff));
    let (field, words) = chat.mount(3);
    assert_eq!((chat.linked(), &*words), (None, "second"));
    let source = chat.sent(field, "second");
    named(&mut chat, 6, 8, 2, None);
    let words = "".into();
    let _ = chat.boxed(BoxInput::Leave { source, words });
    assert!(chat.shell.chat.runs_mut().select_thread(None));
    let (_, words) = chat.mount(4);
    assert_eq!(
        (chat.linked().as_deref(), &*words),
        (Some("Notes"), "first")
    );
}

/// A New draft with only a link isn't empty, so one that rolls back waits behind it. An erase takes
/// the link. Mutations: ask custody alone whether the draft is empty; keep it through an erase.
#[test]
fn a_draft_with_only_a_link_keeps_its_place_until_an_erase() {
    use kumochi_protocol::message::EraseState;
    use kumochi_shell_core::key_paste::KeyPaste;
    use kumochi_shell_core::runs::Models;

    let mut chat = chat_open();
    assert!(chat.shell.chat.runs_mut().select_thread(None));
    let (field, _) = chat.mount(1);
    let source = chat.sent(field, "first");
    named(&mut chat, 5, 7, 1, None);
    let words = "".into();
    let _ = chat.boxed(BoxInput::Leave { source, words });
    assert!(chat.shell.chat.runs_mut().select_thread(None));
    let (source, _) = chat.mount(2);
    chat.link("Notes");
    let words = "".into();
    let _ = chat.boxed(BoxInput::Leave { source, words });
    named(&mut chat, 5, 7, 1, Some(ErrorKey::LocalOff));
    assert_eq!(chat.linked().as_deref(), Some("Notes"));
    let (slot, _) = chat.shell.box_slot_for_tests().expect("a box");
    assert!(chat.shell.links_for_tests(slot));

    let asked =
        (chat.shell.chat.runs_mut()).confirm_erase(Models::Keep, &KeyPaste::default(), |_| true);
    assert_eq!(asked, Ok(()));
    let _ = chat.shell.apply(LinkEvent::ProfileErase {
        generation: 1,
        request: Some(1),
        state: EraseState::Restarting,
        maintenance: false,
    });
    assert!(!chat.shell.links_for_tests(slot));
}

/// A press that waits for speech was made before the box showed the link, so a new link takes it
/// back; removing one lets it go on, unlinked. Mutations: let the press go with a link nobody saw;
/// take it back for a removed one.
#[test]
fn a_new_link_takes_a_waiting_send_back_and_a_removed_one_does_not() {
    for removes in [false, true] {
        let t0 = Instant::now();
        let mut chat = speaking_box(t0);
        assert!(chat.shell.chat.runs_mut().select_thread(None));
        let (field, _) = chat.mount(1);
        if removes {
            chat.link("Notes");
        }
        let press = BoxInput::Press {
            seen: Seen::default(),
            source: Source { edits: 1, ..field },
            words: "first".into(),
        };
        chat.ask_at(Input::Box(press), t0);
        assert!(chat.box_told().is_empty(), "it waits for speech");
        if removes {
            let (slot, _) = chat.shell.box_slot_for_tests().expect("a box");
            chat.ask(Input::Unlink(slot));
        } else {
            chat.link("Notes");
        }
        pair_reads(&chat, TurnBlock::Open, None);
        tick(&mut chat.shell, t0 + RECHECK);
        drop(chat.box_told());
        let went = if removes {
            turns([(1, "first")])
        } else {
            Vec::new()
        };
        assert_eq!(chat.linked_turns(), went);
    }
}
