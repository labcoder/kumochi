//! A message's Try again or Ask again: one press is one decision, which re-checks the pair, the
//! turns sent since, the selection and the page right before it sends the event, never words.

use kumochi_protocol::message::{
    DataToBrain, ErrorKey, EventId, Incarnation, Phase, RepeatHow, RunId, RunOrigin, ThreadId,
    WorkingTask,
};

use super::{Asking, RepeatDecision, RepeatRefusal, Runs};
use crate::presence::typing::Admission;
use crate::strings::Text;

const EVENT: EventId = EventId(7);
const KUMO: ThreadId = ThreadId(1);

/// Connected to brain 1, with main thread 1 as Kumo and no scene to recover.
fn ready() -> Runs {
    let mut runs = Runs::default();
    runs.met(Incarnation(1));
    runs.connected(1);
    runs.settings(KUMO);
    runs.apply_scenes(&[]).expect("valid");
    runs
}

fn page(how: Option<RepeatHow>) -> impl Fn(EventId) -> Option<RepeatHow> {
    move |event| how.filter(|_| event == EVENT)
}

fn repeat(turn: u32, how: RepeatHow, working: Option<WorkingTask>) -> DataToBrain {
    DataToBrain::Repeat {
        turn,
        thread: KUMO,
        event: EVENT,
        how,
        working,
    }
}

/// A repeat the store refused for the thread's model says so, not that Kumo is busy.
/// Mutation: map every reason but `NotRepeatable` to `Busy`.
#[test]
fn a_model_unavailable_refusal_is_not_busy() {
    let mut runs = ready();
    assert!(runs.ask_repeat(EVENT, RepeatHow::TryAgain));
    let page = page(Some(RepeatHow::TryAgain));
    assert_eq!(
        runs.decide_repeat(Admission::Proceed, &page, None, |_| Ok(())),
        RepeatDecision::Sent
    );
    let reason = ErrorKey::ModelUnavailable.into();
    assert_eq!(runs.refused(1, Some(KUMO), Some(&reason)), None);
    assert_eq!(
        runs.asking(EVENT),
        Asking::Refused(RepeatRefusal::ModelUnavailable)
    );
}

#[test]
fn a_press_sends_the_event_once_and_its_refusal_puts_nothing_back() {
    let mut runs = ready();
    assert!(runs.ask_repeat(EVENT, RepeatHow::TryAgain));
    assert!(
        !runs.ask_repeat(EVENT, RepeatHow::TryAgain),
        "a second press"
    );
    assert_eq!(runs.asking(EVENT), Asking::Sending);
    let mut sent = Vec::new();
    let page = page(Some(RepeatHow::TryAgain));
    assert_eq!(
        runs.decide_repeat(Admission::Proceed, &page, None, |message| {
            sent.push(message);
            Ok(())
        }),
        RepeatDecision::Sent
    );
    assert_eq!(sent, [repeat(1, RepeatHow::TryAgain, None)]);
    assert_eq!(runs.asking(EVENT), Asking::Sending);
    assert!(
        !runs.ask_repeat(EVENT, RepeatHow::TryAgain),
        "a press while it goes"
    );
    assert_eq!(
        runs.decide_repeat(Admission::Proceed, &page, None, |_| panic!("used up")),
        RepeatDecision::Ignore
    );
    assert_eq!(
        runs.refused(1, Some(KUMO), None),
        None,
        "no words go back in the box"
    );
    assert_eq!(runs.asking(EVENT), Asking::Refused(RepeatRefusal::Busy));
    assert_eq!(runs.asking(EventId(8)), Asking::Idle);
    assert!(
        runs.ask_repeat(EVENT, RepeatHow::TryAgain),
        "a refused one is pressed again"
    );
}

#[test]
fn its_runs_first_state_settles_the_row() {
    let mut runs = ready();
    assert!(runs.ask_repeat(EVENT, RepeatHow::AskAgain));
    let page = page(Some(RepeatHow::AskAgain));
    assert_eq!(
        runs.decide_repeat(Admission::Proceed, page, None, |_| Ok(())),
        RepeatDecision::Sent
    );
    assert_eq!(runs.asking(EVENT), Asking::Sending);
    runs.apply_run_state(
        RunId(2),
        KUMO,
        Phase::Thinking,
        None,
        Some(RunOrigin::Typed { turn: 1 }),
    );
    assert_eq!(runs.asking(EVENT), Asking::Idle);
}

#[test]
fn each_check_at_the_decision_refuses_with_its_reason_and_uses_the_press_up() {
    type Setup = fn(&mut Runs);
    let typed: Setup = |runs| runs.submit("newer", |_| true).expect("sent");
    let moved: Setup = |runs| assert!(runs.select_thread(Some(ThreadId(9))));
    let cases: [(Admission, Setup, Option<RepeatHow>, RepeatRefusal); 7] = [
        (
            Admission::Ignore,
            |_| {},
            Some(RepeatHow::TryAgain),
            RepeatRefusal::Offline,
        ),
        (
            Admission::Proceed,
            |runs| runs.connected(2),
            Some(RepeatHow::TryAgain),
            RepeatRefusal::Offline,
        ),
        (
            Admission::Refused(Text::TurnBusy),
            |_| {},
            Some(RepeatHow::TryAgain),
            RepeatRefusal::Busy,
        ),
        (
            Admission::Proceed,
            typed,
            Some(RepeatHow::TryAgain),
            RepeatRefusal::Superseded,
        ),
        (
            Admission::Proceed,
            moved,
            Some(RepeatHow::TryAgain),
            RepeatRefusal::Busy,
        ),
        (
            Admission::Proceed,
            |_| {},
            None,
            RepeatRefusal::Unrepeatable,
        ),
        (
            Admission::Proceed,
            |_| {},
            Some(RepeatHow::AskAgain),
            RepeatRefusal::Unrepeatable,
        ),
    ];
    for (n, (admission, setup, offered, why)) in cases.into_iter().enumerate() {
        let mut runs = ready();
        assert!(runs.ask_repeat(EVENT, RepeatHow::TryAgain));
        setup(&mut runs);
        assert_eq!(
            runs.decide_repeat(admission, page(offered), None, |_| panic!("refused")),
            RepeatDecision::Refused(why),
            "case {n}"
        );
        assert_eq!(runs.asking(EVENT), Asking::Refused(why), "case {n}");
        assert_eq!(
            runs.decide_repeat(
                Admission::Proceed,
                page(Some(RepeatHow::TryAgain)),
                None,
                |_| panic!("used up")
            ),
            RepeatDecision::Ignore,
            "case {n}"
        );
    }
}

#[test]
fn a_send_says_whether_the_pair_refused_or_is_gone() {
    use crate::link::SendDenied;
    for (denied, why) in [
        (SendDenied::Busy, RepeatRefusal::Busy),
        (SendDenied::Offline, RepeatRefusal::Offline),
    ] {
        let mut runs = ready();
        assert!(runs.ask_repeat(EVENT, RepeatHow::TryAgain));
        assert_eq!(
            runs.decide_repeat(
                Admission::Proceed,
                page(Some(RepeatHow::TryAgain)),
                None,
                |_| Err(denied)
            ),
            RepeatDecision::Refused(why),
            "{denied:?}"
        );
        assert_eq!(runs.asking(EVENT), Asking::Refused(why), "{denied:?}");
    }
}

#[test]
fn a_wait_keeps_the_press_and_a_working_task_is_asked_about_first() {
    let mut runs = ready();
    let page = page(Some(RepeatHow::AskAgain));
    assert!(runs.ask_repeat(EVENT, RepeatHow::AskAgain));
    assert_eq!(
        runs.decide_repeat(Admission::Wait, &page, None, |_| panic!("waits")),
        RepeatDecision::Wait
    );
    assert_eq!(runs.asking(EVENT), Asking::Sending);
    let working = WorkingTask {
        thread: ThreadId(8),
        run: RunId(2),
    };
    runs.apply_state(working.run, working.thread, Phase::Thinking, None);
    assert_eq!(
        runs.decide_repeat(Admission::Proceed, &page, None, |_| panic!("asks first")),
        RepeatDecision::Ask(working)
    );
    assert_eq!(runs.repeat_asked(), Some(EVENT));
    let mut sent = Vec::new();
    assert_eq!(
        runs.decide_repeat(Admission::Proceed, &page, Some(working), |message| {
            sent.push(message);
            Ok(())
        }),
        RepeatDecision::Sent
    );
    assert_eq!(sent, [repeat(1, RepeatHow::AskAgain, Some(working))]);

    let mut runs = ready();
    runs.apply_state(working.run, working.thread, Phase::Thinking, None);
    assert!(runs.ask_repeat(EVENT, RepeatHow::AskAgain));
    assert_eq!(
        runs.decide_repeat(Admission::Proceed, &page, None, |_| panic!("asks first")),
        RepeatDecision::Ask(working)
    );
    runs.drop_repeat();
    assert_eq!(runs.asking(EVENT), Asking::Idle, "Not now drops it");
    assert_eq!(
        runs.decide_repeat(Admission::Proceed, &page, Some(working), |_| panic!(
            "dropped"
        )),
        RepeatDecision::Ignore
    );
}

/// A confirmed task must be the one working: a confirmation for another task, or for one while
/// nothing works, is refused as Busy and sends nothing.
/// Mutation: drop the `working != confirmed` refusal in `decide_repeat`.
#[test]
fn a_confirmation_for_a_task_that_is_not_working_is_refused() {
    let working = WorkingTask {
        thread: ThreadId(8),
        run: RunId(2),
    };
    let stale = WorkingTask {
        thread: ThreadId(9),
        run: RunId(3),
    };
    for (live, confirmed) in [(Some(working), stale), (None, working)] {
        let mut runs = ready();
        if let Some(live) = live {
            runs.apply_state(live.run, live.thread, Phase::Thinking, None);
        }
        assert!(runs.ask_repeat(EVENT, RepeatHow::AskAgain));
        assert_eq!(
            runs.decide_repeat(
                Admission::Proceed,
                page(Some(RepeatHow::AskAgain)),
                Some(confirmed),
                |_| panic!("a mismatched confirmation sends nothing"),
            ),
            RepeatDecision::Refused(RepeatRefusal::Busy)
        );
        assert_eq!(runs.asking(EVENT), Asking::Refused(RepeatRefusal::Busy));
    }
}

#[test]
fn a_store_refusal_settles_its_repeat_and_keeps_the_live_run_stoppable() {
    use kumochi_protocol::message::{ErrorKey, UserError};

    let mut runs = ready();
    runs.apply_run_state(
        RunId(1),
        KUMO,
        Phase::Thinking,
        None,
        Some(RunOrigin::Typed { turn: 1 }),
    );
    assert!(runs.ask_repeat(EVENT, RepeatHow::TryAgain));
    let page = page(Some(RepeatHow::TryAgain));
    assert_eq!(
        runs.decide_repeat(Admission::Proceed, &page, None, |_| Ok(())),
        RepeatDecision::Sent
    );
    let reason: UserError = ErrorKey::NotRepeatable.into();
    assert_eq!(runs.refused(1, Some(KUMO), Some(&reason)), None);
    assert_eq!(
        runs.asking(EVENT),
        Asking::Refused(RepeatRefusal::Unrepeatable),
        "the store's reason reaches the row"
    );
    assert_eq!(
        runs.stoppable(),
        Some(RunId(1)),
        "the refusal never displaces the live run"
    );
}
