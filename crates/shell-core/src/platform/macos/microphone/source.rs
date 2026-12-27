//! Device ownership for one Mac hold, behind a narrow seam so its failure paths run without a
//! device: open pins the input and registers the IO block, check compares the device with that
//! pin, and stop tears the registration down exactly once.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::thread;
use std::time::{Duration, Instant};

use kumochi_protocol::message::MicrophoneId;
use objc2_core_audio::AudioObjectID;
use objc2_core_audio_types::AudioStreamBasicDescription;

use super::block::{Context, IoBlock};
use super::{read_format, stall_after};
use crate::platform::macos::permission::{Permission, admit};
use crate::platform::microphone::stream::{self, Stream};
use crate::platform::microphone::{Format, Generation, MicError, Mode, POLL};

/// How long teardown waits for an IO cycle in progress to let go of the ring; tests shorten it.
const CLOSE_WAIT: Duration = if cfg!(any(test, feature = "test-support")) {
    Duration::from_millis(60)
} else {
    Duration::from_secs(2)
};

/// One reading of an input device's state.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Device {
    pub(super) alive: bool,
    /// Hog mode held by another process.
    pub(super) hogged: bool,
    pub(super) nominal_rate: f64,
    pub(super) variable_cycle: bool,
    pub(super) cycle_frames: u32,
    /// The device's input-scope streams.
    pub(super) inputs: Vec<Input>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Input {
    pub(super) id: AudioObjectID,
    pub(super) active: bool,
    pub(super) format: AudioStreamBasicDescription,
}

/// The Core Audio calls one hold makes. Every failure is a fixed `MicError` kind.
pub(super) trait Hal {
    type Proc: Copy;
    fn permission(&self) -> Permission;
    /// The system default input; `Unavailable` when there is none.
    fn default_input(&self) -> Result<AudioObjectID, MicError>;
    /// The device with this UID; `None` only when Core Audio says there is none.
    fn translate(&self, uid: &MicrophoneId) -> Result<Option<AudioObjectID>, MicError>;
    /// Live, not hidden, and with an input stream, as the Voice settings' list requires.
    fn connected(&self, device: AudioObjectID) -> Result<bool, MicError>;
    fn read(&self, device: AudioObjectID) -> Result<Device, MicError>;
    fn create(&self, device: AudioObjectID, block: &IoBlock) -> Result<Self::Proc, MicError>;
    /// Turns every output stream off and the one input stream on for `proc`, and reads it back.
    fn use_input_only(&self, device: AudioObjectID, proc: Self::Proc) -> Result<(), MicError>;
    fn start(&self, device: AudioObjectID, proc: Self::Proc) -> Result<(), MicError>;
    fn stop(&self, device: AudioObjectID, proc: Self::Proc) -> Result<(), MicError>;
    fn destroy(&self, device: AudioObjectID, proc: Self::Proc) -> Result<(), MicError>;
}

/// What a hold pins at open and compares on every check: the one input stream, its whole
/// virtual format (whose rate equals the nominal rate) and the IO cycle.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Pin {
    stream: AudioObjectID,
    format: AudioStreamBasicDescription,
    cycle_frames: u32,
}

/// A live, unhogged device with one active input stream in an accepted format and a fixed,
/// short IO cycle. Loss or hog is `Unavailable`; any other shape is `Format`.
fn pin(device: &Device) -> Result<(Pin, Format), MicError> {
    if !device.alive || device.hogged {
        return Err(MicError::Unavailable);
    }
    let [input] = device.inputs.as_slice() else {
        return Err(MicError::Format);
    };
    if !input.active || device.variable_cycle {
        return Err(MicError::Format);
    }
    let format = read_format(&input.format, device.nominal_rate)?;
    stall_after(device.cycle_frames, format.rate)?;
    let pin = Pin {
        stream: input.id,
        format: input.format,
        cycle_frames: device.cycle_frames,
    };
    Ok((pin, format))
}

/// The connected input whose UID is `saved`. A failed read is absence only once Core Audio no
/// longer knows the UID.
fn find<H: Hal>(hal: &H, saved: &MicrophoneId) -> Result<Option<AudioObjectID>, MicError> {
    let Some(device) = hal.translate(saved)? else {
        return Ok(None);
    };
    match hal.connected(device) {
        Ok(connected) => Ok(connected.then_some(device)),
        Err(_) if hal.translate(saved)?.is_none() => Ok(None),
        Err(error) => Err(error),
    }
}

/// Whether the hold may keep opening: neither released nor failed.
pub(super) fn live(token: &Generation, session: &AtomicBool) -> Result<(), MicError> {
    match token.mode(session, Instant::now())? {
        Mode::Release => Err(MicError::Cancelled),
        Mode::Preparing | Mode::Collecting => Ok(()),
    }
}

#[derive(Clone, Copy)]
enum Registration<P> {
    Created(P),
    /// Start was asked for, whether or not it succeeded, so teardown stops before destroying.
    Started(P),
    Destroyed,
    /// A stop or destroy failed: Core Audio may still hold the block, so nothing touches the
    /// registration again and the hold ends `Unconfirmed`.
    Unconfirmed,
}

/// The capture worker's hold on one pinned device and its registered IO block.
pub(super) struct Source<'h, H: Hal> {
    hal: &'h H,
    device: AudioObjectID,
    pin: Pin,
    format: Format,
    context: Arc<Context>,
    _block: IoBlock,
    registration: Registration<H::Proc>,
}

impl<'h, H: Hal> Source<'h, H> {
    /// Opens the `saved` input or the default one, without starting IO. Nothing is touched unless
    /// the permission is granted.
    pub(super) fn open(
        hal: &'h H,
        saved: Option<&MicrophoneId>,
        token: &Generation,
        session: &Arc<AtomicBool>,
    ) -> Result<Self, MicError> {
        live(token, session)?;
        admit(hal.permission(), || {
            stream::open_saved(
                saved,
                |id| find(hal, id),
                || hal.default_input(),
                |device| Self::open_device(hal, device, token, session),
            )
        })
    }

    /// Pins `device` and registers a block for it. The generation is checked between steps, and a
    /// failure after registration tears it down before returning.
    fn open_device(
        hal: &'h H,
        device: AudioObjectID,
        token: &Generation,
        session: &Arc<AtomicBool>,
    ) -> Result<Self, MicError> {
        let (pin, format) = pin(&hal.read(device)?)?;
        live(token, session)?;
        let context = Arc::new(Context::new(
            token.clone(),
            Arc::clone(session),
            format.rate,
            format.channels,
            pin.cycle_frames,
        )?);
        let block = IoBlock::new(Arc::clone(&context));
        let proc = hal.create(device, &block)?;
        let mut source = Self {
            hal,
            device,
            pin,
            format,
            context,
            _block: block,
            registration: Registration::Created(proc),
        };
        match hal
            .use_input_only(device, proc)
            .and_then(|()| live(token, session))
        {
            Ok(()) => Ok(source),
            Err(error) => Err(match source.stop() {
                Err(MicError::Unconfirmed) => MicError::Unconfirmed,
                _ => error,
            }),
        }
    }

    pub(super) fn context(&self) -> &Context {
        &self.context
    }

    pub(super) fn cycle_frames(&self) -> u32 {
        self.pin.cycle_frames
    }

    /// Starts IO once. A failed start still counts as started, so teardown stops it.
    pub(super) fn start(&mut self) -> Result<(), MicError> {
        let Registration::Created(proc) = self.registration else {
            return Err(MicError::Stale);
        };
        self.registration = Registration::Started(proc);
        self.hal.start(self.device, proc)
    }

    /// Closes the ring to the IO block for good, waiting out a cycle in progress; what it
    /// already published stays for one last drain.
    pub(super) fn close(&self) -> Result<(), MicError> {
        let end = Instant::now() + CLOSE_WAIT;
        while !self.context.ring().close() {
            if Instant::now() >= end {
                return Err(MicError::Unconfirmed);
            }
            thread::sleep(POLL);
        }
        Ok(())
    }

    /// Closes the ring, then wipes every slot.
    fn scrub(&self) -> Result<(), MicError> {
        self.close()?;
        if self.context.ring().scrub() {
            Ok(())
        } else {
            Err(MicError::Unconfirmed)
        }
    }
}

impl<H: Hal> Stream for Source<'_, H> {
    fn format(&self) -> Format {
        self.format
    }

    /// Stops a started registration and destroys it, each at most once; a failed stop still
    /// destroys. Either failing, or a cycle that never lets go of the ring, is `Unconfirmed` for
    /// good. Cycles still published are wiped, not delivered, so collection closes the ring and
    /// drains it before stopping.
    fn stop(&mut self) -> Result<(), MicError> {
        let (proc, started) = match self.registration {
            Registration::Created(proc) => (proc, false),
            Registration::Started(proc) => (proc, true),
            Registration::Destroyed => return self.scrub(),
            Registration::Unconfirmed => {
                return self.scrub().and(Err(MicError::Unconfirmed));
            }
        };
        self.registration = Registration::Unconfirmed;
        let stopped = !started || self.hal.stop(self.device, proc).is_ok();
        let destroyed = self.hal.destroy(self.device, proc).is_ok();
        let scrubbed = self.scrub();
        if stopped && destroyed && scrubbed.is_ok() {
            self.registration = Registration::Destroyed;
            return Ok(());
        }
        Err(MicError::Unconfirmed)
    }

    /// The permission still granted, and the device still matching its pin with no IO fault.
    fn check(&self) -> Result<(), MicError> {
        if self.hal.permission() != Permission::Granted {
            return Err(MicError::Permission);
        }
        let (pin, _) = pin(&self.hal.read(self.device)?)?;
        if pin != self.pin {
            return Err(MicError::Format);
        }
        self.context.fault()
    }
}

impl<H: Hal> Drop for Source<'_, H> {
    fn drop(&mut self) {
        if matches!(
            self.registration,
            Registration::Created(_) | Registration::Started(_)
        ) {
            // shortcut: a worker that ends without stopping, unwinding included, is already
            // failing its hold and has no one to tell.
            let _unreported = self.stop();
        }
    }
}

#[cfg(test)]
mod tests;
