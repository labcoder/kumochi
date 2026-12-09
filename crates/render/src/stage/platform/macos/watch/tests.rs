//! The marker watch and the stage thread's one wake on a real Metal device. Each test skips, and
//! says so, on a machine with no Metal adapter, as a CI runner may be.

use std::{
    pin::pin,
    task::{Context, Poll, Waker},
    thread,
    time::{Duration, Instant},
};

use super::Watch;
use crate::limits::GPU_BUDGET;
use crate::stage::platform::{Signal, Timer, Woke, wait};
use crate::stage::{FrameBuf, Gpu, View};

const LONG: Duration = Duration::from_secs(5);
const SHORT: Duration = Duration::from_millis(100);

fn ready<T>(future: impl Future<Output = T>) -> T {
    match pin!(future).poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(value) => value,
        Poll::Pending => panic!("wgpu answers native futures at once"),
    }
}

fn instance() -> wgpu::Instance {
    wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::METAL,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    })
}

/// Whether this machine has a Metal adapter; when it has none, the test says it skipped.
fn metal() -> bool {
    let found = !ready(instance().enumerate_adapters(wgpu::Backends::METAL)).is_empty();
    if !found {
        eprintln!("skipped: this machine has no Metal adapter");
    }
    found
}

/// A device opened as the stage opens one, or none without a Metal adapter.
pub(in crate::stage::platform::macos) fn gpu() -> Option<Gpu> {
    metal().then(|| Gpu::open(GPU_BUDGET).expect("a Metal adapter opens a device"))
}

/// A bare device and its queue for a watch of the test's own, or none without a Metal adapter.
fn queue() -> Option<(wgpu::Device, wgpu::Queue)> {
    if !metal() {
        return None;
    }
    let adapter = ready(instance().request_adapter(&wgpu::RequestAdapterOptions::default()))
        .expect("a Metal adapter");
    Some(ready(adapter.request_device(&wgpu::DeviceDescriptor::default())).expect("a device"))
}

/// Hands `gpu`'s queue work: an empty frame drawn into a small target.
fn hand(gpu: &mut Gpu) {
    let target = gpu.target(8, 8).expect("a target");
    let view = View {
        origin: [0.0, 0.0],
        scale: 1.0,
    };
    gpu.draw(&target, &FrameBuf::new(), None, &[], view)
        .expect("an empty frame draws");
    gpu.release_target(target).expect("its own target");
}

/// What wakes a wait of `within` at most on `watch`, with `signal` the stage thread's wake.
fn woken(signal: &Signal, watch: &Watch, within: Duration) -> Option<Woke> {
    let mut timer = Timer::new().expect("a timer");
    let now = Instant::now();
    timer.arm(Some(now + within), now);
    wait(signal, &mut timer, Some(watch))
}

#[test]
fn a_metal_device_opens_at_rest_and_its_idle_wait_takes_no_wake() {
    let Some(mut gpu) = gpu() else {
        return;
    };
    let signal = Signal::new().expect("a signal");
    assert!(gpu.rested(), "a new device has been handed nothing");
    assert_eq!(
        woken(&signal, gpu.watch(), SHORT),
        Some(Woke::Timer),
        "nothing handed, nothing wakes"
    );
    assert_eq!(gpu.observe(), Ok(()));
    assert_eq!(
        woken(&signal, gpu.watch(), SHORT),
        Some(Woke::Timer),
        "a read with nothing handed commits no marker"
    );
}

#[test]
fn a_marker_behind_handed_work_wakes_the_wait_and_proves_rest() {
    let Some(mut gpu) = gpu() else {
        return;
    };
    let signal = Signal::new().expect("a signal");
    hand(&mut gpu);
    assert!(!gpu.rested(), "a draw hands the queue work");
    assert_eq!(gpu.observe(), Ok(()), "the read that commits the marker");
    assert_eq!(
        woken(&signal, gpu.watch(), LONG),
        Some(Woke::Device),
        "the marker's completion wakes the wait, even one before the wait took the watch"
    );
    assert_eq!(gpu.observe(), Ok(()));
    assert!(gpu.rested(), "completed without an error");
    assert_eq!(gpu.poll(), Ok(()));
    assert_eq!(gpu.in_flight(), 0, "the work before the marker retired");
    assert_eq!(
        woken(&signal, gpu.watch(), SHORT),
        Some(Woke::Timer),
        "a device at rest raises nothing"
    );
}

#[test]
fn a_completion_read_before_a_newer_marker_proves_nothing_of_it() {
    let Some((device, queue)) = queue() else {
        return;
    };
    let mut watch = Watch::new(&device, &queue).expect("a Metal queue");
    let signal = Signal::new().expect("a signal");
    assert!(watch.mark(), "the live queue takes a marker");
    assert_eq!(woken(&signal, &watch, LONG), Some(Woke::Device));
    assert_eq!(watch.reached(), Some(true), "the first marker completed");
    let gate = watch.hold();
    assert!(watch.mark(), "a second marker, behind the hold");
    assert_eq!(
        woken(&signal, &watch, SHORT),
        Some(Woke::Timer),
        "a marker behind held work wakes nothing"
    );
    assert_eq!(
        watch.reached(),
        Some(false),
        "the first marker's completion doesn't stand for the second"
    );
    let opener = thread::spawn(move || {
        thread::sleep(SHORT);
        gate.open();
    });
    let asleep = Instant::now();
    assert_eq!(
        woken(&signal, &watch, LONG),
        Some(Woke::Device),
        "the completion wakes the wait asleep before it"
    );
    assert!(
        asleep.elapsed() < LONG,
        "the completion, not the due, ended the wait"
    );
    opener.join().expect("the gate opens");
    assert_eq!(watch.reached(), Some(true), "the second marker completed");
}

#[test]
fn a_marker_failed_is_final_and_a_later_completion_does_not_undo_it() {
    let Some((device, queue)) = queue() else {
        return;
    };
    let mut watch = Watch::new(&device, &queue).expect("a Metal queue");
    let signal = Signal::new().expect("a signal");
    watch.fail_next();
    assert!(watch.mark(), "the live queue takes a marker");
    assert_eq!(
        woken(&signal, &watch, LONG),
        Some(Woke::Device),
        "a failed marker wakes the wait too"
    );
    assert_eq!(watch.reached(), None, "a failed marker reads as gone");
    assert!(watch.mark(), "the queue still takes a marker");
    assert_eq!(woken(&signal, &watch, LONG), Some(Woke::Device));
    assert_eq!(
        watch.reached(),
        None,
        "a marker completed after the failure doesn't undo it"
    );
}

#[test]
fn a_queue_that_gives_no_command_buffer_leaves_the_work_handed() {
    let Some(mut gpu) = gpu() else {
        return;
    };
    let signal = Signal::new().expect("a signal");
    hand(&mut gpu);
    gpu.watch().refuse();
    assert_eq!(gpu.observe(), Ok(()), "a refused marker isn't a loss");
    assert_eq!(
        woken(&signal, gpu.watch(), SHORT),
        Some(Woke::Timer),
        "no marker, no wake"
    );
    assert_eq!(gpu.observe(), Ok(()));
    assert!(!gpu.rested(), "nothing proved the handed work done");
    gpu.watch().relent();
    assert_eq!(gpu.observe(), Ok(()), "the next read commits the marker");
    assert_eq!(woken(&signal, gpu.watch(), LONG), Some(Woke::Device));
    assert_eq!(gpu.observe(), Ok(()));
    assert!(gpu.rested(), "the marker proved it");
}
