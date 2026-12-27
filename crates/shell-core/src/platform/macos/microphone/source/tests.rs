use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use kumochi_protocol::message::{GestureId, MicrophoneId};

use super::{Device, Source};
use crate::platform::macos::microphone::fake::{DEVICE, FRAMES, Fake, SAVED, STREAM};
use crate::platform::macos::permission::Permission;
use crate::platform::microphone::stream::Stream;
use crate::platform::microphone::{CollectionGate, Format, Generation, MicError, Sample};
use crate::platform::unix::ring::{Produced, Stamp};

fn hold() -> (CollectionGate, Generation, Arc<AtomicBool>) {
    let gate = CollectionGate::default();
    let token = Generation::collecting_for_tests(&gate, GestureId(5), 1).unwrap();
    (gate, token, Arc::new(AtomicBool::new(true)))
}

/// A device change open must refuse, and the error it refuses with.
type Shape = (&'static str, fn(&mut Device), MicError);
/// A change that open, or a check after it, must fail on, and the error.
type Change = (&'static str, fn(&Fake), MicError);

const OPENED: [&str; 4] = ["default", "read", "create", "usage"];

/// Publishes one cycle of `0x5a` bytes into the source's ring.
fn publish(source: &Source<'_, Fake>) -> Option<Produced> {
    let stamp = Stamp {
        frames: FRAMES,
        host_time: 9,
        sample_time: 0.0,
    };
    let mut producer = source.context().ring().claim()?;
    Some(producer.produce(stamp, |raw| {
        raw.fill(0x5a);
        raw.len()
    }))
}

#[test]
fn a_refused_permission_touches_no_device() {
    for refused in [Permission::Undetermined, Permission::Denied] {
        let (_gate, token, session) = hold();
        let hal = Fake::new(&token);
        hal.set_permission(refused);
        assert_eq!(
            Source::open(&hal, None, &token, &session).err(),
            Some(MicError::Permission)
        );
        assert_eq!(hal.calls(), Vec::<&str>::new());
    }
}

#[test]
fn open_pins_the_default_input_and_registers_without_starting() {
    let (_gate, token, session) = hold();
    let hal = Fake::new(&token);
    let source = Source::open(&hal, None, &token, &session).unwrap();
    assert_eq!(hal.calls(), OPENED);
    assert_eq!(
        (source.format(), source.cycle_frames()),
        (
            Format {
                rate: 48_000,
                channels: 1,
                sample: Sample::F32,
            },
            512
        )
    );
    assert_eq!(source.check(), Ok(()));
}

#[test]
fn a_device_off_the_supported_shape_refuses_before_registering() {
    let cases: [Shape; 9] = [
        ("dead", |d| d.alive = false, MicError::Unavailable),
        ("hogged", |d| d.hogged = true, MicError::Unavailable),
        ("no input", |d| d.inputs.clear(), MicError::Format),
        (
            "two inputs",
            |d| d.inputs.push(d.inputs[0]),
            MicError::Format,
        ),
        ("inactive", |d| d.inputs[0].active = false, MicError::Format),
        (
            "variable cycle",
            |d| d.variable_cycle = true,
            MicError::Format,
        ),
        (
            "off nominal",
            |d| d.nominal_rate = 44_100.0,
            MicError::Format,
        ),
        ("long cycle", |d| d.cycle_frames = 4_801, MicError::Format),
        (
            "stereo at mono size",
            |d| d.inputs[0].format.mChannelsPerFrame = 2,
            MicError::Format,
        ),
    ];
    for (why, change, error) in cases {
        let (_gate, token, session) = hold();
        let hal = Fake::new(&token);
        hal.change(change);
        assert_eq!(
            Source::open(&hal, None, &token, &session).err(),
            Some(error),
            "{why}"
        );
        assert_eq!(hal.calls(), ["default", "read"], "{why}");
    }
}

#[test]
fn a_failure_after_registering_destroys_it_before_returning() {
    let (_gate, token, session) = hold();
    let hal = Fake::new(&token);
    hal.fail("usage");
    assert_eq!(
        Source::open(&hal, None, &token, &session).err(),
        Some(MicError::Unavailable)
    );
    assert_eq!(hal.calls(), [&OPENED[..], &["destroy"]].concat());

    let (_gate, token, session) = hold();
    let hal = Fake::new(&token);
    hal.cancel_on("usage");
    assert_eq!(
        Source::open(&hal, None, &token, &session).err(),
        Some(MicError::Cancelled)
    );
    assert_eq!(hal.calls(), [&OPENED[..], &["destroy"]].concat());
}

#[test]
fn a_failed_destroy_while_opening_is_unconfirmed() {
    let (_gate, token, session) = hold();
    let hal = Fake::new(&token);
    hal.fail("usage");
    hal.fail("destroy");
    assert_eq!(
        Source::open(&hal, None, &token, &session).err(),
        Some(MicError::Unconfirmed)
    );
    assert_eq!(hal.calls(), [&OPENED[..], &["destroy"]].concat());
}

#[test]
fn stop_tears_down_once_and_scrubs_the_ring() {
    let (_gate, token, session) = hold();
    let hal = Fake::new(&token);
    let mut source = Source::open(&hal, None, &token, &session).unwrap();
    assert_eq!(source.start(), Ok(()));
    assert_eq!(publish(&source), Some(Produced::Published));
    assert_eq!(source.stop(), Ok(()));
    let torn_down = [&OPENED[..], &["start", "stop", "destroy"]].concat();
    assert_eq!(hal.calls(), torn_down);
    assert_eq!(publish(&source), None);
    assert_eq!(source.context().ring().pop(|_, bytes| bytes.to_vec()), None);
    assert_eq!(source.stop(), Ok(()));
    assert_eq!(source.start(), Err(MicError::Stale));
    drop(source);
    assert_eq!(hal.calls(), torn_down);
}

#[test]
fn a_stop_or_destroy_error_is_unconfirmed_for_good() {
    for failing in ["stop", "destroy"] {
        let (_gate, token, session) = hold();
        let hal = Fake::new(&token);
        let mut source = Source::open(&hal, None, &token, &session).unwrap();
        assert_eq!(source.start(), Ok(()));
        assert_eq!(publish(&source), Some(Produced::Published));
        hal.fail(failing);
        assert_eq!(source.stop(), Err(MicError::Unconfirmed), "{failing}");
        let calls = [&OPENED[..], &["start", "stop", "destroy"]].concat();
        assert_eq!(hal.calls(), calls, "{failing}");
        assert_eq!(publish(&source), None, "{failing}");
        assert_eq!(source.context().ring().pop(|_, _| ()), None, "{failing}");
        assert_eq!(source.stop(), Err(MicError::Unconfirmed), "{failing}");
        drop(source);
        assert_eq!(hal.calls(), calls, "{failing}");
    }
}

#[test]
fn a_source_dropped_while_registered_still_tears_down() {
    let (_gate, token, session) = hold();
    let hal = Fake::new(&token);
    let mut source = Source::open(&hal, None, &token, &session).unwrap();
    assert_eq!(source.start(), Ok(()));
    drop(source);
    assert_eq!(
        hal.calls(),
        [&OPENED[..], &["start", "stop", "destroy"]].concat()
    );
}

#[test]
fn check_fails_closed_on_any_change() {
    let cases: [Change; 9] = [
        (
            "revoked",
            |h| h.set_permission(Permission::Denied),
            MicError::Permission,
        ),
        (
            "undetermined",
            |h| h.set_permission(Permission::Undetermined),
            MicError::Permission,
        ),
        (
            "gone",
            |h| h.change(|d| d.alive = false),
            MicError::Unavailable,
        ),
        (
            "hogged",
            |h| h.change(|d| d.hogged = true),
            MicError::Unavailable,
        ),
        ("unreadable", |h| h.fail("read"), MicError::Unavailable),
        (
            "another stream",
            |h| h.change(|d| d.inputs[0].id = STREAM + 1),
            MicError::Format,
        ),
        (
            "another rate",
            |h| {
                h.change(|d| {
                    d.nominal_rate = 44_100.0;
                    d.inputs[0].format.mSampleRate = 44_100.0;
                });
            },
            MicError::Format,
        ),
        (
            "another cycle",
            |h| h.change(|d| d.cycle_frames = 256),
            MicError::Format,
        ),
        ("a block fault", |_| {}, MicError::Format),
    ];
    for (why, change, error) in cases {
        let (_gate, token, session) = hold();
        let hal = Fake::new(&token);
        let source = Source::open(&hal, None, &token, &session).unwrap();
        assert_eq!(source.check(), Ok(()), "{why}");
        change(&hal);
        if why == "a block fault" {
            source.context().fault_for_tests();
        }
        assert_eq!(source.check(), Err(error), "{why}");
    }
}

#[test]
fn a_cycle_that_never_lets_go_of_the_ring_leaves_teardown_unconfirmed() {
    let (_gate, token, session) = hold();
    let hal = Fake::new(&token);
    let mut source = Source::open(&hal, None, &token, &session).unwrap();
    assert_eq!(publish(&source), Some(Produced::Published));
    let context = Arc::clone(&source.context);
    let paused = context.ring().claim();
    assert!(paused.is_some());
    assert_eq!(source.stop(), Err(MicError::Unconfirmed));
    assert_eq!(hal.calls(), [&OPENED[..], &["destroy"]].concat());
    drop(paused);
    assert_eq!(context.ring().pop(|_, bytes| bytes[0]), Some(0x5a));
    assert_eq!(source.stop(), Err(MicError::Unconfirmed));
    assert_eq!(hal.calls(), [&OPENED[..], &["destroy"]].concat());
}

#[test]
fn a_cancel_before_registering_creates_nothing() {
    let (_gate, token, session) = hold();
    let hal = Fake::new(&token);
    hal.cancel_on("read");
    assert_eq!(
        Source::open(&hal, None, &token, &session).err(),
        Some(MicError::Cancelled)
    );
    assert_eq!(hal.calls(), ["default", "read"]);
}

#[test]
fn a_failed_start_is_stopped_before_it_is_destroyed() {
    let (_gate, token, session) = hold();
    let hal = Fake::new(&token);
    hal.fail("start");
    let mut source = Source::open(&hal, None, &token, &session).unwrap();
    assert_eq!(source.start(), Err(MicError::Unavailable));
    assert_eq!(source.stop(), Ok(()));
    assert_eq!(
        hal.calls(),
        [&OPENED[..], &["start", "stop", "destroy"]].concat()
    );
}

fn usb() -> MicrophoneId {
    MicrophoneId::new("usb").unwrap()
}

/// Mutation: open the default whatever is saved.
#[test]
fn a_connected_saved_input_is_the_one_opened_and_the_default_is_never_asked_for() {
    let (_gate, token, session) = hold();
    let hal = Fake::new(&token);
    hal.connect("usb");
    let source = Source::open(&hal, Some(&usb()), &token, &session).unwrap();
    assert_eq!(hal.created(), [SAVED]);
    assert_eq!(
        hal.calls(),
        ["translate", "connected", "read", "create", "usage"]
    );
    assert_eq!(source.check(), Ok(()));
}

/// An absent input takes the default, and so does one that leaves while it opens, once its own
/// registration is gone. Mutations: refuse either; keep the first registration.
#[test]
fn a_saved_input_that_is_gone_or_leaves_while_opening_takes_the_default() {
    let (_gate, token, session) = hold();
    let hal = Fake::new(&token);
    hal.connect("another");
    let source = Source::open(&hal, Some(&usb()), &token, &session).unwrap();
    assert_eq!(hal.created(), [DEVICE]);
    assert_eq!(hal.calls(), [&["translate"], &OPENED[..]].concat());
    assert_eq!(source.check(), Ok(()));

    let (_gate, token, session) = hold();
    let hal = Fake::new(&token);
    hal.connect("usb");
    hal.unplug_on("usage");
    let source = Source::open(&hal, Some(&usb()), &token, &session).unwrap();
    assert_eq!(hal.created(), [SAVED, DEVICE]);
    let left = [
        "translate",
        "connected",
        "read",
        "create",
        "usage",
        "destroy",
        "translate",
    ];
    assert_eq!(hal.calls(), [&left[..], &OPENED[..]].concat());
    assert_eq!(source.check(), Ok(()));
}

/// Mutation: fall back on any failed open.
#[test]
fn a_connected_saved_input_that_fails_to_open_never_takes_the_default() {
    let cases: [Change; 4] = [
        (
            "busy",
            |hal| hal.change(|device| device.hogged = true),
            MicError::Unavailable,
        ),
        (
            "unsupported",
            |hal| hal.change(|device| device.variable_cycle = true),
            MicError::Format,
        ),
        ("refused", |hal| hal.fail("create"), MicError::Unavailable),
        (
            "unconfirmed as it leaves",
            |hal| {
                hal.unplug_on("usage");
                hal.fail("destroy");
            },
            MicError::Unconfirmed,
        ),
    ];
    for (why, break_it, error) in cases {
        let (_gate, token, session) = hold();
        let hal = Fake::new(&token);
        hal.connect("usb");
        break_it(&hal);
        assert_eq!(
            Source::open(&hal, Some(&usb()), &token, &session).err(),
            Some(error),
            "{why}"
        );
        assert!(!hal.calls().contains(&"default"), "{why}");
    }
}

/// Only Core Audio not knowing the UID proves a saved input gone. Mutations: take a failed read for
/// absence, at the first look or the one after a busy open; end the hold of one that did leave.
#[test]
fn a_saved_input_that_cannot_be_read_never_takes_the_default_unless_it_left() {
    for failing in ["translate", "connected"] {
        let (_gate, token, session) = hold();
        let hal = Fake::new(&token);
        hal.connect("usb");
        hal.fail(failing);
        assert_eq!(
            Source::open(&hal, Some(&usb()), &token, &session).err(),
            Some(MicError::Unavailable),
            "{failing} at first"
        );
        let calls = hal.calls();
        assert!(!calls.contains(&"read") && !calls.contains(&"default"));

        let (_gate, token, session) = hold();
        let hal = Fake::new(&token);
        hal.connect("usb");
        hal.change(|device| device.hogged = true);
        hal.fail_after("read", failing);
        assert_eq!(
            Source::open(&hal, Some(&usb()), &token, &session).err(),
            Some(MicError::Unavailable),
            "{failing} after a busy open"
        );
        let calls = hal.calls();
        assert_eq!(calls.iter().filter(|call| **call == failing).count(), 2);
        assert!(!calls.contains(&"default"), "{failing}");
    }

    let (_gate, token, session) = hold();
    let hal = Fake::new(&token);
    hal.connect("usb");
    hal.unplug_on("connected");
    let source = Source::open(&hal, Some(&usb()), &token, &session).unwrap();
    let left = ["translate", "connected", "translate"];
    assert_eq!(hal.calls(), [&left[..], &OPENED[..]].concat());
    assert_eq!(source.check(), Ok(()));
}
