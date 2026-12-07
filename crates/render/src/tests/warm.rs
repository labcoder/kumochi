//! The warm stage: while the owner wants it warm, the device and the label raster are made before
//! any open and outlast the last host; once it doesn't, a stage with no host lets them go.

use std::sync::atomic::Ordering;

use super::turn::{Rig, open, rig, trace, traced};
use crate::{
    Report, RequestId,
    stage::{Control, Step},
};

#[derive(Clone, Copy, PartialEq)]
enum Wish {
    Warm,
    Cold,
}

fn wish(rig: &mut Rig, warm: Wish) {
    rig.warm.store(warm == Wish::Warm, Ordering::Release);
    rig.turn();
}

#[test]
fn a_warm_stage_keeps_its_device_past_its_last_host_and_lets_it_go_once_cold() {
    let mut rig = rig();
    wish(&mut rig, Wish::Warm);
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
    wish(&mut rig, Wish::Cold);
    assert!(
        rig.stage.device().is_none(),
        "a cold stage with no host holds no device"
    );
}

#[test]
fn warming_a_stage_with_no_device_makes_one_and_its_raster_before_any_open() {
    let mut rig = rig();
    wish(&mut rig, Wish::Warm);
    wish(&mut rig, Wish::Cold);
    assert!(rig.stage.device().is_none(), "cooled with no host");
    trace();
    wish(&mut rig, Wish::Warm);
    assert_eq!(
        (rig.stage.device().is_some(), traced(), rig.reports()),
        (true, vec![Step::Raster], vec![]),
        "the warm makes both and answers nothing"
    );
}
