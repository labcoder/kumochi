//! Drawing a frame's pictures into a target: the records written into the record buffer, then
//! per record one indexed draw and one draw of its labels, then the hold line's draw over them,
//! into a 4x multisampled image, resolved into the target.

use std::fmt;

use super::{Built, FORMAT, Gpu, GpuFailure, SAMPLES, Target, bytes, channels, label, scoped};
use crate::limits::{DASH, HALO, STAGE_RECORDS};
use crate::stage::{FrameBuf, Picture, Record};

/// Words per encoded record: four rows of four.
const RECORD_WORDS: usize = 16;
/// Bytes per encoded record.
pub(super) const RECORD_BYTES: usize = RECORD_WORDS * 4;
/// The hold line's record slot, past every slot a frame's pictures use.
#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "the record slots fit u32, and From isn't const"
)]
const LINE_AT: u32 = STAGE_RECORDS as u32;
/// The backing's record slot, past every slot a frame's pictures use and the hold line's.
#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "the record slots fit u32, and From isn't const"
)]
const BACKING_AT: u32 = STAGE_RECORDS as u32 + 1;
/// The hold line's record: drawn whole and opaque, its points in target pixels.
const LINE: Record = Record {
    object: 0,
    first: 0,
    count: 0,
    transform: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
    opacity: 1.0,
    draw: 1.0,
    color: None,
    flow: 0.0,
    paint_scale: 1.0,
};
/// The backing's instance: drawn whole and opaque like the hold line's, in stage pixels the
/// view scales.
const BACKING: Record = LINE;
/// A view in target pixels, as the hold line's points are.
const PIXELS: View = View {
    origin: [0.0, 0.0],
    scale: 1.0,
};

/// Where a frame's world lands in its target: a target pixel is `(world − origin) × scale`.
#[derive(Clone, Copy, PartialEq)]
pub struct View {
    /// The world point at the target's top left.
    pub origin: [f32; 2],
    /// Target pixels per world unit.
    pub scale: f32,
}

/// Where the drawing is looked at from is the drawing's: nothing.
impl fmt::Debug for View {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("View(..)")
    }
}

/// Draws every halo of `picture`'s records before any of their ink; whether any was drawn.
fn draw_halos(
    pass: &mut wgpu::RenderPass<'_>,
    frame: &FrameBuf,
    picture: &Picture,
    built: &Built,
) -> bool {
    let mut any = false;
    for (at, record) in (picture.first..).zip(frame.records(picture)) {
        let shown = record.opacity.is_finite() && record.opacity > 0.0 && record.draw.is_finite();
        if !shown {
            continue;
        }
        let Some(span) = built.span(record) else {
            continue;
        };
        for prim in span {
            let range = built.halo(prim);
            if !range.is_empty() {
                pass.draw_indexed(range, 0, at..at + 1);
                any = true;
            }
        }
    }
    any
}

/// What a draw issued for the pictures it was given: counts of commands, not of ink. It is
/// provisional, as a [`Built`] is: its commands were submitted with no error and no loss seen,
/// not confirmed on the GPU, which may still be drawing when the answer arrives. wgpu reports
/// nothing when a device is lost under a submission, so such a loss shows only once it is
/// latched, when every later call answers `Lost`. Nothing is presented.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Drawn {
    /// Pictures for which at least one draw was issued: a record with a range or a label, a
    /// positive finite opacity and a finite reveal. That proves no visible ink: a stroke-only
    /// picture at a reveal of 0 issues a draw and covers nothing.
    pub drawn: u32,
    /// Pictures whose geometry was given built but that issued no draw: empty ranges without
    /// labels, or opacity 0 or not finite.
    pub empty: u32,
    /// Pictures whose geometry wasn't given built.
    pub unbuilt: u32,
}

impl Gpu {
    /// Draws picture `picture` of `frame`, or every picture when none, into `target`: it is
    /// cleared, then each record draws its range in its pose through `view`, from the one of
    /// `built` of its picture's geometry. Records are read in place, by their place in the
    /// frame.
    ///
    /// # Errors
    /// [`GpuFailure::Mismatch`], before any GPU command, for a target or geometry of another
    /// device, a geometry none of the pictures shows, a picture the frame doesn't list or a
    /// record outside its geometry; [`GpuFailure::Refused`] when the GPU refuses the records'
    /// write or the submission; [`GpuFailure::Lost`] when the device is lost, before work, when
    /// the records' write is refused with no error to say why, or once it is submitted. Only a
    /// submission that passes is counted to retire what it reads. [`GpuFailure::Poisoned`] once
    /// the device is pinned, and for a submission refused while a surface is configured.
    pub fn draw(
        &mut self,
        target: &Target,
        frame: &FrameBuf,
        picture: Option<usize>,
        built: &[&Built],
        view: View,
    ) -> Result<Drawn, GpuFailure> {
        self.usable()?;
        if target.device != self.id {
            return Err(GpuFailure::Mismatch);
        }
        let pictures = self.pictures(frame, picture, built)?;
        self.stage_frame(frame, pictures, view, target.size())?;
        let done = self.submitted + 1;
        let (encoder, drawn) =
            self.encode(&target.samples, &target.view, frame, pictures, built, done);
        target.held.last.set(done);
        self.submit(Some(encoder))?;
        Ok(drawn)
    }

    /// Picture `picture` of `frame`, or every picture when none, once `built` is checked
    /// against them.
    ///
    /// # Errors
    /// [`GpuFailure::Mismatch`] for a geometry of another device or none of the pictures shows,
    /// a picture the frame doesn't list or a record outside its geometry.
    pub(super) fn pictures<'f>(
        &self,
        frame: &'f FrameBuf,
        picture: Option<usize>,
        built: &[&Built],
    ) -> Result<&'f [Picture], GpuFailure> {
        let pictures = match picture {
            Some(at) => frame.pictures().get(at..=at).ok_or(GpuFailure::Mismatch)?,
            None => frame.pictures(),
        };
        let of = |picture: &Picture| {
            built
                .iter()
                .find(|built| built.geometry == picture.geometry)
        };
        let foreign = built.iter().any(|built| {
            built.device != self.id || !pictures.iter().any(|p| p.geometry == built.geometry)
        });
        let outside = pictures.iter().any(|picture| {
            of(picture).is_some_and(|built| {
                frame
                    .records(picture)
                    .iter()
                    .any(|record| built.range(record).is_none())
            })
        });
        if foreign || outside {
            return Err(GpuFailure::Mismatch);
        }
        Ok(pictures)
    }

    /// One pass that clears `samples` and resolves into `resolve`, each record of `pictures`
    /// drawing its range from the one of `built` of its picture's geometry, marked read by
    /// submission `done`.
    pub(super) fn encode(
        &self,
        samples: &wgpu::TextureView,
        resolve: &wgpu::TextureView,
        frame: &FrameBuf,
        pictures: &[Picture],
        built: &[&Built],
        done: u64,
    ) -> (wgpu::CommandEncoder, Drawn) {
        let of = |picture: &Picture| {
            built
                .iter()
                .find(|built| built.geometry == picture.geometry)
        };
        let mut drawn = Drawn::default();
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        if let Some((mask, pipelines)) = self.active_hold() {
            mask.cover(&mut encoder, &self.line, pipelines, done);
        }
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: samples,
                    depth_slice: None,
                    resolve_target: Some(resolve),
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Discard,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.pipeline);
            // One plate a backed picture, drawn just under it unless it would cover an older
            // picture's card: a fallback placement may overlap, but its card must not hide the
            // ink it overlapped. `pictures` may be a slice of the frame's, so the first backed
            // picture before it sets the place.
            let first = pictures.first().map(|picture| picture.first);
            let mut plate = frame
                .pictures()
                .iter()
                .take_while(|listed| Some(listed.first) != first)
                .filter(|listed| listed.backing.is_some())
                .count();
            for picture in pictures {
                let under = picture.backing.map(|_| {
                    let at = plate;
                    plate += 1;
                    at
                });
                let Some(built) = of(picture) else {
                    drawn.unbuilt += 1;
                    continue;
                };
                if let Some((first, count)) = under
                    .filter(|_| frame.plate_draws(picture))
                    .and_then(|at| self.plates.get(at).copied().flatten())
                {
                    pass.set_bind_group(0, &self.backing.bind, &[]);
                    pass.set_vertex_buffer(0, self.backing.vertices.slice(..));
                    pass.set_index_buffer(
                        self.backing.indices.slice(..),
                        wgpu::IndexFormat::Uint32,
                    );
                    pass.draw_indexed(first..first + count, 0, BACKING_AT..BACKING_AT + 1);
                }
                built.held.last.set(done);
                pass.set_bind_group(0, &built.bind, &[]);
                pass.set_vertex_buffer(0, built.vertices.slice(..));
                pass.set_index_buffer(built.indices.slice(..), wgpu::IndexFormat::Uint32);
                // Every halo of the picture first: a later object's halo never paints over an
                // earlier object's ink, including when the objects came in different batches.
                let mut any = draw_halos(&mut pass, frame, picture, built);
                for (at, record) in (picture.first..).zip(frame.records(picture)) {
                    let shown = record.opacity.is_finite()
                        && record.opacity > 0.0
                        && record.draw.is_finite();
                    if !shown {
                        continue;
                    }
                    if let Some(ranges) = built.ink_ranges(record) {
                        for range in ranges {
                            pass.draw_indexed(range, 0, at..at + 1);
                            any = true;
                        }
                    }
                    if let Some((atlas, vertices)) = built.labels(record) {
                        pass.set_pipeline(&self.labels.pipeline);
                        pass.set_bind_group(1, atlas, &[]);
                        pass.draw(vertices, at..at + 1);
                        pass.set_pipeline(&self.pipeline);
                        any = true;
                    }
                }
                if any {
                    drawn.drawn += 1;
                } else {
                    drawn.empty += 1;
                }
            }
            self.draw_line(&mut pass);
        }
        (encoder, drawn)
    }

    fn draw_line(&self, pass: &mut wgpu::RenderPass<'_>) {
        if self.line.len == 0 {
            return;
        }
        if let Some((mask, pipelines)) = self.active_hold() {
            mask.composite(pass, pipelines);
        } else {
            pass.set_bind_group(0, &self.line.bind, &[]);
            pass.set_vertex_buffer(0, self.line.vertices.slice(..));
            pass.set_index_buffer(self.line.indices.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..self.line.len, 0, LINE_AT..LINE_AT + 1);
        }
    }

    /// Stages `pictures`' records, the hold line's record and the backing's for an image of
    /// `image` pixels through `view`: the one path a draw and a present both take, before an
    /// image is taken.
    pub(super) fn stage_frame(
        &self,
        frame: &FrameBuf,
        pictures: &[Picture],
        view: View,
        image: [u32; 2],
    ) -> Result<(), GpuFailure> {
        let mask = self.active_hold().map(|(mask, _)| mask);
        if mask.is_some_and(|mask| mask.image != image) {
            return Err(GpuFailure::Mismatch);
        }
        let (first, records) = frame.span(pictures);
        self.stage_records(first, records, view, image)?;
        if mask.is_none() {
            self.stage_line(image)?;
        }
        self.stage_backing(image, view)
    }

    /// Stages the hold line's record for an image of `image` pixels while the line draws.
    pub(super) fn stage_line(&self, image: [u32; 2]) -> Result<(), GpuFailure> {
        if self.line.len == 0 {
            return Ok(());
        }
        self.stage_records(LINE_AT, &[LINE], PIXELS, image)
    }

    /// Stages the backing's record for an image of `image` pixels while it draws, in stage
    /// pixels through `view`.
    pub(super) fn stage_backing(&self, image: [u32; 2], view: View) -> Result<(), GpuFailure> {
        if self.backing.len == 0 {
            return Ok(());
        }
        self.stage_records(BACKING_AT, &[BACKING], view, image)
    }

    /// Stages `records` for their slots from `first` on, as an upload stages its buffers.
    pub(super) fn stage_records(
        &self,
        first: u32,
        records: &[Record],
        view: View,
        image: [u32; 2],
    ) -> Result<(), GpuFailure> {
        if records.is_empty() {
            return Ok(());
        }
        let size = bytes(records.len(), RECORD_BYTES)?;
        let offset = u64::from(first) * bytes(1, RECORD_BYTES)?;
        let staged = scoped(&self.device, || {
            let mut staging = self.queue.write_buffer_with(
                &self.records,
                offset,
                wgpu::BufferSize::new(size)?,
            )?;
            let (slots, _) = staging.slice(..).into_chunks::<4>();
            slots.write_iter(
                records
                    .iter()
                    .flat_map(|record| record_words(record, view, image))
                    .map(u32::to_le_bytes),
            );
            Some(())
        });
        self.staged(staged)
    }
}

/// A record as the shader reads it: its pose taken to clip space through `view` and the
/// target's size, the origin subtracted once and then scaled; opacity, reveal and dash phase;
/// whether there is a colour override, the target's size for placing labels, and the override.
#[expect(
    clippy::as_conversions,
    clippy::cast_precision_loss,
    reason = "image sides stay within the device's texture limit, far under 2^24"
)]
fn record_words(record: &Record, view: View, [width, height]: [u32; 2]) -> [u32; RECORD_WORDS] {
    let [xx, xy, yx, yy, ex, ey] = record.transform;
    let [sx, sy] = [width as f32, height as f32].map(|side| 2.0 * view.scale / side);
    let [ox, oy] = view.origin;
    let period = DASH[0] + DASH[1];
    let phase = (1.0 - record.flow.rem_euclid(1.0)) * period;
    let (over, rgb, opacity) = record
        .color
        .map_or((0.0, 0, 1.0), |color| (1.0, color.rgb, color.opacity));
    let [red, green, blue] = channels(rgb);
    [
        sx * xx,
        -sy * xy,
        sx * yx,
        -sy * yy,
        sx * (ex - ox) - 1.0,
        1.0 - sy * (ey - oy),
        record.opacity,
        record.draw,
        phase,
        over,
        width as f32,
        height as f32,
        red,
        green,
        blue,
        opacity,
    ]
    .map(f32::to_bits)
}

/// The record buffer, its bind group layout, the pipeline every geometry draws with and the
/// one every label draws with.
pub(super) fn pipeline(
    device: &wgpu::Device,
    records_bytes: u64,
) -> (
    wgpu::Buffer,
    wgpu::BindGroupLayout,
    wgpu::RenderPipeline,
    label::Labels,
) {
    let records = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: records_bytes,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let storage = |binding, visibility| wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only: true },
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    };
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: None,
        entries: &[
            storage(0, wgpu::ShaderStages::VERTEX_FRAGMENT),
            storage(1, wgpu::ShaderStages::FRAGMENT),
        ],
    });
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: None,
        source: wgpu::ShaderSource::Wgsl(include_str!("draw.wgsl").into()),
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: None,
        bind_group_layouts: &[Some(&layout)],
        immediate_size: 0,
    });
    let constants = [
        ("ON", f64::from(DASH[0])),
        ("PERIOD", f64::from(DASH[0] + DASH[1])),
        ("GROW", f64::from(HALO)),
    ];
    let options = || wgpu::PipelineCompilationOptions {
        constants: &constants,
        zero_initialize_workgroup_memory: false,
    };
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: None,
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vertex"),
            compilation_options: options(),
            buffers: &[Some(super::VERTEX_LAYOUT)],
        },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState {
            count: SAMPLES,
            ..Default::default()
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fragment"),
            compilation_options: options(),
            targets: &[Some(wgpu::ColorTargetState {
                format: FORMAT,
                blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    });
    let labels = label::pipeline(device, &layout, &shader, options);
    (records, layout, pipeline, labels)
}

/// A geometry's bind group: the shared records and its own pieces.
pub(super) fn bind(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    records: &wgpu::Buffer,
    pieces: &wgpu::Buffer,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: records.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: pieces.as_entire_binding(),
            },
        ],
    })
}
