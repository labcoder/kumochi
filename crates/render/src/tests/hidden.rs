//! A host the system doesn't show: hidden is no loss and no loop. A present that finds the window
//! hidden takes nothing and ends nothing, ticks wait, a cut is cleared at once and presented once
//! the host reads visible, and a refused image ends the host only while it reads visible. The
//! window's own read is always visible here, so a test says hidden in its place.

use std::time::{Duration, Instant};

use super::turn::{answers, earned, opened, shape};
use crate::{
    HostEnd, Outcome, Report, RequestId,
    limits::PICTURES,
    stage::{Control, HIDDEN, HOOK, NO_IMAGE, Step, Turn},
};

#[test]
fn a_hidden_host_holds_its_wanted_tick_with_nothing_due_until_it_reads_visible() {
    let (mut rig, host, _) = opened();
    HIDDEN.set(true);
    let one = shape(1);
    rig.list(host, &[(1, &one, None)], Some(rig.batch(&[&one])));
    rig.turn();
    let hidden = rig.reports();
    rig.send(Control::Tick);
    let start = Instant::now();
    let wanted = rig.stage.turn(&|| start);
    let later = start + Duration::from_secs(1);
    let idle = (rig.stage.turn(&|| later), rig.reports());
    let presents = rig.presents();
    HIDDEN.set(false);
    rig.sight.settle();
    rig.stage.turn(&|| later);
    let shown = rig.reports();
    assert!(
        matches!(hidden[..], [Report::Visibility { host: seen }, Report::Frame { .. }] if seen == host),
        "{hidden:?}"
    );
    assert_eq!(answers(&hidden), [(earned(&[Outcome::Dropped]), Some(1))]);
    assert_eq!(wanted, Turn::Idle(None), "a hidden host's tick is not due");
    assert_eq!(idle, (Turn::Idle(None), Vec::new()), "nor is it sent");
    assert!(
        matches!(shown[..], [Report::Visibility { host: seen }, Report::Tick(_)] if seen == host),
        "the host reads visible, then the held tick goes: {shown:?}"
    );
    assert_eq!(
        (presents, rig.presents()),
        (0, 1),
        "nothing is presented while hidden, the shown list once it is visible"
    );
}

#[test]
fn a_refused_image_while_the_host_reads_hidden_keeps_the_host() {
    let (mut rig, host, _) = opened();
    HOOK.set(Some((Step::Present, |_| {
        HIDDEN.set(true);
        NO_IMAGE.set(true);
    })));
    let one = shape(1);
    rig.list(host, &[(1, &one, None)], Some(rig.batch(&[&one])));
    rig.turn();
    let refused = rig.reports();
    HIDDEN.set(false);
    rig.sight.settle();
    rig.list(host, &[(1, &one, None)], Some(rig.batch(&[&one])));
    rig.turn();
    let again = rig.reports();
    assert!(
        matches!(refused[..], [Report::Visibility { host: seen }, Report::Frame { .. }] if seen == host),
        "hidden, the frame dropped, and no end: {refused:?}"
    );
    assert_eq!(answers(&refused), [(earned(&[Outcome::Dropped]), Some(1))]);
    assert!(
        matches!(again[..], [Report::Visibility { host: seen }, Report::Frame { .. }] if seen == host),
        "{again:?}"
    );
    assert_eq!(
        (answers(&again), rig.presents()),
        (vec![(earned(&[Outcome::Presented]), Some(1))], 2),
        "the host still draws: the shown list once, then the frame"
    );
}

#[test]
fn a_refused_image_while_the_host_reads_visible_still_ends_it_with_the_device() {
    let (mut rig, host, _) = opened();
    NO_IMAGE.set(true);
    let one = shape(1);
    rig.list(host, &[(1, &one, None)], Some(rig.batch(&[&one])));
    rig.turn();
    let reports = rig.reports();
    assert!(
        matches!(reports[..], [Report::Frame { .. }, Report::Ended { host: ended, why: HostEnd::Device }] if ended == host),
        "{reports:?}"
    );
    assert_eq!(answers(&reports), [(earned(&[Outcome::Dropped]), Some(1))]);
}

#[test]
fn a_cut_while_hidden_answers_cleared_and_is_presented_once_the_host_reads_visible() {
    let (mut rig, host, _) = opened();
    let one = shape(1);
    rig.list(host, &[(1, &one, None)], Some(rig.batch(&[&one])));
    rig.turn();
    let first = answers(&rig.reports());
    HIDDEN.set(true);
    let request = RequestId::next();
    rig.send(Control::Barrier {
        request,
        keep: [None; PICTURES],
        swap: None,
    });
    rig.turn();
    let cut = (rig.reports(), rig.presents());
    rig.turn();
    let still = (rig.reports(), rig.presents());
    HIDDEN.set(false);
    rig.sight.settle();
    rig.turn();
    let shown = (rig.reports(), rig.presents());
    rig.turn();
    let after = (rig.reports(), rig.presents());
    assert_eq!(first, [(earned(&[Outcome::Presented]), Some(1))]);
    assert_eq!(
        cut,
        (
            vec![
                Report::Visibility { host },
                Report::Barrier {
                    request,
                    cleared: true
                }
            ],
            1
        ),
        "nothing of a hidden host shows, so the cut is cleared unpresented"
    );
    assert_eq!(still, (Vec::new(), 1), "nothing more while hidden");
    assert_eq!(
        (shown, after),
        ((vec![Report::Visibility { host }], 2), (Vec::new(), 2)),
        "the cut is presented once the host reads visible, and once"
    );
}
