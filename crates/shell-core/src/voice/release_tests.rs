use kumochi_protocol::geometry::PhysicalPoint;
use kumochi_protocol::message::{GestureId, Incarnation, LeaseGeneration};

use super::Cover;
use crate::link::{LinkHandle, Session};
use crate::platform::microphone::CollectionGate;
use crate::presence::exclusion::machine::Error;
use crate::runs::Runs;
use crate::voice::gates::Gates;
use crate::voice::owner::{Ctx, Owner, Step};
use crate::voice::{Stamp, State};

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
    let (steps, watch) = owner.covered(&mut cx, ticket, None, cover, (false, None));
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
            matches!(steps.as_slice(), [Step::Revoke(LEASE)]),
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
    assert!(steps.is_empty());
}
