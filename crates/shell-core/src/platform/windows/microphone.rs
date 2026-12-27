//! Input-only WASAPI polling worker. No callbacks, loopback, resampling or reopen.

use std::sync::atomic::AtomicBool;
use std::time::Instant;

use async_channel::Sender;
use kumochi_protocol::message::{MAX_MIC_SAMPLES, MicPcm, MicrophoneId};
use windows::Win32::Foundation::{E_INVALIDARG, ERROR_NOT_FOUND};
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY, AUDCLNT_BUFFERFLAGS_SILENT,
    AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR, AUDCLNT_E_DEVICE_INVALIDATED, AUDCLNT_SHAREMODE_SHARED,
    DEVICE_STATE_ACTIVE, IAudioCaptureClient, IAudioClient, IMMDevice, IMMDeviceEnumerator,
    MMDeviceEnumerator, WAVEFORMATEX, WAVEFORMATEXTENSIBLE, eCapture, eCommunications,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize,
};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::core::{GUID, HRESULT, HSTRING, Interface};
use zeroize::{Zeroize, Zeroizing};

use crate::platform::microphone::stream::{self, Packet, Polled, Stream};
use crate::platform::microphone::{
    CAPTURE_BUFFER, Finalization, Format, Generation, MicError, Mode, PacketBoundary, PacketStatus,
    Packetizer, Running, Sample,
};

pub(super) struct Apartment;
impl Apartment {
    pub(super) fn new() -> Result<Self, MicError> {
        // SAFETY: this dedicated worker owns its COM apartment until all interfaces drop.
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
            .ok()
            .map_err(|_| MicError::Unavailable)?;
        Ok(Self)
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: balances this thread's successful CoInitializeEx, after interface teardown.
        unsafe { CoUninitialize() };
    }
}

pub(super) struct Mix(pub(super) *mut WAVEFORMATEX);
impl Drop for Mix {
    fn drop(&mut self) {
        // SAFETY: GetMixFormat allocated this pointer with the COM allocator.
        unsafe { CoTaskMemFree(Some(self.0.cast())) };
    }
}

struct Source {
    device: IMMDevice,
    client: IAudioClient,
    input: IAudioCaptureClient,
    format: Format,
    started: bool,
}

impl Source {
    /// Opens the `saved` endpoint, or the default communications one.
    fn open(
        saved: Option<&MicrophoneId>,
        token: &Generation,
        session: &AtomicBool,
    ) -> Result<Self, MicError> {
        live(token, session)?;
        // SAFETY: COM is initialized on this thread; the documented class implements this interface.
        let devices: IMMDeviceEnumerator =
            unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
                .map_err(|_| MicError::Unavailable)?;
        live(token, session)?;
        stream::open_saved(
            saved,
            |id| find(&devices, id),
            || {
                // SAFETY: the enumerator is live, and eCapture chooses input only.
                unsafe { devices.GetDefaultAudioEndpoint(eCapture, eCommunications) }
                    .map_err(|_| MicError::Unavailable)
            },
            |device| Self::open_device(device, token, session),
        )
    }

    /// `device` is retained for the entire generation; a failure releases all of it.
    fn open_device(
        device: IMMDevice,
        token: &Generation,
        session: &AtomicBool,
    ) -> Result<Self, MicError> {
        live(token, session)?;
        // SAFETY: this endpoint supplies IAudioClient; no activation parameters are needed.
        let client: IAudioClient =
            unsafe { device.Activate(CLSCTX_ALL, None) }.map_err(|_| MicError::Unavailable)?;
        live(token, session)?;
        // SAFETY: client is live; Mix frees the returned allocation on every subsequent path.
        let mix = Mix(unsafe { client.GetMixFormat() }.map_err(|_| MicError::Format)?);
        let format = read_format(&mix)?;
        live(token, session)?;
        let buffer =
            i64::try_from(CAPTURE_BUFFER.as_nanos() / 100).map_err(|_| MicError::Format)?;
        // SAFETY: the mix format is live and validated. Flags exclude loopback and rate conversion.
        unsafe { client.Initialize(AUDCLNT_SHAREMODE_SHARED, 0, buffer, 0, mix.0, None) }
            .map_err(|_| MicError::Unavailable)?;
        live(token, session)?;
        // SAFETY: the initialized input client supplies this capture service.
        let input = unsafe { client.GetService() }.map_err(|_| MicError::Unavailable)?;
        Ok(Self {
            device,
            client,
            input,
            format,
            started: false,
        })
    }
}

/// The active endpoint `saved` names, as the Voice settings list them. An ID Windows doesn't know,
/// or can't read as one, names none.
fn find(
    devices: &IMMDeviceEnumerator,
    saved: &MicrophoneId,
) -> Result<Option<IMMDevice>, MicError> {
    // SAFETY: the enumerator is live and the string outlives the call.
    let device = match unsafe { devices.GetDevice(&HSTRING::from(saved.as_str())) } {
        Ok(device) => device,
        Err(error) if [ERROR_NOT_FOUND.to_hresult(), E_INVALIDARG].contains(&error.code()) => {
            return Ok(None);
        }
        Err(_) => return Err(MicError::Unavailable),
    };
    // SAFETY: the endpoint is live.
    let state = unsafe { device.GetState() }.map_err(|_| MicError::Unavailable)?;
    Ok((state == DEVICE_STATE_ACTIVE).then_some(device))
}

impl Stream for Source {
    fn format(&self) -> Format {
        self.format
    }

    fn check(&self) -> Result<(), MicError> {
        // SAFETY: the pinned endpoint remains owned on this COM thread.
        if unsafe { self.device.GetState() }.map_err(|_| MicError::Unavailable)?
            != DEVICE_STATE_ACTIVE
        {
            return Err(MicError::Unavailable);
        }
        // SAFETY: this off-pump query owns its COM allocation until Mix drops.
        let mix = Mix(unsafe { self.client.GetMixFormat() }.map_err(|_| MicError::Format)?);
        if read_format(&mix)? != self.format {
            return Err(MicError::Format);
        }
        Ok(())
    }

    fn stop(&mut self) -> Result<(), MicError> {
        if self.started {
            self.started = false;
            // SAFETY: only this worker starts/stops this client, and no native buffer is borrowed.
            unsafe { self.client.Stop() }.map_err(|error| teardown_error(error.code()))?;
        }
        Ok(())
    }
}

impl Polled for Source {
    type Packet<'a> = WasapiPacket<'a>;

    fn next(&mut self) -> Result<Option<WasapiPacket<'_>>, MicError> {
        // SAFETY: no buffer is currently held; this is a nonblocking capture-size query.
        if unsafe { self.input.GetNextPacketSize() }.map_err(|_| MicError::Unavailable)? == 0 {
            return Ok(None);
        }
        WasapiPacket::acquire(&mut self.input, self.format).map(Some)
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        if self.stop().is_err() {
            // The explicit stop path returns Unconfirmed; unwinding never creates a receipt.
        }
    }
}

/// A device gone mid-hold ended its stream, and dropping the client releases it; any other
/// teardown failure leaves the stream's state unknown.
pub(in crate::platform) fn teardown_error(code: HRESULT) -> MicError {
    if code == AUDCLNT_E_DEVICE_INVALIDATED {
        MicError::Unavailable
    } else {
        MicError::Unconfirmed
    }
}

pub(super) fn read_format(mix: &Mix) -> Result<Format, MicError> {
    read_mix(mix)?.0.check()
}

pub(super) fn read_mix(mix: &Mix) -> Result<(Format, u32), MicError> {
    if mix.0.is_null() {
        return Err(MicError::Format);
    }
    // SAFETY: GetMixFormat returns at least WAVEFORMATEX; read_unaligned handles packed layout.
    let wave = unsafe { mix.0.read_unaligned() };
    let (tag, valid, mask) = if wave.wFormatTag == 0xfffe {
        if usize::from(wave.cbSize) < size_of::<WAVEFORMATEXTENSIBLE>() - size_of::<WAVEFORMATEX>()
        {
            return Err(MicError::Format);
        }
        // SAFETY: cbSize establishes that this allocation contains WAVEFORMATEXTENSIBLE.
        let ext = unsafe { mix.0.cast::<WAVEFORMATEXTENSIBLE>().read_unaligned() };
        // SAFETY: for PCM/float extensible formats this union field is the valid-bit count.
        let valid = unsafe { ext.Samples.wValidBitsPerSample };
        let subtype = ext.SubFormat;
        let tag = if subtype == GUID::from_u128(0x00000001_0000_0010_8000_00aa00389b71) {
            1
        } else if subtype == GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71) {
            3
        } else {
            return Err(MicError::Format);
        };
        (tag, valid, ext.dwChannelMask)
    } else {
        (wave.wFormatTag, wave.wBitsPerSample, 0)
    };
    if valid != wave.wBitsPerSample {
        return Err(MicError::Format);
    }
    let sample = match (tag, wave.wBitsPerSample) {
        (1, 8) => Sample::U8,
        (1, 16) => Sample::I16,
        (1, 24) => Sample::I24,
        (1, 32) => Sample::I32,
        (3, 32) => Sample::F32,
        _ => return Err(MicError::Format),
    };
    let format = Format {
        rate: wave.nSamplesPerSec,
        channels: wave.nChannels,
        sample,
    };
    let align = format.bytes() * usize::from(format.channels);
    if usize::from(wave.nBlockAlign) != align
        || u64::from(wave.nAvgBytesPerSec)
            != u64::from(format.rate) * u64::try_from(align).map_err(|_| MicError::Format)?
    {
        return Err(MicError::Format);
    }
    Ok((format, mask))
}

fn live(token: &Generation, session: &AtomicBool) -> Result<(), MicError> {
    match token.mode(session, Instant::now())? {
        Mode::Release => Err(MicError::Cancelled),
        Mode::Preparing | Mode::Collecting => Ok(()),
    }
}

pub(in crate::platform) fn collection_start() -> Result<u64, MicError> {
    let (ticks, frequency) = performance_clock()?;
    capture_cutoff_100ns(ticks, frequency)
}

/// Key-up on the same clock, rounded back so nothing captured after it is admitted.
pub(in crate::platform) fn collection_end() -> Result<u64, MicError> {
    let (ticks, frequency) = performance_clock()?;
    key_up_100ns(ticks, frequency)
}

fn performance_clock() -> Result<(i64, i64), MicError> {
    let mut frequency = 0;
    // SAFETY: the output is writable and stays alive through the call.
    unsafe { QueryPerformanceFrequency(&raw mut frequency) }.map_err(|_| MicError::Timestamp)?;
    let mut ticks = 0;
    // SAFETY: the output is writable and stays alive through the call.
    unsafe { QueryPerformanceCounter(&raw mut ticks) }.map_err(|_| MicError::Timestamp)?;
    Ok((ticks, frequency))
}

fn key_up_100ns(ticks: i64, frequency: i64) -> Result<u64, MicError> {
    let ticks = u128::try_from(ticks).map_err(|_| MicError::Timestamp)?;
    let frequency = u128::try_from(frequency).map_err(|_| MicError::Timestamp)?;
    (ticks * 10_000_000)
        .checked_div(frequency)
        .and_then(|at| u64::try_from(at).ok())
        .ok_or(MicError::Timestamp)
}

fn capture_cutoff_100ns(ticks: i64, frequency: i64) -> Result<u64, MicError> {
    let frequency = u64::try_from(frequency).map_err(|_| MicError::Timestamp)?;
    let ticks = u64::try_from(ticks).map_err(|_| MicError::Timestamp)?;
    if frequency == 0 || ticks == 0 {
        return Err(MicError::Timestamp);
    }
    // A cross-thread reading one tick ahead is ambiguous even if WASAPI rounds it up.
    let last_ambiguous = ((u128::from(ticks) + 1) * 10_000_000).div_ceil(u128::from(frequency));
    u64::try_from(last_ambiguous + 1).map_err(|_| MicError::Timestamp)
}

pub(crate) fn capture(
    saved: Option<&MicrophoneId>,
    token: &Generation,
    session: &AtomicBool,
    running: &Sender<Running>,
    output: &Sender<MicPcm>,
) -> Result<Finalization, MicError> {
    let mut boundary = PacketBoundary::default();
    let result = capture_with(saved, token, session, running, output, &mut boundary);
    boundary.log();
    result
}

fn capture_with(
    saved: Option<&MicrophoneId>,
    token: &Generation,
    session: &AtomicBool,
    running: &Sender<Running>,
    output: &Sender<MicPcm>,
    boundary: &mut PacketBoundary,
) -> Result<Finalization, MicError> {
    let _apartment = match Apartment::new() {
        Ok(apartment) => apartment,
        Err(error) => return Ok(Finalization::Discarded(error)),
    };
    stream::run(
        token,
        session,
        output,
        boundary,
        Source::open(saved, token, session),
        |source, packets, boundary| {
            collect(source, token, session, running, output, packets, boundary)
        },
    )
}

fn collect(
    source: &mut Source,
    token: &Generation,
    session: &AtomicBool,
    running: &Sender<Running>,
    output: &Sender<MicPcm>,
    packets: &mut Packetizer,
    boundary: &mut PacketBoundary,
) -> Result<(), MicError> {
    live(token, session)?;
    source.check()?;
    let mut raw = Zeroizing::new(vec![0_u8; MAX_MIC_SAMPLES * source.format.frame_bytes()]);
    live(token, session)?;
    boundary.started(Instant::now());
    source.started = true;
    // SAFETY: this initialized capture client has one worker, no borrowed buffer and no callbacks.
    unsafe { source.client.Start() }.map_err(|_| MicError::Unavailable)?;
    live(token, session)?;
    token.running()?;
    running
        .try_send(Running {
            gesture: token.gesture(),
            rate: source.format.rate,
        })
        .map_err(|_| MicError::Unavailable)?;
    let result = stream::poll(source, token, session, output, packets, &mut raw, boundary);
    if result.is_err() {
        token.cancel();
    }
    raw.zeroize();
    result
}

struct WasapiPacket<'a> {
    input: &'a mut IAudioCaptureClient,
    data: *mut u8,
    format: Format,
    status: PacketStatus,
    silent: bool,
}

impl<'a> WasapiPacket<'a> {
    fn acquire(input: &'a mut IAudioCaptureClient, format: Format) -> Result<Self, MicError> {
        let mut data = std::ptr::null_mut();
        let mut frames = 0;
        let mut flags = 0;
        let mut position = 0;
        let mut captured_qpc_100ns = 0;
        let vtable = input.vtable();
        let interface = input.as_raw();
        // SAFETY: outputs outlive the call; raw HRESULT avoids allocating COM errors while borrowing audio.
        let acquired = unsafe {
            (vtable.GetBuffer)(
                interface,
                &raw mut data,
                &raw mut frames,
                &raw mut flags,
                &raw mut position,
                &raw mut captured_qpc_100ns,
            )
        };
        if acquired.is_err() {
            return Err(MicError::Unavailable);
        }
        Ok(Self {
            input,
            data,
            format,
            status: PacketStatus {
                frames,
                position,
                captured_at: captured_qpc_100ns,
                discontinuity: flags & AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0.cast_unsigned()
                    != 0,
                timestamp_error: flags & AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0.cast_unsigned() != 0,
            },
            silent: flags & AUDCLNT_BUFFERFLAGS_SILENT.0.cast_unsigned() != 0,
        })
    }
}

impl Packet for WasapiPacket<'_> {
    fn status(&self) -> PacketStatus {
        self.status
    }

    fn samples(&self) -> Result<Option<&[u8]>, MicError> {
        if self.silent {
            return Ok(None);
        }
        let frames = usize::try_from(self.status.frames).map_err(|_| MicError::Overflow)?;
        if frames > MAX_MIC_SAMPLES || self.data.is_null() {
            return Err(MicError::Overflow);
        }
        // SAFETY: WASAPI owns frames * block_align readable bytes until this packet is released.
        let data =
            unsafe { std::slice::from_raw_parts(self.data, frames * self.format.frame_bytes()) };
        Ok(Some(data))
    }

    fn release(self) -> Result<(), MicError> {
        let vtable = self.input.vtable();
        let interface = self.input.as_raw();
        // SAFETY: balances the one successful GetBuffer; no borrowed slice survives this call.
        let released = unsafe { (vtable.ReleaseBuffer)(interface, self.status.frames) };
        if released.is_err() {
            return Err(teardown_error(released));
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "microphone_format_tests.rs"]
mod format_tests;
