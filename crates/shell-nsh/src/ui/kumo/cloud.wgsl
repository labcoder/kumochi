// The turn is in the cloud, not the window. Orthographic, +z toward us.
const TURN = 9; // sine of yaw and pitch, fleece phase (radians), compression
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

fn model(cam: Camera, p: vec2f, turn: vec2f) -> Hit {
  if (!SOLID) {
    let surf = vec2f((p.x - 0.144*turn.x) / 0.94, (p.y - 0.396 + 0.129*turn.y) / 0.72);
    let height = sqrt(max(0.001, 1.0 - dot(surf, surf)));
    return Hit(sd_body(p), height * 0.56, normalize(vec3f(surf, height)));
  }
  let crown = ball(cam, vec3f(-0.021, 0.543, 0.076), vec3f(0.548, 0.542, 0.538));
  let left = ball(cam, vec3f(-0.526, 0.354, -0.164), vec3f(0.386, 0.38, 0.386));
  let right = ball(cam, vec3f(0.539, 0.339, -0.148), vec3f(0.376, 0.37, 0.382));
  let foot = ball(cam, vec3f(0.009, 0.157, 0.011), vec3f(0.683, 0.266, 0.447));
  var h = join(join(join(crown, left, 0.51), right, 0.51), foot, 0.39);
  h.d = smax(h.d, -p.y, 0.113);
  let across = p.x - 0.046 * cam.axis[2].x;
  let shoulder = smoothstep(0.16, 0.39, abs(across)) * fade(0.56, 0.89, abs(across)) * fade(0.665, 0.932, p.y);
  let span = normalize(vec3f(0.91*across, 1.43*(p.y - 0.337), 0.771));
  let n = mix(h.normal, span, shoulder * (0.88 - 0.43*abs(cam.axis[2].x)));
  h.normal = normalize(mix(n, vec3f(0.0, -0.87, 0.495), 0.78 * fade(0.0, 0.103, p.y)));
  return h;
}

fn wash(p: vec2f, hit: Hit, strength: f32) -> vec3f {
  let glow = uniforms.w[GLOW];
  let stretch = uniforms.w[POSE].xy;
  let n = normalize(mix(hit.normal, vec3f(0.79*p.x, p.y-0.38, 0.69), 0.21) * vec3f(1.0/stretch, stretch.x*stretch.y));
  let diffuse = clamp((dot(n, KEY) + 0.56) / 1.56, 0.0, 1.0);
  let height = clamp((p.y + 0.152*n.y) / 1.05, 0.0, 1.0);
  let belly = mix(uniforms.w[LOW].rgb, uniforms.w[MID].rgb, smoothstep(0.0, 0.55, height));
  var c = mix(belly, uniforms.w[TOP].rgb, smoothstep(0.29, 0.92, height));
  c *= 0.843 + 0.168*diffuse;
  let lee = smoothstep(-0.25, 0.91, n.x) * smoothstep(0.15, 0.73, p.y);
  c += vec3f(0.024, 0.008, -0.012)*sq(diffuse) + vec3f(-0.042, -0.027, 0.056)*lee;
  c += vec3f(0.004, -0.015, 0.052)*smoothstep(0.09, 0.445, p.y)*fade(0.53, 0.84, p.y);
  let rim = sq(1.0 - clamp(n.z, 0.0, 1.0))*0.27*glow.w;
  c = mix(c, vec3f(0.928, 0.925, 1.0), rim);
  let off = p - glow.xy;
  let spot = exp(-dot(off, off) / max(glow.z*glow.z, 0.0001));
  let scatter = clamp(strength*spot*(0.22 + 0.5*smoothstep(0.0, 0.196, -hit.d)), 0.0, 1.0);
  c = mix(c, mix(uniforms.w[LIGHT].rgb, vec3f(1.0), 0.205), scatter*smoothstep(0.24, 0.68, p.y));
  return greyed(mix(mix(uniforms.w[LOW].rgb*0.913, c, 0.48), c, smoothstep(0.035, 0.39, p.y)));
}

fn face(cam: Camera, p: vec2f, aa: f32) -> f32 {
  var ink = 0.0;
  var middle = vec2f(0.0);
  for (var i = 0; i < 2; i++) {
    let side = f32(i)*2.0 - 1.0;
    let eye = uniforms.w[EYE_L + 2*i];
    let lid = uniforms.w[LID_L + 2*i];
    let delta = eye.xy - vec2f(-0.021, 0.543);
    let z = 0.076 + sqrt(max(0.033, sq(0.538) - dot(delta, delta)));
    let anchor = vec3f(eye.xy, z + 0.011);
    let centre = CENTRE + cam.axis * (anchor - CENTRE);
    middle += 0.5 * centre.xy;
    let tangent = cam.axis * vec3f(1.0, 0.0, -0.75*delta.x / max(0.26, z - 0.076));
    var ep = p - centre.xy;
    ep.y -= ep.x*tangent.y;
    let ew = (eye.z + 0.022*lid.y) * clamp(tangent.x, 0.702, 1.124);
    let height = eye.w * mix(1.0, cam.axis[1].y, 0.74);
    let inset = height * 0.82 * lid.x;
    let eh = height - inset;
    ep.y += inset*0.86 + side*0.78*lid.z*ep.x;
    var d = sd_box(ep, vec2f(ew, eh), min(ew, eh));
    if (abs(lid.w) > 0.001) {
      let h = abs(lid.w);
      let span = ew - eh*fade(0.0, 0.032, h);
      let r = (span*span + h*h) / (2.0*h);
      let q = vec2f(abs(ep.x), -sign(lid.w)*ep.y);
      let circle = q - vec2f(0.0, h - r);
      let arc = select(length(q - vec2f(span, 0.0)), abs(length(circle) - r), circle.y*span >= circle.x*(r-h));
      d = arc - eh;
    } else if (SOLID && lid.x == 0.0 && eh > ew && abs(ep.x) < 0.22 && abs(ep.y) < 0.33) {
      let slope = delta.x / 0.56;
      let rot = mat3x3f(normalize(vec3f(1.0, 0.0, -slope)), vec3f(0.0, 1.0, 0.0), normalize(vec3f(slope, 0.0, 1.0)));
      let view = Camera(cam.axis*rot, transpose(rot)*(cam.origin-anchor), transpose(rot)*cam.ray);
      let shift = clamp(view.origin.y + view.ray.y*centre.z, ew-eh, eh-ew);
      let cap = ball(view, vec3f(0.0, shift, 0.0), vec3f(eye.z, ew, 0.028));
      d = mix(d, cap.d, smoothstep(0.0, 0.028, eh-ew));
    }
    d = mix(d, max(d, 0.085 - length(ep + vec2f(0.0, 0.07))), lid.y);
    ink = max(ink, clamp(0.5 - d/aa, 0.0, 1.0));
  }
  let mouth = uniforms.w[FX].y;
  let mh = 0.012 + 0.035*mouth;
  let m = sd_box(p - vec2f(middle.x, middle.y - 0.2), vec2f(0.04, mh), min(0.04, mh));
  return max(ink, clamp(0.5 - m/aa, 0.0, 1.0)*min(mouth*6.0, 1.0));
}

fn noise(v: vec2f) -> f32 {
  var p = fract(vec3f(v.xyx) * vec3f(0.1031, 0.103, 0.0973));
  p += dot(p, p.yzx + 33.33);
  return fract((p.x + p.y)*p.z);
}
fn wind(v: vec2f) -> f32 {
  let u = floor(v);
  let f = fract(v);
  let a = f*f*(3.0 - 2.0*f);
  let lo = mix(noise(u), noise(u + vec2f(1, 0)), a.x);
  let hi = mix(noise(u + vec2f(0, 1)), noise(u + vec2f(1, 1)), a.x);
  return mix(lo, hi, a.y) - 0.5;
}
fn swirl(x: vec2f) -> vec2f { return vec2f(0.83*x.x - 0.558*x.y, 0.558*x.x + 0.83*x.y); }
fn wave(t: f32) -> vec2f { return vec2f(cos(t), sin(t)); }

struct Fleece { cover: f32, grain: f32, edge: f32 }
fn cotton(p: vec2f, d: f32, t: f32, aa: f32) -> Fleece {
  let w = swirl(p) + 0.157*wave(t) + 0.056*wave(3.0*t + 0.7);
  let bend = wind(w*4.23);
  let seam = wind(w*9.4 + 0.217*wave(-2.0*t) + 1.132*bend);
  let fibre = swirl(w) + vec2f(0.049*seam, 0.037*bend);
  let flock = wind(fibre*vec2f(19.0, 12.3) + wave(2.0*t)*0.43);
  let lint = wind(fibre*vec2f(29.0, 49.0) + 0.082*wave(-3.0*t));
  var pile = 0.0;
  if (aa < 0.034) { pile = fade(0.009, 0.034, aa)*wind(fibre*vec2f(81.0, 62.0)); }
  let fleck = 0.071*bend + 0.061*seam + 0.038*flock + 0.035*lint + 0.028*pile;
  let base = smoothstep(-0.037, 0.149, p.y);
  let f = d + fleck*mix(0.294, 1.0, base);
  let body = fade(-0.043 - 0.49*aa, 0.028 + 0.49*aa, f);
  let curl = 1.0 - abs(2.0*flock);
  let loose = fade(-0.03, 0.085 + 0.48*aa, f + 0.032*seam - 0.018*curl);
  let wool = clamp(0.29 + 0.442*lint + 0.36*flock + 0.36*pile, 0.0, 0.81);
  var cover = body + (1.0-body)*loose*wool*mix(0.368, 1.0, base);
  let edge = select(f, mix(f, d, 0.37), OUTLINE);
  if (OUTLINE) { cover = max(cover, fade(0.0, 1.22*aa, edge)); }
  return Fleece(cover, 0.045*bend + 0.036*seam + 0.033*flock + 0.04*lint + 0.059*pile, edge);
}

fn cloth(p: vec2f, hit: Hit, fleece: Fleece, c: vec3f, unit: f32, aa: f32) -> vec3f {
  let hush = 1.0 - 0.737*fade(0.21, 0.561, length((p-vec2f(0.0, 0.415))*vec2f(1.0, 1.512)));
  let bed = mix(c, uniforms.w[MID].rgb, 0.203*fade(0.0, 0.321, p.y));
  let white = 0.15*smoothstep(-0.047, 0.06, fleece.edge);
  var body = mix(bed + vec3f(0.926, 0.875, 1.0)*hush*fleece.grain, vec3f(0.946, 0.94, 1.0), white);
  let shade = smoothstep(-0.48, 0.78, -dot(hit.normal, KEY));
  let wrap = (1.0 - clamp(hit.normal.z, 0.0, 1.0))*0.054;
  body -= vec3f(0.118, 0.103, 0.046)*shade*hush + vec3f(0.017, 0.013, 0.0)*hush + vec3f(wrap);
  if (uniforms.w[GROUND].x > 0.5) {
    body -= vec3f(0.115, 0.106, 0.028)*smoothstep(0.338, 0.958, p.y);
  }
  if (OUTLINE) {
    let width = min(0.061, (1.21 + 0.43*shade) / unit);
    let line = fade(width*0.21, width*0.55 + aa*0.64, abs(fleece.edge + width*0.79));
    let tint = mix(vec3f(0.32, 0.36, 0.645), vec3f(0.17, 0.193, 0.398), shade);
    let turn = uniforms.w[TURN].xy;
    let near = dot(p - vec2f(0.0, 0.43), vec2f(turn.x, -turn.y));
    body = mix(body, tint, line*(0.90 - 0.25*near));
    let glint = fade(0.0, 0.84*aa, abs(fleece.edge - 0.37*aa));
    body = mix(body, vec3f(0.955, 0.964, 1.0), 0.78*glint);
  }
  return body;
}

fn shade(uv: vec2f) -> vec4f {
  let px = uv * nsh.size;
  let pose = uniforms.w[POSE];
  let turn = uniforms.w[TURN];
  let fx = uniforms.w[FX];
  let light = uniforms.w[LIGHT].rgb;
  let strength = max(uniforms.w[LIGHT].a, 0.0);
  let on = pose.w;
  var acc = vec4f(0.0);
  if (on <= 0.003) { return acc; }

  for (var i = 0; i < 3; i++) {
    let puff = uniforms.w[PUFF + i];
    if (puff.w <= 0.003) { continue; }
    let p = vec2f(px.x - puff.x, puff.y - px.y) / puff.z;
    if (abs(p.x) > 1.4 || p.y < -0.4 || p.y > 1.5) { continue; }
    var d = sd_body(p);
    if (COTTON) { d += 0.047*sin(6.3*p.x + 2.0*turn.z + f32(i)) + 0.029*cos(5.665*p.y + turn.z); }
    let cover = clamp(0.5 - d*puff.z*nsh.scale, 0.0, 1.0);
    if (cover > 0.0) { acc = over(acc, lit(p, d, strength*0.7), cover*puff.w*on*0.94); }
  }

  let k = uniforms.w[K];
  let q = vec2f(px.x - k.x, k.y - px.y) / k.z;
  let aa = 1.0 / (k.z*nsh.scale);
  let p = (q - vec2f(0.0, pose.z)) / pose.xy;
  if (abs(q.x) < 0.97 && abs(q.y) < 0.24) {
    let sh = sq(q.x / (0.62*(1.0-0.5*pose.z))) + sq((q.y+0.02) / 0.09);
    let perch = fade(k.w - 0.03, k.w + 0.03, q.y);
    acc = over(acc, uniforms.w[SHADOW].rgb, 0.38*fade(0.2, 1.0, sh)*perch*on);
  }
  if (fx.z > 0.01 && abs(q.x) < 0.7 && q.y < 0.1) {
    for (var i = 0; i < 4; i++) {
      let fi = f32(i);
      let ph = fract(fx.w * 0.7 + fi * 0.37);
      let r = q - vec2f(-0.42 + 0.28*fi + 0.05*sin(fi*5.0), -0.1 - ph*0.4);
      let dd = length(vec2f(r.x, r.y - clamp(r.y, 0.0, 0.09))) - 0.024*(1.0 - 0.4*smoothstep(0.0, 0.09, r.y));
      acc = over(acc, mix(light, vec3f(1.0), 0.35), clamp(0.5 - dd/aa, 0.0, 1.0)*fx.z*sin(3.1416*ph)*on);
    }
  }
  if (abs(p.x) < 1.37 && p.y > -0.44 && p.y < 1.54) {
    let cam = camera(p, turn.xy);
    var hit = model(cam, p, turn.xy);
    hit.d -= turn.w*0.044*fade(0.14, 0.355, p.y);
    if (hit.d < select(aa, 0.25 + aa, COTTON)) {
      var fleece = Fleece(clamp(0.5 - hit.d*min(pose.x, pose.y)/aa, 0.0, 1.0), 0.0, hit.d);
      if (COTTON) { fleece = cotton(p, hit.d, turn.z, aa); }
      if (fleece.cover > 0.001) {
        let ink = face(cam, p, aa);
        var body = wash(p, hit, strength);
        if (COTTON) { body = cloth(p, hit, fleece, body, k.z, aa); }
        let c = mix(clamp(body, vec3f(0.0), vec3f(1.0)), uniforms.w[INK].rgb, ink);
        acc = over(acc, mix(uniforms.w[GROUND].rgb, c, on), max(fleece.cover, ink));
      }
    }
  }
  if (acc.a <= 0.0) { return vec4f(0.0); }
  return vec4f(acc.rgb / acc.a, acc.a);
}
