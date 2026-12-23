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
const PLATE: u32 = 16u;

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
}

struct Sample {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(linear, sample) along: f32,
    @location(1) @interpolate(linear, sample) reveal: f32,
    @location(2) @interpolate(linear, sample) weight: f32,
    @location(3) @interpolate(flat, first) skip: f32,
    @location(4) @interpolate(flat, first) piece: u32,
    @location(5) @interpolate(flat, first) record: u32,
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
    var color = piece.color;
    // A colour track recolours the ink and only fades its backing.
    if r.dash.y > 0.0 {
        let over = select(r.over.xyz, piece.color.xyz, (piece.flags & (HALO | PLATE)) != 0u);
        color = vec4(over, r.over.w * piece.color.w);
    }
    let alpha = clamp(color.w * r.place.z, 0.0, 1.0);
    return vec4(color.xyz * alpha, alpha);
}

const RECOLOUR: u32 = 1u;
const FILLED: u32 = 2u;

// cell: x and y, then width and height, as u16 pairs; anchor: the first baseline's leftmost ink
// in primitive space; origin: that ink's column and the baseline's row in the cell, a u16 pair;
// alpha: the label's opacity; flags: RECOLOUR when an override recolours it, FILLED when its
// item's own fill backs it, the high half its raster scale in 8.8 fixed; ink: its 0xRRGGBB;
// behind: its halo's 0xRRGGBB and opacity's bits, zero without one, or the palette's two inks as
// 0xRRGGBB for a FILLED label, which has no halo.
struct Label {
    cell: vec2<u32>,
    anchor: vec2<f32>,
    origin: u32,
    alpha: f32,
    flags: u32,
    ink: u32,
    behind: vec2<u32>,
}

@group(1) @binding(0) var atlas: texture_2d<f32>;
@group(1) @binding(1) var bilinear: sampler;
@group(1) @binding(2) var<storage, read> labels: array<Label>;

struct Texel {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) @interpolate(flat, first) label: u32,
    @location(2) @interpolate(flat, first) record: u32,
    @location(3) @interpolate(flat, first) ink: vec3<f32>,
}

fn rgb(packed: u32) -> vec3<f32> {
    return unpack4x8unorm(packed).zyx;
}

// WCAG 2's relative luminance and contrast ratio of sRGB colours, as the scene's theme has them.
fn luminance(color: vec3<f32>) -> f32 {
    let curve = pow((color + 0.055) / 1.055, vec3(2.4));
    let linear = select(curve, color / 12.92, color <= vec3(0.04045));
    return dot(linear, vec3(0.2126, 0.7152, 0.0722));
}

fn contrast(a: vec3<f32>, b: vec3<f32>) -> f32 {
    let pair = vec2(luminance(a), luminance(b)) + 0.05;
    return max(pair.x, pair.y) / min(pair.x, pair.y);
}

// The ink of a label whose record's override paints the fill under it: its own where that reads
// at AA, otherwise whichever of the palette's two reads better.
fn ink_on(fill: vec3<f32>, l: Label) -> vec3<f32> {
    let own = rgb(l.ink);
    if contrast(own, fill) >= 4.5 {
        return own;
    }
    let a = rgb(l.behind.x);
    let b = rgb(l.behind.y);
    return select(a, b, contrast(b, fill) > contrast(a, fill));
}

// Six vertices a label: corners (0, 0), (1, 0), (0, 1), then (0, 1), (1, 0), (1, 1). The anchor
// goes through the record's pose and is rounded to a whole pixel, half up; the cell hangs from it
// upright, scaled by the pose's area over its raster scale, so a mirror or a turn moves a label
// and never flips it, and a cell rastered at the scale it draws at lands one texel a pixel.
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
    let zoom = sqrt(abs(r.pose.x * r.pose.w - r.pose.z * r.pose.y) * half.x * half.y);
    let scale = f32(l.flags >> 16u) / 256.0;
    let packed = vec4(l.cell.x & 0xFFFFu, l.cell.x >> 16u, l.cell.y & 0xFFFFu, l.cell.y >> 16u);
    let cell = vec4<f32>(packed);
    let origin = vec2(f32(l.origin & 0xFFFFu), f32(l.origin >> 16u));
    let pixel = snapped + zoom * (corner * cell.zw - origin) / scale;
    let uv = (cell.xy + corner * cell.zw) / vec2<f32>(textureDimensions(atlas));
    var ink = rgb(l.ink);
    if r.dash.y > 0.0 {
        ink = r.over.xyz;
        if (l.flags & FILLED) != 0u {
            ink = ink_on(r.over.xyz, l);
        }
    }
    let position = vec4(pixel.x / half.x - 1.0, 1.0 - pixel.y / half.y, 0.0, 1.0);
    return Texel(position, uv, index, record, ink);
}

// The atlas is premultiplied with the label's colour at full opacity, so one factor fades it; an
// override replaces the colour of a label without colour glyphs and fades every label. On its
// item's own fill, which the override paints, the label takes an ink that reads there instead. A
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
    if (l.flags & RECOLOUR) != 0u {
        let halo_alpha = bitcast<f32>(l.behind.y);
        if (l.flags & FILLED) == 0u && halo_alpha > 0.0 {
            let under = halo_alpha * texel.x;
            color = t.ink * texel.w + rgb(l.behind.x) * under;
            alpha = texel.w + under;
        } else if overridden {
            color = t.ink * texel.w;
        }
    }
    return vec4(color, alpha) * clamp(k, 0.0, 1.0);
}
