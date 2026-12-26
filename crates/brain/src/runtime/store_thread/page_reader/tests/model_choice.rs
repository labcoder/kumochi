use super::*;

use kumochi_protocol::message::{ChoiceRead, ChoiceRev, SavedChoice};

use crate::coordinator::ModelRead;
use crate::recall::control::{Control, READ_TIME};
use crate::runtime::store_thread::page_reader::context;

const TASK: ThreadId = ThreadId(2);

fn read(request: u32) -> StoreOp {
    StoreOp::ReadModel(ModelRead {
        session: 1,
        request,
        thread: TASK,
        control: Control::new(std::time::Instant::now() + READ_TIME),
    })
}

fn answered(reply: Input) -> (u32, ChoiceRead) {
    let Input::ModelRead { read, result } = reply else {
        panic!("a model read's answer: {reply:?}")
    };
    (read.request, result)
}

/// A read sent while an earlier Set is still writing waits for it and answers the committed
/// choice with its revision.
#[test]
fn a_read_waits_for_an_earlier_write_and_answers_its_revision() {
    let scratch = Scratch::new("model-read-barrier");
    let mut store = Store::open(&scratch.db()).expect("store");
    store.recover().expect("recover");
    store
        .begin_turn(TASK, Some("task"), RunId(1), "prior")
        .expect("turn");
    store
        .end_run(TASK, RunId(1), &[], RunEnd::Done)
        .expect("end");
    let running = run(store, None);
    assert!(running.thread.send(read(1)));
    assert_eq!(
        answered(running.ack()),
        (
            1,
            ChoiceRead::Found {
                choice: SavedChoice::Inherit,
                revision: ChoiceRev(0)
            }
        )
    );
    let picked = ModelChoice {
        model: ModelSlug::new("picked").expect("valid"),
        effort: Effort::High,
        connection: kumochi_protocol::message::ConnectionKind::ChatGpt,
    };
    let release = gate(&running.gates, |op| matches!(op, StoreOp::SetModel { .. }));
    assert!(running.thread.send(StoreOp::SetModel {
        session: 1,
        request: 2,
        thread: TASK,
        choice: Some(picked.clone()),
    }));
    running.saw(|seen| matches!(seen, Seen::StoreOpStarted(StoreOp::SetModel { .. })));
    assert!(running.thread.send(read(3)));
    running.saw(|seen| *seen == Seen::ReadWaiting);
    release.send(()).expect("released");
    let committed = ChoiceRead::Found {
        choice: SavedChoice::Chosen(picked),
        revision: ChoiceRev(1),
    };
    assert_eq!(
        running.ack(),
        Input::ModelSet {
            session: 1,
            request: 2,
            thread: TASK,
            result: committed.clone(),
        }
    );
    assert_eq!(answered(running.ack()), (3, committed));
}

/// A read whose pair is gone or whose deadline passed answers Failed, never a guess.
#[test]
fn a_cancelled_or_late_read_answers_failed() {
    let scratch = Scratch::new("model-read-cancelled");
    let mut store = Store::open(&scratch.db()).expect("store");
    store.recover().expect("recover");
    let running = run(store, None);
    let cancel = Arc::new(std::sync::atomic::AtomicBool::new(true));
    for control in [
        Control::new(std::time::Instant::now() + READ_TIME).observe(cancel),
        Control::new(std::time::Instant::now()),
    ] {
        assert!(running.thread.send(StoreOp::ReadModel(ModelRead {
            session: 1,
            request: 1,
            thread: ThreadId(1),
            control,
        })));
        assert_eq!(answered(running.ack()), (1, ChoiceRead::Failed));
    }
}

fn logged(admitting: crate::recall::Error, control: Control) -> String {
    let captured = crate::test_support::Captured::default();
    let _guard = captured.install();
    let read = ModelRead {
        session: 1,
        request: 1,
        thread: TASK,
        control,
    };
    assert_eq!(
        answered(context::read_model(Err(admitting), read, || {})),
        (1, ChoiceRead::Failed)
    );
    captured.text()
}

/// A read ended by its own owner (a lost pair, a quit) is an expected no-op: it answers Failed
/// at debug, never as a failure. Mutation: log it as a failure.
#[test]
fn a_cancelled_read_is_quiet() {
    let cancel = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let control = Control::new(std::time::Instant::now() + READ_TIME).owned_by(cancel);
    let text = logged(crate::recall::Error::Cancelled, control);
    assert!(
        text.contains("a cancelled model choice read answered nothing"),
        "{text}"
    );
    assert!(!text.contains("a model choice read failed"), "{text}");
}

/// A read that ran out of time is a failure: its pair is still live and the answer is lost.
/// Mutation: quiet every failed read.
#[test]
fn an_expired_read_still_warns() {
    let text = logged(
        crate::recall::Error::Timeout,
        Control::new(std::time::Instant::now()),
    );
    assert!(text.contains("a model choice read failed"), "{text}");
    assert!(
        !text.contains("a cancelled model choice read answered nothing"),
        "{text}"
    );
}

/// A store closing under a live pair is an ending, not the pair's cancel: it still warns.
#[test]
fn a_store_closing_still_warns() {
    let closed = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let control = Control::new(std::time::Instant::now() + READ_TIME).observe(closed);
    let text = logged(crate::recall::Error::Ended, control);
    assert!(text.contains("a model choice read failed"), "{text}");
    assert!(
        !text.contains("a cancelled model choice read answered nothing"),
        "{text}"
    );
}

/// The cause classified is the one admission observed: a read that ran out of time still warns
/// when its pair is cancelled before the reader gets to it, since the barrier's error, not a
/// later recheck, is what the read carries. Mutation: recheck the pair's flag after failure.
#[test]
fn an_observed_timeout_warns_even_after_the_pair_is_cancelled() {
    let cancel = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let control = Control::new(std::time::Instant::now() + READ_TIME).owned_by(cancel);
    let text = logged(crate::recall::Error::Timeout, control);
    assert!(text.contains("a model choice read failed"), "{text}");
    assert!(
        !text.contains("a cancelled model choice read answered nothing"),
        "{text}"
    );
}

/// The order the user acted in decides who gets a picture sent around "Use the default": one whose
/// model was read first keeps it through its run's first build, and one read after the change goes to
/// the default. Another model picked in between is what that build finds, so the picture goes to
/// neither. Mutation: read the default for a chat whose own model is still stored.
#[test]
fn a_picture_goes_to_the_model_its_chat_had_when_it_was_sent() {
    use crate::coordinator::{Arrived, TypedKey, TypedRead, TypedSnapshot};

    let default = || Some(choice("default-model"));
    let read = |turn| {
        let StoreOp::BuildContext(build) = build(2, 1, default()) else {
            unreachable!("build makes a build");
        };
        StoreOp::ReadTyped(TypedRead {
            control: build.control,
            snapshot: TypedSnapshot {
                key: TypedKey { epoch: 0, turn },
                thread: Some(ThreadId(2)),
                generation: None,
                defaults: build.snapshot.expect("a snapshot"),
                arrived: Arrived::default(),
            },
        })
    };
    for (change, finishes_on) in [(None, "own-model"), (Some("picked"), "picked")] {
        let scratch = Scratch::new("picture-order");
        let mut store = Store::open(&scratch.db()).expect("store");
        store.recover().expect("recovered");
        with_thread(&mut store, 2);
        let running = run(store, None);
        let set = |request, to: Option<&str>| StoreOp::SetModel {
            session: 1,
            request,
            thread: ThreadId(2),
            choice: to.map(choice),
        };
        let pinned = || match running.ack() {
            Input::TypedPrepared { result, .. } => result.expect("a read").defaults.choice,
            other => panic!("not a typed read: {other:?}"),
        };
        assert!(running.thread.send(set(1, Some("own-model"))));
        assert!(matches!(running.ack(), Input::ModelSet { .. }));
        assert!(running.thread.send(read(1)));
        let before = pinned();
        assert_eq!(before, Some(choice("own-model")));
        assert!(running.thread.send(set(2, change)));
        assert!(matches!(running.ack(), Input::ModelSet { .. }));
        assert!(running.thread.send(build(2, 1, before)));
        assert_eq!(made(running.ack()).1, Some(choice(finishes_on)));
        assert!(running.thread.send(read(2)));
        assert_eq!(
            pinned(),
            Some(choice(change.unwrap_or("default-model"))),
            "one sent after the change never goes to the old model"
        );
        running.thread.close().blocking_recv().expect("closed");
    }
}
