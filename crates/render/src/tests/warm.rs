//! The warm stage: once the owner wants it warm, the device and the label raster are made before
//! any open and held past the last host, though a lost device still goes.

use std::sync::atomic::Ordering;

use super::turn::{Rig, open, redraws, rig, trace, traced, unasked};
use crate::{
    Report, RequestId,
    stage::{Control, Step, Woke},
};

fn warm(rig: &mut Rig) {
    rig.warm.store(true, Ordering::Release);
    rig.turn();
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
fn warming_a_stage_makes_its_raster_before_any_open_and_answers_nothing() {
    let mut rig = rig();
    trace();
    warm(&mut rig);
    assert_eq!(
        (rig.stage.device().is_some(), traced(), rig.reports()),
        (true, vec![Step::Raster], vec![]),
        "the warm holds the device, makes the raster and answers nothing"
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
