// The turn is in the cloud, not the window. Orthographic, +z toward us.
const TURN = 9; // sine of yaw and pitch, phase (radians), compression or overcast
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
