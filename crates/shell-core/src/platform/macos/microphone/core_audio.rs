//! The `Hal` over Core Audio itself: property reads on the pinned device and the lifecycle of
//! its one IO proc. Any status but `noErr` becomes a fixed `MicError` kind and is never logged.

use std::ffi::c_void;
use std::mem::{MaybeUninit, size_of};
use std::ptr::{self, NonNull};

use kumochi_protocol::message::MicrophoneId;
use objc2_core_audio::{
    AudioDeviceCreateIOProcIDWithBlock, AudioDeviceDestroyIOProcID, AudioDeviceIOProcID,
    AudioDeviceStart, AudioDeviceStop, AudioObjectGetPropertyData, AudioObjectGetPropertyDataSize,
    AudioObjectHasProperty, AudioObjectID, AudioObjectPropertyAddress, AudioObjectSetPropertyData,
    kAudioDevicePropertyBufferFrameSize, kAudioDevicePropertyDeviceIsAlive,
    kAudioDevicePropertyDeviceUID, kAudioDevicePropertyHogMode,
    kAudioDevicePropertyIOProcStreamUsage, kAudioDevicePropertyIsHidden,
    kAudioDevicePropertyNominalSampleRate, kAudioDevicePropertyStreams,
    kAudioDevicePropertyUsesVariableBufferFrameSizes, kAudioHardwarePropertyDefaultInputDevice,
    kAudioHardwarePropertyDevices, kAudioHardwarePropertyTranslateUIDToDevice,
    kAudioObjectPropertyElementMain, kAudioObjectPropertyName, kAudioObjectPropertyScopeGlobal,
    kAudioObjectPropertyScopeInput, kAudioObjectPropertyScopeOutput, kAudioObjectSystemObject,
    kAudioObjectUnknown, kAudioStreamPropertyIsActive, kAudioStreamPropertyVirtualFormat,
};
use objc2_core_audio_types::AudioStreamBasicDescription;
use objc2_core_foundation::{CFRetained, CFString};

use super::InputDevice;
use super::block::IoBlock;
use super::source::{Device, Hal, Input};
use crate::platform::macos::permission::{self, Permission};
use crate::platform::microphone::MicError;

/// The most streams in one scope whose usage this adapter sets; a device with more refuses. The
/// device list is held to it too.
const MAX_STREAMS: usize = 64;
/// A stream's usage flag: off, or on for the IO proc.
const OFF: u32 = 0;
const ON: u32 = 1;

/// Core Audio on this Mac.
pub(super) struct CoreAudio;

/// A property value any bit pattern of its size makes valid, so a full read initializes it.
///
/// # Safety
///
/// Every bit pattern of `size_of::<Self>()` bytes must be a valid value.
unsafe trait Plain: Copy {}
// SAFETY: integers and floats accept every bit pattern.
unsafe impl Plain for u32 {}
// SAFETY: as above.
unsafe impl Plain for i32 {}
// SAFETY: as above; NaNs are values.
unsafe impl Plain for f64 {}
// SAFETY: a struct of integers and a float with no padding.
unsafe impl Plain for AudioStreamBasicDescription {}

fn address(selector: u32, scope: u32) -> AudioObjectPropertyAddress {
    AudioObjectPropertyAddress {
        mSelector: selector,
        mScope: scope,
        mElement: kAudioObjectPropertyElementMain,
    }
}

fn ok(status: i32) -> Result<(), MicError> {
    if status == 0 {
        Ok(())
    } else {
        Err(MicError::Unavailable)
    }
}

/// One fixed-size property; a short or failed read is `Unavailable`.
fn read<T: Plain>(object: AudioObjectID, selector: u32, scope: u32) -> Result<T, MicError> {
    read_for(object, selector, scope, None)
}

/// `read`, asked about `uid` for a property that takes one.
fn read_for<T: Plain>(
    object: AudioObjectID,
    selector: u32,
    scope: u32,
    uid: Option<&CFString>,
) -> Result<T, MicError> {
    let address = address(selector, scope);
    let expected = u32::try_from(size_of::<T>()).map_err(|_| MicError::Unavailable)?;
    let mut size = expected;
    let mut value = MaybeUninit::<T>::uninit();
    let uid = uid.map(ptr::from_ref);
    let qualifier = uid
        .as_ref()
        .map_or(ptr::null(), |uid| ptr::from_ref(uid).cast());
    let qualifier_size =
        u32::try_from(uid.as_ref().map_or(0, size_of_val)).map_err(|_| MicError::Unavailable)?;
    // SAFETY: the address, size and any qualifier, a pointer to a live string, outlive the call,
    // and `value` has `size` writable bytes.
    let status = unsafe {
        AudioObjectGetPropertyData(
            object,
            NonNull::from(&address),
            qualifier_size,
            qualifier,
            NonNull::from(&mut size),
            NonNull::from(&mut value).cast(),
        )
    };
    ok(status)?;
    if size != expected {
        return Err(MicError::Unavailable);
    }
    // SAFETY: Core Audio wrote all of it, and any bit pattern is a valid `Plain` value.
    Ok(unsafe { value.assume_init() })
}

fn has(object: AudioObjectID, selector: u32, scope: u32) -> bool {
    let address = address(selector, scope);
    // SAFETY: the address outlives the call.
    unsafe { AudioObjectHasProperty(object, NonNull::from(&address)) }
}

/// The device's streams in `scope`. A list that changes size between its two reads is
/// `Unavailable`; more than `MAX_STREAMS` is `Format`.
fn streams(device: AudioObjectID, scope: u32) -> Result<Vec<AudioObjectID>, MicError> {
    ids(device, kAudioDevicePropertyStreams, scope)
}

/// The object ids `object`'s `selector` lists in `scope`, as `streams` reads them.
fn ids(object: AudioObjectID, selector: u32, scope: u32) -> Result<Vec<AudioObjectID>, MicError> {
    let address = address(selector, scope);
    let mut size = 0_u32;
    // SAFETY: the address and size outlive the call.
    ok(unsafe {
        AudioObjectGetPropertyDataSize(
            object,
            NonNull::from(&address),
            0,
            ptr::null(),
            NonNull::from(&mut size),
        )
    })?;
    let count = stream_count(size)?;
    let mut ids = vec![kAudioObjectUnknown; count];
    if count == 0 {
        return Ok(ids);
    }
    let mut read = size;
    // SAFETY: `ids` has `size` writable bytes, and the address and size outlive the call.
    ok(unsafe {
        AudioObjectGetPropertyData(
            object,
            NonNull::from(&address),
            0,
            ptr::null(),
            NonNull::from(&mut read),
            NonNull::from(&mut ids[..]).cast(),
        )
    })?;
    if read != size {
        return Err(MicError::Unavailable);
    }
    Ok(ids)
}

fn stream_count(bytes: u32) -> Result<usize, MicError> {
    let id = size_of::<AudioObjectID>();
    let bytes = usize::try_from(bytes).map_err(|_| MicError::Unavailable)?;
    if bytes % id != 0 {
        return Err(MicError::Unavailable);
    }
    let count = bytes / id;
    if count > MAX_STREAMS {
        return Err(MicError::Format);
    }
    Ok(count)
}

/// Hog mode held by a process other than this one; -1 means nobody holds it.
fn hogged_by_other(owner: i32, this: u32) -> bool {
    owner != -1 && u32::try_from(owner).ok() != Some(this)
}

/// `AudioHardwareIOProcStreamUsage` with room for `MAX_STREAMS` flags; Core Audio reads and
/// writes only the header and `streams` flags.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Usage {
    proc: *mut c_void,
    streams: u32,
    on: [u32; MAX_STREAMS],
}

/// Where the flags start, as in Apple's `{ void *; UInt32; UInt32[] }`.
const FLAGS_AT: usize = std::mem::offset_of!(Usage, on);
const _: () = assert!(
    FLAGS_AT == 12,
    "the flags follow an 8-byte pointer and a u32"
);

impl Usage {
    /// Every one of `streams` streams set to `flag` for `proc`, and the byte size Core Audio takes.
    fn new(proc: *mut c_void, streams: usize, flag: u32) -> Result<(Self, u32), MicError> {
        if streams > MAX_STREAMS {
            return Err(MicError::Format);
        }
        let mut usage = Self {
            proc,
            streams: u32::try_from(streams).map_err(|_| MicError::Format)?,
            on: [0; MAX_STREAMS],
        };
        usage.on[..streams].fill(flag);
        let size = FLAGS_AT + size_of::<u32>() * streams;
        Ok((usage, u32::try_from(size).map_err(|_| MicError::Format)?))
    }

    /// Whether a read back holds the same proc, count and flags.
    fn matches(&self, back: &Self) -> bool {
        let Some(flags) = usize::try_from(self.streams)
            .ok()
            .and_then(|streams| self.on.get(..streams))
        else {
            return false;
        };
        back.proc == self.proc
            && back.streams == self.streams
            && back.on.get(..flags.len()) == Some(flags)
    }
}

/// Sets every stream in `scope` to `flag` for `proc` and reads it back.
fn use_streams(
    device: AudioObjectID,
    proc: *mut c_void,
    scope: u32,
    flag: u32,
    streams: usize,
) -> Result<(), MicError> {
    let address = address(kAudioDevicePropertyIOProcStreamUsage, scope);
    let (usage, size) = Usage::new(proc, streams, flag)?;
    // SAFETY: `usage` holds `size` readable bytes, and the address outlives the call.
    ok(unsafe {
        AudioObjectSetPropertyData(
            device,
            NonNull::from(&address),
            0,
            ptr::null(),
            size,
            NonNull::from(&usage).cast(),
        )
    })?;
    let (mut back, _) = Usage::new(proc, streams, flag ^ ON)?;
    let mut read = size;
    // SAFETY: `back` names the proc and holds `size` writable bytes; the rest outlive the call.
    ok(unsafe {
        AudioObjectGetPropertyData(
            device,
            NonNull::from(&address),
            0,
            ptr::null(),
            NonNull::from(&mut read),
            NonNull::from(&mut back).cast(),
        )
    })?;
    if read != size || !usage.matches(&back) {
        return Err(MicError::Unavailable);
    }
    Ok(())
}

fn proc_pointer(proc: AudioDeviceIOProcID) -> *mut c_void {
    #[expect(
        clippy::as_conversions,
        reason = "Core Audio names an IO proc by its address"
    )]
    proc.map_or(ptr::null_mut(), |proc| proc as *mut c_void)
}

impl Hal for CoreAudio {
    type Proc = AudioDeviceIOProcID;

    fn permission(&self) -> Permission {
        permission::permission()
    }

    fn default_input(&self) -> Result<AudioObjectID, MicError> {
        let device = read::<u32>(
            system()?,
            kAudioHardwarePropertyDefaultInputDevice,
            kAudioObjectPropertyScopeGlobal,
        )?;
        if device == kAudioObjectUnknown {
            return Err(MicError::Unavailable);
        }
        Ok(device)
    }

    fn translate(&self, uid: &MicrophoneId) -> Result<Option<AudioObjectID>, MicError> {
        let uid = CFString::from_str(uid.as_str());
        let device = read_for::<u32>(
            system()?,
            kAudioHardwarePropertyTranslateUIDToDevice,
            kAudioObjectPropertyScopeGlobal,
            Some(&uid),
        )?;
        Ok((device != kAudioObjectUnknown).then_some(device))
    }

    fn connected(&self, device: AudioObjectID) -> Result<bool, MicError> {
        connected(device)
    }

    fn read(&self, device: AudioObjectID) -> Result<Device, MicError> {
        let global = kAudioObjectPropertyScopeGlobal;
        let variable = kAudioDevicePropertyUsesVariableBufferFrameSizes;
        let inputs = streams(device, kAudioObjectPropertyScopeInput)?
            .into_iter()
            .map(|id| {
                Ok(Input {
                    id,
                    active: read::<u32>(id, kAudioStreamPropertyIsActive, global)? != 0,
                    format: read(id, kAudioStreamPropertyVirtualFormat, global)?,
                })
            })
            .collect::<Result<_, MicError>>()?;
        Ok(Device {
            alive: read::<u32>(device, kAudioDevicePropertyDeviceIsAlive, global)? != 0,
            hogged: hogged_by_other(
                read(device, kAudioDevicePropertyHogMode, global)?,
                std::process::id(),
            ),
            nominal_rate: read(device, kAudioDevicePropertyNominalSampleRate, global)?,
            variable_cycle: has(device, variable, global)
                && read::<u32>(device, variable, global)? != 0,
            cycle_frames: read(device, kAudioDevicePropertyBufferFrameSize, global)?,
            inputs,
        })
    }

    fn create(&self, device: AudioObjectID, block: &IoBlock) -> Result<Self::Proc, MicError> {
        let mut proc: AudioDeviceIOProcID = None;
        // SAFETY: `proc` is writable; Core Audio copies the live block and keeps that copy until
        // the proc is destroyed. With no queue it runs the block on its IO thread.
        ok(unsafe {
            AudioDeviceCreateIOProcIDWithBlock(
                NonNull::from(&mut proc),
                device,
                None,
                block.as_ptr(),
            )
        })?;
        if proc.is_none() {
            return Err(MicError::Unavailable);
        }
        Ok(proc)
    }

    fn use_input_only(&self, device: AudioObjectID, proc: Self::Proc) -> Result<(), MicError> {
        let proc = proc_pointer(proc);
        let outputs = streams(device, kAudioObjectPropertyScopeOutput)?.len();
        if outputs > 0 {
            use_streams(device, proc, kAudioObjectPropertyScopeOutput, OFF, outputs)?;
        }
        use_streams(device, proc, kAudioObjectPropertyScopeInput, ON, 1)
    }

    fn start(&self, device: AudioObjectID, proc: Self::Proc) -> Result<(), MicError> {
        // SAFETY: `proc` was created on `device` and not destroyed.
        ok(unsafe { AudioDeviceStart(device, proc) })
    }

    fn stop(&self, device: AudioObjectID, proc: Self::Proc) -> Result<(), MicError> {
        // SAFETY: `proc` was created on `device` and not destroyed.
        ok(unsafe { AudioDeviceStop(device, proc) })
    }

    fn destroy(&self, device: AudioObjectID, proc: Self::Proc) -> Result<(), MicError> {
        // SAFETY: `proc` was created on `device`; `Source` destroys it at most once.
        ok(unsafe { AudioDeviceDestroyIOProcID(device, proc) })
    }
}

/// Every live, visible device with an input stream, by UID and name. Reading them needs no
/// permission and opens nothing. None when the system's list can't be read; a device that can't
/// be read, as one unplugged meanwhile, is left out.
pub(super) fn input_devices() -> Option<Vec<InputDevice>> {
    let devices = ids(
        system().ok()?,
        kAudioHardwarePropertyDevices,
        kAudioObjectPropertyScopeGlobal,
    )
    .ok()?;
    Some(devices.into_iter().filter_map(input_device).collect())
}

fn system() -> Result<AudioObjectID, MicError> {
    AudioObjectID::try_from(kAudioObjectSystemObject).map_err(|_| MicError::Unavailable)
}

/// Live, not hidden, and with an input stream.
fn connected(device: AudioObjectID) -> Result<bool, MicError> {
    let global = kAudioObjectPropertyScopeGlobal;
    let alive = read::<u32>(device, kAudioDevicePropertyDeviceIsAlive, global)? != 0;
    let hidden = has(device, kAudioDevicePropertyIsHidden, global)
        && read::<u32>(device, kAudioDevicePropertyIsHidden, global)? != 0;
    Ok(alive && !hidden && !streams(device, kAudioObjectPropertyScopeInput)?.is_empty())
}

fn input_device(device: AudioObjectID) -> Option<InputDevice> {
    if !connected(device).ok()? {
        return None;
    }
    Some(InputDevice {
        uid: string(device, kAudioDevicePropertyDeviceUID)?,
        name: string(device, kAudioObjectPropertyName)?,
    })
}

/// A `CFString` property, which Core Audio hands over retained.
fn string(object: AudioObjectID, selector: u32) -> Option<String> {
    let address = address(selector, kAudioObjectPropertyScopeGlobal);
    let expected = u32::try_from(size_of::<*const CFString>()).ok()?;
    let mut size = expected;
    let mut value: *const CFString = ptr::null();
    // SAFETY: the address and size outlive the call, and `value` has room for one pointer.
    ok(unsafe {
        AudioObjectGetPropertyData(
            object,
            NonNull::from(&address),
            0,
            ptr::null(),
            NonNull::from(&mut size),
            NonNull::from(&mut value).cast(),
        )
    })
    .ok()?;
    let value = NonNull::new(value.cast_mut())?;
    // SAFETY: Core Audio returned this string with a +1 retain count, which this takes over.
    let value = unsafe { CFRetained::from_raw(value) };
    (size == expected).then(|| value.to_string())
}

#[cfg(test)]
mod tests {
    use std::ffi::c_void;
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;
    use std::thread;
    use std::time::{Duration, Instant};

    use kumochi_protocol::message::{GestureId, MicrophoneId};

    use super::super::source::Hal as _;
    use super::{CoreAudio, MAX_STREAMS, OFF, ON, Usage, hogged_by_other, stream_count};
    use crate::platform::microphone::{
        CollectionGate, Finalization, MicError, MicOwner, StopReason, StopReceipt,
    };

    #[test]
    fn only_another_process_holding_hog_mode_hogs_the_device() {
        assert!(!hogged_by_other(-1, 700));
        assert!(!hogged_by_other(700, 700));
        assert!(hogged_by_other(701, 700));
        assert!(hogged_by_other(i32::MIN, 700));
    }

    #[test]
    fn stream_lists_are_whole_ids_and_bounded() {
        assert_eq!(stream_count(0), Ok(0));
        assert_eq!(stream_count(8), Ok(2));
        assert_eq!(stream_count(6), Err(MicError::Unavailable));
        assert_eq!(stream_count(256), Ok(MAX_STREAMS));
        assert_eq!(stream_count(260), Err(MicError::Format));
    }

    #[test]
    fn a_usage_covers_its_header_and_one_flag_per_stream() {
        let proc = std::ptr::dangling_mut::<c_void>();
        let (usage, size) = Usage::new(proc, 2, ON).unwrap();
        assert_eq!((usage.proc, usage.streams, size), (proc, 2, 20));
        assert_eq!(&usage.on[..3], &[1, 1, 0]);
        let (off, size) = Usage::new(proc, 0, OFF).unwrap();
        assert_eq!((off.streams, size), (0, 12));
        assert_eq!(Usage::new(proc, MAX_STREAMS + 1, ON), Err(MicError::Format));
    }

    #[test]
    fn a_read_back_must_name_the_proc_and_repeat_every_flag() {
        let proc = std::ptr::dangling_mut::<c_void>();
        let (set, _) = Usage::new(proc, 2, ON).unwrap();
        let mut back = set;
        back.on[2] = 9;
        assert!(set.matches(&back));
        back.on[1] = 0;
        assert!(!set.matches(&back));
        let (fewer, _) = Usage::new(proc, 1, ON).unwrap();
        assert!(!set.matches(&fewer));
        let mut recounted = set;
        recounted.streams = 3;
        assert!(!set.matches(&recounted));
        let (other, _) = Usage::new(std::ptr::null_mut(), 2, ON).unwrap();
        assert!(!set.matches(&other));
    }

    /// Waits up to `limit` for `ready` to return a value.
    fn within<T>(limit: Duration, mut ready: impl FnMut() -> Option<T>) -> T {
        let until = Instant::now() + limit;
        loop {
            if let Some(value) = ready() {
                return value;
            }
            assert!(Instant::now() < until, "native capture must make progress");
            thread::sleep(Duration::from_millis(5));
        }
    }

    /// A plain test binary has no microphone permission, so a full list here shows the listing
    /// needs none.
    #[test]
    #[ignore = "needs a Mac with an input device; run `cargo test -p kumochi-shell-core --lib \
                platform::macos::microphone::core_audio::tests::inputs_list_without_permission_or_a_stream \
                -- --ignored --exact`"]
    fn inputs_list_without_permission_or_a_stream() {
        let inputs = super::input_devices().expect("the device list reads");
        assert!(!inputs.is_empty(), "this Mac lists an input");
        for input in &inputs {
            assert!(!input.uid.is_empty() && !input.name.trim().is_empty());
            let uid = MicrophoneId::new(&input.uid).unwrap();
            let device = CoreAudio.translate(&uid).expect("the lookup reads");
            assert_eq!(
                CoreAudio.connected(device.expect("a listed input")),
                Ok(true)
            );
        }
        let absent = MicrophoneId::new("kumochi-test-no-such-input").unwrap();
        assert_eq!(CoreAudio.translate(&absent), Ok(None));
    }

    /// N1 in the Mac voice design: a one-second hold on the real default input.
    #[test]
    #[ignore = "opens the microphone: needs the owner at the Mac with microphone access granted \
                and Kumo's word; run `cargo test -p kumochi-shell-core --lib \
                platform::macos::microphone::core_audio::tests::native -- --ignored`"]
    fn native_one_second_hold_releases_contiguous_packets() {
        let gate = CollectionGate::default();
        let generation = gate.arm(GestureId(1)).unwrap();
        let mut owner = MicOwner::start_with(
            generation,
            Arc::new(AtomicBool::new(true)),
            |token, session, running, output| {
                super::super::capture(None, token, session, running, output)
            },
        )
        .unwrap();
        let running = owner
            .running
            .recv_blocking()
            .expect("the worker reports Running or ends");
        owner.accept_running(running).unwrap();
        let mut packets = Vec::new();
        let until = Instant::now() + Duration::from_secs(1);
        while Instant::now() < until {
            packets.push(
                owner
                    .pcm
                    .recv_blocking()
                    .expect("a live hold keeps sending"),
            );
        }
        owner.stop(StopReason::Release);
        packets.extend(std::iter::from_fn(|| owner.pcm.recv_blocking().ok()));
        let receipt = within(Duration::from_secs(3), || owner.try_receipt()).unwrap();
        let count = u32::try_from(packets.len()).unwrap();
        assert_eq!(
            receipt,
            StopReceipt {
                gesture: GestureId(1),
                finalization: Finalization::Released { packets: count },
            }
        );
        assert!(count >= 40, "about 50 packets in one second, got {count}");
        let shape: Vec<_> = packets
            .iter()
            .map(|packet| (packet.seq, packet.last))
            .collect();
        let expected: Vec<_> = (0..count).map(|seq| (seq, seq + 1 == count)).collect();
        assert_eq!(shape, expected);
    }
}
