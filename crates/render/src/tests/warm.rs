//! The warm stage: once the owner wants it warm, the device and the label raster are made before
//! any open and held past the last host until the warm's idle has passed, though a lost device
//! still goes.

use std::sync::{Arc, Mutex, mpsc::sync_channel};
use std::time::{Duration, Instant};

use super::{
    stack::untop,
    turn::{Rig, open, opened, redraws, rig, rig_with, settle, shape, trace, traced, unasked},
};
use crate::{
    Event, EventSink, Gpu, HostEnd, HostId, Open, Report, RequestId,
    limits::{GIVE_BACK_AFTER, WARM_IDLE},
    stage::{Control, HOOK, Step, TRACE, Turn, Warm, Woke},
};

/// Warms `rig`'s stage and takes the one report a warm gets.
fn warm(rig: &mut Rig) {
    rig.warm.request(Warm::Stage);
    rig.turn();
    assert_eq!(rig.reports(), vec![Report::Warmed], "a warm reports once");
}

#[test]
fn a_screen_hold_warms_the_mask_before_a_host_or_any_frame() {
    let base = super::gpu::OPEN_BYTES;
    let mask = 24 * 16 * 8 + 16;
    let surface = 24 * 16 * 24;
    let exact = base + mask + surface;
    for (limit, expected) in [(exact - 1, base), (exact, base + mask)] {
        let mut rig = rig();
        rig.stage
            .lend(Gpu::software(limit).expect("software adapter"));
        for _ in 0..2 {
            rig.warm.request(Warm::Hold([24, 16]));
            rig.turn();
            let gpu = rig.stage.device().expect("warm device");
            assert_eq!(
                (gpu.charged(), gpu.line_len()),
                (expected, 0),
                "warm owns only the mask's admitted charge and draws nothing"
            );
        }
    }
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

/// A millisecond short of the warm's idle.
const JUST_SHORT: Duration = WARM_IDLE.saturating_sub(Duration::from_millis(1));

/// Warms `rig`'s stage at `at` on the test's clock, takes the one report a warm from cold gets,
/// and gives back what the turn left.
fn warm_at(rig: &mut Rig, at: Instant) -> Turn {
    rig.warm.request(Warm::Stage);
    let turn = rig.stage.turn(&|| at);
    assert_eq!(
        rig.reports(),
        vec![Report::Warmed],
        "a warm from cold reports once"
    );
    turn
}

/// With no host the warm lasts its idle from the warm, the turn waking for its end, and the
/// device goes at that end. Mutations: keep the device at the end; leave the end out of the
/// turn's wake.
#[test]
fn a_warm_stage_with_no_host_goes_cold_once_its_idle_has_passed() {
    let mut rig = rig();
    let start = Instant::now();
    let warmed = warm_at(&mut rig, start);
    rig.stage.turn(&|| start + JUST_SHORT);
    let kept = rig.stage.device().is_some();
    let ended = rig.stage.turn(&|| start + WARM_IDLE);
    assert_eq!(
        (warmed, kept, rig.stage.device().is_some(), ended),
        (
            Turn::Idle(Some(start + WARM_IDLE)),
            true,
            false,
            Turn::Idle(Some(start + WARM_IDLE + GIVE_BACK_AFTER))
        ),
        "held until the end it wakes for, then let go with only the give-back left due"
    );
}

/// A stage gone cold asks once for the memory its device freed, a while after letting it go.
/// Mutations: never ask; ask as the device goes; ask on every later turn.
#[test]
fn a_stage_gone_cold_asks_once_for_its_freed_memory_back() {
    let mut rig = rig();
    let start = Instant::now();
    warm_at(&mut rig, start);
    let due = start + WARM_IDLE + GIVE_BACK_AFTER;
    trace();
    rig.stage.turn(&|| start + WARM_IDLE);
    rig.stage.turn(&|| start + JUST_SHORT + GIVE_BACK_AFTER);
    let early = traced();
    trace();
    let asked = [rig.stage.turn(&|| due), rig.stage.turn(&|| due)];
    assert_eq!(
        (early, asked, traced()),
        (vec![], [Turn::Idle(None); 2], vec![Step::GiveBack]),
        "asked at its time, once, with nothing left due"
    );
}

/// A stage warmed again before the give-back is due doesn't ask while it's in use; the next time
/// it goes cold it does. Mutation: ask while warm.
#[test]
fn a_stage_in_use_again_asks_only_after_it_next_goes_cold() {
    let mut rig = rig();
    let start = Instant::now();
    warm_at(&mut rig, start);
    rig.stage.turn(&|| start + WARM_IDLE);
    let again = start + WARM_IDLE + GIVE_BACK_AFTER / 2;
    let warmed = warm_at(&mut rig, again);
    trace();
    rig.stage.turn(&|| start + WARM_IDLE + GIVE_BACK_AFTER);
    let while_warm = traced();
    trace();
    let cold = rig.stage.turn(&|| again + WARM_IDLE);
    rig.stage.turn(&|| again + WARM_IDLE + GIVE_BACK_AFTER);
    assert_eq!(
        (warmed, while_warm, cold, traced()),
        (
            Turn::Idle(Some(again + WARM_IDLE)),
            vec![],
            Turn::Idle(Some(again + WARM_IDLE + GIVE_BACK_AFTER)),
            vec![Step::GiveBack]
        ),
        "not while warm, then once after the second let-go"
    );
}

/// A device lost with no host is dropped by the read that finds it, and its memory is due back
/// too. Mutation: time the give-back only where a retire or a warm's end drops the device.
#[test]
fn a_device_lost_with_no_host_is_given_back_too() {
    super::gpu::surface::in_child_at(
        "tests::warm::a_device_lost_with_no_host_is_given_back_too",
        || {
            let mut rig = rig();
            rig.stage.device().expect("the lent device").remove();
            let start = Instant::now();
            let woke = rig.stage.sleep(Some(start + Duration::from_secs(2)), start);
            let turn = rig.stage.turn(&|| start);
            assert_eq!(
                (woke, rig.stage.device().is_none(), turn),
                (
                    Some(Woke::Device),
                    true,
                    Turn::Idle(Some(start + GIVE_BACK_AFTER))
                ),
                "dropped at the read, with its give-back due"
            );
        },
    );
}

/// A device lost at rest goes with its host's surface, before the retire settles, and its memory
/// is due back all the same. Mutation: as above.
#[test]
fn a_device_lost_under_a_host_is_given_back_after_the_retire() {
    super::gpu::surface::in_child_at(
        "tests::warm::a_device_lost_under_a_host_is_given_back_after_the_retire",
        || {
            let (mut rig, host, _) = opened();
            settle(&mut rig);
            rig.stage.device().expect("the host's device").remove();
            let request = RequestId::next();
            rig.send(Control::Retire { request, host });
            let start = Instant::now();
            let turn = rig.stage.turn(&|| start);
            assert_eq!(
                (rig.reports(), rig.stage.device().is_none(), turn),
                (
                    vec![Report::Retired {
                        request,
                        host,
                        gone: true
                    }],
                    true,
                    Turn::Idle(Some(start + GIVE_BACK_AFTER))
                ),
                "retired without its device, whose give-back is due"
            );
        },
    );
}

/// An open refused once it had a surface gives that back first, which can take seconds; the
/// give-back's wait starts after it. Mutation: time it from the open.
#[test]
fn a_refused_open_s_give_back_counts_from_its_release() {
    let mut rig = rig();
    HOOK.set(Some((Step::Show, untop)));
    trace();
    rig.send(Control::Open {
        request: RequestId::next(),
        host: HostId::next(),
        open: Open::default(),
    });
    let start = Instant::now();
    let released = start + Duration::from_secs(2);
    let clock = || {
        let done = TRACE.with_borrow(|trace| {
            trace
                .as_ref()
                .is_some_and(|steps| steps.contains(&Step::Release))
        });
        if done { released } else { start }
    };
    let turn = rig.stage.turn(&clock);
    assert_eq!(
        (traced(), rig.stage.device().is_none(), turn),
        (
            vec![Step::Show, Step::Destroy, Step::Release],
            true,
            Turn::Idle(Some(released + GIVE_BACK_AFTER))
        ),
        "due from the release, not the open"
    );
}

/// A warm on a warm stage moves its end and reports nothing. Mutation: keep the first warm's end.
#[test]
fn a_second_warm_moves_the_end_and_reports_nothing() {
    let mut rig = rig();
    let start = Instant::now();
    warm_at(&mut rig, start);
    let again = start + WARM_IDLE / 2;
    rig.warm.request(Warm::Stage);
    let moved = rig.stage.turn(&|| again);
    let reports = rig.reports();
    rig.stage.turn(&|| start + WARM_IDLE);
    let kept = rig.stage.device().is_some();
    rig.stage.turn(&|| again + WARM_IDLE);
    assert_eq!(
        (moved, reports, kept, rig.stage.device().is_some()),
        (Turn::Idle(Some(again + WARM_IDLE)), vec![], true, false),
        "the second warm's end holds it past the first's"
    );
}

/// However long a host shows, the warm's idle counts from its retire. Mutation: don't move the
/// end while a host holds the device.
#[test]
fn a_warm_stage_s_idle_counts_from_its_last_host() {
    let mut rig = rig();
    let start = Instant::now();
    warm_at(&mut rig, start);
    let (host, _) = open(&mut rig);
    let retired = start + 3 * WARM_IDLE;
    rig.send(Control::Retire {
        request: RequestId::next(),
        host,
    });
    rig.stage.turn(&|| retired);
    drop(rig.reports());
    rig.stage.turn(&|| retired + JUST_SHORT);
    let kept = rig.stage.device().is_some();
    rig.stage.turn(&|| retired + WARM_IDLE);
    assert_eq!(
        (kept, rig.stage.device().is_some()),
        (true, false),
        "held for the idle past the retire, then let go"
    );
}

/// A stage warmed again once it went cold makes its device and raster again and reports again.
/// Mutation: leave the raster made when the stage goes cold.
#[test]
fn a_stage_warmed_after_going_cold_makes_its_device_and_raster_again() {
    let mut rig = rig();
    let start = Instant::now();
    warm_at(&mut rig, start);
    rig.stage.turn(&|| start + WARM_IDLE);
    trace();
    warm_at(&mut rig, start + WARM_IDLE);
    assert_eq!(
        (rig.stage.device().is_some(), traced()),
        (true, vec![Step::Raster]),
        "a new device and raster"
    );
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
    rig.warm.request(Warm::Stage);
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

/// A warm on a warm stage whose device was lost makes a new one and reports nothing. Mutation:
/// make nothing on a warm stage.
#[test]
fn a_warm_on_a_warm_stage_that_lost_its_device_makes_a_new_one() {
    super::gpu::surface::in_child_at(
        concat!(
            "tests::warm::",
            "a_warm_on_a_warm_stage_that_lost_its_device_makes_a_new_one"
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
            let lost = rig.stage.device().is_none();
            drop(rig.reports());
            rig.warm.request(Warm::Stage);
            rig.turn();
            assert_eq!(
                (lost, rig.reports(), rig.stage.device().is_some()),
                (true, vec![], true),
                "the second warm makes a new device"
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
