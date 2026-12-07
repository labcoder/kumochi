use kumochi_protocol::message::{GestureId, Incarnation};

use super::{Ctx, Facts, Owner, Step};
use crate::link::{LinkHandle, Session};
use crate::platform::microphone::CollectionGate;
use crate::runs::Runs;
use crate::voice::gates::Gates;
use crate::voice::{Stamp, State};

/// The longest call: a recognition that ends the pending hold it replaces, then waits on the
/// panels. Mutation: `STEPS = 3` overflows it.
#[test]
fn a_recognition_that_replaces_a_pending_hold_fits_its_steps_in_order() {
    let (mut link, _data) = LinkHandle::recording();
    let _controls = link.record_controls();
    let session = Session::detached(1, Incarnation(1));
    let stamp = Stamp {
        target: (None, 0),
        session: 1,
        choice: link.choice_revision(),
    };
    let mut state = State::default();
    let earlier = CollectionGate::default().arm(GestureId(1)).expect("armed");
    state.begin(earlier, stamp, session.clone(), false, None, false);
    let gates = Gates::default();
    gates.follow(true);
    gates.warm(link.output(), GestureId(2), 1, stamp.choice);
    gates.recognized(GestureId(2), true);
    let mut runs = Runs::default();
    let mut owner = Owner {
        state: &mut state,
        gates: &gates,
    };
    let steps = owner.recognized(
        Ctx {
            link: &link,
            session: Some(&session),
            runs: &mut runs,
        },
        Facts {
            hold_to_talk: None,
            view: true,
            show_pending: false,
        },
        GestureId(2),
        CollectionGate::default().arm(GestureId(2)),
        stamp,
        0,
        None,
    );
    let steps: Vec<Step> = steps.into_iter().collect();
    assert!(matches!(
        steps.as_slice(),
        [
            Step::StopLine,
            Step::MarksDropped(GestureId(1)),
            Step::Notice { .. },
            Step::Dismiss(ticket),
        ] if ticket.gesture == GestureId(2)
    ));
}
