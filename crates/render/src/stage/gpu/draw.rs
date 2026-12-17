//! Drawing a frame's pictures into a target: the records written into the record buffer, then
//! per record one indexed draw and one draw of its labels, then the hold line's draw over them,
//! into a 4x multisampled image, resolved into the target.

use std::{fmt, mem::size_of};

use super::{Built, FORMAT, Gpu, GpuFailure, SAMPLES, Target, bytes, channels, label, scoped};
use crate::limits::{DASH, HALO, STAGE_RECORDS};
use crate::stage::{FrameBuf, LineBuf, Picture, Record};

/// Words per encoded record: four rows of four.
const RECORD_WORDS: usize = 16;
/// Bytes per encoded record.
pub(super) const RECORD_BYTES: usize = RECORD_WORDS * 4;
/// Words per encoded vertex: position, along, skip, reveal, weight, piece and fade. The one
/// owner of the vertex layout: the uploader, the budget and the pipeline all read it.
pub(super) const VERTEX_WORDS: usize = 8;
/// The vertex stride in bytes: `VERTEX_WORDS` of four.
#[expect(
    clippy::as_conversions,
    reason = "a stride of a few dozen bytes fits u64, and From isn't const"
)]
const VERTEX_STRIDE: u64 = (VERTEX_WORDS * size_of::<u32>()) as u64;
/// The hold line's vertex corners, in the order the shader reads them.
const CORNERS: [wgpu::VertexAttribute; 7] = wgpu::vertex_attr_array![
    0 => Float32x2, 1 => Float32, 2 => Float32, 3 => Float32, 4 => Float32, 5 => Uint32,
    6 => Float32
];
// The corners are laid end to end and fill the stride the uploader writes.
const _: () = {
    let (mut at, mut bytes) = (0, 0u64);
    while at < CORNERS.len() {
        assert!(CORNERS[at].offset == bytes, "corners are laid end to end");
        bytes += CORNERS[at].format.size();
        at += 1;
    }
    assert!(bytes == VERTEX_STRIDE, "the corners fill the vertex stride");
};
/// The hold line's record slot, past every slot a frame's pictures use.
#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "the record slots fit u32, and From isn't const"
)]
const LINE_AT: u32 = STAGE_RECORDS as u32;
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

/// A target's attachments: the multisampled colour, the multisampled stencil the hold line
/// draws through, and the resolved colour.
#[derive(Clone, Copy)]
pub(super) struct Views<'a> {
    pub samples: &'a wgpu::TextureView,
    pub stencil: &'a wgpu::TextureView,
    pub resolve: &'a wgpu::TextureView,
}

/// Where the drawing is looked at from is the drawing's: nothing.
impl fmt::Debug for View {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("View(..)")
    }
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
        let (first, records) = frame.span(pictures);
        self.stage_records(first, records, view, target.size())?;
        self.stage_line(frame.line(), target.size())?;
        let done = self.submitted + 1;
        let views = Views {
            samples: &target.samples,
            stencil: &target.stencil,
            resolve: &target.view,
        };
        let (encoder, drawn) = self.encode(views, frame, pictures, built, done);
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
        views: Views<'_>,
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
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: views.samples,
                    depth_slice: None,
                    resolve_target: Some(views.resolve),
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Discard,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: views.stencil,
                    depth_ops: None,
                    stencil_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(0),
                        store: wgpu::StoreOp::Discard,
                    }),
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.pipeline);
            for picture in pictures {
                let Some(built) = of(picture) else {
                    drawn.unbuilt += 1;
                    continue;
                };
                built.held.last.set(done);
                pass.set_bind_group(0, &built.bind, &[]);
                pass.set_vertex_buffer(0, built.vertices.slice(..));
                pass.set_index_buffer(built.indices.slice(..), wgpu::IndexFormat::Uint32);
                let mut any = false;
                for (at, record) in (picture.first..).zip(frame.records(picture)) {
                    let shown = record.opacity.is_finite()
                        && record.opacity > 0.0
                        && record.draw.is_finite();
                    if !shown {
                        continue;
                    }
                    let range = built.range(record).unwrap_or_default();
                    if !range.is_empty() {
                        pass.draw_indexed(range, 0, at..at + 1);
                        any = true;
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
            if self.line.len > 0 {
                pass.set_bind_group(0, &self.line.bind, &[]);
                pass.set_vertex_buffer(0, self.line.vertices.slice(..));
                pass.set_index_buffer(self.line.indices.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..self.line.len, 0, LINE_AT..LINE_AT + 1);
            }
        }
        (encoder, drawn)
    }

    /// Stages the hold line's record for an image of `image` pixels while the line draws. Its
    /// opacity word carries the fade clock the line's vertices read as `now`, and its blue the
    /// fade's length, which the shader reads as `FADE`: the one owner of both is the shell's.
    pub(super) fn stage_line(&self, line: &LineBuf, image: [u32; 2]) -> Result<(), GpuFailure> {
        if self.line.len == 0 {
            return Ok(());
        }
        let mut words = record_words(&LINE, PIXELS, image);
        words[RECORD_WORDS - 1] = whole(line.now());
        words[RECORD_WORDS - 2] = whole(line.fade());
        self.stage_words(LINE_AT, 1, words.into_iter())
    }

    /// Stages `records` for their slots from `first` on, as an upload stages its buffers.
    pub(super) fn stage_records(
        &self,
        first: u32,
        records: &[Record],
        view: View,
        image: [u32; 2],
    ) -> Result<(), GpuFailure> {
        let words = records
            .iter()
            .flat_map(|record| record_words(record, view, image));
        self.stage_words(first, records.len(), words)
    }

    /// Stages `words`, `count` records, for their slots from `first` on.
    fn stage_words(
        &self,
        first: u32,
        count: usize,
        words: impl Iterator<Item = u32>,
    ) -> Result<(), GpuFailure> {
        if count == 0 {
            return Ok(());
        }
        let size = bytes(count, RECORD_BYTES)?;
        let offset = u64::from(first) * bytes(1, RECORD_BYTES)?;
        let staged = scoped(&self.device, || {
            let mut staging = self.queue.write_buffer_with(
                &self.records,
                offset,
                wgpu::BufferSize::new(size)?,
            )?;
            let (slots, _) = staging.slice(..).into_chunks::<4>();
            slots.write_iter(words.map(u32::to_le_bytes));
            Some(())
        });
        self.staged(staged)
    }
}

/// A whole-millisecond count as the bit-cast `f32` the shader reads: the clock it reads as
/// `now`, and the fade's length it reads as `FADE`. Exact for any hold (under 2^24 ms, four
/// and a half hours).
#[expect(
    clippy::as_conversions,
    clippy::cast_precision_loss,
    reason = "a hold's whole milliseconds stay under the integers f32 holds exactly"
)]
fn whole(millis: u32) -> u32 {
    (millis as f32).to_bits()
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
            buffers: &[wgpu::VertexBufferLayout {
                array_stride: VERTEX_STRIDE,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &CORNERS,
            }],
        },
        primitive: wgpu::PrimitiveState::default(),
        // Each sample of the line blends once: a fragment that finds its sample already drawn
        // is dropped, so crossing strokes cannot stack one ink twice.
        depth_stencil: Some(wgpu::DepthStencilState {
            format: wgpu::TextureFormat::Stencil8,
            depth_write_enabled: Some(false),
            depth_compare: Some(wgpu::CompareFunction::Always),
            stencil: wgpu::StencilState {
                front: ONE_INK,
                back: ONE_INK,
                read_mask: 0xFF,
                write_mask: 0xFF,
            },
            bias: wgpu::DepthBiasState::default(),
        }),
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

/// A line fragment passes where its sample holds no ink yet, and leaves it inked: the first
/// fragment of a sample draws, every later one is dropped.
const ONE_INK: wgpu::StencilFaceState = wgpu::StencilFaceState {
    compare: wgpu::CompareFunction::Equal,
    fail_op: wgpu::StencilOperation::Keep,
    depth_fail_op: wgpu::StencilOperation::Keep,
    pass_op: wgpu::StencilOperation::IncrementWrap,
};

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

#[cfg(test)]
mod tests {
    use super::CORNERS;

    /// What the shader reads at a corner's location, as its WGSL type names it.
    fn kind(format: wgpu::VertexFormat) -> &'static str {
        match format {
            wgpu::VertexFormat::Float32x2 => "vec2<f32>",
            wgpu::VertexFormat::Float32 => "f32",
            wgpu::VertexFormat::Uint32 => "u32",
            other => panic!("no shader kind for {other:?}"),
        }
    }

    #[test]
    fn the_shader_reads_the_corners_the_pipeline_lays_out() {
        let source = include_str!("draw.wgsl");
        let corner = source
            .split("struct Corner {")
            .nth(1)
            .and_then(|rest| rest.split('}').next())
            .expect("the shader declares its Corner inputs");
        let read: Vec<(u32, String, String)> = corner
            .lines()
            .filter_map(|line| {
                let rest = line.trim().strip_prefix("@location(")?;
                let (at, rest) = rest.split_once(')')?;
                let (name, kind) = rest.trim().split_once(':')?;
                Some((
                    at.parse().expect("a location number"),
                    name.trim().to_owned(),
                    kind.trim().trim_end_matches(',').to_owned(),
                ))
            })
            .collect();
        assert_eq!(read.len(), CORNERS.len(), "one shader input per corner");
        for (corner, (at, name, reads)) in CORNERS.iter().zip(&read) {
            assert_eq!(
                corner.shader_location, *at,
                "`{name}` is at its own location"
            );
            assert_eq!(
                kind(corner.format),
                *reads,
                "`{name}` reads its corner's format"
            );
        }
    }
}
