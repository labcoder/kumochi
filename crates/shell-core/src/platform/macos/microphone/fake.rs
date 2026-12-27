//! Core Audio as a script for the Mac adapter's tests: every call is recorded, named calls
//! fail, and a registered block can be run the way Core Audio's IO thread runs it.

use std::ptr::NonNull;
use std::sync::{Mutex, MutexGuard, PoisonError};

use kumochi_protocol::message::MicrophoneId;
use objc2_core_audio::AudioObjectID;
use objc2_core_audio_types::{
    AudioBuffer, AudioBufferList, AudioStreamBasicDescription, AudioTimeStamp, AudioTimeStampFlags,
    SMPTETime, SMPTETimeFlags, SMPTETimeType, kAudioFormatFlagIsFloat, kAudioFormatFlagIsPacked,
    kAudioFormatLinearPCM,
};

use super::block::IoBlock;
use super::source::{Device, Hal, Input};
use crate::platform::macos::permission::Permission;
use crate::platform::microphone::{Generation, MicError};

pub(super) const DEVICE: AudioObjectID = 41;
/// The input a test saved, beside the default one.
pub(super) const SAVED: AudioObjectID = 51;
pub(super) const STREAM: AudioObjectID = 42;
pub(super) const PROC: u32 = 7;
/// Frames per IO cycle of [`device`].
pub(super) const FRAMES: u32 = 512;

pub(super) fn float(rate: f64, channels: u32) -> AudioStreamBasicDescription {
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
pub(super) fn device() -> Device {
    Device {
        alive: true,
        hogged: false,
        nominal_rate: 48_000.0,
        variable_cycle: false,
        cycle_frames: FRAMES,
        inputs: vec![Input {
            id: STREAM,
            active: true,
            format: float(48_000.0, 1),
        }],
    }
}

/// The fake's own reference to a registered block, as Core Audio keeps one until destroy.
struct Registered(IoBlock);

// SAFETY: the block's closure captures only an `Arc<Context>`, which is `Send + Sync`, and block
// reference counts are atomic; Core Audio likewise runs the block on its own thread.
unsafe impl Send for Registered {}

pub(super) struct Fake {
    permission: Mutex<Permission>,
    device: Mutex<Device>,
    failing: Mutex<Vec<&'static str>>,
    cancel_on: Mutex<Option<&'static str>>,
    revoke_on: Mutex<Option<&'static str>>,
    /// The connected saved input's UID.
    saved: Mutex<Option<&'static str>>,
    unplug_on: Mutex<Option<&'static str>>,
    fail_after: Mutex<Option<(&'static str, &'static str)>>,
    /// Every device a block was registered on, in order.
    created: Mutex<Vec<AudioObjectID>>,
    token: Generation,
    calls: Mutex<Vec<&'static str>>,
    registered: Mutex<Option<Registered>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Fake {
    pub(super) fn new(token: &Generation) -> Self {
        Self {
            permission: Mutex::new(Permission::Granted),
            device: Mutex::new(device()),
            failing: Mutex::new(Vec::new()),
            cancel_on: Mutex::new(None),
            revoke_on: Mutex::new(None),
            saved: Mutex::new(None),
            unplug_on: Mutex::new(None),
            fail_after: Mutex::new(None),
            created: Mutex::new(Vec::new()),
            token: token.clone(),
            calls: Mutex::new(Vec::new()),
            registered: Mutex::new(None),
        }
    }

    pub(super) fn set_permission(&self, permission: Permission) {
        *lock(&self.permission) = permission;
    }

    pub(super) fn change(&self, change: impl FnOnce(&mut Device)) {
        change(&mut lock(&self.device));
    }

    /// Makes every later call named `name` fail `Unavailable`.
    pub(super) fn fail(&self, name: &'static str) {
        lock(&self.failing).push(name);
    }

    /// Makes every call named `name` fail once one named `earlier` was made.
    pub(super) fn fail_after(&self, earlier: &'static str, name: &'static str) {
        *lock(&self.fail_after) = Some((earlier, name));
    }

    /// Cancels the hold as the call named `name` returns.
    pub(super) fn cancel_on(&self, name: &'static str) {
        *lock(&self.cancel_on) = Some(name);
    }

    /// Denies the permission as the call named `name` returns.
    pub(super) fn revoke_on(&self, name: &'static str) {
        *lock(&self.revoke_on) = Some(name);
    }

    /// Connects the saved input as `uid`.
    pub(super) fn connect(&self, uid: &'static str) {
        *lock(&self.saved) = Some(uid);
    }

    /// Takes the saved input away as the call named `name` is made, which then fails.
    pub(super) fn unplug_on(&self, name: &'static str) {
        *lock(&self.unplug_on) = Some(name);
    }

    /// The devices a block was registered on, in order.
    pub(super) fn created(&self) -> Vec<AudioObjectID> {
        lock(&self.created).clone()
    }

    pub(super) fn calls(&self) -> Vec<&'static str> {
        lock(&self.calls).clone()
    }

    fn call(&self, name: &'static str) -> Result<(), MicError> {
        lock(&self.calls).push(name);
        if *lock(&self.cancel_on) == Some(name) {
            self.token.cancel();
        }
        if *lock(&self.revoke_on) == Some(name) {
            self.set_permission(Permission::Denied);
        }
        if lock(&self.failing).contains(&name) {
            return Err(MicError::Unavailable);
        }
        if let Some((earlier, later)) = *lock(&self.fail_after)
            && earlier == name
        {
            self.fail(later);
        }
        Ok(())
    }

    /// A call on one of the two inputs, which fails on a saved one that isn't connected.
    fn call_on(&self, device: AudioObjectID, name: &'static str) -> Result<(), MicError> {
        if *lock(&self.unplug_on) == Some(name) {
            *lock(&self.saved) = None;
        }
        self.call(name)?;
        if device == SAVED && lock(&self.saved).is_none() {
            return Err(MicError::Unavailable);
        }
        Ok(())
    }

    /// Asserts the one registration is `device`'s.
    fn owns(&self, device: AudioObjectID, proc: u32) {
        assert_eq!((lock(&self.created).last(), proc), (Some(&device), PROC));
    }

    /// One IO cycle of `value` in every frame through the registered block, stamped with both
    /// times. False when no block is registered.
    pub(super) fn cycle(&self, sample_time: f64, host_time: u64, value: f32) -> bool {
        let registered = lock(&self.registered);
        let Some(Registered(block)) = registered.as_ref() else {
            return false;
        };
        let mut audio = vec![value; usize::try_from(FRAMES).unwrap()];
        let mut input = list(1, 4 * audio.len(), audio.as_mut_ptr().cast());
        let mut output = list(0, 0, std::ptr::null_mut());
        let mut stamp = time(sample_time, host_time);
        let (mut now, mut later) = (time(0.0, 0), time(0.0, 0));
        // SAFETY: the fake's reference keeps the block alive for the call.
        let callable = unsafe { &*block.as_ptr() };
        callable.call((
            NonNull::from(&mut now),
            NonNull::from(&mut input),
            NonNull::from(&mut stamp),
            NonNull::from(&mut output),
            NonNull::from(&mut later),
        ));
        true
    }
}

fn list(buffers: u32, bytes: usize, data: *mut std::ffi::c_void) -> AudioBufferList {
    AudioBufferList {
        mNumberBuffers: buffers,
        mBuffers: [AudioBuffer {
            mNumberChannels: 1,
            mDataByteSize: u32::try_from(bytes).unwrap(),
            mData: data,
        }],
    }
}

fn time(sample_time: f64, host_time: u64) -> AudioTimeStamp {
    AudioTimeStamp {
        mSampleTime: sample_time,
        mHostTime: host_time,
        mRateScalar: 1.0,
        mWordClockTime: 0,
        mSMPTETime: SMPTETime {
            mSubframes: 0,
            mSubframeDivisor: 0,
            mCounter: 0,
            mType: SMPTETimeType(0),
            mFlags: SMPTETimeFlags::empty(),
            mHours: 0,
            mMinutes: 0,
            mSeconds: 0,
            mFrames: 0,
        },
        mFlags: AudioTimeStampFlags::HostTimeValid | AudioTimeStampFlags::SampleTimeValid,
        mReserved: 0,
    }
}

#[expect(
    clippy::panic_in_result_fn,
    reason = "the fake asserts the device and proc it is handed"
)]
impl Hal for Fake {
    type Proc = u32;

    fn permission(&self) -> Permission {
        *lock(&self.permission)
    }

    fn default_input(&self) -> Result<AudioObjectID, MicError> {
        self.call("default").map(|()| DEVICE)
    }

    fn translate(&self, uid: &MicrophoneId) -> Result<Option<AudioObjectID>, MicError> {
        self.call("translate")?;
        Ok((*lock(&self.saved) == Some(uid.as_str())).then_some(SAVED))
    }

    fn connected(&self, device: AudioObjectID) -> Result<bool, MicError> {
        self.call_on(device, "connected").map(|()| true)
    }

    fn read(&self, device: AudioObjectID) -> Result<Device, MicError> {
        self.call_on(device, "read")
            .map(|()| lock(&self.device).clone())
    }

    fn create(&self, device: AudioObjectID, block: &IoBlock) -> Result<u32, MicError> {
        self.call_on(device, "create")?;
        let earlier = lock(&self.registered).replace(Registered(block.clone()));
        assert!(earlier.is_none(), "one registration at a time");
        lock(&self.created).push(device);
        Ok(PROC)
    }

    fn use_input_only(&self, device: AudioObjectID, proc: u32) -> Result<(), MicError> {
        self.owns(device, proc);
        self.call_on(device, "usage")
    }

    fn start(&self, device: AudioObjectID, proc: u32) -> Result<(), MicError> {
        self.owns(device, proc);
        self.call("start")
    }

    fn stop(&self, device: AudioObjectID, proc: u32) -> Result<(), MicError> {
        self.owns(device, proc);
        self.call("stop")
    }

    /// A destroyed registration drops the fake's block reference; a failed one keeps it.
    fn destroy(&self, device: AudioObjectID, proc: u32) -> Result<(), MicError> {
        self.owns(device, proc);
        self.call("destroy")?;
        *lock(&self.registered) = None;
        Ok(())
    }
}
