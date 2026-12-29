use kumochi_protocol::geometry::{DisplayId, PhysicalPoint, ReleasePointer};
use kumochi_protocol::message::{
    AudioSession, DataToBrain, Incarnation, LeaseGeneration, NoticeRevision, Phase, RunId,
    ThreadId, TypedRelease, WorkingTask,
};

use super::{
    Admission, Decision, Pictured, ScreenCheck, Submission, Ticked, Unpictured, admit, decide,
    submit,
};
use crate::link::{LinkHandle, Session};
use crate::runs::{Refused, Runs};
use crate::strings::{Strings, Text};

#[test]
fn a_blank_enter_sends_nothing_and_a_refusal_says_why() {
    let strings = Strings::english();
    let (link, sent) = LinkHandle::recording();
    let session = Session::detached(1, Incarnation(1));
    let mut runs = Runs::default();
    runs.connected(1);
    for (refused, expected) in [
        (
            submit(&mut runs, &link, Some(&session), "before settings"),
            "Not sent: the background process isn't connected.",
        ),
        (
            Submission::from(Err(Refused::TooLong)),
            "That message is too long to send.",
        ),
    ] {
        let Submission::Refused(text) = refused else {
            panic!("expected a refusal, got {refused:?}");
        };
        assert_eq!(strings.get(text), expected);
    }
    runs.settings(ThreadId(3));
    assert_eq!(admit(&link, Some(&session)), Admission::Proceed);
    let blank = submit(&mut runs, &link, Some(&session), "  ");
    assert_eq!(blank, Submission::Blank);
    assert_eq!(sent.try_recv(), Err(async_channel::TryRecvError::Empty));

    let submitted = submit(&mut runs, &link, Some(&session), "a new draft");
    assert_eq!(submitted, Submission::Sent);
    let DataToBrain::TextSubmit { text, .. } = sent.try_recv().expect("the typed turn") else {
        panic!("expected a typed turn");
    };
    assert_eq!(text.as_str(), "a new draft");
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
