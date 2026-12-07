use kumochi_protocol::geometry::PhysicalPoint;
use kumochi_protocol::message::{GestureId, Incarnation, LeaseGeneration};

use super::Cover;
use crate::link::{LinkHandle, Session};
use crate::platform::microphone::CollectionGate;
use crate::runs::Runs;
use crate::voice::gates::Gates;
use crate::voice::owner::{Ctx, Owner, Step};
use crate::voice::{Stamp, State};

/// A cover answered after its hold was cancelled only gives its lease back: no line, no watch,
/// no `ScreenRelease`. Mutation: drop the ticket's live check in `covered`.
#[test]
fn a_cover_answered_after_a_cancel_only_gives_its_lease_back() {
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
    let (_ended, _queued) = owner.cancel(&mut cx);
    assert!(!owner.state.live(GestureId(1)));
    let cover = Cover {
        gesture: GestureId(1),
        session: session.clone(),
        pointer: PhysicalPoint([10, 10]),
        qpc: 5,
    };
    let (steps, watch) = owner.covered(
        &mut cx,
        cover,
        None,
        Some((Ok(LeaseGeneration(3)), || 7)),
        (false, None),
    );
    assert!(watch.is_none());
    assert!(matches!(
        steps.into_iter().collect::<Vec<_>>().as_slice(),
        [Step::Revoke(LeaseGeneration(3))]
    ));
}
