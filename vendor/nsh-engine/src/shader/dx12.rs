// Modified for Kumochi: Windows shader recovery and frames on visuals (docs/development/shell-nsh.md).
//! Open a new device on the removed device's adapter, once the removed one is released.

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU8, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

use windows::{
    Win32::{
        Foundation::LUID,
        Graphics::Direct3D12::ID3D12Device,
        System::{
            LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
            SystemInformation::GetSystemDirectoryW,
        },
    },
    core::{Owned, PCWSTR, s},
};

use super::{PixelFormat, Renderer};

pub(super) struct Device {
    pub(super) raw: ID3D12Device,
    pub(super) lost: Arc<AtomicBool>,
}

struct Admission {
    paired: bool,
    state: AtomicU8,
}

impl Admission {
    const FRESH: u8 = 0;
    const REMOVED: u8 = 1;
    const CLOSED: u8 = 2;

    const fn new(paired: bool) -> Self {
        Self {
            paired,
            state: AtomicU8::new(Self::FRESH),
        }
    }

    fn initial(&self) -> bool {
        self.state.load(Ordering::Acquire) == Self::FRESH
    }

    fn observe(&self, flag: &AtomicBool, removed: bool) {
        if self.paired {
            self.state.fetch_max(
                if removed { Self::REMOVED } else { Self::CLOSED },
                Ordering::AcqRel,
            );
            flag.store(true, Ordering::Release);
        }
    }

    fn replace(&self, removed: bool) -> bool {
        self.paired && removed && self.state.swap(Self::CLOSED, Ordering::AcqRel) != Self::CLOSED
    }
}

static ADMISSION: Admission = Admission::new(cfg!(feature = "dx12-shader-recovery"));

/// Acquiring a visual's frame never waits on its swap chain: a view that
/// presents to a visual polls the latency waitable itself and skips a frame
/// while the last one is on its way, so the UI thread never blocks.
pub(super) fn no_present_wait(desc: &mut wgpu::InstanceDescriptor) {
    desc.backend_options.dx12.latency_waitable_object =
        wgpu::Dx12UseFrameLatencyWaitableObject::DontWait;
}

pub(super) fn initial_allowed() -> bool {
    ADMISSION.initial()
}

pub(super) fn watch(device: &wgpu::Device) -> Option<Device> {
    if !ADMISSION.paired {
        return None;
    }
    let raw = crate::shader_surfaces::raw_device(device)?;
    let lost = Arc::new(AtomicBool::new(false));
    let flag = lost.clone();
    let owner = raw.clone();
    device.set_device_lost_callback(move |_, _| {
        // SAFETY: the callback owns this COM reference; it only reads the removal reason.
        ADMISSION.observe(&flag, unsafe { owner.GetDeviceRemovedReason() }.is_err());
    });
    Some(Device { raw, lost })
}

impl Renderer {
    /// A Windows surface accepting its first asynchronous open must not install a DX12
    /// result queued before another surface consumed the process's recovery admission.
    pub fn initial_shader_allowed(&self) -> bool {
        self.dx12.is_none() || initial_allowed()
    }

    /// Whether a new Windows shader surface can still use the normal device factory.
    pub fn can_open_initial() -> bool {
        initial_allowed()
    }

    /// Whether the device was lost, on whichever backend it opened.
    pub fn lost(&self) -> bool {
        self.dx12_lost() || self.lost.load(Ordering::Acquire)
    }

    /// Core loss can precede (or occur without) native removal, notably after a failed signal.
    pub fn dx12_lost(&self) -> bool {
        let Some(dx12) = &self.dx12 else { return false };
        if dx12.lost.load(Ordering::Acquire) {
            return true;
        }
        if self.dx12_removed() {
            ADMISSION.observe(&dx12.lost, true);
            return true;
        }
        false
    }

    /// Whether this is a removed Direct3D 12 device. Other backends keep their normal lifecycle.
    pub fn dx12_removed(&self) -> bool {
        self.dx12.as_ref().is_some_and(|d| {
            // SAFETY: a status query on our retained interface.
            unsafe { d.raw.GetDeviceRemovedReason() }.is_err()
        })
    }

    /// A proved device on this one's adapter, apart from it (as [`Renderer::replace_dx12`]
    /// opens), for a test to remove without removing the process's own device.
    #[cfg(feature = "test-support")]
    #[doc(hidden)]
    pub fn independent_for_test(&self) -> Option<Renderer> {
        // SAFETY: a read-only query on our retained device.
        independent(
            unsafe { self.dx12.as_ref()?.raw.GetAdapterLuid() },
            self.format,
            || {},
        )
    }

    /// A device on Vulkan, which no Direct3D 12 watcher follows, for a test to lose.
    #[cfg(feature = "test-support")]
    #[doc(hidden)]
    pub fn vulkan_for_test(format: PixelFormat) -> Option<Renderer> {
        let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
        desc.backends = wgpu::Backends::VULKAN;
        desc.flags = wgpu::InstanceFlags::empty();
        let instance = wgpu::Instance::new(desc);
        let adapter = pollster::block_on(instance.request_adapter(&Default::default())).ok()?;
        let (device, queue) = Self::request_device(&adapter).ok()?;
        Some(Self::from_device(
            format, device, queue, None, instance, adapter,
        ))
    }

    /// Loses this device as wgpu does, whichever backend it is on.
    #[cfg(feature = "test-support")]
    #[doc(hidden)]
    pub fn destroy_for_test(&self) {
        self.device.destroy();
    }

    /// Removes this DX12 device once its queue is at rest, as a driver reset would: only for
    /// a test in a process of its own.
    #[cfg(feature = "test-support")]
    #[doc(hidden)]
    pub fn remove_dx12_for_test(&self) -> bool {
        use windows::{Win32::Graphics::Direct3D12::ID3D12Device5, core::Interface};
        let Some(dx12) = &self.dx12 else { return false };
        let at_rest = self.device.poll(wgpu::PollType::wait_indefinitely());
        let Ok(raw) = dx12.raw.cast::<ID3D12Device5>() else {
            return false;
        };
        if at_rest.is_err() {
            return false;
        }
        // SAFETY: removes our retained device with nothing in flight on its queue.
        unsafe { raw.RemoveDevice() };
        true
    }

    /// Opens and proves an independent replacement on the same adapter, off the calling thread,
    /// once this removed device is released there: Direct3D 12 opened no new device on an adapter
    /// while the process's own removed device on it lived, so the caller hands over its last
    /// reference. The shared textures a frame was submitted to keep it as well, so they go
    /// there too (`release_retired`).
    /// `false` means no attempt was admitted and `done` was dropped. A refused attempt
    /// (`done(None)`) or loss of its replacement is terminal: all surfaces share one attempt.
    pub fn replace_dx12(self, done: impl FnOnce(Option<Renderer>) + Send + 'static) -> bool {
        let Some(old) = self.dx12.as_ref() else {
            return false;
        };
        if !ADMISSION.replace(self.dx12_removed()) {
            return false;
        }
        // SAFETY: a read-only query on our retained device, even after removal.
        let luid = unsafe { old.raw.GetAdapterLuid() };
        let format = self.format;
        Self::open_on_worker(
            move || {
                // A retained set's slots can hold the last wgpu context that keeps d3d12.dll
                // loaded, and its raw fence's release calls into it: the instance keeps it
                // loaded through every drain.
                let instance = self.instance.clone();
                // wgpu waits for the queue as it drops, at once on a removed device.
                drop(self);
                // Drained on every poll, so a set another surface retires late can't keep the
                // adapter from offering a device, and once more for a refused lookup or a set
                // retired during the last poll.
                let replacement = independent(luid, format, crate::shader_surfaces::release_retired);
                crate::shader_surfaces::release_retired();
                drop(instance);
                replacement
            },
            done,
        );
        true
    }
}

#[cfg(test)]
mod tests {
    use super::{Admission, AtomicBool, Ordering};

    #[test]
    fn simultaneous_losses_share_one_attempt_and_close_fresh_and_pending_opens() {
        let budget = Admission::new(true);
        assert!(budget.initial(), "a first device may start opening");
        let winners = std::thread::scope(|s| {
            let tasks: Vec<_> = (0..4).map(|_| s.spawn(|| budget.replace(true))).collect();
            tasks
                .into_iter()
                .filter_map(|t| t.join().unwrap().then_some(()))
                .count()
        });
        assert_eq!(winners, 1);
        assert!(
            !budget.initial(),
            "a pending initial result may not install"
        );
        assert!(
            !budget.replace(true),
            "neither an old surface nor its replacement may retry"
        );
    }

    #[test]
    fn core_only_loss_closes_a_paired_owner_even_if_native_removal_follows() {
        let budget = Admission::new(true);
        let generation = AtomicBool::new(false);
        budget.observe(&generation, false);
        assert!(generation.load(Ordering::Acquire));
        assert!(!budget.initial());
        assert!(!budget.replace(false));
        budget.observe(&generation, true);
        assert!(!budget.replace(true));
    }

    #[test]
    fn stock_has_no_recovery_and_keeps_its_existing_factory() {
        let stock = Admission::new(false);
        let generation = AtomicBool::new(false);
        stock.observe(&generation, true);
        assert!(!generation.load(Ordering::Acquire));
        assert!(stock.initial());
        assert!(!stock.replace(true));
    }
}

/// How long a removed device's last references may take to go once its renderer dropped: its
/// adapter offers no new device until then. Who holds them is not shown yet; the engine's
/// pipeline thread and DirectComposition's hold on a hosted swap chain are the candidates.
const RELEASED_WITHIN: Duration = Duration::from_secs(2);

/// Whether `done` holds within [`RELEASED_WITHIN`].
fn waited(mut done: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + RELEASED_WITHIN;
    while !done() {
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    true
}

/// `each_poll` runs before each look for the adapter.
pub(super) fn independent(
    luid: LUID,
    format: PixelFormat,
    mut each_poll: impl FnMut(),
) -> Option<Renderer> {
    let Some(sdk) = system_sdk() else {
        log::warn!("shaders: no system Direct3D 12 runtime for a replacement");
        return None;
    };
    let mut found = None;
    if !waited(|| {
        each_poll();
        found = offered(luid, &sdk);
        found.is_some()
    }) {
        log::warn!("shaders: the lost device's adapter offered no new device");
        return None;
    }
    let (instance, adapter) = found?;
    let Ok((device, queue)) = Renderer::request_device(&adapter) else {
        log::warn!("shaders: the adapter refused a replacement device");
        return None;
    };
    let renderer = Renderer::from_device(format, device, queue, None, instance, adapter);
    let new = &renderer.dx12.as_ref()?.raw;
    // SAFETY: a read-only identity query on the new device.
    if unsafe { new.GetAdapterLuid() } != luid
        || renderer.dx12_lost()
        || !executed(&renderer)
        || renderer.dx12_lost()
    {
        log::warn!("shaders: the replacement device failed its proof");
        return None;
    }
    Some(renderer)
}

/// Tests refuse the system runtime lookup with this, and count the looks for the adapter.
#[cfg(test)]
pub(super) static SDK_REFUSED: AtomicBool = AtomicBool::new(false);
#[cfg(test)]
pub(super) static OFFERS: AtomicU8 = AtomicU8::new(0);

/// A fresh instance and its adapter with `luid`, once that adapter offers a device: none does
/// while the process's own removed device on it still lives.
fn offered(luid: LUID, sdk: &wgpu::wgt::Dx12AgilitySDK) -> Option<(wgpu::Instance, wgpu::Adapter)> {
    #[cfg(test)]
    OFFERS.fetch_add(1, Ordering::Relaxed);
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::DX12;
    desc.flags = wgpu::InstanceFlags::empty();
    desc.backend_options.dx12.agility_sdk = Some(sdk.clone());
    no_present_wait(&mut desc);
    let instance = wgpu::Instance::new(desc);
    let adapters = pollster::block_on(instance.enumerate_adapters(wgpu::Backends::DX12));
    let adapter = adapters
        .into_iter()
        .find(|a| adapter_luid(a) == Some(luid))?;
    Some((instance, adapter))
}

fn adapter_luid(adapter: &wgpu::Adapter) -> Option<LUID> {
    // SAFETY: the borrowed HAL adapter is only queried while its guard lives.
    let hal = unsafe { adapter.as_hal::<wgpu::hal::api::Dx12>() }?;
    // SAFETY: reads the descriptor of the live adapter.
    Some(unsafe { hal.raw_adapter().GetDesc1() }.ok()?.AdapterLuid)
}

fn system_sdk() -> Option<wgpu::wgt::Dx12AgilitySDK> {
    #[cfg(test)]
    if SDK_REFUSED.load(Ordering::Relaxed) {
        return None;
    }
    let mut path = [0u16; 260];
    // SAFETY: the API has the size of the supplied writable buffer.
    let len = unsafe { GetSystemDirectoryW(Some(&mut path)) } as usize;
    if len == 0 || len >= path.len() {
        return None;
    }
    let folder = String::from_utf16(&path[..len]).ok()?;
    // wgpu passes this folder to the factory as a narrow path. Never probe a lossy spelling.
    if !folder.is_ascii() {
        return None;
    }
    let file: Vec<_> = path[..len]
        .iter()
        .copied()
        .chain(r"\D3D12Core.dll".encode_utf16())
        .chain([0])
        .collect();
    // SAFETY: absolute system path, NUL-terminated; dependencies searched in System32 only.
    let module =
        unsafe { LoadLibraryExW(PCWSTR(file.as_ptr()), None, LOAD_LIBRARY_SEARCH_SYSTEM32) }
            .ok()?;
    // SAFETY: the successful load transferred one module reference.
    let module = unsafe { Owned::new(module) };
    // SAFETY: the system runtime exports this u32, and the module stays loaded for the read.
    let version = unsafe { GetProcAddress(*module, s!("D3D12SDKVersion")) }?;
    let sdk_version = unsafe { (version as *const u32).read() };
    Some(wgpu::wgt::Dx12AgilitySDK {
        sdk_path: folder,
        sdk_version,
        on_load_failure: wgpu::wgt::Dx12AgilitySDKLoadFailure::Error,
    })
}

pub(super) fn executed(renderer: &Renderer) -> bool {
    const PATTERN: &[u8; 8] = b"DX12copy";
    let device = &renderer.device;
    let src = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: PATTERN.len() as u64,
        mapped_at_creation: false,
        usage: wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
    });
    let dst = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: PATTERN.len() as u64,
        mapped_at_creation: false,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
    });
    let mut commands = device.create_command_encoder(&Default::default());
    renderer.queue.write_buffer(&src, 0, PATTERN);
    commands.copy_buffer_to_buffer(&src, 0, &dst, 0, PATTERN.len() as u64);
    let index = renderer.queue.submit([commands.finish()]);
    let (tx, rx) = mpsc::channel();
    dst.slice(..).map_async(wgpu::MapMode::Read, move |r| {
        let _ = tx.send(r);
    });
    if device
        .poll(wgpu::PollType::Wait {
            submission_index: Some(index),
            timeout: Some(Duration::from_secs(2)),
        })
        .is_err()
        || !matches!(rx.try_recv(), Ok(Ok(())))
        || renderer.dx12_lost()
    {
        return false;
    }
    let copied = dst
        .slice(..)
        .get_mapped_range()
        .is_ok_and(|b| &*b == PATTERN);
    dst.unmap();
    copied
}
