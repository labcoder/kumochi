// One pass: each record's range of its geometry, posed in the vertex stage and painted per
// sample in the fragment stage, so a reveal's or a dash's end is antialiased like an edge; then
// the record's labels, upright on whole pixels, from the geometry's atlas.

override ON: f32;
override PERIOD: f32;
override GROW: f32;

const DASHED: u32 = 1u;
const REVEALED: u32 = 2u;
const RETRACE: u32 = 4u;
const HALO: u32 = 8u;
const UNDER: u32 = 16u;

// pose: a, b, c, d to clip space; place: e, f, opacity, draw; dash: phase, override, the
// target's width and height; over: the override's red, green, blue and opacity.
struct Record {
    pose: vec4<f32>,
    place: vec4<f32>,
    dash: vec4<f32>,
    over: vec4<f32>,
}

struct Piece {
    color: vec4<f32>,
    length: f32,
    flags: u32,
    pad: vec2<u32>,
}

@group(0) @binding(0) var<storage, read> records: array<Record>;
@group(0) @binding(1) var<storage, read> pieces: array<Piece>;

struct Corner {
    @location(0) at: vec2<f32>,
    @location(1) along: f32,
    @location(2) skip: f32,
    @location(3) reveal: f32,
    @location(4) weight: f32,
    @location(5) piece: u32,
    // Milliseconds from the hold line's start, -1 off it.
    @location(6) born: f32,
}

struct Sample {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(linear, sample) along: f32,
    @location(1) @interpolate(linear, sample) reveal: f32,
    @location(2) @interpolate(linear, sample) weight: f32,
    @location(3) @interpolate(flat, first) skip: f32,
    @location(4) @interpolate(flat, first) piece: u32,
    @location(5) @interpolate(flat, first) record: u32,
    @location(6) @interpolate(linear, sample) fade: f32,
}

// The hold line's fade at a point born `born` milliseconds into it, `now` milliseconds in, over
// `fade` milliseconds: the same whole-millisecond formula shell-core's alpha repeats, so the
// picture and the release agree. Every vertex off the line is born at -1 and draws whole.
fn faded(born: f32, now: f32, fade: u32) -> f32 {
    if born < 0.0 {
        return 1.0;
    }
    let began = u32(born);
    let at = u32(now);
    let age = min(select(0u, at - began, at >= began), fade);
    let left = fade - age;
    return f32((left * 255u + fade - 1u) / fade) / 255.0;
}

@vertex
fn vertex(corner: Corner, @builtin(instance_index) record: u32) -> Sample {
    let r = records[record];
    let at = vec2(
        r.pose.x * corner.at.x + r.pose.z * corner.at.y + r.place.x,
        r.pose.y * corner.at.x + r.pose.w * corner.at.y + r.place.y,
    );
    return Sample(
        vec4(at, 0.0, 1.0),
        corner.along,
        corner.reveal,
        corner.weight,
        corner.skip,
        corner.piece,
        record,
        faded(corner.born, r.over.w, u32(r.over.z)),
    );
}

@fragment
fn fragment(s: Sample) -> @location(0) vec4<f32> {
    let r = records[s.record];
    let piece = pieces[s.piece];
    let draw = r.place.w;
    let distance = s.along + s.skip;
    let dashed = (piece.flags & DASHED) != 0u;
    // A full reveal draws whole and an empty one nothing, without comparing.
    if (piece.flags & REVEALED) != 0u {
        if draw <= 0.0 {
            discard;
        }
        if draw < 1.0 {
            let stroke = piece.length > 0.0;
            if select(s.reveal > draw * s.weight, distance > draw * piece.length, stroke) {
                discard;
            }
        }
    }
    if dashed {
        // A halo's dash runs GROW past each end of its ink's, so every dash end is haloed.
        let grow = select(0.0, GROW, (piece.flags & HALO) != 0u);
        let at = distance + r.dash.x + grow;
        if at - PERIOD * floor(at / PERIOD) >= ON + 2.0 * grow {
            discard;
        }
    }
    if (piece.flags & RETRACE) != 0u && draw >= 1.0 && !dashed {
        discard;
    }
    // The hold line's edge leaves every sample its core covers, so one sample blends one ink:
    // its `reveal` is its distance from the path over the core's half width, and the core draws
    // first.
    if (piece.flags & UNDER) != 0u && abs(s.reveal) <= 1.0 {
        discard;
    }
    var color = piece.color;
    // A colour track recolours the ink and only fades its halo.
    if r.dash.y > 0.0 {
        let over = select(r.over.xyz, piece.color.xyz, (piece.flags & HALO) != 0u);
        color = vec4(over, r.over.w * piece.color.w);
    }
    let alpha = clamp(color.w * r.place.z * s.fade, 0.0, 1.0);
    return vec4(color.xyz * alpha, alpha);
}

// The hold line's coverage, for the mask: the core's ink in R and the rim's in G, max-blended,
// so any number of fragments at a sample leave the strongest of each. Nothing is discarded:
// the whole rim footprint is kept, and a fragment that draws nothing carries zero.
@fragment
fn mask(s: Sample) -> @location(0) vec2<f32> {
    let r = records[s.record];
    let piece = pieces[s.piece];
    let alpha = clamp(piece.color.w * r.place.z * s.fade, 0.0, 1.0);
    if (piece.flags & UNDER) != 0u {
        return vec2(0.0, alpha);
    }
    return vec2(alpha, 0.0);
}

// The mask's box in target pixels, then the core's colour and the rim's, premultiplied.
struct Cover {
    box: vec4<f32>,
    core: vec4<f32>,
    rim: vec4<f32>,
}

@group(0) @binding(0) var coverage: texture_multisampled_2d<f32>;
@group(0) @binding(1) var<uniform> cover: Cover;

// One triangle over the screen: the mask's box is the scissor.
@vertex
fn cover_vertex(@builtin(vertex_index) at: u32) -> @builtin(position) vec4<f32> {
    return vec4(f32(at & 1u) * 4.0 - 1.0, f32(at >> 1u) * 4.0 - 1.0, 0.0, 1.0);
}

// One composite a sample: the strongest core if the core covers it, otherwise the strongest
// rim, so two partial layers never add up. The pass's resolve averages the samples after.
@fragment
fn cover_fragment(
    @builtin(position) at: vec4<f32>,
    @builtin(sample_index) sample: u32,
) -> @location(0) vec4<f32> {
    let pixel = vec2<i32>(at.xy) - vec2<i32>(cover.box.xy);
    let ink = textureLoad(coverage, pixel, sample);
    if ink.r > 0.0 {
        return cover.core * ink.r;
    }
    return cover.rim * ink.g;
}

// cell: x and y, then width and height, as u16 pairs; anchor: the first baseline's leftmost ink
// in primitive space; origin: that ink's column and the baseline's row in the cell, a u16 pair;
// alpha: the label's opacity; recolour: 1 when an override recolours it; ink: its 0xRRGGBB;
// halo, halo_alpha: its halo's 0xRRGGBB and opacity, zero without one.
struct Label {
    cell: vec2<u32>,
    anchor: vec2<f32>,
    origin: u32,
    alpha: f32,
    recolour: u32,
    ink: u32,
    halo: u32,
    halo_alpha: f32,
}

@group(1) @binding(0) var atlas: texture_2d<f32>;
@group(1) @binding(1) var bilinear: sampler;
@group(1) @binding(2) var<storage, read> labels: array<Label>;

struct Texel {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) @interpolate(flat, first) label: u32,
    @location(2) @interpolate(flat, first) record: u32,
}

// Six vertices a label: corners (0, 0), (1, 0), (0, 1), then (0, 1), (1, 0), (1, 1). The anchor
// goes through the record's pose and is rounded to a whole pixel, half up; the cell hangs from it
// upright, scaled by the pose's area, so a mirror or a turn moves a label and never flips it.
@vertex
fn label_vertex(@builtin(vertex_index) at: u32, @builtin(instance_index) record: u32) -> Texel {
    let r = records[record];
    let index = at / 6u;
    let l = labels[index];
    let corner = vec2(f32((0x32u >> (at % 6u)) & 1u), f32((0x2Cu >> (at % 6u)) & 1u));
    let half = r.dash.zw * 0.5;
    let clip = vec2(
        r.pose.x * l.anchor.x + r.pose.z * l.anchor.y + r.place.x,
        r.pose.y * l.anchor.x + r.pose.w * l.anchor.y + r.place.y,
    );
    let snapped = floor(vec2(clip.x + 1.0, 1.0 - clip.y) * half + 0.5);
    // shortcut: the atlas is rastered at 96 dpi, so any zoom but 1, a display scale's included,
    // stretches it bilinearly; raster at the display scale if that loses to GPUI's text there.
    let zoom = sqrt(abs(r.pose.x * r.pose.w - r.pose.z * r.pose.y) * half.x * half.y);
    let packed = vec4(l.cell.x & 0xFFFFu, l.cell.x >> 16u, l.cell.y & 0xFFFFu, l.cell.y >> 16u);
    let cell = vec4<f32>(packed);
    let origin = vec2(f32(l.origin & 0xFFFFu), f32(l.origin >> 16u));
    let pixel = snapped + zoom * (corner * cell.zw - origin);
    let uv = (cell.xy + corner * cell.zw) / vec2<f32>(textureDimensions(atlas));
    return Texel(vec4(pixel.x / half.x - 1.0, 1.0 - pixel.y / half.y, 0.0, 1.0), uv, index, record);
}

// The atlas is premultiplied with the label's colour at full opacity, so one factor fades it; an
// override replaces the colour of a label without colour glyphs and fades every label. A
// recolourable label with a halo is coverage instead, its ink in alpha and the halo under that
// ink in red, painted here in its own colour, or an override's, and the halo's. A label with
// colour glyphs has its halo already under it.
@fragment
fn label_fragment(t: Texel) -> @location(0) vec4<f32> {
    let r = records[t.record];
    let l = labels[t.label];
    let texel = textureSample(atlas, bilinear, t.uv);
    var color = texel.xyz;
    var alpha = texel.w;
    var k = l.alpha * r.place.z;
    let overridden = r.dash.y > 0.0;
    if overridden {
        k = k * r.over.w;
    }
    if l.recolour != 0u {
        if l.halo_alpha > 0.0 {
            let ink = select(unpack4x8unorm(l.ink).zyx, r.over.xyz, overridden);
            let under = l.halo_alpha * texel.x;
            color = ink * texel.w + unpack4x8unorm(l.halo).zyx * under;
            alpha = texel.w + under;
        } else if overridden {
            color = r.over.xyz * texel.w;
        }
    }
    return vec4(color, alpha) * clamp(k, 0.0, 1.0);
}
