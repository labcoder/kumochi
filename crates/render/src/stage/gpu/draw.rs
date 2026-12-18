//! Drawing a frame's pictures into a target: the records written into the record buffer, then
//! per record one indexed draw and one draw of its labels, then the hold line's draw over them,
//! into a 4x multisampled image, resolved into the target.

use std::{fmt, mem::size_of};

use super::{
    Built, FORMAT, Gpu, GpuFailure, Mask, SAMPLES, Target, bytes, channels, label, scoped,
};
use crate::limits::{DASH, HALO, STAGE_RECORDS};
use crate::stage::{FrameBuf, Picture, Record, mesh::HOLD_LINE};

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

/// What a pass draws into: the target's samples, the view they resolve into, the hold line's
/// coverage mask, and, in the two-band layout, the full-size image the bands are copied into.
#[derive(Clone, Copy)]
pub(super) struct Attached<'a> {
    pub samples: &'a wgpu::TextureView,
    pub resolve: &'a wgpu::TextureView,
    pub mask: &'a Mask,
    /// The two-band layout: the full-size image each band is copied into and the one reusable
    /// half-height texture it resolves through first.
    pub bands: Option<Bands<'a>>,
}

/// The two-band layout's shared pieces.
#[derive(Clone, Copy)]
pub(super) struct Bands<'a> {
    /// The full-size 1x image the bands are copied into.
    pub output: &'a wgpu::Texture,
    /// The one reusable half-height 1x texture.
    pub resolve: &'a wgpu::Texture,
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
        self.stage_line(target.size())?;
        let done = self.submitted + 1;
        let attached = Attached {
            samples: &target.samples,
            resolve: target.band.as_ref().map_or(&target.view, |(_, view)| view),
            mask: &target.mask,
            bands: target.band.as_ref().map(|(texture, _)| Bands {
                output: &target.image,
                resolve: texture,
            }),
        };
        let (encoder, drawn) = self.encode(attached, frame, pictures, built, done);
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

    /// The mask pass, when the line draws, then one colour pass a band that clears the target,
    /// draws the pictures and the line's coverage over them, and resolves; in the two-band
    /// layout each band's resolve is copied into its rows of the full-size output.
    #[expect(
        clippy::too_many_lines,
        reason = "one encoder: a band's mask, colour pass and copy read in the order they run"
    )]
    pub(super) fn encode(
        &self,
        attached: Attached<'_>,
        frame: &FrameBuf,
        pictures: &[Picture],
        built: &[&Built],
        done: u64,
    ) -> (wgpu::CommandEncoder, Drawn) {
        let Attached {
            samples,
            resolve,
            mask,
            bands,
        } = attached;
        let [width, height] = mask.image;
        let rows = mask.size[1];
        let ink = self.ink_box(mask.image);
        let draws_line = self.line.len > 0 && ink[0] < ink[2] && ink[1] < ink[3];
        let of = |picture: &Picture| {
            built
                .iter()
                .find(|built| built.geometry == picture.geometry)
        };
        let mut drawn = Drawn::default();
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        let count = bands.map_or(1, |_| 2);
        for band in 0..count {
            let top = band * rows;
            let band_rows = rows.min(height.saturating_sub(top));
            if band_rows == 0 {
                break;
            }
            let shifted = bands.is_some();
            let local = band_rect(ink, top, band_rows);
            if draws_line && let Some([x, y, across, down]) = local {
                self.cover_mask(
                    &mut encoder,
                    mask,
                    shifted.then_some(top),
                    [x, y, across, down],
                );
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
                // A band draws the image's own coordinates, shifted up by its rows; the
                // ordinary layout is the first band of the whole image.
                if shifted {
                    pass.set_viewport(0.0, -side(top), side(width), side(height), 0.0, 1.0);
                }
                pass.set_pipeline(&self.pipeline);
                for picture in pictures {
                    let Some(built) = of(picture) else {
                        if band == 0 {
                            drawn.unbuilt += 1;
                        }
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
                    if band == 0 {
                        if any {
                            drawn.drawn += 1;
                        } else {
                            drawn.empty += 1;
                        }
                    }
                }
                if draws_line && let Some([x, y, across, down]) = local {
                    pass.set_pipeline(&self.composite);
                    pass.set_bind_group(0, &mask.cover, &[]);
                    // The composite reads the mask in its own pixels: the band's, not the
                    // shifted image's.
                    if shifted {
                        pass.set_viewport(0.0, 0.0, side(width), side(rows), 0.0, 1.0);
                    }
                    pass.set_scissor_rect(x, y, across, down);
                    pass.draw(0..3, 0..1);
                }
            }
            if let Some(bands) = bands {
                encoder.copy_texture_to_texture(
                    bands.resolve.as_image_copy(),
                    wgpu::TexelCopyTextureInfo {
                        texture: bands.output,
                        mip_level: 0,
                        origin: wgpu::Origin3d { x: 0, y: top, z: 0 },
                        aspect: wgpu::TextureAspect::All,
                    },
                    wgpu::Extent3d {
                        width,
                        height: band_rows,
                        depth_or_array_layers: 1,
                    },
                );
            }
        }
        (encoder, drawn)
    }

    /// One mask pass, for a band `top` rows down: the line's mesh into `mask`, the core in R
    /// and the rim in G, scissored to the band's ink, keeping the strongest of each. A band's
    /// viewport is shifted so the mesh keeps its full-image coordinates.
    fn cover_mask(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        mask: &Mask,
        shift: Option<u32>,
        [x, y, width, height]: [u32; 4],
    ) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: None,
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &mask.view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.mask);
        pass.set_bind_group(0, &self.line.bind, &[]);
        pass.set_vertex_buffer(0, self.line.vertices.slice(..));
        pass.set_index_buffer(self.line.indices.slice(..), wgpu::IndexFormat::Uint32);
        if let Some(top) = shift {
            let [across, down] = mask.image;
            pass.set_viewport(0.0, -side(top), side(across), side(down), 0.0, 1.0);
        }
        pass.set_scissor_rect(x, y, width, height);
        pass.draw_indexed(0..self.line.len, 0, LINE_AT..LINE_AT + 1);
    }

    /// The line's ink extent in image pixels, whole and inside `image`: x low, y low, x high,
    /// y high.
    fn ink_box(&self, image: [u32; 2]) -> [u32; 4] {
        let [width, height] = image;
        let [x0, y0, x1, y1] = self.line.span;
        let low = [x0, y0].map(|at| pixel(at.floor().max(0.0)));
        let high = [x1, y1].map(|at| pixel(at.ceil().max(0.0)));
        [
            low[0].min(width),
            low[1].min(height),
            high[0].min(width),
            high[1].min(height),
        ]
    }

    /// Stages the hold line's record for an image of `image` pixels while the line draws. Its
    /// opacity word carries the fade clock the line's vertices read as `now`, and its blue the
    /// fade's length, which the shader reads as `FADE`: the one owner of both is the shell's.
    pub(super) fn stage_line(&self, image: [u32; 2]) -> Result<(), GpuFailure> {
        if self.line.len == 0 {
            return Ok(());
        }
        let mut words = record_words(&LINE, PIXELS, image);
        words[RECORD_WORDS - 1] = whole(self.line.now);
        words[RECORD_WORDS - 2] = whole(self.line.fade);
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

/// A colour packed as the composite's shader unpacks it: red in the low byte, then green, blue
/// and opaque.
fn packed(rgb: u32) -> u32 {
    let [_, red, green, blue] = rgb.to_be_bytes();
    u32::from_le_bytes([red, green, blue, 0xFF])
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

#[expect(
    clippy::as_conversions,
    clippy::cast_precision_loss,
    reason = "a target's pixel counts stay far under the integers f32 holds exactly"
)]
fn side(pixels: u32) -> f32 {
    pixels as f32
}

#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "clamped to a target's pixel count, which u32 holds"
)]
fn pixel(at: f32) -> u32 {
    at as u32
}

/// `ink`'s part in the band `top` rows down, in the band's own coordinates: x, y, width and
/// height; none when either side is empty.
fn band_rect(ink: [u32; 4], top: u32, rows: u32) -> Option<[u32; 4]> {
    let [x0, y0, x1, y1] = ink;
    let low = y0.max(top);
    let high = y1.min(top.saturating_add(rows));
    (x0 < x1 && low < high).then(|| [x0, low - top, x1 - x0, high - low])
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

/// What every geometry draws with: the record buffer, its layout, the ink pipeline, the mask
/// pipeline that keeps the hold line's coverage, the composite's layout and pipeline, and the
/// labels' pipeline.
pub(super) struct Pipelines {
    pub records: wgpu::Buffer,
    pub layout: wgpu::BindGroupLayout,
    pub ink: wgpu::RenderPipeline,
    pub mask: wgpu::RenderPipeline,
    pub cover: wgpu::BindGroupLayout,
    pub composite: wgpu::RenderPipeline,
    pub labels: label::Labels,
}

pub(super) fn pipeline(device: &wgpu::Device, records_bytes: u64) -> Pipelines {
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
    let [core, rim] = HOLD_LINE.map(|(rgb, _)| f64::from(packed(rgb)));
    // Every pipeline gets them all: an entry point that ignores one costs nothing, and a
    // module-level override is never left without a value.
    let constants = [
        ("ON", f64::from(DASH[0])),
        ("PERIOD", f64::from(DASH[0] + DASH[1])),
        ("GROW", f64::from(HALO)),
        ("CORE", core),
        ("RIM", rim),
    ];
    let options = || wgpu::PipelineCompilationOptions {
        constants: &constants,
        zero_initialize_workgroup_memory: false,
    };
    let corners = [wgpu::VertexBufferLayout {
        array_stride: VERTEX_STRIDE,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &CORNERS,
    }];
    let target = |format, blend| {
        Some(wgpu::ColorTargetState {
            format,
            blend: Some(blend),
            write_mask: wgpu::ColorWrites::ALL,
        })
    };
    let ink = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: None,
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vertex"),
            compilation_options: options(),
            buffers: &corners,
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
            targets: &[target(
                FORMAT,
                wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING,
            )],
        }),
        multiview_mask: None,
        cache: None,
    });
    let (mask, cover, composite) = coverage(device, &shader, &pipeline_layout, &constants);
    let labels = label::pipeline(device, &layout, &shader, options);
    Pipelines {
        records,
        layout,
        ink,
        mask,
        cover,
        composite,
        labels,
    }
}

/// The line's coverage: the mask pipeline, and the composite's layout and pipeline that
/// resolves it once a sample.
fn coverage(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    pipeline_layout: &wgpu::PipelineLayout,
    constants: &[(&str, f64)],
) -> (
    wgpu::RenderPipeline,
    wgpu::BindGroupLayout,
    wgpu::RenderPipeline,
) {
    let options = || wgpu::PipelineCompilationOptions {
        constants,
        zero_initialize_workgroup_memory: false,
    };
    let corners = [wgpu::VertexBufferLayout {
        array_stride: VERTEX_STRIDE,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &CORNERS,
    }];
    let target = |format, blend| {
        Some(wgpu::ColorTargetState {
            format,
            blend: Some(blend),
            write_mask: wgpu::ColorWrites::ALL,
        })
    };
    // The coverage mask keeps the strongest of each channel: max ignores the factors.
    let keep = wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::One,
        dst_factor: wgpu::BlendFactor::One,
        operation: wgpu::BlendOperation::Max,
    };
    let mask = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: None,
        layout: Some(pipeline_layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vertex"),
            compilation_options: options(),
            buffers: &corners,
        },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState {
            count: SAMPLES,
            ..Default::default()
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("mask"),
            compilation_options: options(),
            targets: &[target(
                wgpu::TextureFormat::Rg8Unorm,
                wgpu::BlendState {
                    color: keep,
                    alpha: keep,
                },
            )],
        }),
        multiview_mask: None,
        cache: None,
    });
    let cover = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: None,
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: true,
            },
            count: None,
        }],
    });
    let composite = composited(device, shader, &cover, constants);
    (mask, cover, composite)
}

/// The composite's pipeline: a triangle over the screen, scissored to the mask's box, one
/// resolved ink a sample.
fn composited(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    cover: &wgpu::BindGroupLayout,
    colours: &[(&str, f64)],
) -> wgpu::RenderPipeline {
    let options = || wgpu::PipelineCompilationOptions {
        constants: colours,
        zero_initialize_workgroup_memory: false,
    };
    let cover_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: None,
        bind_group_layouts: &[Some(cover)],
        immediate_size: 0,
    });
    let target = |format, blend| {
        Some(wgpu::ColorTargetState {
            format,
            blend: Some(blend),
            write_mask: wgpu::ColorWrites::ALL,
        })
    };
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: None,
        layout: Some(&cover_layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("cover_vertex"),
            compilation_options: options(),
            buffers: &[],
        },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState {
            count: SAMPLES,
            ..Default::default()
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("cover_fragment"),
            compilation_options: options(),
            targets: &[target(
                FORMAT,
                wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING,
            )],
        }),
        multiview_mask: None,
        cache: None,
    })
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

#[cfg(test)]
mod tests {
    use super::{CORNERS, band_rect};

    /// A band keeps only its own rows of the ink, in the band's coordinates, and has none where
    /// the ink misses it.
    #[test]
    fn a_band_keeps_only_its_rows_of_the_ink() {
        assert_eq!(band_rect([2, 1, 6, 4], 0, 3), Some([2, 1, 4, 2]));
        assert_eq!(band_rect([2, 1, 6, 4], 3, 2), Some([2, 0, 4, 1]));
        assert_eq!(band_rect([2, 4, 6, 6], 0, 3), None);
        assert_eq!(band_rect([2, 0, 6, 3], 3, 2), None, "an empty height");
    }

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
