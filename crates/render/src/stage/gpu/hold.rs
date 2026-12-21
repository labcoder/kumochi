//! Dormant analytic hold renderer. It shares only the hold slot and packed mesh with Lyon.

use std::{num::NonZeroU32, time::Instant};

use super::{
    FORMAT, Gpu, GpuFailure, Held, Mesh, SAMPLES, StageSlot, VERTEX_LAYOUT, scoped, stage,
};
use crate::limits::ROUND_POINTS;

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
}

#[derive(Clone, Copy)]
struct Stamp {
    revision: u64,
    clock: Clock,
    elapsed: u32,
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
    pub(super) fn active_hold(&self) -> Option<(&Mask, &Pipelines)> {
        let mask = self.hold.as_ref().filter(|mask| mask.active())?;
        self.hold_pipelines
            .as_ref()
            .map(|pipelines| (mask, pipelines))
    }

    /// Admits a revision or advances its clock without rebuilding or rewriting its mesh.
    /// The live stage still calls `write_line`; a future producer must provide the revisions.
    #[cfg_attr(
        not(all(test, windows)),
        expect(dead_code, reason = "not selected by the live hold")
    )]
    pub(crate) fn write_hold_mask(
        &mut self,
        mesh: &mut Mesh,
        hold: Hold<'_>,
        at: Instant,
        image: [u32; 2],
    ) -> Result<(), GpuFailure> {
        if let Some(old) = self.hold.as_ref().and_then(|mask| mask.stamp)
            && (hold.revision < old.revision
                || (hold.revision == old.revision && hold.clock != old.clock)
                || (hold.clock == old.clock
                    && hold
                        .clock
                        .elapsed(at)
                        .is_some_and(|time| time < old.elapsed)))
        {
            return Err(GpuFailure::Mismatch);
        }
        let result = self.stage_hold_mask(mesh, hold, at, image);
        if result.is_err() {
            self.clear_line();
        }
        result
    }

    fn stage_hold_mask(
        &mut self,
        mesh: &mut Mesh,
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
        };
        let old = self.hold.as_ref();
        let rebuild = old
            .and_then(|mask| mask.stamp)
            .is_none_or(|old| old.revision != stamp.revision);
        let resize = old.is_none_or(|mask| mask.image != image);
        if rebuild {
            if mesh.building()
                || hold.points.len() > ROUND_POINTS
                || hold.births.len() != hold.points.len()
                || hold.births.last().is_some_and(|&born| born > elapsed)
                || !hold.births.is_sorted()
            {
                return Err(GpuFailure::Mismatch);
            }
            mesh.hold_mask(hold.points, hold.births, hold.width)
                .map_err(|_| GpuFailure::Mismatch)?;
            if mesh.indices().is_empty() {
                self.clear_line();
                return Ok(());
            }
        }
        if resize {
            self.release_hold();
            let [width, height] = image;
            let most = self.device.limits().max_texture_dimension_2d;
            if width == 0 || height == 0 || width > most || height > most {
                return Err(GpuFailure::Size);
            }
            let bytes = u64::from(width)
                .checked_mul(u64::from(height))
                .and_then(|pixels| pixels.checked_mul(2 * u64::from(SAMPLES)))
                .and_then(|coverage| coverage.checked_add(PARAMS_BYTES))
                .ok_or(GpuFailure::Budget)?;
            self.reserve(bytes)?;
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
        }
        if rebuild {
            self.write_line_slot(mesh)?;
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
            &[VERTEX_LAYOUT],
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
    buffers: &[wgpu::VertexBufferLayout<'_>],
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
