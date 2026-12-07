use std::cell::{Cell, RefCell};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use kumochi_protocol::message::GestureId;
use objc2_core_audio::AudioObjectID;
use objc2_core_audio_types::{
    AudioStreamBasicDescription, kAudioFormatFlagIsFloat, kAudioFormatFlagIsPacked,
    kAudioFormatLinearPCM,
};

use super::{Device, Hal, Input, Source};
use crate::platform::macos::microphone::block::IoBlock;
use crate::platform::macos::permission::Permission;
use crate::platform::macos::ring::{Produced, Stamp};
use crate::platform::microphone::stream::Stream;
use crate::platform::microphone::{CollectionGate, Format, Generation, MicError, Sample};

const DEVICE: AudioObjectID = 41;
const STREAM: AudioObjectID = 42;
const PROC: u32 = 7;

fn float(rate: f64, channels: u32) -> AudioStreamBasicDescription {
    AudioStreamBasicDescription {
        mSampleRate: rate,
        mFormatID: kAudioFormatLinearPCM,
        mFormatFlags: kAudioFormatFlagIsFloat | kAudioFormatFlagIsPacked,
        mBytesPerPacket: 4 * channels,
        mFramesPerPacket: 1,
        mBytesPerFrame: 4 * channels,
        mChannelsPerFrame: channels,
        mBitsPerChannel: 32,
        mReserved: 0,
    }
}

/// A built-in style input: 48 kHz mono float32 in 512-frame cycles.
fn device() -> Device {
    Device {
        alive: true,
        hogged: false,
        nominal_rate: 48_000.0,
        variable_cycle: false,
        cycle_frames: 512,
        inputs: vec![Input {
            id: STREAM,
            active: true,
            format: float(48_000.0, 1),
        }],
    }
}

/// Core Audio as a script: every call is recorded, and the named ones fail. A call named in
/// `cancel_on` cancels the hold as it returns.
struct Fake {
    permission: Cell<Permission>,
    device: RefCell<Device>,
    failing: RefCell<Vec<&'static str>>,
    cancel_on: Cell<Option<&'static str>>,
    token: Generation,
    calls: RefCell<Vec<&'static str>>,
}

impl Fake {
    fn new(token: &Generation) -> Self {
        Self {
            permission: Cell::new(Permission::Granted),
            device: RefCell::new(device()),
            failing: RefCell::new(Vec::new()),
            cancel_on: Cell::new(None),
            token: token.clone(),
            calls: RefCell::new(Vec::new()),
        }
    }

    fn call(&self, name: &'static str) -> Result<(), MicError> {
        self.calls.borrow_mut().push(name);
        if self.cancel_on.get() == Some(name) {
            self.token.cancel();
        }
        if self.failing.borrow().contains(&name) {
            return Err(MicError::Unavailable);
        }
        Ok(())
    }

    fn calls(&self) -> Vec<&'static str> {
        self.calls.borrow().clone()
    }
}

#[expect(
    clippy::panic_in_result_fn,
    reason = "the fake asserts the device and proc it is handed"
)]
impl Hal for Fake {
    type Proc = u32;

    fn permission(&self) -> Permission {
        self.permission.get()
    }

    fn default_input(&self) -> Result<AudioObjectID, MicError> {
        self.call("default").map(|()| DEVICE)
    }

    fn read(&self, device: AudioObjectID) -> Result<Device, MicError> {
        assert_eq!(device, DEVICE);
        self.call("read").map(|()| self.device.borrow().clone())
    }

    fn create(&self, device: AudioObjectID, _: &IoBlock) -> Result<u32, MicError> {
        assert_eq!(device, DEVICE);
        self.call("create").map(|()| PROC)
    }

    fn use_input_only(&self, device: AudioObjectID, proc: u32) -> Result<(), MicError> {
        assert_eq!((device, proc), (DEVICE, PROC));
        self.call("usage")
    }

    fn start(&self, device: AudioObjectID, proc: u32) -> Result<(), MicError> {
        assert_eq!((device, proc), (DEVICE, PROC));
        self.call("start")
    }

    fn stop(&self, device: AudioObjectID, proc: u32) -> Result<(), MicError> {
        assert_eq!((device, proc), (DEVICE, PROC));
        self.call("stop")
    }

    fn destroy(&self, device: AudioObjectID, proc: u32) -> Result<(), MicError> {
        assert_eq!((device, proc), (DEVICE, PROC));
        self.call("destroy")
    }
}

fn hold() -> (CollectionGate, Generation, Arc<AtomicBool>) {
    let gate = CollectionGate::default();
    let token = Generation::collecting_for_tests(&gate, GestureId(5), 1).unwrap();
    (gate, token, Arc::new(AtomicBool::new(true)))
}

/// A device change open must refuse, and the error it refuses with.
type Shape = (&'static str, fn(&mut Device), MicError);
/// A change after open that check must fail on, and the error.
type Change = (&'static str, fn(&Fake), MicError);

const OPENED: [&str; 4] = ["default", "read", "create", "usage"];

/// Publishes one cycle of `0x5a` bytes into the source's ring.
fn publish(source: &Source<'_, Fake>) -> Option<Produced> {
    let stamp = Stamp {
        frames: 512,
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
        hal.permission.set(refused);
        assert_eq!(
            Source::open(&hal, &token, &session).err(),
            Some(MicError::Permission)
        );
        assert_eq!(hal.calls(), Vec::<&str>::new());
    }
}

#[test]
fn open_pins_the_default_input_and_registers_without_starting() {
    let (_gate, token, session) = hold();
    let hal = Fake::new(&token);
    let source = Source::open(&hal, &token, &session).unwrap();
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
        change(&mut hal.device.borrow_mut());
        assert_eq!(
            Source::open(&hal, &token, &session).err(),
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
    hal.failing.borrow_mut().push("usage");
    assert_eq!(
        Source::open(&hal, &token, &session).err(),
        Some(MicError::Unavailable)
    );
    assert_eq!(hal.calls(), [&OPENED[..], &["destroy"]].concat());

    let (_gate, token, session) = hold();
    let hal = Fake::new(&token);
    hal.cancel_on.set(Some("usage"));
    assert_eq!(
        Source::open(&hal, &token, &session).err(),
        Some(MicError::Cancelled)
    );
    assert_eq!(hal.calls(), [&OPENED[..], &["destroy"]].concat());
}

#[test]
fn a_failed_destroy_while_opening_is_unconfirmed() {
    let (_gate, token, session) = hold();
    let hal = Fake::new(&token);
    hal.failing.borrow_mut().extend(["usage", "destroy"]);
    assert_eq!(
        Source::open(&hal, &token, &session).err(),
        Some(MicError::Unconfirmed)
    );
    assert_eq!(hal.calls(), [&OPENED[..], &["destroy"]].concat());
}

#[test]
fn stop_tears_down_once_and_scrubs_the_ring() {
    let (_gate, token, session) = hold();
    let hal = Fake::new(&token);
    let mut source = Source::open(&hal, &token, &session).unwrap();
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
        let mut source = Source::open(&hal, &token, &session).unwrap();
        assert_eq!(source.start(), Ok(()));
        assert_eq!(publish(&source), Some(Produced::Published));
        hal.failing.borrow_mut().push(failing);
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
    let mut source = Source::open(&hal, &token, &session).unwrap();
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
            |h| h.permission.set(Permission::Denied),
            MicError::Permission,
        ),
        (
            "undetermined",
            |h| h.permission.set(Permission::Undetermined),
            MicError::Permission,
        ),
        (
            "gone",
            |h| h.device.borrow_mut().alive = false,
            MicError::Unavailable,
        ),
        (
            "hogged",
            |h| h.device.borrow_mut().hogged = true,
            MicError::Unavailable,
        ),
        (
            "unreadable",
            |h| h.failing.borrow_mut().push("read"),
            MicError::Unavailable,
        ),
        (
            "another stream",
            |h| h.device.borrow_mut().inputs[0].id = STREAM + 1,
            MicError::Format,
        ),
        (
            "another rate",
            |h| {
                let mut device = h.device.borrow_mut();
                device.nominal_rate = 44_100.0;
                device.inputs[0].format.mSampleRate = 44_100.0;
            },
            MicError::Format,
        ),
        (
            "another cycle",
            |h| h.device.borrow_mut().cycle_frames = 256,
            MicError::Format,
        ),
        ("a block fault", |_| {}, MicError::Format),
    ];
    for (why, change, error) in cases {
        let (_gate, token, session) = hold();
        let hal = Fake::new(&token);
        let source = Source::open(&hal, &token, &session).unwrap();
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
    let mut source = Source::open(&hal, &token, &session).unwrap();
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
    hal.cancel_on.set(Some("read"));
    assert_eq!(
        Source::open(&hal, &token, &session).err(),
        Some(MicError::Cancelled)
    );
    assert_eq!(hal.calls(), ["default", "read"]);
}

#[test]
fn a_failed_start_is_stopped_before_it_is_destroyed() {
    let (_gate, token, session) = hold();
    let hal = Fake::new(&token);
    hal.failing.borrow_mut().push("start");
    let mut source = Source::open(&hal, &token, &session).unwrap();
    assert_eq!(source.start(), Err(MicError::Unavailable));
    assert_eq!(source.stop(), Ok(()));
    assert_eq!(
        hal.calls(),
        [&OPENED[..], &["start", "stop", "destroy"]].concat()
    );
}
