// Kumo's one drawing: a soft cloud of four ellipsoids and, while he thinks, a fifth, with pill eyes,
// light moving through mist inside him, a shadow and rain under him, and the trail's three puffs.
// It has no texture, clock or colour of its own: the pose is the presenter's (kumo.rs) and the
// colours are the palette's (palette.rs), so a still pose is drawn once and another palette needs no
// new program. Points are the view box's, y down; body units put the floor at 0 with y up.

struct Uniforms {
  w: array<vec4f, 44>, // the pose, the placement and his colours, in the order below
}

// The pose's words in `w`, as `Form::packed` orders them. The two eyes have one gaze and size.
const POSE: i32 = 0;   // Working's sweep phase (sin, cos); lift; opacity
const EYE_L: i32 = 1;  // the gaze's offset x, y; half width, half height
const LID_L: i32 = 2;  // each eye's lid, droop, smile
const DRIFT: i32 = 3;  // Thinking's orbit phase; smoke phase; the lids' bend (positive down)
const GATHER: i32 = 4; // Thinking's three weights; the header's share by Day, -1 by Dusk
const LIGHT: i32 = 5;  // the inner light's colour and strength
const GLOW: i32 = 6;   // its centre x, y and radius; the puffs' rim
const FX: i32 = 7;     // grey mix, mouth, rain, the rain's seconds
// The placement's, as `Place::packed` orders them.
const K: i32 = 8;      // floor centre x, y in the box; points per body unit; native elapsed seconds (0 on paced frames)
const TURN: i32 = 9;   // sine of yaw and pitch; the mist's phase (radians); the blend toward Overcast
const PUFF: i32 = 10;  // the trail's three puffs, each: floor centre x, y; points per unit; alpha
const MOTION: i32 = 13; // bob phase, pulse weight and whether the eyes follow the orbit
const PALETTE: i32 = 14; // the look's colours, then the ground, by the names palette.rs puts before this source

const KEY: vec3f = vec3f(-0.4511, 0.7018, 0.5514);

fn tone(i: i32) -> vec3f { return uniforms.w[PALETTE + i].rgb; }
fn sq(x: f32) -> f32 { return x * x; }
fn smin(a: f32, b: f32, k: f32) -> f32 { let h = max(k - abs(a - b), 0.0) / k; return min(a, b) - h * h * k * 0.25; }
fn smax(a: f32, b: f32, k: f32) -> f32 { return -smin(-a, -b, k); }
fn sd_box(p: vec2f, b: vec2f, r: f32) -> f32 { let q = abs(p) - b + r; return length(max(q, vec2f(0.0))) + min(max(q.x, q.y), 0.0) - r; }
// 1 before `a`, 0 after `b`.
fn fade(a: f32, b: f32, x: f32) -> f32 { return 1.0 - smoothstep(a, b, x); }

const PI = 3.141592653589793;
const TAU = 2.0 * PI;

fn bump(t: f32, a: f32, b: f32, c: f32) -> f32 {
  return smoothstep(a, b, t) * fade(b, c, t);
}

fn advance(pair: vec2f, angle: f32) -> vec2f {
  return pair * cos(angle) + vec2f(pair.y, -pair.x) * sin(angle);
}

fn thought() -> vec2f {
  return advance(uniforms.w[DRIFT].xy, (TAU * 0.49) * (uniforms.w[K].w % 100.0));
}

fn lap_time() -> f32 {
  return (uniforms.w[TURN].z * (17.5 / TAU) + uniforms.w[K].w % 17.5) % 17.5;
}

fn smoke(i: i32, seconds: f32) -> vec4f {
  let first = uniforms.w[PUFF];
  let last = uniforms.w[PUFF + 2];
  let t = fract(uniforms.w[DRIFT].z + (seconds % 21.0) / 0.84 + 0.5) - 0.5;
  let advance = (last.xyz - first.xyz) * (0.5 * t);
  let bend = 0.5 * (1.0 - cos(PI * t));
  let sway = (uniforms.w[PUFF + 1].xyz - (first.xyz + last.xyz) * 0.5) * bend;
  let puff = uniforms.w[PUFF + i];
  let alpha = select(1.0, fade(0.0, 0.5, abs(t)), i == select(2, 0, t < 0.0));
  return vec4f(puff.xyz + advance + select(sway, -sway, i == 1), puff.w * alpha);
}

// The icon's silhouette: a base and three lobes, 1 unit is half the icon's width.
fn sd_body_k(p: vec2f, k: f32, kf: f32) -> f32 {
  var d = sd_box(p - vec2f(0.01, 0.19), vec2f(0.56, 0.19), 0.02);
  d = smin(d, length(p - vec2f(-0.542, 0.365)) - 0.365, k);
  d = smin(d, length(p - vec2f(-0.021, 0.542)) - 0.542, k);
  d = smin(d, length(p - vec2f(0.5625, 0.333)) - 0.354, k);
  return smax(d, -p.y, kf);
}
fn sd_body(p: vec2f) -> f32 { return sd_body_k(p, 0.05, 0.03); }
// The same body with its creases melted, so the light rolls over the lobes without seams.
fn sd_soft(p: vec2f) -> f32 { return sd_body_k(p, 0.3, 0.16); }

// `c` over `a` at `cover`, which a light stronger than 1 can push past it.
fn over(a: vec4f, c: vec3f, cover: f32) -> vec4f {
  let al = clamp(cover, 0.0, 1.0);
  return vec4f(a.rgb * (1.0 - al) + c * al, a.a * (1.0 - al) + al);
}
fn greyed(c: vec3f) -> vec3f { return mix(c, vec3f(dot(c, vec3f(GREY_WEIGHT))) * GREY, uniforms.w[FX].x); }

// A puff's surface at `p`, `d0` from its edge.
fn lit(p: vec2f, d0: f32) -> vec3f {
  let e = 0.03;
  let ds = sd_soft(p);
  let gx = (sd_soft(p + vec2f(e, 0.0)) - ds) / e;
  let gy = (sd_soft(p + vec2f(0.0, e)) - ds) / e;
  let t = clamp(-min(d0, ds + 0.02) / 0.36, 0.0, 1.0);
  let h = sqrt(t * (2.0 - t));
  let n = normalize(vec3f(gx * (1.0 - h), gy * (1.0 - h), 0.35 + h));
  let diffuse = clamp((dot(n, KEY) + 0.6) / 1.6, 0.0, 1.0);
  let height = clamp((p.y + 0.2 * n.y) / 1.05, 0.0, 1.0);
  var base = mix(tone(SKY), tone(PALE), smoothstep(0.0, 0.5, height));
  base = mix(base, tone(PEARL), smoothstep(0.38, 0.95, height));
  let rim = (1.0 - h) * (1.0 - h) * (1.0 - h) * 0.5 * clamp(0.5 + 0.5 * (n.x * KEY.x + n.y * KEY.y), 0.0, 1.0);
  var c = base * (0.74 + 0.34 * diffuse);
  c = c + min(rim * uniforms.w[GLOW].w, 1.0) * (vec3f(1.0) - c);
  return greyed(clamp(c, vec3f(0.0), vec3f(1.0)));
}
// The turn is in the cloud, not the window. Orthographic, +z toward us.
const CENTRE = vec3f(0.0, 0.495, 0.0);
struct Camera { axis: mat3x3f, origin: vec3f, ray: vec3f }
struct Hit { d: f32, z: f32, normal: vec3f }

fn camera(p: vec2f, turn: vec2f) -> Camera {
  let a = turn.x;
  let b = turn.y;
  let ca = sqrt(1.0 - a*a);
  let cb = sqrt(1.0 - b*b);
  let axis = mat3x3f(vec3f(ca, 0.0, -a), vec3f(a*b, cb, ca*b), vec3f(a*cb, -b, ca*cb));
  return Camera(axis, CENTRE + transpose(axis) * (vec3f(p, 0.0) - CENTRE), vec3f(-a, ca*b, ca*cb));
}

// Front intersection with an ellipsoid, and how far the ray missed its outline.
fn ball(cam: Camera, centre: vec3f, radius: vec3f) -> Hit {
  let eye = (cam.origin - centre) / radius;
  let ray = cam.ray / radius;
  let inv = 1.0 / dot(ray, ray);
  let mid = -dot(eye, ray) * inv;
  let near = eye + ray * mid;
  let det = 1.0 - dot(near, near);
  let z = sqrt(max(0.0, det) * inv);
  let normal_z = sqrt((max(0.0, det) + 0.017) * inv);
  let n = cam.axis * ((near + ray * normal_z) / radius);
  let dist = -det / max(1.0, 2.0 * length((cam.axis * (near / radius)).xy));
  return Hit(dist, mid + z, normalize(n));
}

fn join(a: Hit, b: Hit, blend: f32) -> Hit {
  let da = a.z - 2.8 * max(a.d, 0.0);
  let db = b.z - 2.8 * max(b.d, 0.0);
  let w = smoothstep(-blend, blend, db - da) * fade(-0.015, 0.083, b.d);
  let x = smoothstep(-0.015, 0.083, a.d) * fade(-0.015, 0.092, b.d);
  let f = mix(w, 1.0, x);
  return Hit(smin(a.d, b.d, 0.092), mix(a.z, b.z, f), mix(a.normal, b.normal, f));
}

fn noise(v: vec2f) -> f32 {
  var p = fract(vec3f(v.xyx) * vec3f(0.1031, 0.103, 0.0973));
  p += dot(p, p.yzx + 33.33);
  return fract((p.x + p.y)*p.z);
}
const FOOT = vec4f(0.004, 0.164, 0.674, 0.268);

struct Lobes { crown: vec4f, left: vec4f, right: vec4f, bud: vec4f }

fn lobes() -> Lobes {
  let t = 0.8 * lap_time();
  let d = 0.65 * vec3f(
    bump(t, 0.18, 1.79, 4.83) + 0.79 * bump(t, 7.26, 9.18, 12.36),
    bump(t, 1.01, 3.43, 6.30) + 0.94 * bump(t, 7.91, 10.29, 13.04),
    bump(t, 2.31, 4.84, 7.55) + 0.85 * bump(t, 8.97, 11.92, 13.92));
  let g = uniforms.w[GATHER].xyz;
  let crown = vec4f(-0.040, 0.555, 0.534, 0.555) + vec4f(
    0.14*d.x - 0.124*d.z + 0.037*d.y - 0.127*g.x + 0.048*g.z,
    0.058*d.y - 0.019*(d.x+d.z) + 0.056*g.z - 0.024*g.x,
    -0.05*d.y + 0.021*(d.x+d.z) - 0.047*g.x,
    0.079*d.y - 0.023*(d.x+d.z) + 0.051*g.z - 0.027*g.x);
  let left = vec4f(-0.531, 0.358, 0.384, 0.407)
    + d.x*vec4f(-0.025, 0.093, 0.038, 0.085)
    + d.z*vec4f(0.039, -0.019, -0.028, -0.045)
    + g.z*vec4f(-0.032, 0.072, 0.024, 0.057);
  let right = vec4f(0.544, 0.322, 0.371, 0.370)
    + d.z*vec4f(0.026, 0.121, 0.044, 0.104)
    - d.x*vec4f(0.018, 0.017, 0.029, 0.040)
    + g.x*vec4f(0.022, 0.089, 0.038, 0.046);
  let bud = vec4f(0.516 - 0.148*g.y - 0.221*g.z,
    0.39 + dot(g, vec3f(0.157, 0.342, 0.091)),
    0.030 + dot(g, vec3f(0.108, 0.168, 0.047)), g.y);
  return Lobes(crown, left, right, bud);
}

fn shell(cam: Camera, p: vec2f, shape: Lobes, aa: f32) -> Hit {
  let c0 = vec3f(shape.crown.xy, 0.080);
  let c1 = vec3f(shape.left.xy, -0.133);
  let c2 = vec3f(shape.right.xy, -0.166);
  let crown = ball(cam, c0, vec3f(shape.crown.zw, 0.558));
  let left = ball(cam, c1, vec3f(shape.left.zw, 0.401));
  let right = ball(cam, c2, vec3f(shape.right.zw, 0.377));
  let foot = ball(cam, vec3f(FOOT.xy, 0.012), vec3f(FOOT.zw, 0.463));
  var h = join(join(join(crown, left, 0.54), right, 0.54), foot, 0.46);
  let bud = shape.bud.z;
  let centre = vec3f(shape.bud.xy, -0.057);
  if (bud > 0.055) {
    let extra = ball(cam, centre, bud * vec3f(0.99, 1.0, 1.22));
    let earlier = h.d;
    h = join(h, extra, 0.37);
    h.d = smin(earlier, extra.d, 0.073);
  }
  h.d = smax(h.d, -p.y, 0.113);
  if (h.d >= 0.5*aa) { return h; }

  let axis = cam.axis;
  let across = p.x - 0.046*axis[2].x;
  let shoulder = smoothstep(0.16, 0.39, abs(across))*fade(0.56, 0.89, abs(across))*fade(0.665, 0.932, p.y);
  let span = normalize(vec3f(0.91*across, 1.43*(p.y - 0.337), 0.771));
  var n = mix(h.normal, span, shoulder*(0.88 - 0.43*abs(axis[2].x))*0.56);
  n = normalize(mix(n, vec3f(0.0, -0.87, 0.495), 0.78*fade(0.0, 0.103, p.y)));
  n = normalize(mix(n, vec3f(0.79*p.x, p.y-0.38, 0.69), 0.18));

  // Soften the interior normal with three projected paraboloids, not the silhouette.
  let a = CENTRE + axis*(c0 - CENTRE);
  let l = CENTRE + axis*(c1 - CENTRE);
  let r = CENTRE + axis*(c2 - CENTRE);
  let dx = (p.x - vec3f(a.x, l.x, r.x))*vec3f(0.534, 0.384, 0.371)/vec3f(shape.crown.z, shape.left.z, shape.right.z);
  let dy = (p.y - vec3f(a.y, l.y, r.y))*vec3f(0.555, 0.407, 0.370)/vec3f(shape.crown.w, shape.left.w, shape.right.w);
  let depth = vec3f(0.51, 0.308, 0.299) + 0.46*vec3f(a.z, l.z, r.z)
    - vec3f(1.33, 1.28, 1.30)*dx*dx - vec3f(0.84, 1.76, 1.83)*dy*dy;
  var w = exp(clamp(16.0*depth, vec3f(-40.0), vec3f(20.0)));
  w /= w.x + w.y + w.z;
  let vn = vec3f(dot(w, dx*vec3f(2.05, 2.14, 2.20)) + 0.18*p.x + 0.27*axis[2].x,
    dot(w, dy*vec3f(1.47, 2.33, 2.46)) - 0.67*fade(0.0, 0.245, p.y) + 0.21*axis[2].y, 0.89);
  n = normalize(mix(normalize(vn), n, 0.86*fade(0.002, 0.207, -h.d)));
  if (bud > 0.055) {
    let q = (p - (CENTRE + axis*(centre - CENTRE)).xy)/bud;
    let roll = shape.bud.w * fade(0.12, 1.18, length(q)) * smoothstep(0.48, 0.88, p.y);
    n = normalize(mix(n, normalize(vec3f(q, 0.84)), 0.73*roll));
  }
  h.normal = n;
  return h;
}

fn arch(q: vec2f, limit: vec2f, radius: f32) -> f32 {
  let v = vec2f(abs(q.x), q.y);
  let unit = normalize(vec2f(v.x, max(0.001, v.y)));
  return length(v - 0.075*select(unit, limit, unit.x > limit.x)) - radius;
}

fn face(cam: Camera, p: vec2f, aa: f32) -> f32 {
  let eye = uniforms.w[EYE_L] + vec4f(vec2f(0.023, 0.018) * thought() * uniforms.w[MOTION].w, 0.0, 0.0);
  let lids = uniforms.w[LID_L];
  let bend = uniforms.w[DRIFT].w;
  var ink = 0.0;
  for (var i = 0; i < 2; i++) {
    let side = f32(i)*2.0 - 1.0;
    let at = vec2f(side*0.2, 0.4) + eye.xy;
    let delta = at - vec2f(-0.04, 0.555);
    let z = sqrt(max(0.033, sq(0.558) - dot(delta, delta)));
    let anchor = vec3f(at, 0.080 + z + 0.011);
    let centre = CENTRE + cam.axis*(anchor - CENTRE);
    var ep = p - centre.xy;
    if (abs(ep.x) > 0.22 || abs(ep.y) > 0.33) { continue; }
    let tangent = cam.axis*vec3f(1.0, 0.0, -0.75*delta.x/max(0.26, z));
    ep.y += ep.x*(side*lids.z*0.84 - tangent.y);
    let ew = eye.z * clamp(tangent.x, 0.702, 1.124);
    let eh = eye.w * mix(1.0, cam.axis[1].y, 0.74);
    let lid = lids[i];
    var d = sd_box(ep, vec2f(ew, eh), min(ew, eh));
    if (eh > ew && lid < 0.01) {
      let slope = delta.x/0.56;
      let rot = mat3x3f(normalize(vec3f(1.0, 0.0, -slope)), vec3f(0.0, 1.0, 0.0), normalize(vec3f(slope, 0.0, 1.0)));
      let view = Camera(cam.axis*rot, transpose(rot)*(cam.origin-anchor), transpose(rot)*cam.ray);
      let shift = clamp(view.origin.y + view.ray.y*centre.z, ew-eh, eh-ew);
      let cap = ball(view, vec3f(0.0, shift, 0.0), vec3f(0.052, ew, 0.028));
      d = mix(d, cap.d, fade(0.0, 0.01, lid)*smoothstep(0.0, 0.028, eh-ew));
    }
    d = max(d, ep.y - eh*(1.0 - 1.8*lid));
    if (lids.w > 0.0) {
      d = mix(d, arch(ep + vec2f(0.0, 0.039), vec2f(sin(1.04), cos(1.04)), 0.024), lids.w);
    }
    if (bend != 0.0) {
      let q = vec2f(ep.x, 0.047 - sign(bend)*ep.y);
      d = mix(d, arch(q, vec2f(sin(0.96), cos(0.96)), 0.015), abs(bend));
    }
    ink = max(ink, saturate(0.5 - d/aa));
  }
  let open = uniforms.w[FX].y;
  if (open > 0.001) {
    let m = p - (CENTRE + cam.axis*(vec3f(eye.x, 0.277, 0.621) - CENTRE)).xy;
    let d = length(m*vec2f(1.0, 1.26/max(open, 0.28))) - 0.052*sqrt(open);
    ink = max(ink, saturate(0.5 - d/aa)*smoothstep(0.0, 0.12, open));
  }
  return ink;
}

fn skylight(p: vec2f, hit: Hit, cam: Camera, aa: f32, unit: f32, dusk: bool) -> vec3f {
  let sky = 0.52 + 0.34*cos(0.5);
  let shift = 0.37*sin(-0.02) + 0.062*sin(0.85);
  let key = normalize(vec3f(-0.54 + 1.45*shift, 0.72 + 0.10*sin(0.5), 0.54 + 0.24*sky));
  let n = hit.normal;
  let d = -hit.d;
  let diag = dot(n, key);
  let wrapped = saturate((diag + 0.5)/1.5);
  let height = p.y + 0.135*n.y;
  let high = smoothstep(0.21, 0.94, height);
  let graz = saturate(dot(n, normalize(key + vec3f(0.0, 0.0, 1.0))));
  let base = smoothstep(-0.04, 0.27, p.y);
  let sun = smoothstep(-0.22, 0.95, diag);
  let collar = fade(0.08, 0.66, p.y + 0.10*n.y);
  let edge = fade(0.003, 0.102 + 0.1*aa, d);
  let reflection = saturate(0.57 + 0.42*n.x + 0.22*cam.axis[2].x);
  let wet = uniforms.w[TURN].w;
  let header = select(uniforms.w[GATHER].w, 0.0, dusk);
  let shade_k = 1.0 - saturate(dot(n, KEY)*0.59 + 0.44);
  let support = min(0.057, (0.86 + 0.28*shade_k)/unit);
  let line = fade(0.06*support, 1.34*support + 0.27*aa, d)*(0.335 + 0.19*shade_k + 0.11*header);
  var c = vec3f(0.0);
  if (wet < 1.0) {
    let beam = smoothstep(-0.61, 0.50, 0.15 + 0.71*(p.y-0.36) - 0.72*p.x + shift + 0.28*n.y);
    let occl = smoothstep(0.52, 0.97, abs(p.x + 0.21*n.x))*0.16;
    let diffuse = saturate(0.46*wrapped + 0.34*beam + 0.20*high);
    c = mix(tone(SHADE), tone(CLOUD), diffuse);
    c = mix(c, tone(PEARL), smoothstep(0.13, 0.89, height + 0.23*beam)*(0.33 + 0.67*sun));
    let reflected = fade(-0.016, 0.56, height - 0.07*p.x)*(0.39 + 0.61*reflection);
    c = mix(c, tone(SKY), reflected*(0.36 + 0.41*sky));
    c = mix(c, tone(PALE), (0.26 + 0.28*sky)*sq(saturate(dot(n, normalize(vec3f(0.86,-0.17,0.36)))))*base);
    c = mix(c, tone(GLINT), 0.4*pow(graz, 8.0)*beam*base);
    c += vec3f(0.015, 0.009, -0.004)*beam;
    c = mix(c, tone(EDGE), 0.13*fade(0.016, 0.158, p.y) + 0.25*edge + occl*(1.0-sun));
    c = mix(c, tone(RIM), 0.50*edge*base*(0.24 + 0.76*sun));
  }
  var storm = vec3f(0.0);
  if (wet > 0.0) {
    var fog = mix(tone(STORM_LOW), tone(STORM_MID), smoothstep(-0.09, 0.58, height));
    fog = mix(fog, tone(STORM_TOP), smoothstep(0.34, 1.00, height));
    storm = fog*(0.76 + 0.246*wrapped) + vec3f(0.031, 0.024, 0.015)*sun;
    storm = mix(storm, tone(STORM_SKY), (0.22 + 0.36*sky)*collar*(0.49 + 0.51*reflection));
    storm = mix(storm, tone(STORM_VEIL), 0.22*sq(1.0 - saturate(n.z)));
    storm = mix(storm, tone(STORM_GLINT), 0.47*pow(graz, 15.0)*base);
    storm = mix(storm, tone(STORM_PALE), (0.21 + 0.30*sky)*pow(saturate(dot(n, normalize(vec3f(0.93,0.22,0.4)))), 4.0)*base);
    storm = mix(storm, tone(STORM_EDGE), (0.21 + 0.18*(1.0-sun))*edge);
    storm = mix(storm, tone(STORM_RIM), 0.22*fade(0.002, 0.041, d)*base);
  }
  let tint = tone(HAZE);
  let amount = select(header*(0.12 + 0.045*high), 0.12*collar + 0.045, dusk);
  c = mix(mix(c, tint, amount), tone(LINE), line);
  if (wet > 0.0) {
    storm = mix(mix(storm, tint, amount), tone(LINE), line);
    storm = mix(vec3f(dot(storm, vec3f(0.23, 0.66, 0.11))), storm, 0.75);
    c = mix(c, storm*0.91, wet);
  }
  return c;
}

fn mist_noise(xy: vec2f) -> f32 {
  let i = floor(xy);
  let f = fract(xy);
  let t = f*f*f*(10.0 + f*(6.0*f - 15.0));
  let lo = mix(noise(i), noise(i + vec2f(1, 0)), t.x);
  let hi = mix(noise(i + vec2f(0, 1)), noise(i + 1.0), t.x);
  return mix(lo, hi, t.y) - 0.5;
}

// Squared distance through a lobe is quadratic in depth. Reuse its coefficients
// for all ten samples, even as the lobes move independently of the camera.
fn coefficients(cam: Camera, g: vec4f, z: f32, radius: f32) -> vec3f {
  let inv = 1.0 / vec3f(g.zw, radius);
  let a = (cam.origin - vec3f(g.xy, z))*inv;
  let b = cam.ray*inv;
  return vec3f(dot(a, a), 2.0*dot(a, b), dot(b, b));
}

fn outside(curve: vec3f, t: f32) -> f32 {
  return smoothstep(0.20, 1.39, curve.x + t*(curve.y + t*curve.z));
}

fn fog_light(c: vec3f, h: Hit, p: vec2f, cam: Camera, shape: Lobes, aa: f32) -> vec3f {
  let theta = PI * (uniforms.w[K].w % 2.0);
  let work = uniforms.w[POSE].xy;
  let pulse = advance(vec2f(uniforms.w[MOTION].z, sq(work.y)-sq(work.x)), 2.0*theta).x;
  let orbit = thought();
  let power = uniforms.w[LIGHT].w + 0.12*pulse + 0.115*orbit.x;
  let tint = uniforms.w[LIGHT].rgb;
  let phase = lap_time() * (TAU / 17.5);
  let at = cam.origin.xy - cam.ray.xy*cam.origin.z/cam.ray.z;
  let advect = vec2f(0.45*sin(phase) + 0.09*cos(3.0*phase), 0.28*cos(phase) + 0.12*sin(2.0*phase));
  let centre = uniforms.w[GLOW].xy + vec2f(0.135*advance(work, theta).x + 0.126*orbit.y, 0.071*orbit.x);
  let src = vec3f(centre, 0.062);
  let pos = at*vec2f(1.94, 3.69) + vec2f(3.64, 6.13);
  let sweep = mist_noise(pos + advect);
  let rise = mist_noise(pos + vec2f(17.0, 2.0) - advect.yx);
  let q = pos*1.89 + vec2f(4.7, 1.8) + vec2f(rise, sweep)*0.67 + vec2f(0.63*cos(2.0*phase), 0.29*sin(3.0*phase));
  let wisps = mist_noise(q);
  var lace = 0.0;
  if (aa < 0.069) {
    lace = mist_noise(q*1.82 + 0.28*vec2f(wisps, sweep) - advect)*fade(0.029, 0.069, aa);
  }
  let sheet = 0.49*sweep + 0.32*rise + 0.19*wisps;
  let vapor = 0.59*wisps + 0.26*lace + 0.33*rise;
  let scale = vec3f(0.88, 1.01, 0.91)/(uniforms.w[GLOW].z + 0.019*orbit.x);
  let crown = coefficients(cam, shape.crown, 0.08, 0.558);
  let left = coefficients(cam, shape.left, -0.133, 0.401);
  let right = coefficients(cam, shape.right, -0.166, 0.377);
  let foot = coefficients(cam, FOOT, 0.012, 0.46);
  let raised = shape.bud.z > 0.055;
  var puff = vec3f(0.0);
  if (raised) { puff = coefficients(cam, shape.bud.xyzz, -0.057, 1.22*shape.bud.z); }
  var transmit = 1.0;
  var near_light = 0.0;
  var bounce = 0.0;
  var column = 0.0;
  for (var k = 0; k < 10; k++) {
    let z = 0.754 - 0.151*f32(k);
    let v = cam.origin + cam.ray*z;
    var empty = outside(crown, z)*outside(left, z)*outside(right, z)*outside(foot, z);
    if (raised) { empty *= outside(puff, z); }
    let front = smoothstep(-0.2, 0.44, v.z);
    let foggy = mix(sheet, vapor, front);
    let bank = exp(-sq((v.y - 0.263 + 0.12*v.x + 0.19*sheet + 0.064*vapor)/0.167))*front;
    let mass = (1.0 - empty)*max(0.36, 1.0 + 0.66*foggy + 0.68*bank);
    var rad = (v - src)*scale;
    rad.y += 0.33*sheet + 0.17*vapor*(0.6 + front);
    let rr = dot(rad, rad);
    let energy = transmit*mass;
    near_light += energy*exp(-1.84*rr);
    bounce += energy*exp(-0.54*rr);
    column += mass;
    transmit *= exp(-0.254*mass);
  }
  let lit_k = 1.0 - exp(-power*1.40*near_light);
  let wide = 1.0 - exp(-power*0.78*bounce);
  let focus = 1.0 - exp(-power*2.73);
  let path = 1.0 - exp(-0.17*column);
  let height = smoothstep(-0.22, 1.24, p.y);
  var base = mix(tone(MIST_LOW), tone(MIST_HIGH), height);
  let screen = sq((at.x-src.x)*0.87) + sq((at.y-src.y)*0.99);
  let fill = exp(-1.5*screen);
  base = mix(base, tint, 0.12 + 0.40*fill + 0.058*rise);
  base += 0.138*vec3f(0.74, 0.88, 1.0)*(path - 0.49);
  base += 0.032*sheet + 0.016*vapor;
  let proxy = normalize(vec3f(p.x*1.05 - 0.1, (p.y-0.43)*1.45, 0.73));
  let broad = 0.60*dot(proxy, KEY) + 0.40*dot(h.normal, KEY);
  let diffuse = mix(c*vec3f(0.90, 0.92, 0.94), base, 0.78);
  base = mix(diffuse, base, 0.43) + vec3f(0.157, 0.147, 0.134)*(broad - 0.44);
  base -= vec3f(0.046, 0.034, 0.020)*fade(-0.041, 0.20, p.y);
  base += vec3f(0.068, 0.063, 0.060)*smoothstep(0.61, 1.09, at.y);

  // Two rolling layers cross the emitter. The silhouette supplies only coverage.
  let y0 = 0.355 + 0.091*cos(3.8*at.x + 2.0*phase - 0.26) + 0.063*sin(6.9*at.x - 1.4 - 3.0*phase);
  let y1 = 0.245 + 0.086*sin(4.3*at.x + 1.3 - 3.0*phase) + 0.14*at.x;
  let ledge = at.y - y0 - 0.181*sheet - 0.167*vapor;
  let fore = at.y - y1 + 0.142*vapor - 0.172*sheet;
  let valley = fade(-0.22, 0.12, ledge);
  let foreground = fade(-0.16, 0.098, fore);
  let softness = 0.108 + 0.29*aa;
  let silver = exp(-sq(ledge/(softness + 0.045)))*(0.51 + 0.38*vapor);
  let frost = exp(-sq(fore/softness))*(0.55 + 0.42*sheet);
  let peak = saturate(fill*0.54 + lit_k*0.72 + 0.18*wide);
  let gate = 1.0 - 0.24*focus*valley;
  let sun = mix(tint, vec3f(1.0), 0.25 + 0.12*path);
  let hot = mix(tint, vec3f(1.0), 0.39 + 0.52*lit_k);
  var sky = mix(mix(c, base, focus), sun, 0.74*wide*gate);
  sky = mix(sky, hot, lit_k*gate);
  sky += vec3f(0.92, 0.97, 1.0)*(0.018*path*wide + 0.11*sheet*wide + 0.096*vapor*wide);
  let lower = mix(tone(MIST_FLOOR), tint, 0.43*fill + 0.10);
  let cloud = mix(lower, sky, 0.20 + 0.18*height);
  sky = mix(sky, cloud, 0.48*valley*focus);
  sky += vec3f(0.92, 0.95, 1.0)*0.168*silver*peak*focus*(1.0 - 0.60*lit_k);
  sky = mix(sky, 0.92*lower, 0.50*foreground*focus);
  sky += mix(tint, vec3f(1.0), 0.8)*0.139*frost*peak*focus*(1.0 - 0.55*lit_k);
  let veil = smoothstep(0.29, 0.655, at.y + 0.2*vapor - 0.21*sheet)*fade(0.53, 0.94, at.y + 0.24*vapor);
  let band = exp(-sq((at.y - 0.56 - 0.118*sin(3.7*at.x + 2.0*phase) - 0.106*sweep - 0.169*wisps - 0.109*lace)/0.168));
  sky = mix(sky, mix(base, tint, 0.32), 0.23*focus*band*veil*(0.15 + 0.76*fill));
  sky += vec3f(0.82, 0.94, 1.0)*0.083*sheet*wide;
  return mix(sky, sqrt(max(sky, vec3f(0.0))), 0.07*focus);
}

fn shower(p: vec2f, aa: f32, unit: f32, seconds: f32) -> vec4f {
  let turn = fract(seconds*0.25);
  let wind = 6.28318530718*turn;
  let radius = max(0.030, 0.88/unit);
  for (var k = 0; k < 4; k++) {
    let i = f32(k);
    let seed = i*2.4 + 0.2;
    let u = fract(turn*6.0 + 0.25*i + 0.23 + 0.068*sin(seed + wind) + 0.017*cos(3.0*wind + 2.0*seed));
    let fall = 0.34*u + 0.66*u*u;
    let x = (i-1.5)*0.274 + 0.036*sin(2.0*wind + seed) - (0.040 + 0.02*cos(wind))*fall;
    let y = -0.052 - 0.319*fall;
    let r = radius*(0.97 + 0.12*sin(seed + 3.0*wind));
    let len = r*(0.83 + 1.83*u);
    var q = p - vec2f(x, y);
    q.x -= 0.155*q.y;
    if (abs(q.x) > r + aa) { continue; }
    let t = saturate(q.y/len);
    let d = length(vec2f(q.x, q.y - t*len)) - r*(1.0 - 0.49*t);
    let a = saturate(0.5 - d/aa)*smoothstep(0.0, 0.13, u)*fade(0.80, 0.995, u)
      * smoothstep(-0.405, -0.353, p.y)*fade(-0.051, -0.015, p.y);
    if (a <= 0.0) { continue; }
    let base = tone(RAIN);
    let tip = tone(RAIN_TIP);
    var c = mix(base, tip, 0.50 + 0.30*t - 0.19*q.x/r);
    c = mix(c, tone(RAIN_EDGE), 0.39*smoothstep(-0.56*r, 0.10*r, d));
    let glint = fade(0.12, 0.51, length(q/r - vec2f(-0.28, 0.05)));
    c = mix(c, tone(RAIN_GLINT), 0.68*glint*fade(0.20, 0.90, aa/r));
    return vec4f(c, a);
  }
  return vec4f(0.0);
}

fn shade(uv: vec2f) -> vec4f {
  let px = uv*nsh.size;
  var pose = uniforms.w[POSE];
  let seconds = uniforms.w[K].w;
  pose.z += (0.02 * 1.14) * advance(uniforms.w[MOTION].xy, PI * (seconds % 2.0)).x;
  let turn = uniforms.w[TURN];
  let fx = uniforms.w[FX];
  let dusk = uniforms.w[GATHER].w < 0.0;
  var acc = vec4f(0.0);
  for (var i = 0; i < 3; i++) {
    let puff = smoke(i, seconds);
    if (puff.w <= 0.003) { continue; }
    let q = vec2f(px.x - puff.x, puff.y - px.y)/puff.z;
    if (abs(q.x) > 1.4 || q.y < -0.4 || q.y > 1.5) { continue; }
    let d = sd_body(q);
    let cover = saturate(0.5 - d*puff.z*nsh.scale);
    if (cover > 0.0) { acc = over(acc, lit(q, d), cover*puff.w*pose.w*0.94); }
  }
  let k = uniforms.w[K];
  let aa = 1.0/(k.z*nsh.scale);
  let p = vec2f(px.x - k.x, k.y - px.y)/k.z - vec2f(0.0, pose.z);
  if (abs(p.x) <= 1.15 && p.y >= -0.45 && p.y <= 1.56) {
    if (p.y < 0.24 && abs(p.x) < 0.7) {
      let q = vec2f(p.x/0.62, (p.y + 0.02 + pose.z)/0.09);
      let sh = 0.38*fade(0.2, 1.0, dot(q, q))*(1.0 - 0.83*turn.w)*clamp(1.0 - pose.z*3.0, 0.4, 1.0);
      acc = over(acc, tone(SHADOW), sh*pose.w);
      if (fx.z > 0.0 && p.y <= 0.0 && p.y > -0.405 && abs(p.x) <= 0.61) {
        let drop = shower(p, aa, k.z, fx.w);
        acc = over(acc, drop.rgb, drop.a*fx.z);
      }
    }
    if (p.y > -0.5*aa) {
      let cam = camera(p, turn.xy);
      let shape = lobes();
      let hit = shell(cam, p, shape, aa);
      let alpha = saturate(0.5 - hit.d/aa);
      if (alpha > 0.0) {
        var c = skylight(p, hit, cam, aa, k.z, dusk);
        if (uniforms.w[LIGHT].w > 0.0001) { c = fog_light(c, hit, p, cam, shape, aa); }
        c = mix(c, vec3f(dot(c, vec3f(0.28, 0.59, 0.13))), fx.x);
        let pigment = mix(tone(INK), tone(STORM_INK), turn.w);
        c = mix(saturate(c), pigment, face(cam, p, aa));
        acc = over(acc, mix(tone(GROUND), c, pose.w), alpha);
      }
    }
  }
  if (acc.a <= 0.0) { return vec4f(0.0); }
  return vec4f(acc.rgb/acc.a, acc.a);
}
