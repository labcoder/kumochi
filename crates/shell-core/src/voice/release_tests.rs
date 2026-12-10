use std::cell::RefCell;

use kumochi_protocol::geometry::PhysicalPoint;
use kumochi_protocol::message::{ControlToBrain, GestureId, Incarnation, LeaseGeneration};

use super::Cover;
use crate::link::{LinkHandle, Session};
use crate::platform::microphone::CollectionGate;
use crate::presence::exclusion::machine::Error;
use crate::runs::Runs;
use crate::voice::gates::Gates;
use crate::voice::owner::{Ctx, Owner, Step};
use crate::voice::{Source, Stamp, State};

const LEASE: LeaseGeneration = LeaseGeneration(3);

fn unread() -> i64 {
    panic!("this cover has nothing to stamp")
}

/// Answers a cover for hold 1, cancelled first when `cancelled`: its steps, and whether a
/// watch came back.
#[expect(
    clippy::fn_params_excessive_bools,
    reason = "whether the hold was cancelled first"
)]
fn covered(
    cancelled: bool,
    cover: Option<(Result<LeaseGeneration, Error>, impl FnOnce() -> i64)>,
) -> (Vec<Step>, bool) {
    let (link, _data) = LinkHandle::recording();
    let session = Session::detached(1, Incarnation(1));
    let stamp = Stamp {
        target: (None, 0),
        session: 1,
        choice: link.choice_revision(),
    };
    let mut state = State::default();
    let token = CollectionGate::default().arm(GestureId(1)).expect("armed");
    state.begin(token, stamp, session.clone(), false, None, false);
    let (gates, mut runs) = (Gates::default(), Runs::default());
    let mut owner = Owner {
        state: &mut state,
        gates: &gates,
    };
    let mut cx = Ctx {
        link: &link,
        session: Some(&session),
        runs: &mut runs,
    };
    if cancelled {
        let (_ended, _queued) = owner.cancel(&mut cx);
        assert!(!owner.state.live(GestureId(1)));
    }
    let ticket = Cover {
        gesture: GestureId(1),
        session: session.clone(),
        pointer: PhysicalPoint([10, 10]),
        qpc: 5,
    };
    let (steps, watch) = owner.covered(
        &mut cx,
        ticket,
        None,
        cover,
        crate::runs::ScreenTarget::Unsettled,
    );
    (steps.into_iter().collect(), watch.is_some())
}

/// A cover answered after its hold was cancelled only gives its lease back: no stamp, no line,
/// no watch, no `ScreenRelease`. Mutation: drop the ticket's live check in `covered`.
#[test]
fn a_cover_answered_after_a_cancel_only_gives_its_lease_back() {
    let (steps, watch) = covered(true, Some((Ok(LEASE), unread)));
    assert!(!watch);
    assert!(matches!(steps.as_slice(), [Step::Revoke(LEASE)]));
}

/// The brain never saw a lease whose stamp isn't positive, so giving it back is no lapse.
/// Mutation: drop the `stamp > 0` check in `covered`.
#[test]
fn a_counter_with_no_positive_reading_gives_the_lease_back() {
    for reading in [0, -1, i64::MIN] {
        let (steps, watch) = covered(false, Some((Ok(LEASE), move || reading)));
        assert!(!watch, "a reading of {reading}");
        assert!(
            matches!(
                steps.as_slice(),
                [Step::Revoke(LEASE), Step::Stopping(GestureId(1))]
            ),
            "a reading of {reading}"
        );
    }
}

/// A refused cover reads no counter and has no lease to give back. Mutation: read the counter
/// before the cover's `and_then`.
#[test]
fn a_refused_cover_reads_no_counter() {
    let (steps, watch) = covered(false, Some((Err(Error::Busy), unread)));
    assert!(!watch);
    assert!(matches!(steps.as_slice(), [Step::Stopping(GestureId(1))]));
}

/// A hold whose screen release is out keeps its words: joined and released, it sends no `KeyUp`
/// until its cover settles, here by a live refusal (a busy cover, or no input counter), which
/// says it stops; then one `KeyUp` goes. Mutations: drop `releasing` from `key_up`; skip the
/// settle on either live refusal.
#[test]
fn a_release_s_words_wait_for_its_cover_and_go_once_it_settles() {
    words_wait_for(Some((Err(Error::Busy), unread)));
    words_wait_for(None);
}

/// A cover's answer with the input counter it reads.
type Answered = Option<(Result<LeaseGeneration, Error>, fn() -> i64)>;

fn words_wait_for(refused: Answered) {
    let (link, _data) = LinkHandle::recording();
    let session = Session::detached(1, Incarnation(1));
    let stamp = Stamp {
        target: (None, 0),
        session: 1,
        choice: link.choice_revision(),
    };
    let mut state = State::default();
    let token = CollectionGate::default().arm(GestureId(1)).expect("armed");
    state.begin(token, stamp, session.clone(), false, None, false);
    let hold = state.pending.as_mut().expect("begun");
    hold.set_collected(true);
    hold.set_source(Source::Joined(2));
    hold.set_released(5);
    state.screen_releasing(GestureId(1), true);
    let sent = RefCell::new(Vec::new());
    let write = |_: &Session, message: ControlToBrain| {
        let key_up = matches!(message, ControlToBrain::KeyUp { chunks: 2, .. });
        sent.borrow_mut().push(key_up);
        true
    };
    assert!(state.finish(write).is_none());
    assert!(sent.borrow().is_empty(), "nothing while the release is out");
    let (gates, mut runs) = (Gates::default(), Runs::default());
    let mut owner = Owner {
        state: &mut state,
        gates: &gates,
    };
    let mut cx = Ctx {
        link: &link,
        session: Some(&session),
        runs: &mut runs,
    };
    let ticket = Cover {
        gesture: GestureId(1),
        session: session.clone(),
        pointer: PhysicalPoint([10, 10]),
        qpc: 5,
    };
    let (steps, watch) = owner.covered(
        &mut cx,
        ticket,
        None,
        refused,
        crate::runs::ScreenTarget::Unsettled,
    );
    assert!(watch.is_none());
    let steps: Vec<Step> = steps.into_iter().collect();
    assert!(matches!(steps.as_slice(), [Step::Stopping(GestureId(1))]));
    assert!(state.finish(write).is_none());
    assert_eq!(*sent.borrow(), [true], "one KeyUp, after the settle");
}
