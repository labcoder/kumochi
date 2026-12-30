//! Analytic hold renderer. Its streamed geometry never interrupts a picture build.

use std::{num::NonZeroU32, time::Instant};

use kumochi_protocol::{
    geometry::{DisplayRef, TRAIL_FADE_MS, TRAIL_SOLID_MS, trail_first},
    message::GestureId,
};

use super::{
    FORMAT, Gpu, GpuFailure, Held, LineOwner, PIECE_WORDS, SAMPLES, StageSlot, Surface,
    VERTEX_LAYOUT, VERTEX_WORDS, piece_words, scoped, stage, surface::surface_bytes, vertex_words,
};
use crate::limits::{ROUND_POINTS, ROUND_WIDTH};
use crate::stage::mesh::HoldMesh;
use crate::stage::{HoldLine, HoldPaint, Mesh};

const COVERAGE: wgpu::TextureFormat = wgpu::TextureFormat::Rg8Unorm;
const MAX_MS: u32 = 1 << 24;
const PARAMS_BYTES: u64 = 16;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Clock {
    pub(crate) start: Instant,
    pub(crate) fade_ms: NonZeroU32,
}

impl Clock {
    fn elapsed(self, at: Instant) -> Option<u32> {
        if at < self.start {
            return None;
        }
        let elapsed = u32::try_from(at.checked_duration_since(self.start)?.as_millis()).ok()?;
        (elapsed <= MAX_MS && self.fade_ms.get() <= MAX_MS).then_some(elapsed)
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Hold<'a> {
    pub(crate) revision: u64,
    pub(crate) clock: Clock,
    pub(crate) points: &'a [[f32; 2]],
    pub(crate) births: &'a [u32],
    pub(crate) width: f32,
    pub(crate) first: usize,
    pub(crate) plateau_ms: u32,
    pub(crate) frozen: bool,
}

#[derive(Clone, Copy)]
struct Stamp {
    revision: u64,
    clock: Clock,
    elapsed: u32,
    first: usize,
    frozen: bool,
}

pub(super) struct Opaque {
    gesture: GestureId,
    display: DisplayRef,
    start: Instant,
    width_bits: u32,
    revision: u64,
    presented: bool,
}

impl Opaque {
    fn matches(&self, hold: HoldLine<'_>) -> bool {
        self.gesture == hold.gesture
            && self.display == hold.display
            && self.start == hold.start
            && self.width_bits == hold.width.to_bits()
    }
}

pub(super) struct Mask {
    pub(super) image: [u32; 2],
    pub(super) held: Held,
    stamp: Option<Stamp>,
    params: wgpu::Buffer,
    view: wgpu::TextureView,
    raster_bind: wgpu::BindGroup,
    paint_bind: wgpu::BindGroup,
}

pub(super) struct Pipelines {
    raster: wgpu::RenderPipeline,
    paint: wgpu::RenderPipeline,
}

impl Gpu {
    pub(crate) fn clear_live_hold(&mut self) {
        if matches!(self.line_owner, LineOwner::Opaque(_)) || self.active_hold().is_some() {
            self.clear_line();
        }
    }

    pub(crate) fn confirm_opaque_hold(&mut self) {
        if let LineOwner::Opaque(stroke) = &mut self.line_owner {
            stroke.presented = true;
        }
    }

    pub(super) fn active_hold(&self) -> Option<(&Mask, &Pipelines)> {
        let mask = self.hold.as_ref().filter(|mask| mask.active())?;
        self.hold_pipelines
            .as_ref()
            .map(|pipelines| (mask, pipelines))
    }

    pub(crate) fn write_live_hold(
        &mut self,
        mesh: &mut Mesh,
        hold: HoldLine<'_>,
        revision: u64,
        at: Instant,
        image: [u32; 2],
    ) -> Option<Result<HoldPaint, ()>> {
        match self.stage_live_hold(hold, revision, at, image) {
            Ok(elapsed) => {
                self.line_owner = LineOwner::Standalone;
                Some(Ok(HoldPaint::Timed(elapsed)))
            }
            Err(GpuFailure::Budget) => self.write_opaque_hold(mesh, hold, revision, image),
            Err(_) => {
                self.clear_line();
                Some(Err(()))
            }
        }
    }

    fn write_opaque_hold(
        &mut self,
        mesh: &mut Mesh,
        hold: HoldLine<'_>,
        revision: u64,
        image: [u32; 2],
    ) -> Option<Result<HoldPaint, ()>> {
        let presented = match &self.line_owner {
            LineOwner::Opaque(stroke) if stroke.presented && stroke.matches(hold) => {
                Some(stroke.revision)
            }
            _ => None,
        };
        if presented == Some(revision) {
            return Some(Ok(HoldPaint::Opaque));
        }
        if presented.is_some_and(|old| revision < old)
            || !hold.samples.is_sorted_by_key(|sample| sample.born_ms)
            || hold
                .samples
                .iter()
                .any(|sample| (0..2).any(|axis| u32::from(sample.offset[axis]) >= image[axis]))
        {
            self.clear_line();
            return Some(Err(()));
        }
        if mesh.building() {
            if hold.frozen_at.is_some() || presented.is_none() {
                self.clear_line();
            }
            return None;
        }
        self.clear_line();
        let mut points = [[0.0; 2]; ROUND_POINTS];
        for (point, sample) in points.iter_mut().zip(hold.samples) {
            *point = sample.offset.map(|at| f32::from(at) + 0.5);
        }
        if mesh
            .hold_line(&points[..hold.samples.len()], hold.width)
            .is_err()
            || self.write_line_slot(mesh).is_err()
        {
            return Some(Err(()));
        }
        self.line_owner = LineOwner::Opaque(Opaque {
            gesture: hold.gesture,
            display: hold.display,
            start: hold.start,
            width_bits: hold.width.to_bits(),
            revision,
            presented: false,
        });
        Some(Ok(HoldPaint::Opaque))
    }

    fn stage_live_hold(
        &mut self,
        hold: HoldLine<'_>,
        revision: u64,
        at: Instant,
        image: [u32; 2],
    ) -> Result<u32, GpuFailure> {
        let clock = Clock {
            start: hold.start,
            fade_ms: NonZeroU32::new(TRAIL_FADE_MS).ok_or(GpuFailure::Mismatch)?,
        };
        let at = hold.frozen_at.unwrap_or(at);
        let elapsed = clock.elapsed(at).ok_or(GpuFailure::Mismatch)?;
        if elapsed == MAX_MS
            || hold.display.0.size != image
            || !(0.0 < hold.width && hold.width <= ROUND_WIDTH)
            || hold.samples.len() > ROUND_POINTS
            || hold
                .samples
                .last()
                .is_some_and(|sample| sample.born_ms > elapsed)
        {
            return Err(GpuFailure::Mismatch);
        }
        let first = trail_first(hold.samples, elapsed);
        let samples = &hold.samples[first..];
        if samples.len() < 2 {
            if hold.samples.len() >= 2 {
                self.ensure_hold_mask(image, 0)?;
            }
            self.clear_line();
            return Ok(elapsed);
        }
        let mut points = [[0.0; 2]; ROUND_POINTS];
        let mut births = [0; ROUND_POINTS];
        let mut len = 0;
        if !self.has_hold_mesh(revision, first) {
            if !hold.samples.is_sorted_by_key(|sample| sample.born_ms) {
                return Err(GpuFailure::Mismatch);
            }
            for sample in samples {
                if [0, 1]
                    .into_iter()
                    .any(|axis| u32::from(sample.offset[axis]) >= image[axis])
                {
                    return Err(GpuFailure::Mismatch);
                }
                points[len] = sample.offset.map(|at| f32::from(at) + 0.5);
                births[len] = sample.born_ms;
                len += 1;
            }
        }
        self.write_hold_mask(
            Hold {
                revision,
                clock,
                points: &points[..len],
                births: &births[..len],
                width: hold.width,
                first,
                plateau_ms: TRAIL_SOLID_MS,
                frozen: hold.frozen_at.is_some(),
            },
            at,
            image,
        )
        .map(|()| elapsed)
    }

    fn has_hold_mesh(&self, revision: u64, first: usize) -> bool {
        self.hold
            .as_ref()
            .and_then(|mask| mask.stamp)
            .is_some_and(|stamp| stamp.revision == revision && stamp.first == first)
    }

    /// Admits a revision or advances its clock without rebuilding or rewriting its mesh.
    pub(crate) fn write_hold_mask(
        &mut self,
        hold: Hold<'_>,
        at: Instant,
        image: [u32; 2],
    ) -> Result<(), GpuFailure> {
        if let Some(old) = self.hold.as_ref().and_then(|mask| mask.stamp) {
            let same = hold.revision == old.revision;
            let freeze = hold.frozen && !old.frozen;
            let elapsed = hold.clock.elapsed(at).ok_or(GpuFailure::Mismatch)?;
            if hold.revision < old.revision
                || (same
                    && (hold.clock != old.clock
                        || (old.frozen && (!hold.frozen || elapsed != old.elapsed))))
                || (!freeze && hold.clock == old.clock && elapsed < old.elapsed)
            {
                return Err(GpuFailure::Mismatch);
            }
        }
        let result = self.stage_hold_mask(hold, at, image);
        if result.is_err()
            && !(result == Err(GpuFailure::Budget)
                && matches!(self.line_owner, LineOwner::Opaque(_)))
        {
            self.clear_line();
        }
        result
    }

    fn stage_hold_mask(
        &mut self,
        hold: Hold<'_>,
        at: Instant,
        image: [u32; 2],
    ) -> Result<(), GpuFailure> {
        self.usable()?;
        let elapsed = hold.clock.elapsed(at).ok_or(GpuFailure::Mismatch)?;
        let stamp = Stamp {
            revision: hold.revision,
            clock: hold.clock,
            elapsed,
            first: hold.first,
            frozen: hold.frozen,
        };
        let rebuild = !self.has_hold_mesh(hold.revision, hold.first);
        let mut adjusted = [0; ROUND_POINTS];
        let mesh = if rebuild {
            if hold.points.len() > ROUND_POINTS
                || hold.births.len() != hold.points.len()
                || hold.births.last().is_some_and(|&born| born > elapsed)
                || !hold.births.is_sorted()
            {
                return Err(GpuFailure::Mismatch);
            }
            let births = if hold.plateau_ms > 0 && !hold.births.is_empty() {
                let timed = &mut adjusted[..hold.births.len()];
                for (birth, &recorded) in timed.iter_mut().zip(hold.births) {
                    *birth = recorded.saturating_add(hold.plateau_ms).min(MAX_MS);
                }
                if let Some(head) = timed.last_mut() {
                    *head = MAX_MS;
                }
                &*timed
            } else {
                hold.births
            };
            let mesh =
                HoldMesh::new(hold.points, births, hold.width).map_err(|_| GpuFailure::Mismatch)?;
            if mesh.counts()[1] == 0 {
                self.clear_line();
                return Ok(());
            }
            Some(mesh)
        } else {
            None
        };
        self.ensure_hold_mask(image, 0)?;
        if let Some(mesh) = mesh {
            self.upload_hold_mesh(&mesh)?;
        }
        let mask = self.hold.as_mut().ok_or(GpuFailure::Mismatch)?;
        let clock_changed = mask
            .stamp
            .is_none_or(|old| old.elapsed != elapsed || old.clock != stamp.clock);
        mask.stamp = Some(stamp);
        if clock_changed {
            let [width, height] = image;
            let words = [width, height, elapsed, stamp.clock.fade_ms.get()];
            mask.held.last.set(self.submitted + 1);
            let staged = scoped(&self.device, || {
                stage::<4>(&self.queue, &mask.params, 1, words.into_iter())
            });
            self.staged(staged)?;
        }
        Ok(())
    }

    /// Prepares resources without replacing a live trail or taking space its surface needs.
    pub(crate) fn prepare_hold_mask(
        &mut self,
        image: [u32; 2],
        surface: Option<&Surface>,
    ) -> Result<(), GpuFailure> {
        self.usable()?;
        if surface.is_some_and(|surface| surface.size() != image)
            || self.hold.as_ref().is_some_and(Mask::active)
        {
            return Ok(());
        }
        let headroom = if surface.is_none() {
            surface_bytes(image)?
        } else {
            0
        };
        self.ensure_hold_mask(image, headroom)
    }

    fn ensure_hold_mask(&mut self, image: [u32; 2], headroom: u64) -> Result<(), GpuFailure> {
        if self.hold.as_ref().is_some_and(|mask| mask.image == image) {
            return Ok(());
        }
        let [width, height] = image;
        let most = self.device.limits().max_texture_dimension_2d;
        if width == 0 || height == 0 || width > most || height > most {
            return Err(GpuFailure::Size);
        }
        self.release_hold();
        let bytes = u64::from(width)
            .checked_mul(u64::from(height))
            .and_then(|pixels| pixels.checked_mul(2 * u64::from(SAMPLES)))
            .and_then(|coverage| coverage.checked_add(PARAMS_BYTES))
            .ok_or(GpuFailure::Budget)?;
        self.reserve(bytes.checked_add(headroom).ok_or(GpuFailure::Budget)?)?;
        self.budget.refund(headroom);
        if self.hold_pipelines.is_none() {
            let made = scoped(&self.device, || Pipelines::new(&self.device));
            self.hold_pipelines = Some(
                self.live()
                    .and(made)
                    .inspect_err(|_| self.budget.refund(bytes))?,
            );
        }
        let made = scoped(&self.device, || {
            self.hold_pipelines
                .as_ref()
                .map(|pipelines| Mask::new(&self.device, &self.line, image, bytes, pipelines))
        });
        self.hold = Some(
            self.live()
                .and(made)
                .and_then(|mask| mask.ok_or(GpuFailure::Refused))
                .inspect_err(|_| self.budget.refund(bytes))?,
        );
        Ok(())
    }

    fn upload_hold_mesh(&mut self, mesh: &HoldMesh<'_>) -> Result<(), GpuFailure> {
        self.line.len = 0;
        let [vertices, indices, pieces] = mesh.counts();
        let staged = scoped(&self.device, || {
            stage::<VERTEX_WORDS>(
                &self.queue,
                &self.line.vertices,
                vertices,
                mesh.vertices().flat_map(|vertex| vertex_words(&vertex)),
            )?;
            stage::<1>(&self.queue, &self.line.indices, indices, mesh.indices())?;
            stage::<PIECE_WORDS>(
                &self.queue,
                &self.line.pieces,
                pieces,
                mesh.pieces().flat_map(|piece| piece_words(&piece)),
            )
        });
        self.staged(staged)?;
        self.line.len = u32::try_from(indices).map_err(|_| GpuFailure::Budget)?;
        Ok(())
    }
}

impl Mask {
    pub(super) fn active(&self) -> bool {
        self.stamp.is_some()
    }

    pub(super) fn clear(&mut self) {
        self.stamp = None;
    }

    fn new(
        device: &wgpu::Device,
        slot: &StageSlot,
        image: [u32; 2],
        bytes: u64,
        pipelines: &Pipelines,
    ) -> Self {
        let [width, height] = image;
        let view = device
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
                format: COVERAGE,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
            .create_view(&wgpu::TextureViewDescriptor::default());
        let params = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: PARAMS_BYTES,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind = |pipeline: &wgpu::RenderPipeline, entries| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &pipeline.get_bind_group_layout(0),
                entries,
            })
        };
        let pieces = || wgpu::BindGroupEntry {
            binding: 1,
            resource: slot.pieces.as_entire_binding(),
        };
        let mask_entries = [
            wgpu::BindGroupEntry {
                binding: 0,
                resource: params.as_entire_binding(),
            },
            pieces(),
        ];
        let raster_bind = bind(&pipelines.raster, &mask_entries);
        let paint_bind = bind(
            &pipelines.paint,
            &[
                pieces(),
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
            ],
        );
        Self {
            image,
            held: Held::new(bytes, 0),
            stamp: None,
            params,
            view,
            raster_bind,
            paint_bind,
        }
    }

    pub(super) fn cover(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        slot: &StageSlot,
        pipelines: &Pipelines,
        done: u64,
    ) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &self.view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        pass.set_pipeline(&pipelines.raster);
        pass.set_bind_group(0, &self.raster_bind, &[]);
        pass.set_vertex_buffer(0, slot.vertices.slice(..));
        pass.set_index_buffer(slot.indices.slice(..), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(0..slot.len, 0, 0..1);
        self.held.last.set(done);
    }

    pub(super) fn composite(&self, pass: &mut wgpu::RenderPass<'_>, pipelines: &Pipelines) {
        pass.set_pipeline(&pipelines.paint);
        pass.set_bind_group(0, &self.paint_bind, &[]);
        pass.draw(0..3, 0..1);
    }
}

impl Pipelines {
    fn new(device: &wgpu::Device) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: None,
            source: wgpu::ShaderSource::Wgsl(include_str!("hold.wgsl").into()),
        });
        let maximum = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::One,
            operation: wgpu::BlendOperation::Max,
        };
        let raster = pipeline(
            device,
            &shader,
            ["mask_vertex", "mask_fragment"],
            &[Some(VERTEX_LAYOUT)],
            COVERAGE,
            wgpu::BlendState {
                color: maximum,
                alpha: maximum,
            },
        );
        let paint = pipeline(
            device,
            &shader,
            ["paint_vertex", "paint_fragment"],
            &[],
            FORMAT,
            wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING,
        );
        Self { raster, paint }
    }
}

fn pipeline(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    [vertex, fragment]: [&str; 2],
    buffers: &[Option<wgpu::VertexBufferLayout<'_>>],
    format: wgpu::TextureFormat,
    blend: wgpu::BlendState,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: None,
        layout: None,
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some(vertex),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers,
        },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState {
            count: SAMPLES,
            ..Default::default()
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(fragment),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(blend),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

#[cfg(test)]
mod tests;
