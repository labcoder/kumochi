//! The warm stage: once the owner wants it warm, the device and the label raster are made before
//! any open and held past the last host, though a lost device still goes.

use std::sync::{Arc, Mutex, atomic::Ordering, mpsc::sync_channel};

use super::turn::{
    Rig, open, opened, redraws, rig, rig_with, settle, shape, trace, traced, unasked,
};
use crate::{
    Event, EventSink, Gpu, HostEnd, Report, RequestId,
    stage::{Control, Step, TRACE, Woke},
};

/// Warms `rig`'s stage and takes the one report a warm gets.
fn warm(rig: &mut Rig) {
    rig.warm.store(true, Ordering::Release);
    rig.turn();
    assert_eq!(rig.reports(), vec![Report::Warmed], "a warm reports once");
}

/// Each report a route took, with the steps the stage had taken when it was posted.
type Posted = Arc<Mutex<Vec<(Report, Vec<Step>)>>>;

/// A route that keeps each report with the steps the stage had taken when it was posted.
struct Noting(Posted);

impl EventSink for Noting {
    fn post(&self, event: Event) -> Result<(), Event> {
        let steps = TRACE.with_borrow(|trace| trace.clone().unwrap_or_default());
        self.0
            .lock()
            .expect("no test thread panics holding it")
            .push((*event.as_report(), steps));
        Ok(())
    }
}

#[test]
fn a_warm_stage_keeps_its_device_past_its_last_host() {
    let mut rig = rig();
    warm(&mut rig);
    let (host, _) = open(&mut rig);
    let request = RequestId::next();
    rig.send(Control::Retire { request, host });
    rig.turn();
    assert_eq!(
        (rig.reports(), rig.stage.device().is_some()),
        (
            vec![Report::Retired {
                request,
                host,
                gone: true
            }],
            true
        ),
        "a warm stage keeps its device with no host"
    );
}

#[test]
fn warming_a_stage_makes_its_raster_before_any_open() {
    let mut rig = rig();
    trace();
    warm(&mut rig);
    assert_eq!(
        (rig.stage.device().is_some(), traced()),
        (true, vec![Step::Raster]),
        "the warm holds the device and makes the raster"
    );
}

#[test]
fn a_warm_stage_reports_warmed_only_once_its_device_and_raster_are_made() {
    let posted = Posted::default();
    let mut rig = rig_with(Box::new(Noting(Arc::clone(&posted))), sync_channel(1).1);
    trace();
    rig.warm.store(true, Ordering::Release);
    rig.turn();
    let device = rig.stage.device().is_some();
    drop(traced());
    let reports = posted
        .lock()
        .expect("no test thread panics holding it")
        .clone();
    assert_eq!(
        (device, reports),
        (true, vec![(Report::Warmed, vec![Step::Raster])]),
        "the report follows the raster, which follows the device"
    );
}

#[test]
fn a_warm_stage_drops_a_removed_device_and_the_next_open_makes_a_new_one() {
    super::gpu::surface::in_child_at(
        concat!(
            "tests::warm::",
            "a_warm_stage_drops_a_removed_device_and_the_next_open_makes_a_new_one"
        ),
        || {
            let mut rig = rig();
            warm(&mut rig);
            rig.stage
                .device()
                .expect("the warm holds a device")
                .remove();
            assert_eq!(
                unasked(&mut rig),
                Some(Woke::Device),
                "the removal wakes it"
            );
            assert!(
                rig.stage.device().is_none(),
                "a warm stage keeps no lost device"
            );
            redraws(&mut rig);
        },
    );
}

#[test]
fn a_warm_stage_lets_a_device_lost_mid_frame_go_to_be_retained() {
    super::gpu::surface::in_child_at(
        concat!(
            "tests::warm::",
            "a_warm_stage_lets_a_device_lost_mid_frame_go_to_be_retained"
        ),
        || {
            let (mut rig, host, _) = opened();
            warm(&mut rig);
            settle(&mut rig);
            let one = shape(1);
            rig.list(host, &[(1, &one, None)], Some(rig.batch(&[&one])));
            rig.turn();
            // Nothing has read the device since the present, so its rest can't be proved.
            rig.stage.direct().0.remove();
            assert_eq!(
                unasked(&mut rig),
                Some(Woke::Device),
                "the removal wakes it"
            );
            let request = RequestId::next();
            rig.send(Control::Retire { request, host });
            rig.turn();
            let reports = rig.reports();
            assert!(
                matches!(
                    reports[..],
                    [
                        Report::Frame { .. },
                        Report::Ended { host: ended, why: HostEnd::Device },
                        Report::Retired { request: retired, host: gone, gone: true },
                    ] if ended == host && retired == request && gone == host
                ),
                "{reports:?}"
            );
            assert_eq!(
                (rig.stage.device().is_none(), Gpu::retained()),
                (true, 1),
                "the warm keeps no stranded device: its drop retains it"
            );
            redraws(&mut rig);
        },
    );
}
