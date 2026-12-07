use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::thread;
use std::time::{Duration, Instant};

use kumochi_protocol::message::{GestureId, MicPcm};

use super::capture_with;
use crate::platform::macos::microphone::fake::{FRAMES, Fake};
use crate::platform::microphone::{
    CollectionGate, Finalization, MicError, MicOwner, Running, StopReason, StopReceipt,
};

/// A host time well past any acceptance edge this process can take.
const LATER: u64 = 1 << 62;

/// Waits up to two seconds for `ready` to return a value.
fn within<T>(mut ready: impl FnMut() -> Option<T>) -> T {
    let until = Instant::now() + Duration::from_secs(2);
    loop {
        if let Some(value) = ready() {
            return value;
        }
        assert!(Instant::now() < until, "the Mac worker must make progress");
        thread::sleep(Duration::from_millis(1));
    }
}

/// A hold on the fake device, started once the worker has asked Core Audio to start.
fn started(gate: &CollectionGate) -> (Arc<Fake>, MicOwner) {
    let generation = gate.arm(GestureId(1)).unwrap();
    let fake = Arc::new(Fake::new(&generation));
    let hal = Arc::clone(&fake);
    let owner = MicOwner::start_with(
        generation,
        Arc::new(AtomicBool::new(true)),
        move |token, session, running, output| capture_with(&*hal, token, session, running, output),
    )
    .unwrap();
    within(|| fake.calls().contains(&"start").then_some(()));
    (fake, owner)
}

/// Started, then one valid cycle reports Running and the hold is accepted.
fn collecting(gate: &CollectionGate) -> (Arc<Fake>, MicOwner) {
    let (fake, owner) = started(gate);
    assert!(owner.running.try_recv().is_err());
    assert!(fake.cycle(0.0, 1, 0.25));
    let running = within(|| owner.running.try_recv().ok());
    assert_eq!(running, Running::for_tests(GestureId(1), 48_000));
    owner.accept_running(running).unwrap();
    (fake, owner)
}

fn receipt(owner: &mut MicOwner) -> Result<StopReceipt, MicError> {
    within(|| owner.try_receipt())
}

fn finalized(finalization: Finalization) -> StopReceipt {
    StopReceipt {
        gesture: GestureId(1),
        finalization,
    }
}

/// Core Audio calls other than the polled device reads.
fn lifecycle(fake: &Fake) -> Vec<&'static str> {
    fake.calls()
        .into_iter()
        .filter(|&call| call != "read")
        .collect()
}

const TORN_DOWN: [&str; 6] = ["default", "create", "usage", "start", "stop", "destroy"];

#[test]
fn key_up_delivers_every_cycle_committed_after_the_edge() {
    let gate = CollectionGate::default();
    let (fake, mut owner) = collecting(&gate);
    let frames = f64::from(FRAMES);
    assert!(fake.cycle(frames, 2, 0.75));
    assert!(fake.cycle(2.0 * frames, LATER, 0.5));
    assert!(fake.cycle(3.0 * frames, LATER, 0.5));
    owner.stop(StopReason::Release);
    assert_eq!(
        receipt(&mut owner),
        Ok(finalized(Finalization::Released { packets: 2 }))
    );
    let packets: Vec<MicPcm> = std::iter::from_fn(|| owner.pcm.try_recv().ok()).collect();
    let shape: Vec<_> = packets
        .iter()
        .map(|packet| (packet.seq, packet.last, packet.samples.len()))
        .collect();
    assert_eq!(shape, [(0, false, 960), (1, true, 64)]);
    assert!(
        packets
            .iter()
            .all(|packet| packet.samples.iter().all(|&sample| sample == 16_384))
    );
    assert_eq!(lifecycle(&fake), TORN_DOWN);
    assert!(!fake.cycle(4.0 * frames, LATER, 0.5));
}

#[test]
fn a_permission_revoked_before_the_receipt_discards_the_whole_hold() {
    let gate = CollectionGate::default();
    let (fake, mut owner) = collecting(&gate);
    let frames = f64::from(FRAMES);
    assert!(fake.cycle(frames, LATER, 0.5));
    assert!(fake.cycle(2.0 * frames, LATER, 0.5));
    fake.revoke_on("stop");
    owner.stop(StopReason::Release);
    assert_eq!(
        receipt(&mut owner),
        Ok(finalized(Finalization::Discarded(MicError::Permission)))
    );
    assert!(owner.pcm.try_recv().is_err());
    assert_eq!(lifecycle(&fake), TORN_DOWN);
}

#[test]
fn input_that_stops_arriving_ends_the_hold_unavailable() {
    let gate = CollectionGate::default();
    let (fake, mut owner) = collecting(&gate);
    assert_eq!(
        receipt(&mut owner),
        Ok(finalized(Finalization::Discarded(MicError::Unavailable)))
    );
    assert_eq!(lifecycle(&fake), TORN_DOWN);
}

#[test]
fn key_up_before_any_input_releases_nothing_after_teardown() {
    let gate = CollectionGate::default();
    let (fake, mut owner) = started(&gate);
    owner.stop(StopReason::Release);
    assert_eq!(
        receipt(&mut owner),
        Ok(finalized(Finalization::Released { packets: 0 }))
    );
    assert!(owner.running.try_recv().is_err());
    assert_eq!(lifecycle(&fake), TORN_DOWN);
}

#[test]
fn an_unconfirmed_teardown_keeps_the_gate_unavailable() {
    let gate = CollectionGate::default();
    let (fake, mut owner) = collecting(&gate);
    fake.fail("destroy");
    owner.stop(StopReason::Release);
    assert_eq!(receipt(&mut owner), Err(MicError::Unconfirmed));
    assert_eq!(lifecycle(&fake), TORN_DOWN);
    assert!(gate.arm(GestureId(2)).is_err());
}

#[test]
fn an_unconfirmed_teardown_while_opening_keeps_the_gate_unavailable() {
    let gate = CollectionGate::default();
    let generation = gate.arm(GestureId(1)).unwrap();
    let fake = Arc::new(Fake::new(&generation));
    fake.fail("usage");
    fake.fail("destroy");
    let hal = Arc::clone(&fake);
    let mut owner = MicOwner::start_with(
        generation,
        Arc::new(AtomicBool::new(true)),
        move |token, session, running, output| capture_with(&*hal, token, session, running, output),
    )
    .unwrap();
    assert_eq!(receipt(&mut owner), Err(MicError::Unconfirmed));
    assert_eq!(lifecycle(&fake), ["default", "create", "usage", "destroy"]);
    assert!(gate.arm(GestureId(2)).is_err());
}

#[test]
fn input_that_keeps_arriving_never_reads_as_stalled() {
    let gate = CollectionGate::default();
    let (fake, mut owner) = collecting(&gate);
    let frames = f64::from(FRAMES);
    let until = Instant::now() + Duration::from_millis(400);
    let (mut cycles, mut forwarded) = (0_u32, 0_u32);
    while Instant::now() < until {
        cycles += 1;
        assert!(fake.cycle(f64::from(cycles) * frames, LATER, 0.5));
        while owner.pcm.try_recv().is_ok() {
            forwarded += 1;
        }
        // Longer than a poll, so some polls see no new cycle; far enough under the stall bound
        // that a busy runner's scheduling delay doesn't read as one.
        thread::sleep(Duration::from_millis(25));
    }
    owner.stop(StopReason::Release);
    let packets = (cycles * FRAMES).div_ceil(960);
    assert_eq!(
        receipt(&mut owner),
        Ok(finalized(Finalization::Released { packets }))
    );
    while owner.pcm.try_recv().is_ok() {
        forwarded += 1;
    }
    assert_eq!(forwarded, packets);
}
