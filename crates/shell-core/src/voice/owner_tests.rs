use std::time::Instant;

use kumochi_protocol::message::{GestureId, Incarnation, ThreadId};

use super::{Ctx, Facts, Owner, Step};
use crate::link::{LinkHandle, Session};
use crate::platform::microphone::CollectionGate;
use crate::runs::Runs;
use crate::voice::gates::Gates;
use crate::voice::{Stamp, State};

/// The longest call: a recognition that ends the pending hold it replaces, then waits on the
/// panels; its ticket then begins. Mutation: `STEPS = 3` overflows it.
#[test]
fn a_recognition_that_replaces_a_pending_hold_fits_its_steps_in_order() {
    let (mut link, _data) = LinkHandle::recording();
    let _controls = link.record_controls();
    let session = Session::detached(1, Incarnation(1));
    let mut runs = Runs::default();
    runs.met(session.incarnation());
    runs.connected(session.generation());
    runs.settings(ThreadId(1));
    runs.apply_scenes(&[]).expect("valid");
    let stamp = Stamp {
        target: (runs.thread(), runs.revision()),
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
    link.track_input(GestureId(2));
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
    let Ok(
        [
            Step::StopLine,
            Step::MarksDropped(GestureId(1)),
            Step::Notice { release: true },
            Step::Dismiss(ticket),
        ],
    ) = <[Step; 4]>::try_from(steps.into_iter().collect::<Vec<_>>())
    else {
        panic!("the replaced hold's end, then the panels");
    };
    assert_eq!(ticket.gesture, GestureId(2));
    let cx = Ctx {
        link: &link,
        session: Some(&session),
        runs: &mut runs,
    };
    let Ok([Step::Begin(ticket)]) = <[Step; 1]>::try_from(
        owner
            .dismissed(&cx, ticket, true, Instant::now(), || true)
            .into_iter()
            .collect::<Vec<_>>(),
    ) else {
        panic!("an admitted hold begins");
    };
    let steps = owner.begin(cx, ticket, None, false, None);
    assert!(matches!(
        steps.into_iter().collect::<Vec<_>>().as_slice(),
        [
            Step::MarksChanged,
            Step::TurnBegan,
            Step::Notice { release: false },
        ]
    ));
}
