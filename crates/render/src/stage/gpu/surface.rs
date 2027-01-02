//! Presenting a frame to a compositor surface: a swap chain of two buffers and the multisample
//! image every draw resolves from. A failure that leaves an image or a submission in doubt pins
//! the device, and so does a device lost with a surface configured and work in flight, at the
//! surface's release; a pinned device is retained, never torn down, and the next open makes a
//! new one. A device lost at rest gives its surface back (docs/development/render.md).

use std::{
    fmt, mem,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

use super::{Built, Drawn, FORMAT, Gpu, GpuFailure, SAMPLES, View, scoped};
use crate::limits::RELEASE_POLLS;
use crate::stage::{
    FrameBuf,
    platform::{self, Visual},
};

/// Reads a release or a drop makes, a millisecond apart, about 2 s, for rest to be proved and
/// the counted work to retire.
pub(super) const POLLS: u32 = RELEASE_POLLS;
/// Frames queued ahead of the compositor, so Direct3D 12 keeps two buffers.
const LATENCY: u32 = 1;
/// Bytes a surface requests a pixel: four samples, then two buffers, of four bytes each.
const PIXEL_BYTES: u64 = 4 * 4 + 2 * 4;
const _: () = assert!(SAMPLES == 4, "the pixel charge counts four samples");

pub(super) fn surface_bytes([width, height]: [u32; 2]) -> Result<u64, GpuFailure> {
    u64::from(width)
        .checked_mul(u64::from(height))
        .and_then(|pixels| pixels.checked_mul(PIXEL_BYTES))
        .ok_or(GpuFailure::Budget)
}

/// One device's pin, shared by the `Gpu` and whatever can leave its work in doubt. Set once and
/// never cleared: every call on that device refuses from then on, and its device and queue are
/// retained for the process, so wgpu-core's destructors for them never run, whatever is
/// dropped later. Other devices are untouched.
#[derive(Clone)]
pub(super) struct Pin {
    pinned: Arc<AtomicBool>,
    device: wgpu::Device,
    queue: wgpu::Queue,
}

impl Pin {
    pub(super) fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        Self {
            pinned: Arc::new(AtomicBool::new(false)),
            device: device.clone(),
            queue: queue.clone(),
        }
    }

    pub(super) fn pin(&self) {
        if !self.pinned.swap(true, Ordering::AcqRel) {
            mem::forget(self.device.clone());
            mem::forget(self.queue.clone());
        }
    }

    pub(super) fn pinned(&self) -> bool {
        self.pinned.load(Ordering::Acquire)
    }
}

/// A configured compositor surface and the multisample image its draws resolve from. Hand it
/// back with [`Gpu::release_surface`]: one dropped instead forgets its swap chain and pins its
/// device, since a drop can't prove the GPU is done with it.
pub struct Surface {
    gpu: u64,
    raw: Option<wgpu::Surface<'static>>,
    samples: wgpu::TextureView,
    size: [u32; 2],
    bytes: u64,
    pin: Pin,
}

impl Surface {
    /// Width and height in pixels.
    pub fn size(&self) -> [u32; 2] {
        self.size
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        if let Some(surface) = self.raw.take() {
            mem::forget(surface);
            self.pin.pin();
        }
    }
}

/// Its size only.
impl fmt::Debug for Surface {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Surface")
            .field("size", &self.size)
            .finish_non_exhaustive()
    }
}

/// What a release did with its surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Released {
    /// Every counted submission had retired, on a device still there or one lost at rest: the
    /// surface and its image are dropped and their charge is back.
    Dropped,
    /// Pinned, the device lost with work in flight, or work still out after the last poll: the
    /// surface is forgotten, its charge kept, and the device pinned.
    Forgotten,
}

impl Gpu {
    /// A surface on `visual` of `size` pixels, presenting first in first out a frame behind
    /// the compositor and charged 24 bytes a pixel. No image is ever asked of one whose
    /// configure failed: it is dropped here, or forgotten with its device pinned when the device
    /// is gone, never acquired, viewed or submitted to.
    ///
    /// # Errors
    /// [`GpuFailure::Poisoned`]; [`GpuFailure::Lost`]; [`GpuFailure::Size`] for a zero side
    /// or one past the device's limit; [`GpuFailure::Budget`] past the budget;
    /// [`GpuFailure::NoDevice`] when the adapter can't present `Bgra8Unorm` with
    /// premultiplied alpha in order; [`GpuFailure::Refused`] when wgpu refuses the surface.
    /// Nothing is charged then.
    pub(crate) fn surface(
        &mut self,
        visual: &Visual,
        size: [u32; 2],
    ) -> Result<Surface, GpuFailure> {
        let most = self.device.limits().max_texture_dimension_2d;
        if size.iter().any(|side| *side == 0 || *side > most) {
            return Err(GpuFailure::Size);
        }
        self.configure(visual, size)
    }

    /// [`Gpu::surface`] past its checks, so a test can have core refuse a configure.
    pub(crate) fn configure(
        &mut self,
        visual: &Visual,
        size: [u32; 2],
    ) -> Result<Surface, GpuFailure> {
        self.usable()?;
        let [width, height] = size;
        let bytes = surface_bytes(size)?;
        let surface = platform::surface(&self.instance, visual).ok_or(GpuFailure::Refused)?;
        let can = surface.get_capabilities(&self.adapter);
        if !can.formats.contains(&FORMAT)
            || !can.alpha_modes.contains(&platform::ALPHA)
            || !can.present_modes.contains(&wgpu::PresentMode::Fifo)
        {
            return Err(GpuFailure::NoDevice);
        }
        self.reserve(bytes)?;
        self.hand();
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format: FORMAT,
            width,
            height,
            present_mode: wgpu::PresentMode::Fifo,
            desired_maximum_frame_latency: LATENCY,
            alpha_mode: platform::ALPHA,
            color_space: wgpu::SurfaceColorSpace::Auto,
            view_formats: Vec::new(),
        };
        let made = scoped(&self.device, || {
            platform::configure(&surface, || surface.configure(&self.device, &config));
            self.device
                .create_texture(&wgpu::TextureDescriptor {
                    label: None,
                    size: wgpu::Extent3d {
                        width,
                        height,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: SAMPLES,
                    dimension: wgpu::TextureDimension::D2,
                    format: FORMAT,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                    view_formats: &[],
                })
                .create_view(&wgpu::TextureViewDescriptor::default())
        });
        let samples = match self.live().and(made) {
            Ok(samples) => samples,
            Err(failure) => {
                self.budget.refund(bytes);
                // A configure that met a loss may have left a swap chain the GPU still holds.
                if failure == GpuFailure::Lost || self.gone() {
                    mem::forget(surface);
                    self.pin.pin();
                }
                return Err(failure);
            }
        };
        self.surfaces += 1;
        Ok(Surface {
            gpu: self.id,
            raw: Some(surface),
            samples,
            size,
            bytes,
            pin: self.pin.clone(),
        })
    }
}

impl Gpu {
    /// Stages `frame`'s records, takes the surface's next image, draws every picture of `frame`
    /// into it as [`Gpu::draw`] does and presents it. The image never leaves this call.
    ///
    /// # Errors
    /// [`GpuFailure::Poisoned`] once the device is pinned, and for any failure that leaves the
    /// image or a submission in doubt, which pins it; before work, [`GpuFailure::Lost`], and
    /// [`GpuFailure::Mismatch`] for a surface of another device or as a draw answers it;
    /// `Lost` or [`GpuFailure::Refused`] from the records' write, with no image taken;
    /// [`GpuFailure::NoImage`] when the surface gave none with nothing seen; `Refused` for a
    /// draw wgpu refused, its image discarded; `Lost` for a loss seen at Direct3D's present,
    /// the image consumed, and `Poisoned` for anything else caught there. `Ok` means Direct3D
    /// took the image.
    pub fn present(
        &mut self,
        surface: &Surface,
        frame: &FrameBuf,
        built: &[&Built],
        view: View,
    ) -> Result<Drawn, GpuFailure> {
        self.present_with(surface, frame, built, view, |_| {})
    }

    /// [`Gpu::present`], with `hook` run inside the draw's scopes once an image is taken.
    pub(crate) fn present_with(
        &mut self,
        surface: &Surface,
        frame: &FrameBuf,
        built: &[&Built],
        view: View,
        hook: impl FnOnce(&wgpu::Device),
    ) -> Result<Drawn, GpuFailure> {
        self.usable()?;
        let raw = match &surface.raw {
            Some(raw) if surface.gpu == self.id => raw,
            _ => return Err(GpuFailure::Mismatch),
        };
        let pictures = self.pictures(frame, None, built)?;
        self.stage_frame(frame, pictures, view, surface.size)?;
        self.live()?;
        let mut image = Image {
            surface,
            texture: None,
            armed: true,
        };
        // shortcut: wgpu may wait 1 s here with no status; the owner's present deadline covers it.
        let took = scoped(&self.device, || image.take(raw.get_current_texture()));
        let seen = self.seen(&took);
        if image.texture.is_none() {
            let answer = without_image(seen);
            if answer == GpuFailure::NoImage {
                image.disarm();
            }
            return Err(answer);
        }
        if seen != Seen::NOTHING {
            return Err(GpuFailure::Poisoned);
        }
        let done = self.submitted + 1;
        let prepared = scoped(&self.device, || {
            hook(&self.device);
            let texture = &image.texture.as_ref()?.texture;
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            let (encoder, drawn) =
                self.encode(&surface.samples, &view, frame, pictures, built, done);
            Some((encoder.finish(), drawn))
        });
        let seen = self.seen(&prepared);
        if seen.lost || seen.invalid {
            return Err(GpuFailure::Poisoned);
        }
        let Ok(Some((commands, drawn))) = prepared else {
            image.discard();
            return Err(GpuFailure::Refused);
        };
        if self.submit_with(|| Some(commands)).is_err() {
            return Err(GpuFailure::Poisoned);
        }
        let presented = scoped(&self.device, move || image.present());
        self.live()?;
        if presented.is_err() {
            // No test reaches this while the Gpu and its Surface own the surface, image and queue:
            // a failing Direct3D 12 Present loses the device; core refused first, image unconsumed.
            surface.pin.pin();
            return Err(GpuFailure::Poisoned);
        }
        Ok(drawn)
    }

    /// Drops `surface` once the device's rest is proved and every submission it counted has
    /// retired, reading the watch and polling without blocking up to 2,000 times a millisecond
    /// apart, about 2 s. A device still there owes the proof too: a removal just after a check
    /// that found it there would meet whatever its queue hadn't finished. A device lost at rest,
    /// latched or as Direct3D reports it, drops the surface at the first read, with no poll and
    /// its count left unretired: the marker read before the loss proved its work done, and a
    /// removed device's callbacks never run. Otherwise, once pinned, with the device lost and its
    /// rest not proved, or with the polls run out, it forgets the surface, keeps its charge and
    /// pins the device.
    ///
    /// # Errors
    /// Hands `surface` back untouched when another device made it.
    #[expect(
        clippy::result_large_err,
        reason = "a refused surface goes back to its caller whole, on a path that never repeats"
    )]
    pub fn release_surface(&mut self, surface: Surface) -> Result<Released, Surface> {
        self.release_polling(surface, POLLS)
    }

    /// [`Gpu::release_surface`] with `polls` polls at most.
    #[expect(
        clippy::result_large_err,
        reason = "a refused surface goes back to its caller whole, on a path that never repeats"
    )]
    pub(crate) fn release_polling(
        &mut self,
        mut surface: Surface,
        polls: u32,
    ) -> Result<Released, Surface> {
        if surface.gpu != self.id {
            return Err(surface);
        }
        self.surfaces = self.surfaces.saturating_sub(1);
        for _ in 0..polls {
            // The read that proves rest, or finds the device gone before it could.
            let lost = self.observe().is_err() || self.gone();
            if self.pin.pinned() || (lost && !self.rested()) {
                break;
            }
            if lost {
                surface.raw = None;
                self.budget.refund(surface.bytes);
                return Ok(Released::Dropped);
            }
            if self.rested() {
                // A non-blocking poll can't reach wgpu's fatal handler here. Until rest is proved
                // nothing is polled: the marker arrives without it.
                drop(self.device.poll(wgpu::PollType::Poll));
                if self.retired.load(Ordering::Acquire) >= self.submitted {
                    surface.raw = None;
                    self.budget.refund(surface.bytes);
                    return Ok(Released::Dropped);
                }
            }
            thread::sleep(Duration::from_millis(1));
        }
        // No order of teardown is safe under a frame the device may still run: the surface is
        // forgotten and the device pinned, and its owner retains it when it drops.
        mem::forget(surface.raw.take());
        surface.pin.pin();
        Ok(Released::Forgotten)
    }

    /// Whether the device is lost, latched or as Direct3D reports it: unconfiguring a swap chain
    /// whose device went with work in flight, or tearing that device down, can crash the process.
    pub(super) fn gone(&self) -> bool {
        self.live().is_err() || platform::removed(&self.device)
    }

    /// What the error scopes of `scoped` and both latches showed.
    fn seen<T>(&self, scoped: &Result<T, GpuFailure>) -> Seen {
        Seen {
            caught: scoped.is_err(),
            lost: self.lost.load(Ordering::Acquire),
            invalid: self.invalid.load(Ordering::Acquire),
        }
    }
}

/// What a call's error scopes and both latches showed once it returned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Seen {
    caught: bool,
    lost: bool,
    invalid: bool,
}

impl Seen {
    const NOTHING: Self = Self {
        caught: false,
        lost: false,
        invalid: false,
    };
}

/// The answer when the surface gave no image. Direct3D 12's acquire fails only before it counts
/// an image out, so with nothing seen nothing is held; anything seen may hide a counted image.
fn without_image(seen: Seen) -> GpuFailure {
    if seen == Seen::NOTHING {
        GpuFailure::NoImage
    } else {
        GpuFailure::Poisoned
    }
}

/// The surface's image, held from before the take to a proved disposal. Dropped armed, on an
/// early return or an unwind, it forgets the image and pins the device: wgpu skips its discard in
/// a panic.
struct Image<'a> {
    surface: &'a Surface,
    texture: Option<wgpu::SurfaceTexture>,
    armed: bool,
}

impl Image<'_> {
    /// Moves an image the surface gave straight into the slot.
    fn take(&mut self, current: wgpu::CurrentSurfaceTexture) {
        if let wgpu::CurrentSurfaceTexture::Success(texture)
        | wgpu::CurrentSurfaceTexture::Suboptimal(texture) = current
        {
            self.texture = Some(texture);
        }
    }

    /// No image was taken, with nothing seen.
    fn disarm(mut self) {
        self.armed = false;
    }

    /// Hands the image back to wgpu, which shows nothing.
    fn discard(mut self) {
        drop(self.texture.take());
        self.armed = false;
    }

    /// Presents the image. The guard stays armed while wgpu runs, since it marks the image
    /// presented before it calls core.
    fn present(mut self) {
        if let Some(texture) = self.texture.take() {
            self.surface.pin.queue.present(texture);
        }
        self.armed = false;
    }
}

impl Drop for Image<'_> {
    fn drop(&mut self) {
        if self.armed {
            mem::forget(self.texture.take());
            self.surface.pin.pin();
        }
    }
}

#[cfg(all(test, windows))]
impl Surface {
    /// The swap chain's count of presents and its number of buffers.
    pub(crate) fn swap_chain(&self) -> [u32; 2] {
        platform::swap_chain(self.raw.as_ref().expect("a configured surface"))
    }
}

#[cfg(all(test, windows))]
impl Gpu {
    /// Raises a validation error on `device`: a buffer whose usage is empty.
    pub(crate) fn refuse(device: &wgpu::Device) {
        drop(device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 4,
            usage: wgpu::BufferUsages::empty(),
            mapped_at_creation: false,
        }));
    }

    /// Removes `device`'s Direct3D 12 device under wgpu, for this process only.
    pub(crate) fn removing(device: &wgpu::Device) {
        platform::remove(device);
    }

    /// Takes an image of `surface`, fills it with the grey `drawn` if given, in a submission of its
    /// own, runs `then` and presents it. Gives the newest submission before `then`, and what `then`
    /// gave.
    pub(crate) fn present_around<T>(
        &self,
        surface: &Surface,
        drawn: Option<f64>,
        then: impl FnOnce(&Self) -> T,
    ) -> (wgpu::SubmissionIndex, T) {
        let raw = surface.raw.as_ref().expect("a configured surface");
        let wgpu::CurrentSurfaceTexture::Success(image) = raw.get_current_texture() else {
            panic!("the surface gives an image");
        };
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        if let Some(level) = drawn {
            let view = image
                .texture
                .create_view(&wgpu::TextureViewDescriptor::default());
            drop(encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: level,
                            g: level,
                            b: level,
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..wgpu::RenderPassDescriptor::default()
            }));
        }
        let newest = self.queue.submit([encoder.finish()]);
        let gave = then(self);
        self.queue.present(image);
        (newest, gave)
    }

    /// Waits up to ten seconds for `submission`; whether the queue was handed none after it.
    pub(crate) fn newest(&self, submission: wgpu::SubmissionIndex) -> bool {
        self.device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(submission),
                timeout: Some(Duration::from_secs(10)),
            })
            .expect("the submission finishes")
            .is_queue_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::{GpuFailure, Seen, without_image};

    #[test]
    fn no_image_is_clean_only_with_no_scope_error_and_both_latches_clear() {
        let cases = [
            (Seen::NOTHING, GpuFailure::NoImage),
            (
                Seen {
                    caught: true,
                    ..Seen::NOTHING
                },
                GpuFailure::Poisoned,
            ),
            (
                Seen {
                    lost: true,
                    ..Seen::NOTHING
                },
                GpuFailure::Poisoned,
            ),
            (
                Seen {
                    invalid: true,
                    ..Seen::NOTHING
                },
                GpuFailure::Poisoned,
            ),
        ];
        for (seen, answer) in cases {
            assert_eq!(without_image(seen), answer, "{seen:?}");
        }
    }
}
