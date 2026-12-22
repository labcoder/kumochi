struct Piece {
    color: vec4<f32>,
    radius: f32,
    flags: u32,
    pad: vec2<u32>,
}

@group(0) @binding(0) var<uniform> hold: vec4<u32>;
@group(0) @binding(1) var<storage, read> pieces: array<Piece>;
@group(0) @binding(2) var coverage: texture_multisampled_2d<f32>;

struct Sample {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(linear, sample) offset: vec2<f32>,
    @location(1) @interpolate(linear, sample) alpha: f32,
    @location(2) @interpolate(flat) layer: u32,
}

@vertex
fn mask_vertex(
    @location(0) at: vec2<f32>,
    @location(1) along: f32,
    @location(2) skip: f32,
    @location(3) birth: f32,
    @location(5) layer: u32,
) -> Sample {
    let clip = at / vec2<f32>(hold.xy) * vec2(2.0, -2.0) + vec2(-1.0, 1.0);
    let age = hold.z - min(hold.z, u32(birth));
    let remaining = hold.w - min(hold.w, age);
    let alpha_byte = (remaining * 255u + hold.w / 2u) / hold.w;
    return Sample(vec4(clip, 0.0, 1.0), vec2(along, skip), f32(alpha_byte) / 255.0, layer);
}

@fragment
fn mask_fragment(s: Sample) -> @location(0) vec2<f32> {
    let radius = pieces[s.layer].radius;
    let inside = dot(s.offset, s.offset) <= radius * radius;
    let alpha = select(0.0, s.alpha, inside);
    return select(vec2(0.0, alpha), vec2(alpha, 0.0), s.layer == 0u);
}

@vertex
fn paint_vertex(@builtin(vertex_index) at: u32) -> @builtin(position) vec4<f32> {
    return vec4(f32(at & 1u) * 4.0 - 1.0, f32(at >> 1u) * 4.0 - 1.0, 0.0, 1.0);
}

@fragment
fn paint_fragment(
    @builtin(position) at: vec4<f32>,
    @builtin(sample_index) sample: u32,
) -> @location(0) vec4<f32> {
    let ink = textureLoad(coverage, vec2<i32>(at.xy), sample).rg;
    let rim = max(ink.g - ink.r, 0.0);
    let color = pieces[0].color.rgb * ink.r + pieces[1].color.rgb * rim;
    return vec4(color, max(ink.r, ink.g));
}
