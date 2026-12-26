use kumochi_protocol::geometry::{DisplayId, PhysicalPoint, ReleasePointer};
use kumochi_protocol::message::{
    AudioSession, DataToBrain, Incarnation, LeaseGeneration, NoticeRevision, Phase, RunId,
    ThreadId, TypedRelease, WorkingTask,
};

use super::{
    Admission, Decision, Hide, Notice, Pictured, ScreenCheck, Submission, Ticked, Typing,
    Unpictured, admit, decide, notice, restore, settle, submit,
};
use crate::link::{LinkHandle, Session};
use crate::runs::{Refused, Runs};
use crate::strings::{Strings, Text};

#[test]
fn reopening_active_input_keeps_blur_dismissal() {
    let mut typing = Typing::default();
    assert!(typing.open(), "a hidden panel just opened");
    typing.activated();
    assert!(!typing.open(), "an already-open panel stays open");
    assert!(typing.close(Hide::Deactivated), "reopening kept activation");
    assert!(!typing.visible, "blur hid the panel");
    assert!(typing.open(), "the panel reopens after blur");
    assert!(
        !typing.close(Hide::Deactivated),
        "blur before activation is ignored"
    );
    assert!(typing.visible, "the panel is still available to click");
    assert!(
        typing.close(Hide::Dismiss),
        "cancel hides an unactivated panel"
    );
    typing.activated();
    assert!(
        !typing.close(Hide::Deactivated),
        "a late blur doesn't hide it twice"
    );
}

#[test]
fn explicit_cancel_can_restore_foreground_but_blur_cannot() {
    assert!(Hide::Dismiss.restores_foreground(), "cancel returns focus");
    assert!(
        !Hide::Deactivated.restores_foreground(),
        "blur leaves focus with the new owner"
    );
}

#[test]
fn blank_enter_preserves_the_retained_notice_until_a_turn_is_sent() {
    let (link, sent) = LinkHandle::recording();
    let session = Session::detached(1, Incarnation(1));
    let mut runs = Runs::default();
    runs.connected(1);
    runs.settings(ThreadId(3));
    assert_eq!(admit(&link, Some(&session)), Admission::Proceed);
    let mut error = Some("Couldn't save that setting. Try again.".to_owned());
    let mut refusal = None;

    let blank = submit(&mut runs, &link, Some(&session), "  ");
    assert_eq!(blank, Submission::Blank);
    assert_eq!(sent.try_recv(), Err(async_channel::TryRecvError::Empty));
    blank.update_notice(&mut error, &mut refusal);
    assert!(matches!(
        notice(refusal, error.as_deref()),
        Notice::Recovery("Couldn't save that setting. Try again.")
    ));
    assert_eq!(refusal, None);

    Submission::Refused(Text::TurnBusy).update_notice(&mut error, &mut refusal);
    assert!(matches!(
        notice(refusal, error.as_deref()),
        Notice::Refusal(Text::TurnBusy)
    ));
    let submitted = submit(&mut runs, &link, Some(&session), "a new draft");
    assert_eq!(submitted, Submission::Sent);
    let DataToBrain::TextSubmit { text, .. } = sent.try_recv().expect("the typed turn") else {
        panic!("expected a typed turn");
    };
    assert_eq!(text.as_str(), "a new draft");
    submitted.update_notice(&mut error, &mut refusal);
    assert_eq!((error, refusal), (None, None));
    assert!(matches!(notice(refusal, None::<&str>), Notice::Fallback));
}

#[test]
fn a_local_refusal_preserves_the_dock_facing_brain_error() {
    let strings = Strings::english();
    let saved = "Your settings file can't be read, so changes aren't saved. Repair or delete config.toml, then restart.";
    let mut error = Some(saved.to_owned());
    let mut refusal = None;
    let link = LinkHandle::detached();
    let session = Session::detached(1, Incarnation(1));
    let mut runs = Runs::default();
    runs.connected(1);
    runs.settings(ThreadId(3));

    let refused = submit(&mut runs, &link, Some(&session), "keep this draft");
    assert_eq!(refused, Submission::Refused(Text::TurnOffline));
    for (result, expected) in [
        (refused, "Not sent: the background process isn't connected."),
        (
            Submission::from(Err(Refused::TooLong)),
            "That message is too long to send.",
        ),
    ] {
        result.update_notice(&mut error, &mut refusal);
        assert_eq!(error.as_deref(), Some(saved));
        let Notice::Refusal(text) = notice(refusal, error.as_deref()) else {
            panic!("the local refusal should win over recovery");
        };
        assert_eq!(strings.get(text), expected);
    }
    assert!(matches!(
        notice(None, error.as_deref()),
        Notice::Recovery(text) if text == saved
    ));
}

#[test]
fn a_pre_settings_refusal_never_becomes_a_dock_or_tasks_error() {
    let strings = Strings::english();
    let mut runs = Runs::default();
    runs.connected(1);
    let (link, sent) = LinkHandle::recording();
    let session = Session::detached(1, Incarnation(1));
    let result = submit(&mut runs, &link, Some(&session), "typed");
    assert_eq!(result, Submission::Refused(Text::TurnOffline));
    assert_eq!(sent.try_recv(), Err(async_channel::TryRecvError::Empty));
    let mut error: Option<String> = None;
    let mut refusal = None;
    result.update_notice(&mut error, &mut refusal);
    assert_eq!(error, None);
    assert_eq!(refusal, Some(Text::TurnOffline));
    let Notice::Refusal(text) = notice(refusal, error.as_deref()) else {
        panic!("the local refusal should be visible");
    };
    assert_eq!(
        strings.get(text),
        "Not sent: the background process isn't connected."
    );
}

#[test]
fn recovery_fills_an_empty_draft_without_overwriting_new_input() {
    let restored = restore("", "Exact draft: café ✓".into()).expect("an empty draft");
    assert_eq!(restored.as_str(), "Exact draft: café ✓");
    for draft in ["newer draft", " "] {
        assert_eq!(restore(draft, "older failed turn".into()), None);
    }
}

/// Kumo's chat on pair 1 while task 8's run 2 works.
fn kumo_while_a_task_works() -> (Runs, WorkingTask) {
    let mut runs = Runs::default();
    runs.connected(1);
    runs.settings(ThreadId(1));
    let working = WorkingTask {
        thread: ThreadId(8),
        run: RunId(2),
    };
    runs.apply_state(working.run, working.thread, Phase::Thinking, None);
    (runs, working)
}

#[test]
fn a_send_decides_from_the_pair_the_draft_and_the_working_task() {
    let mut runs = Runs::default();
    runs.connected(1);
    assert!(matches!(
        decide(&runs, Admission::Proceed, "hello"),
        Decision::Refused(Text::TurnOffline)
    ));
    runs.settings(ThreadId(1));
    assert!(matches!(
        decide(&runs, Admission::Proceed, "hello"),
        Decision::Now
    ));
    for blank in ["", " \n\t"] {
        assert!(matches!(
            decide(&runs, Admission::Proceed, blank),
            Decision::Ignore
        ));
        assert!(matches!(
            decide(&runs, Admission::Wait, blank),
            Decision::Ignore
        ));
    }
    assert!(matches!(
        decide(&runs, Admission::Ignore, "hello"),
        Decision::Ignore
    ));
    assert!(matches!(
        decide(&runs, Admission::Wait, "hello"),
        Decision::Wait
    ));
    assert!(matches!(
        decide(&runs, Admission::Refused(Text::TurnBusy), "hello"),
        Decision::Refused(Text::TurnBusy)
    ));
    let too_long = "x".repeat(kumochi_protocol::frame::Pipe::Data.max_payload());
    assert!(matches!(
        decide(&runs, Admission::Wait, &too_long),
        Decision::Refused(Text::TurnTooLong)
    ));

    let (runs, working) = kumo_while_a_task_works();
    let Decision::Ask(offer) = decide(&runs, Admission::Proceed, "stop it") else {
        panic!("a send from Kumo's chat while a task works asks first");
    };
    assert_eq!(offer.working(), working);
    assert!(matches!(
        decide(&runs, Admission::Wait, "stop it"),
        Decision::Wait
    ));
}

#[test]
fn the_question_closes_with_nothing_stopped_when_the_task_ends_first() {
    let (link, sent) = LinkHandle::recording();
    let session = Session::detached(1, Incarnation(1));
    let (mut runs, working) = kumo_while_a_task_works();
    let Decision::Ask(offer) = decide(&runs, admit(&link, Some(&session)), "my words") else {
        panic!("asks first");
    };
    assert!(runs.replacement_stands(&offer));
    runs.apply_state(working.run, working.thread, Phase::Done, None);
    assert!(!runs.replacement_stands(&offer), "the task finished");
    assert_eq!(
        runs.confirm_task_replacement(offer, "my words", AudioSession::Legacy, |turn| {
            link.send_data(&session, turn)
        }),
        Err(Refused::Busy),
    );
    assert_eq!(sent.try_recv(), Err(async_channel::TryRecvError::Empty));
    assert!(matches!(
        decide(&runs, admit(&link, Some(&session)), "my words"),
        Decision::Now
    ));
}

#[test]
fn the_question_closes_when_its_target_or_pair_changes() {
    let (mut runs, _) = kumo_while_a_task_works();
    let Decision::Ask(offer) = decide(&runs, Admission::Proceed, "words") else {
        panic!("asks first");
    };
    assert!(runs.select_thread(Some(ThreadId(9))));
    assert!(!runs.replacement_stands(&offer), "another target");
    runs.back_to_kumo();
    assert!(!runs.replacement_stands(&offer), "a new selection");

    let (mut runs, _) = kumo_while_a_task_works();
    let Decision::Ask(offer) = decide(&runs, Admission::Proceed, "words") else {
        panic!("asks first");
    };
    runs.disconnected();
    assert!(!runs.replacement_stands(&offer), "the pair dropped");

    let (mut runs, working) = kumo_while_a_task_works();
    let Decision::Ask(offer) = decide(&runs, Admission::Proceed, "words") else {
        panic!("asks first");
    };
    runs.apply_state(RunId(3), working.thread, Phase::Thinking, None);
    assert!(
        !runs.replacement_stands(&offer),
        "a different run of the task works now"
    );
}

#[test]
fn the_answer_sends_only_the_words_asked_about_and_stops_only_the_task_named() {
    let (link, sent) = LinkHandle::recording();
    let session = Session::detached(1, Incarnation(1));
    let (mut runs, working) = kumo_while_a_task_works();
    let Decision::Ask(offer) = decide(&runs, Admission::Proceed, "my words") else {
        panic!("asks first");
    };
    assert_eq!(
        runs.submit("my words", |_| panic!("needs the answer")),
        Err(Refused::Busy)
    );
    runs.confirm_task_replacement(offer, "my words", AudioSession::Legacy, |turn| {
        link.send_data(&session, turn)
    })
    .expect("sent");
    assert_eq!(
        sent.try_recv(),
        Ok(DataToBrain::ReplaceTask {
            turn: 1,
            target: Some(ThreadId(1)),
            working,
            text: "my words".into(),
        })
    );
}

#[test]
fn only_an_accepted_send_of_the_words_still_in_the_box_clears_it() {
    let mut draft = "café ✓".to_owned();
    for refused in [
        Submission::Refused(Text::TurnBusy),
        Submission::Refused(Text::TurnOffline),
        Submission::Blank,
    ] {
        settle(&mut draft, "café ✓", refused);
        assert_eq!(draft, "café ✓");
    }
    let mut edited = "café ✓ and more".to_owned();
    settle(&mut edited, "café ✓", Submission::Sent);
    assert_eq!(edited, "café ✓ and more", "typed while the send was out");
    settle(&mut draft, "café ✓", Submission::Sent);
    assert_eq!(draft, "");
}

#[test]
fn a_screen_check_falls_when_its_chat_is_cleared_and_stands_when_its_offer_moves() {
    let ticked = ScreenCheck {
        target: 3,
        clears: 0,
        pair: 7,
        choice: 2,
        notice: NoticeRevision::FIRST,
    };
    let cleared = ScreenCheck {
        clears: 1,
        ..ticked
    };
    assert!(!ticked.stands(cleared));
    let restamped = ScreenCheck {
        notice: NoticeRevision::FIRST.next(),
        ..ticked
    };
    assert!(ticked.stands(restamped));
}

#[test]
fn a_screen_check_is_used_once_by_a_decided_send_in_its_context() {
    let ticked = ScreenCheck {
        target: 3,
        clears: 0,
        pair: 7,
        choice: 2,
        notice: NoticeRevision::FIRST,
    };
    let moved = NoticeRevision::FIRST.next();
    let (runs, _) = kumo_while_a_task_works();
    let Decision::Ask(offer) = decide(&runs, Admission::Proceed, "stop it") else {
        panic!("sending stops the working task");
    };
    let Decision::Ask(again) = decide(&runs, Admission::Proceed, "stop it") else {
        panic!("sending stops the working task");
    };
    let cases = [
        (
            Decision::Now,
            ticked,
            Some(Ok(Ticked(NoticeRevision::FIRST))),
            false,
        ),
        (
            Decision::Now,
            ScreenCheck {
                notice: moved,
                ..ticked
            },
            Some(Err(Unpictured::Moved)),
            false,
        ),
        (
            Decision::Ask(offer),
            ticked,
            Some(Err(Unpictured::Working)),
            true,
        ),
        (Decision::Refused(Text::TurnBusy), ticked, None, false),
        (Decision::Wait, ticked, None, true),
        (Decision::Ignore, ticked, None, true),
        (
            Decision::Now,
            ScreenCheck {
                target: 4,
                ..ticked
            },
            Some(Err(Unpictured::Moved)),
            false,
        ),
        (
            Decision::Wait,
            ScreenCheck { pair: 8, ..ticked },
            Some(Err(Unpictured::Moved)),
            false,
        ),
        (
            Decision::Wait,
            ScreenCheck {
                choice: 3,
                ..ticked
            },
            Some(Err(Unpictured::Moved)),
            false,
        ),
        (
            Decision::Ask(again),
            ScreenCheck { pair: 8, ..ticked },
            Some(Err(Unpictured::Moved)),
            false,
        ),
        (
            Decision::Ignore,
            ScreenCheck { pair: 8, ..ticked },
            None,
            false,
        ),
    ];
    for (decision, now, taken, kept) in cases {
        let mut check = Some(ticked);
        assert_eq!(
            ScreenCheck::take(&mut check, now, &decision),
            taken,
            "{decision:?} at {now:?}"
        );
        assert_eq!(check, kept.then_some(ticked), "{decision:?} at {now:?}");
    }
    assert_eq!(ScreenCheck::take(&mut None, ticked, &Decision::Now), None);
    let pointer = ReleasePointer(PhysicalPoint([1, 2]));
    assert_eq!(
        Ticked(moved).release(LeaseGeneration(4), 10, 11, pointer, DisplayId::new(5)),
        Pictured(TypedRelease {
            lease: LeaseGeneration(4),
            t_qpc: 10,
            excluded_qpc: 11,
            pointer,
            display: DisplayId::new(5),
            notice: moved,
        })
    );
}
