// Modified for Kumochi: Windows shader recovery, reused uploads and frames on visuals (docs/development/shell-nsh.md).
//! Where a view's GPU frames go and how the backend gets them: rendered into
//! a texture and read back into a [`Frame`] the backend draws, or, on Apple
//! platforms and Windows, rendered into surfaces the backend shows as they
//! are (`shader_surfaces`). A view keeps one [`FrameTarget`]; whoever renders
//! its frames asks it where the next one goes ([`FrameTarget::surface_format`],
//! [`FrameTarget::destination`]), encodes into [`FrameTarget::view`] and hands
//! the work back ([`FrameTarget::submit`]). Nothing here waits for the GPU:
//! with every destination busy the frame is skipped, and a frame is collected
//! by a later call once it is done ([`FrameTarget::collect`]).

use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU8, Ordering},
};

#[cfg(windows)]
use crate::shader_frame::SharedTexture;
use crate::shader_frame::{Frame, PixelFormat};

/// A view's staging memory for the bytes its frames copy into its buffers
/// (a shader's built-ins and uniforms): buffers filled on the thread that
/// encodes a frame and copied from by the frame's own commands, so each
/// frame keeps the bytes it was encoded with, and mapped again once the GPU
/// ran it. A frame takes a free one, so frames make and free no buffers;
/// there are about as many as frames on their way, which
/// [`FrameTarget::destination`] bounds.
#[derive(Default)]
pub(crate) struct Uploads {
    /// The size of each buffer.
    size: u64,
    buffers: Vec<Upload>,
    /// The next upload's bytes, before they are copied into its buffer.
    bytes: Vec<u8>,
}

/// One of [`Uploads`]' buffers.
struct Upload {
    buffer: wgpu::Buffer,
    /// Mapped and not taken: free to fill.
    mapped: Arc<AtomicBool>,
}

impl Uploads {
    /// A buffer of `size` bytes filled by `fill`, ready to copy from and
    /// mapped again once `encoder`'s commands ran: a free one, else a new
    /// one (all new for another size). `None` when a new one can't be made.
    pub(crate) fn fill(
        &mut self,
        device: &wgpu::Device,
        encoder: &wgpu::CommandEncoder,
        size: u64,
        fill: impl FnOnce(&mut [u8]),
    ) -> Option<&wgpu::Buffer> {
        if self.size != size {
            self.buffers.clear();
            self.size = size;
        }
        let i = match self
            .buffers
            .iter()
            .position(|u| u.mapped.swap(false, Ordering::AcqRel))
        {
            Some(i) => i,
            None => {
                self.buffers.push(Upload::new(device, size)?);
                self.buffers.len() - 1
            }
        };
        let upload = &self.buffers[i];
        self.bytes.resize(size as usize, 0);
        fill(&mut self.bytes);
        upload
            .buffer
            .slice(..)
            .get_mapped_range_mut()
            .copy_from_slice(&self.bytes);
        upload.buffer.unmap();
        encoder.map_buffer_on_submit(&upload.buffer, wgpu::MapMode::Write, .., upload.on_mapped());
        Some(&upload.buffer)
    }

    /// How many buffers it holds.
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.buffers.len()
    }
}

impl Upload {
    /// A mapped buffer of `size` bytes, or `None` when it can't be made.
    /// Mapped once made, not at creation: wgpu reports a failed creation's
    /// map as an error, where reading a buffer mapped at creation panics.
    fn new(device: &wgpu::Device, size: u64) -> Option<Self> {
        let upload = Upload {
            buffer: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("nsh shader upload"),
                size,
                usage: wgpu::BufferUsages::MAP_WRITE | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            }),
            mapped: Arc::new(AtomicBool::new(false)),
        };
        upload
            .buffer
            .slice(..)
            .map_async(wgpu::MapMode::Write, upload.on_mapped());
        let _ = device.poll(wgpu::PollType::Poll);
        upload
            .mapped
            .swap(false, Ordering::AcqRel)
            .then_some(upload)
    }

    /// Marks it free once a map of it succeeds.
    fn on_mapped(&self) -> impl FnOnce(Result<(), wgpu::BufferAsyncError>) + Send + 'static {
        let mapped = self.mapped.clone();
        move |result| {
            if result.is_ok() {
                mapped.store(true, Ordering::Release);
            }
        }
    }
}

/// A draw or texture transfer, to finish and submit in order.
pub(crate) struct Submission {
    encoder: wgpu::CommandEncoder,
    completion: Completion,
}

enum Completion {
    #[cfg(any(target_vendor = "apple", windows))]
    Transfer,
    Readback(wgpu::Buffer, Arc<AtomicU8>),
    #[cfg(target_vendor = "apple")]
    Surface(crate::shader_surfaces::Submitted),
}

impl Submission {
    #[cfg(any(target_vendor = "apple", windows))]
    pub(crate) fn transfer(encoder: wgpu::CommandEncoder) -> Self {
        Self {
            encoder,
            completion: Completion::Transfer,
        }
    }

    /// Finishes and submits its commands.
    pub(crate) fn run(self, queue: &wgpu::Queue) {
        queue.submit([self.encoder.finish()]);
        match self.completion {
            #[cfg(any(target_vendor = "apple", windows))]
            Completion::Transfer => {}
            Completion::Readback(buffer, flag) => {
                buffer
                    .slice(..)
                    .map_async(wgpu::MapMode::Read, move |result| {
                        let state = if result.is_ok() {
                            state::MAPPED
                        } else {
                            state::FAILED
                        };
                        flag.store(state, Ordering::Release);
                    });
            }
            #[cfg(target_vendor = "apple")]
            Completion::Surface(submitted) => submitted.after_submit(queue),
        }
    }
}

/// The texture format of read-back frames in `format`.
pub(crate) fn texture_format(format: PixelFormat) -> wgpu::TextureFormat {
    match format {
        PixelFormat::Rgba => wgpu::TextureFormat::Rgba8Unorm,
        PixelFormat::Bgra => wgpu::TextureFormat::Bgra8Unorm,
    }
}

/// Where a read-back buffer is.
mod state {
    pub(super) const IDLE: u8 = 0;
    pub(super) const MAPPING: u8 = 1;
    pub(super) const MAPPED: u8 = 2;
    pub(super) const FAILED: u8 = 3;
}

struct Readback {
    buffer: wgpu::Buffer,
    state: Arc<AtomicU8>,
    /// The frame's number.
    serial: u64,
}

/// The texture read-back frames render into, for one size, and its two
/// buffers.
struct Target {
    width: u32,
    height: u32,
    stride: u32,
    view: wgpu::TextureView,
    texture: wgpu::Texture,
    readbacks: [Readback; 2],
}

impl Target {
    fn newest_mapped(&self) -> Option<usize> {
        let mut newest: Option<usize> = None;
        for (i, r) in self.readbacks.iter().enumerate() {
            match r.state.load(Ordering::Acquire) {
                state::MAPPED if newest.is_none_or(|n| self.readbacks[n].serial < r.serial) => {
                    newest = Some(i)
                }
                state::FAILED => r.state.store(state::IDLE, Ordering::Release),
                _ => {}
            }
        }
        newest
    }

    fn collect_mapped(&self, newest: usize, frame: &mut Frame) -> bool {
        let selected = &self.readbacks[newest];
        let chosen_serial = selected.serial;
        let changed = chosen_serial > frame.serial;
        if changed {
            let data = selected.buffer.slice(..).get_mapped_range();
            frame.pixels.clear();
            frame.pixels.extend_from_slice(&data);
            frame.width = self.width;
            frame.height = self.height;
            frame.stride = self.stride;
            frame.serial = chosen_serial;
        }
        // A newer readback can finish while the chosen pixels are copied.
        for r in &self.readbacks {
            if r.serial <= chosen_serial && r.state.load(Ordering::Acquire) == state::MAPPED {
                r.buffer.unmap();
                r.state.store(state::IDLE, Ordering::Release);
            }
        }
        changed
    }
}

/// Where a frame is drawn ([`FrameTarget::destination`]).
#[derive(Clone, Copy)]
pub(crate) enum Destination {
    /// The target's texture, then read-back buffer `.0`.
    Readback(usize),
    /// Surface `.0`.
    #[cfg(any(target_vendor = "apple", windows))]
    Surface(usize),
    /// Android: the texture acquired from the view's window, presented once
    /// submitted ([`FrameTarget::show_on_window`]).
    #[cfg(target_os = "android")]
    Window,
    /// Windows: the texture acquired from the view's visual, presented once
    /// submitted ([`FrameTarget::show_on_visual`]).
    #[cfg(windows)]
    Visual,
}

/// Windows: a DirectComposition visual a view's frames are presented to,
/// with no shared texture: the window composes the visual and draws
/// nothing of the view.
#[cfg(windows)]
struct Visual {
    /// The texture acquired for the frame being encoded (dropped before
    /// the surface it came from).
    current: Option<(wgpu::SurfaceTexture, wgpu::TextureView)>,
    surface: wgpu::Surface<'static>,
    /// Its configuration, once made for the current size.
    config: Option<wgpu::SurfaceConfiguration>,
    /// The swap chain's frame latency waitable, once configured (its
    /// value: frames move between threads, a handle's pointer may not).
    waitable: Option<usize>,
    /// A wait on `waitable` succeeded for a frame not presented yet: the
    /// next frame takes it instead of waiting again ([`gate`]).
    token: bool,
    /// Frames in a row whose texture could not be had for a failure (not
    /// a skip): at [`VISUAL_FAILURES`] the frames go back to textures.
    failures: u8,
    /// A frame was presented since the last [`FrameTarget::collect`].
    presented: bool,
    /// A frame was presented to it: it shows the view.
    shown: bool,
}

/// Frames in a row a visual may fail to give a texture before its frames
/// go back to shared textures, which the window draws.
#[cfg(windows)]
const VISUAL_FAILURES: u8 = 3;

/// Whether a frame may be acquired from a visual's swap chain: a wait that
/// succeeded is held (`token`) until its frame is presented, otherwise the
/// latency waitable is polled (`ready`, never a wait). With the frame
/// latency at one, at most one frame is on its way, and the UI thread never
/// blocks on the swap chain.
#[cfg(windows)]
fn gate(token: &mut bool, ready: impl FnOnce() -> bool) -> bool {
    if !*token {
        *token = ready();
    }
    *token
}

/// Android: a `TextureView`'s window that a view's frames are presented to,
/// with no read-back: wgpu renders into the `SurfaceTexture`'s buffers and
/// HWUI composes the newest one under the view's children.
#[cfg(target_os = "android")]
struct Window {
    surface: wgpu::Surface<'static>,
    /// Its configuration, once made for the current size (`None`: to make,
    /// or none could be: [`FrameTarget::configure_window`]).
    config: Option<wgpu::SurfaceConfiguration>,
    /// The texture acquired for the frame being encoded.
    current: Option<(wgpu::SurfaceTexture, wgpu::TextureView)>,
    /// A frame was presented since the last [`FrameTarget::collect`].
    presented: bool,
}

/// The configuration of a window of `width` × `height` pixels from what its
/// surface offers (`caps`): an 8-bit non-sRGB format (the shaders write
/// the same values they write for read-back), presenting without a
/// queue the UI thread could block on (`Mailbox` where offered; else `Fifo`
/// with one frame in flight) and premultiplied alpha where offered. `None`
/// when it offers no format.
#[cfg(any(target_os = "android", windows, test))]
pub(crate) fn window_config(
    caps: &wgpu::SurfaceCapabilities,
    width: u32,
    height: u32,
) -> Option<wgpu::SurfaceConfiguration> {
    let format = [
        wgpu::TextureFormat::Rgba8Unorm,
        wgpu::TextureFormat::Bgra8Unorm,
    ]
    .into_iter()
    .find(|f| caps.formats.contains(f))
    .or_else(|| caps.formats.iter().copied().find(|f| !f.is_srgb()))
    .or_else(|| caps.formats.first().copied())?;
    let present_mode = if caps.present_modes.contains(&wgpu::PresentMode::Mailbox) {
        wgpu::PresentMode::Mailbox
    } else {
        wgpu::PresentMode::Fifo
    };
    let alpha_mode = [
        wgpu::CompositeAlphaMode::PreMultiplied,
        wgpu::CompositeAlphaMode::Inherit,
    ]
    .into_iter()
    .find(|m| caps.alpha_modes.contains(m))
    .or_else(|| caps.alpha_modes.first().copied())
    .unwrap_or(wgpu::CompositeAlphaMode::Auto);
    Some(wgpu::SurfaceConfiguration {
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        format,
        width,
        height,
        present_mode,
        desired_maximum_frame_latency: 1,
        alpha_mode,
        view_formats: Vec::new(),
    })
}

/// A view's frames: where they are rendered and the last one collected.
#[derive(Default)]
pub(crate) struct FrameTarget {
    #[cfg(windows)]
    pub(crate) core_loss: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    target: Option<Target>,
    serial: u64,
    frame: Frame,
    /// Its frames go to surfaces ([`Self::show_on_surfaces`]).
    #[cfg(any(target_vendor = "apple", windows))]
    on_surfaces: bool,
    /// The surfaces, once a frame was rendered into one.
    #[cfg(any(target_vendor = "apple", windows))]
    surfaces: Option<crate::shader_surfaces::Surfaces>,
    /// Windows: the textures of the size before the last resize, while the
    /// new size has no frame to show: their frame shows until one does, as
    /// a read-back frame stays shown until the next comes back.
    #[cfg(windows)]
    previous: Option<crate::shader_surfaces::Surfaces>,
    /// Android: the window its frames are presented to, instead of read
    /// back ([`Self::show_on_window`]).
    #[cfg(target_os = "android")]
    window: Option<Window>,
    /// Windows: the visual its frames are presented to while they do not go
    /// to surfaces ([`Self::show_on_visual`]).
    #[cfg(windows)]
    visual: Option<Visual>,
}

#[cfg(windows)]
impl FrameTarget {
    /// Presents its frames to `visual` (an `IDCompositionVisual`) from the
    /// next one, instead of shared textures; `false` when wgpu cannot make
    /// a surface on it. The textures stay until its first frame is
    /// presented: the window draws the last of them meanwhile.
    ///
    /// # Safety
    ///
    /// `visual` must be a live `IDCompositionVisual`; the surface holds a
    /// reference on it.
    pub(crate) unsafe fn show_on_visual(
        &mut self,
        instance: &wgpu::Instance,
        visual: std::ptr::NonNull<std::ffi::c_void>,
    ) -> bool {
        self.visual = None;
        let target = wgpu::SurfaceTargetUnsafe::CompositionVisual(visual.as_ptr());
        // SAFETY: a live visual, as the caller promises.
        match unsafe { instance.create_surface_unsafe(target) } {
            Ok(surface) => {
                self.visual = Some(Visual {
                    current: None,
                    surface,
                    config: None,
                    waitable: None,
                    token: false,
                    failures: 0,
                    presented: false,
                    shown: false,
                });
                self.on_surfaces = false;
                true
            }
            Err(e) => {
                log::debug!("shaders: no surface on the view's visual ({e}); frames stay shared");
                false
            }
        }
    }

    /// Sends its frames back to shared textures; its visual keeps the last
    /// frame presented until [`Self::drop_visual`].
    pub(crate) fn leave_visual(&mut self) {
        self.on_surfaces = true;
    }

    /// Drops its visual's surface and swap chain; its frames go to shared
    /// textures.
    pub(crate) fn drop_visual(&mut self) {
        if self.visual.take().is_some() {
            self.on_surfaces = true;
        }
    }

    /// Makes every wait on its visual's swap chain fail from now on, as a
    /// lost swap chain's does (tests only).
    #[cfg(feature = "test-support")]
    pub(crate) fn fail_visual_waits(&mut self) {
        if let Some(visual) = self.visual.as_mut() {
            visual.waitable = Some(0);
            visual.token = false;
        }
    }

    /// Whether its frames are presented to a visual now.
    pub(crate) fn on_visual(&self) -> bool {
        self.visual.is_some() && !self.on_surfaces
    }

    /// Whether its visual shows a frame of it.
    pub(crate) fn visual_shown(&self) -> bool {
        self.visual.as_ref().is_some_and(|v| v.shown)
    }

    /// Configures its visual for frames of `width` × `height` pixels when it
    /// is not yet, in the format the shared textures use where offered; a
    /// visual the adapter offers nothing for, or that takes no swap chain
    /// (a lost device, a refused configuration), is dropped and its frames
    /// go back to shared textures.
    pub(crate) fn configure_visual(
        &mut self,
        adapter: &wgpu::Adapter,
        device: &wgpu::Device,
        width: u32,
        height: u32,
    ) {
        if self.on_surfaces {
            return;
        }
        let Some(visual) = &mut self.visual else {
            return;
        };
        if visual
            .config
            .as_ref()
            .is_some_and(|c| (c.width, c.height) == (width, height))
        {
            return;
        }
        visual.current = None;
        visual.token = false;
        visual.waitable = None;
        let caps = visual.surface.get_capabilities(adapter);
        let Some(mut config) = window_config(&caps, width, height) else {
            log::debug!("shaders: the view's visual offers no format; frames stay shared");
            self.visual = None;
            self.on_surfaces = true;
            return;
        };
        // The pipelines the shared textures compiled draw it too.
        if caps.formats.contains(&crate::shader_surfaces::FORMAT) {
            config.format = crate::shader_surfaces::FORMAT;
        }
        let scopes = [
            wgpu::ErrorFilter::Validation,
            wgpu::ErrorFilter::OutOfMemory,
            wgpu::ErrorFilter::Internal,
        ]
        .map(|filter| device.push_error_scope(filter));
        visual.surface.configure(device, &config);
        let refused = scopes.into_iter().rev().fold(false, |refused, scope| {
            pollster::block_on(scope.pop()).is_some() | refused
        });
        // SAFETY: the surface's DX12 half, read on the thread that owns it.
        let hal = unsafe { visual.surface.as_hal::<wgpu::hal::api::Dx12>() };
        // SAFETY: the waitable of the swap chain just configured, used only
        // while the surface keeps that swap chain; none when it made none
        // (a lost device reports no error to a scope).
        visual.waitable = hal
            .and_then(|s| unsafe { s.waitable_handle() })
            .map(|h| h.0 as usize);
        if refused || visual.waitable.is_none() {
            // A surface that never configured would panic at its next
            // texture: no frame goes to it.
            log::debug!("shaders: the view's visual took no swap chain; frames stay shared");
            self.drop_visual();
            return;
        }
        visual.config = Some(config);
    }

    /// The texture of its visual's next frame; `None` when the swap chain
    /// still holds the last one (skipped) or must be configured again.
    fn acquire_visual(&mut self) -> Option<Destination> {
        use windows::Win32::{
            Foundation::{HANDLE, WAIT_FAILED, WAIT_OBJECT_0},
            System::Threading::WaitForSingleObject,
        };

        let visual = self.visual.as_mut()?;
        visual.config.as_ref()?;
        let waitable = visual.waitable;
        let failed = std::cell::Cell::new(false);
        let ready = || {
            waitable.is_none_or(|w| {
                // SAFETY: the live swap chain's waitable (or a null one a test made
                // fail), polled without waiting.
                let wait = unsafe { WaitForSingleObject(HANDLE(w as _), 0) };
                failed.set(wait == WAIT_FAILED);
                wait == WAIT_OBJECT_0
            })
        };
        let texture = if gate(&mut visual.token, ready) {
            match visual.surface.get_current_texture() {
                wgpu::CurrentSurfaceTexture::Success(t)
                | wgpu::CurrentSurfaceTexture::Suboptimal(t) => Some(t),
                wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
                    None
                }
                _ => {
                    // Outdated or lost: configured again before the next one.
                    visual.config = None;
                    failed.set(true);
                    None
                }
            }
        } else {
            None
        };
        if failed.get() {
            visual.failures += 1;
            if visual.failures >= VISUAL_FAILURES {
                log::debug!("shaders: the view's visual keeps failing; frames go back to shared");
                self.drop_visual();
            }
            return None;
        }
        visual.failures = 0;
        let texture = texture?;
        let view = texture.texture.create_view(&Default::default());
        visual.current = Some((texture, view));
        Some(Destination::Visual)
    }
}

#[cfg(target_os = "android")]
impl FrameTarget {
    /// Presents its frames to `window` (an `ANativeWindow`) from the next
    /// one; `false` when wgpu cannot make a surface on it (frames are read
    /// back as before).
    ///
    /// # Safety
    ///
    /// `window` must stay valid until [`Self::drop_window`] or the target is
    /// dropped.
    pub(crate) unsafe fn show_on_window(
        &mut self,
        instance: &wgpu::Instance,
        window: std::ptr::NonNull<std::ffi::c_void>,
    ) -> bool {
        use wgpu::rwh::{
            AndroidDisplayHandle, AndroidNdkWindowHandle, RawDisplayHandle, RawWindowHandle,
        };
        self.window = None;
        let target = wgpu::SurfaceTargetUnsafe::RawHandle {
            raw_display_handle: Some(RawDisplayHandle::Android(AndroidDisplayHandle::new())),
            raw_window_handle: RawWindowHandle::AndroidNdk(AndroidNdkWindowHandle::new(window)),
        };
        // SAFETY: the window outlives the surface, as the caller promises.
        match unsafe { instance.create_surface_unsafe(target) } {
            Ok(surface) => {
                self.window = Some(Window {
                    surface,
                    config: None,
                    current: None,
                    presented: false,
                });
                // The read-back frames and their buffers go.
                self.target = None;
                self.frame = Frame::default();
                true
            }
            Err(e) => {
                log::debug!("shaders: no surface on the view's window ({e}); reading frames back");
                false
            }
        }
    }

    /// Stops presenting to its window (it is going): frames are read back.
    pub(crate) fn drop_window(&mut self) {
        self.window = None;
    }

    /// Whether its frames are presented to a window.
    pub(crate) fn on_window(&self) -> bool {
        self.window.is_some()
    }

    /// Configures its window for frames of `width` × `height` pixels when
    /// it is not yet; a window the adapter offers nothing for is dropped
    /// (frames are read back).
    pub(crate) fn configure_window(
        &mut self,
        adapter: &wgpu::Adapter,
        device: &wgpu::Device,
        width: u32,
        height: u32,
    ) {
        let Some(window) = &mut self.window else {
            return;
        };
        if window
            .config
            .as_ref()
            .is_some_and(|c| (c.width, c.height) == (width, height))
        {
            return;
        }
        window.current = None;
        let caps = window.surface.get_capabilities(adapter);
        let Some(config) = window_config(&caps, width, height) else {
            log::debug!("shaders: the view's window offers no format; reading frames back");
            self.window = None;
            return;
        };
        log::debug!(
            "shaders: window {width}x{height} {:?} {:?} {:?}",
            config.format,
            config.present_mode,
            config.alpha_mode
        );
        window.surface.configure(device, &config);
        window.config = Some(config);
    }

    /// The texture of its window's next frame; `None` when none is free
    /// (skipped) or the window must be configured again.
    fn acquire(&mut self) -> Option<Destination> {
        let window = self.window.as_mut()?;
        window.config.as_ref()?;
        let texture = match window.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(t)
            | wgpu::CurrentSurfaceTexture::Suboptimal(t) => t,
            wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => {
                return None;
            }
            _ => {
                // Outdated or lost: configured again before the next one.
                window.config = None;
                return None;
            }
        };
        let view = texture.texture.create_view(&Default::default());
        window.current = Some((texture, view));
        Some(Destination::Window)
    }
}

impl FrameTarget {
    /// Renders frames into surfaces (`on`) or reads them back; `true` when
    /// it stopped using surfaces, which drops them (the next frame is read
    /// back, so the caller renders one).
    #[cfg(any(target_vendor = "apple", windows))]
    pub(crate) fn show_on_surfaces(&mut self, on: bool) -> bool {
        if self.on_surfaces == on {
            return false;
        }
        self.on_surfaces = on;
        if on {
            return false;
        }
        self.surfaces = None;
        #[cfg(windows)]
        {
            self.previous = None;
        }
        true
    }

    /// The format the next frame of `width` × `height` pixels is rendered
    /// in: a surface's where its frames go to surfaces, else `format`'s;
    /// `None` when every surface is busy (the frame is skipped). A device
    /// that cannot share surfaces sends the view back to reading frames
    /// back.
    pub(crate) fn surface_format(
        &mut self,
        device: &wgpu::Device,
        format: PixelFormat,
        width: u32,
        height: u32,
    ) -> Option<wgpu::TextureFormat> {
        #[cfg(any(target_vendor = "apple", windows))]
        if self.on_surfaces {
            if self
                .surfaces
                .as_ref()
                .is_none_or(|s| (s.width, s.height) != (width, height))
            {
                // The old size's frame shows until the new size has one.
                #[cfg(windows)]
                if let Some(old) = (self.surfaces.take()).filter(|s| s.shown_texture().is_some()) {
                    self.previous = Some(old);
                }
                self.surfaces = Some(crate::shader_surfaces::Surfaces::new(width, height));
                #[cfg(windows)]
                {
                    self.surfaces.as_mut().expect("surfaces").core_loss = self.core_loss.clone();
                }
            }
            match self.surfaces.as_mut().expect("surfaces").free(device) {
                Ok(Some(_)) => return Some(crate::shader_surfaces::FORMAT),
                Ok(None) => return None,
                Err(_) => {
                    log::debug!("shaders: no shared frames on this device; reading frames back");
                    self.on_surfaces = false;
                    self.surfaces = None;
                    #[cfg(windows)]
                    {
                        self.previous = None;
                    }
                }
            }
        }
        #[cfg(target_os = "android")]
        if let Some(config) = self.window.as_ref().and_then(|w| w.config.as_ref()) {
            return Some(config.format);
        }
        #[cfg(windows)]
        if let Some(config) = self.visual.as_ref().and_then(|v| v.config.as_ref()) {
            return Some(config.format);
        }
        #[cfg(not(any(target_vendor = "apple", windows)))]
        let _ = (device, width, height);
        Some(texture_format(format))
    }

    /// Where the next frame of `width` × `height` pixels goes, after
    /// [`Self::surface_format`] gave its format: a free surface, or the
    /// read-back texture and a free buffer; `None` when all are busy (the
    /// GPU is behind: the frame is skipped).
    pub(crate) fn destination(
        &mut self,
        device: &wgpu::Device,
        format: PixelFormat,
        width: u32,
        height: u32,
    ) -> Option<Destination> {
        #[cfg(any(target_vendor = "apple", windows))]
        if self.on_surfaces {
            let surfaces = self.surfaces.as_mut()?;
            return surfaces
                .free(device)
                .ok()
                .flatten()
                .map(Destination::Surface);
        }
        #[cfg(target_os = "android")]
        if self.window.is_some() {
            return self.acquire();
        }
        #[cfg(windows)]
        if self.visual.is_some() {
            return self.acquire_visual();
        }
        if self
            .target
            .as_ref()
            .is_none_or(|t| (t.width, t.height) != (width, height))
        {
            self.target = Some(target(device, format, width, height));
        }
        let target = self.target.as_ref().expect("target");
        target
            .readbacks
            .iter()
            .position(|r| r.state.load(Ordering::Acquire) == state::IDLE)
            .map(Destination::Readback)
    }

    /// The texture view a frame for `destination` renders into.
    pub(crate) fn view(&self, destination: Destination) -> &wgpu::TextureView {
        match destination {
            Destination::Readback(_) => &self.target.as_ref().expect("target").view,
            #[cfg(any(target_vendor = "apple", windows))]
            Destination::Surface(i) => self.surfaces.as_ref().expect("surfaces").view(i),
            #[cfg(target_os = "android")]
            Destination::Window => {
                let window = self.window.as_ref().expect("window");
                &window.current.as_ref().expect("an acquired texture").1
            }
            #[cfg(windows)]
            Destination::Visual => {
                let visual = self.visual.as_ref().expect("visual");
                &visual.current.as_ref().expect("an acquired texture").1
            }
        }
    }

    /// Submits `encoder`, which rendered a frame into `destination`'s view:
    /// a surface's frame is ready once the GPU did the work, a read-back
    /// frame is copied into the buffer and mapped. The frame shows from the
    /// [`Self::collect`] after it is done.
    pub(crate) fn submit(
        &mut self,
        queue: &wgpu::Queue,
        destination: Destination,
        encoder: wgpu::CommandEncoder,
    ) {
        self.submit_on(queue, None, destination, encoder);
    }

    /// As [`Self::submit`]. When using `send`, the
    /// destination is busy as soon as the frame is queued, before the
    /// submitting thread finishes the encoder and sends it to the GPU.
    pub(crate) fn submit_on(
        &mut self,
        queue: &wgpu::Queue,
        send: Option<&dyn Fn(Submission)>,
        destination: Destination,
        mut encoder: wgpu::CommandEncoder,
    ) {
        self.serial += 1;
        let completion = match destination {
            #[cfg(target_vendor = "apple")]
            Destination::Surface(i) => Completion::Surface(
                self.surfaces
                    .as_mut()
                    .expect("surfaces")
                    .submitting(i, self.serial),
            ),
            #[cfg(windows)]
            Destination::Surface(i) => {
                queue.submit([encoder.finish()]);
                self.surfaces
                    .as_mut()
                    .expect("surfaces")
                    .submitted(i, self.serial, queue);
                return;
            }
            // Presented once submitted, on this thread: the next frame's
            // texture is acquired only after.
            #[cfg(target_os = "android")]
            Destination::Window => {
                let _ = send;
                let window = self.window.as_mut().expect("window");
                let (texture, view) = window.current.take().expect("an acquired texture");
                drop(view);
                queue.submit([encoder.finish()]);
                texture.present();
                window.presented = true;
                self.frame.serial = self.serial;
                return;
            }
            #[cfg(windows)]
            Destination::Visual => {
                let visual = self.visual.as_mut().expect("visual");
                let (texture, view) = visual.current.take().expect("an acquired texture");
                drop(view);
                queue.submit([encoder.finish()]);
                texture.present();
                visual.token = false;
                visual.presented = true;
                visual.shown = true;
                self.frame.serial = self.serial;
                // The visual shows its frames from now: the textures go.
                self.surfaces = None;
                self.previous = None;
                return;
            }
            Destination::Readback(i) => {
                let target = self.target.as_mut().expect("target");
                let (width, height, stride) = (target.width, target.height, target.stride);
                let readback = &mut target.readbacks[i];
                encoder.copy_texture_to_buffer(
                    wgpu::TexelCopyTextureInfo {
                        texture: &target.texture,
                        mip_level: 0,
                        origin: wgpu::Origin3d::ZERO,
                        aspect: wgpu::TextureAspect::All,
                    },
                    wgpu::TexelCopyBufferInfo {
                        buffer: &readback.buffer,
                        layout: wgpu::TexelCopyBufferLayout {
                            offset: 0,
                            bytes_per_row: Some(stride),
                            rows_per_image: Some(height),
                        },
                    },
                    wgpu::Extent3d {
                        width,
                        height,
                        depth_or_array_layers: 1,
                    },
                );
                readback.serial = self.serial;
                readback.state.store(state::MAPPING, Ordering::Release);
                Completion::Readback(readback.buffer.clone(), readback.state.clone())
            }
        };
        let submission = Submission {
            encoder,
            completion,
        };
        match send {
            Some(send) => send(submission),
            None => submission.run(queue),
        }
    }

    /// Whether a frame is on its way back from the GPU.
    pub(crate) fn pending(&self) -> bool {
        #[cfg(any(target_vendor = "apple", windows))]
        if self.surfaces.as_ref().is_some_and(|s| s.pending()) {
            return true;
        }
        self.target.as_ref().is_some_and(|t| {
            t.readbacks
                .iter()
                .any(|r| r.state.load(Ordering::Acquire) != state::IDLE)
        })
    }

    /// The last frame collected (empty until one is, and while its frames
    /// go to surfaces; on Windows its serial still counts the frames shown
    /// on shared textures).
    pub(crate) fn frame(&self) -> &Frame {
        &self.frame
    }

    /// Takes the last frame collected, leaving an empty one; give it back
    /// with [`Self::restore_frame`].
    pub(crate) fn take_frame(&mut self) -> Frame {
        std::mem::take(&mut self.frame)
    }

    /// Puts back a frame [`Self::take_frame`] took.
    pub(crate) fn restore_frame(&mut self, frame: Frame) {
        self.frame = frame;
    }

    /// Retires the displayed and in-flight frames; `true` when one was shown.
    pub(crate) fn clear_frame(&mut self) -> bool {
        let had = self.frame.width != 0;
        #[cfg(any(target_vendor = "apple", windows))]
        let had = had || self.shown_texture().is_some();
        self.frame = Frame::default();
        self.target = None;
        #[cfg(any(target_vendor = "apple", windows))]
        {
            self.surfaces = None;
        }
        #[cfg(target_os = "android")]
        if let Some(window) = &mut self.window {
            window.current = None;
            window.presented = false;
        }
        #[cfg(windows)]
        {
            self.previous = None;
            if let Some(visual) = &mut self.visual {
                visual.current = None;
                visual.presented = false;
            }
        }
        had
    }

    /// Windows: the texture of the last frame collected, while its frames go
    /// to textures ([`Self::show_on_surfaces`]). Each call is a draw: the
    /// backend signals the value returned once its frame is submitted.
    #[cfg(windows)]
    pub(crate) fn surface(&self) -> Option<SharedTexture> {
        (self.surfaces.as_ref().and_then(|s| s.shown()))
            .or_else(|| self.previous.as_ref().and_then(|s| s.shown()))
    }

    /// The surface of the last frame collected, while its frames go to
    /// surfaces ([`Self::show_on_surfaces`]).
    #[cfg(target_vendor = "apple")]
    pub(crate) fn surface(&self) -> Option<&objc2_io_surface::IOSurfaceRef> {
        self.surfaces.as_ref().and_then(|s| s.shown())
    }

    /// The texture of the frame shown on a surface (Windows: or the one of
    /// the size before, while the new size has none).
    #[cfg(any(target_vendor = "apple", windows))]
    pub(crate) fn shown_texture(&self) -> Option<&wgpu::Texture> {
        let shown = self.surfaces.as_ref().and_then(|s| s.shown_texture());
        #[cfg(windows)]
        let shown = shown.or_else(|| self.previous.as_ref().and_then(|s| s.shown_texture()));
        shown
    }

    /// Shows the newest frame done: on its surface, or copied into
    /// [`Self::frame`] from the newest mapped buffer; `true` when the frame
    /// shown is new. The caller polls the device first.
    pub(crate) fn collect(&mut self) -> bool {
        #[cfg(any(target_vendor = "apple", windows))]
        if let Some(surfaces) = &mut self.surfaces
            && surfaces.collect()
        {
            #[cfg(windows)]
            {
                self.frame.serial = surfaces.shown_serial();
                self.previous = None;
            }
            return true;
        }
        #[cfg(target_os = "android")]
        if let Some(window) = &mut self.window {
            return std::mem::take(&mut window.presented);
        }
        #[cfg(windows)]
        if let Some(visual) = &mut self.visual
            && !self.on_surfaces
        {
            return std::mem::take(&mut visual.presented);
        }
        self.target.as_ref().is_some_and(|target| {
            target
                .newest_mapped()
                .is_some_and(|newest| target.collect_mapped(newest, &mut self.frame))
        })
    }

    /// Signals the surfaces' fence from the CPU, as the backend's device
    /// does once a frame is submitted.
    #[cfg(all(windows, test))]
    pub(crate) fn signal_surfaces(&self, value: u64) {
        if let Some(surfaces) = &self.surfaces {
            surfaces.signal(value);
        }
    }
}

fn target(device: &wgpu::Device, format: PixelFormat, width: u32, height: u32) -> Target {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("nsh frame"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: texture_format(format),
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let stride = (width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let readback = || Readback {
        buffer: device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("nsh frame read-back"),
            size: u64::from(stride) * u64::from(height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        }),
        state: Arc::new(AtomicU8::new(state::IDLE)),
        serial: 0,
    };
    Target {
        width,
        height,
        stride,
        view: texture.create_view(&Default::default()),
        texture,
        readbacks: [readback(), readback()],
    }
}

#[cfg(all(test, target_vendor = "apple"))]
pub(crate) mod tests {
    use std::cell::Cell;

    use super::*;
    use crate::shader::Renderer;

    pub(crate) fn clear(
        device: &wgpu::Device,
        view: &wgpu::TextureView,
        color: wgpu::Color,
    ) -> wgpu::CommandEncoder {
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(color),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        encoder
    }

    #[test]
    fn a_readback_completed_after_selection_stays_pending() {
        let Some((device, queue)) = Renderer::metal_device_for_test() else {
            eprintln!("no Metal GPU: skipped");
            return;
        };
        let mut frames = FrameTarget::default();
        let mut draw = |color| {
            let destination = frames
                .destination(&device, PixelFormat::Bgra, 1, 1)
                .unwrap();
            let encoder = clear(&device, frames.view(destination), color);
            let queued = Cell::new(None);
            frames.submit_on(
                &queue,
                Some(&|submission| queued.set(Some(submission))),
                destination,
                encoder,
            );
            queued.into_inner().unwrap()
        };
        let first = draw(wgpu::Color::RED);
        let second = draw(wgpu::Color::GREEN);
        first.run(&queue);
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        let target = frames.target.as_ref().unwrap();
        let chosen = target.newest_mapped().unwrap();

        second.run(&queue);
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        assert!(target.collect_mapped(chosen, &mut frames.frame));
        assert_eq!(frames.frame().pixels[..4], [0, 0, 255, 255]);
        assert!(
            frames.pending(),
            "newer readback must keep the view scheduled"
        );
        assert!(frames.collect());
        assert_eq!(frames.frame().pixels[..4], [0, 255, 0, 255]);
        assert!(!frames.pending());
    }
}

#[cfg(test)]
mod window_tests {
    use super::*;

    fn caps(
        formats: &[wgpu::TextureFormat],
        modes: &[wgpu::PresentMode],
        alpha: &[wgpu::CompositeAlphaMode],
    ) -> wgpu::SurfaceCapabilities {
        let mut caps = wgpu::SurfaceCapabilities::default();
        caps.formats = formats.to_vec();
        caps.present_modes = modes.to_vec();
        caps.alpha_modes = alpha.to_vec();
        caps
    }

    #[test]
    fn a_window_presents_without_a_queue_the_ui_thread_waits_on() {
        use wgpu::{CompositeAlphaMode as A, PresentMode as P, TextureFormat as F};
        let config = window_config(
            &caps(
                &[F::Rgba8UnormSrgb, F::Rgba8Unorm],
                &[P::Fifo, P::Mailbox],
                &[A::Opaque, A::PreMultiplied, A::Inherit],
            ),
            1080,
            2400,
        )
        .expect("a config");
        assert_eq!(
            config.format,
            F::Rgba8Unorm,
            "the values read-back frames have"
        );
        assert_eq!(config.present_mode, P::Mailbox);
        assert_eq!(config.alpha_mode, A::PreMultiplied);
        assert_eq!((config.width, config.height), (1080, 2400));
        assert_eq!(config.desired_maximum_frame_latency, 1);

        // Fifo alone: one frame in flight; an sRGB format only when it is all.
        let config = window_config(
            &caps(&[F::Rgba8UnormSrgb], &[P::Fifo], &[A::Opaque, A::Inherit]),
            4,
            4,
        )
        .expect("a config");
        assert_eq!(config.format, F::Rgba8UnormSrgb);
        assert_eq!(config.present_mode, P::Fifo);
        assert_eq!(config.alpha_mode, A::Inherit);

        assert!(window_config(&caps(&[], &[P::Fifo], &[A::Opaque]), 4, 4).is_none());
    }
}
