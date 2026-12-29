const REACH: i32 = 9;  // x: how far the box rises above the floor, body units

fn shade(uv: vec2f) -> vec4f {
  let px = uv * nsh.size;
  let dpr = nsh.scale;
  let pose = uniforms.w[POSE];
  let fx = uniforms.w[FX];
  let light = uniforms.w[LIGHT].rgb;
  // A pulse and a voice lift the strength past 1: it stays whole until it is a cover.
  let strength = max(uniforms.w[LIGHT].a, 0.0);
  let on = pose.w;
  var acc = vec4f(0.0);
  if (on <= 0.003) { return acc; }

  for (var i = 0; i < 3; i++) {
    let k = uniforms.w[PUFF + i];
    if (k.w <= 0.003) { continue; }
    let p = vec2f(px.x - k.x, k.y - px.y) / k.z;
    if (abs(p.x) > 1.4 || p.y < -0.4 || p.y > 1.5) { continue; }
    let d = sd_body(p);
    let cover = clamp(0.5 - d * k.z * dpr, 0.0, 1.0);
    acc = over(acc, light, strength * 0.3 * exp(-max(d, 0.0) * 7.0) * (1.0 - cover) * k.w * on);
    if (cover > 0.0) { acc = over(acc, lit(p, d, strength * 0.7), cover * k.w * on * 0.94); }
  }

  let k = uniforms.w[K];
  let reach = uniforms.w[REACH].x;
  let u = k.z;
  let q = vec2f(px.x - k.x, k.y - px.y) / u;
  let aa = 1.0 / (u * dpr);
  if (abs(q.x) < 2.2 && q.y > -1.2 && q.y < 2.5) {
    let p = vec2f(q.x / pose.x, (q.y - pose.z) / pose.y);
    let d0 = sd_body(p);
    let cover = clamp(0.5 - d0 * min(pose.x, pose.y) / aa, 0.0, 1.0);
    // What Kumo sits on catches its shadow and its light.
    let perch = fade(k.w - 0.03, k.w + 0.03, q.y);
    let sh = sq(q.x / (0.62 * (1.0 - 0.5 * pose.z))) + sq((q.y + 0.02) / 0.09);
    acc = over(acc, uniforms.w[SHADOW].rgb, 0.38 * fade(0.2, 1.0, sh) * perch * on);
    // Light fades to nothing before the edge of the box that is drawn.
    let win = fade(1.2, 2.05, abs(q.x)) * smoothstep(-1.05, -0.4, q.y) * fade(reach - 0.65, reach, q.y);
    let thrown = exp(-length(vec2f(q.x * 0.75, (q.y + 0.04) * 1.3)) * 2.6) * perch;
    let halo = exp(-max(d0 * min(pose.x, pose.y), 0.0) * 7.0);
    acc = over(acc, light, strength * 0.55 * thrown * win * (1.0 - cover) * on);
    acc = over(acc, light, strength * 0.55 * halo * win * (1.0 - cover) * on);
    if (fx.z > 0.01) {
      for (var i = 0; i < 4; i++) {
        let fi = f32(i);
        let ph = fract(fx.w * 0.7 + fi * 0.37);
        let r = q - vec2f(-0.42 + 0.28 * fi + 0.05 * sin(fi * 5.0), -0.1 - ph * 0.4);
        let dd = length(vec2f(r.x, r.y - clamp(r.y, 0.0, 0.09))) - 0.024 * (1.0 - 0.4 * smoothstep(0.0, 0.09, r.y));
        acc = over(acc, mix(light, vec3f(1.0), 0.35), clamp(0.5 - dd / aa, 0.0, 1.0) * fx.z * sin(3.1416 * ph) * on);
      }
    }
    if (cover > 0.0) {
      let body = lit(p, d0, strength);
      var eyes = array<vec4f, 2>(uniforms.w[EYE_L], uniforms.w[EYE_R]);
      var lids = array<vec4f, 2>(uniforms.w[LID_L], uniforms.w[LID_R]);
      var ink = 0.0;
      for (var i = 0; i < 2; i++) {
        let side = f32(i) * 2.0 - 1.0;
        let eye = eyes[i];
        let lid = lids[i];
        var ep = p - eye.xy;
        var ew = eye.z + 0.022 * lid.y;
        var eh = eye.w;
        if (lid.w != 0.0) {
          let stroke = abs(lid.w) * 0.25;
          ew += stroke;
          eh += stroke;
          ep.y += lid.w * (1.0 - sq(clamp(ep.x / ew, -1.0, 1.0)));
        }
        // The lid comes down 1.6 half heights when shut, and its droop lowers the outer corner.
        let slope = 0.9 * lid.z;
        let cut = (ep.y - eh * (1.0 - 1.6 * lid.x) + side * slope * ep.x) / sqrt(1.0 + slope * slope);
        var d = max(sd_box(ep, vec2f(ew, eh), min(ew, eh)), cut);
        // A smile is the pill with a circle bitten from below.
        d = mix(d, max(d, 0.085 - length(ep + vec2f(0.0, 0.07))), lid.y);
        ink = max(ink, clamp(0.5 - d / aa, 0.0, 1.0));
      }
      let face = (eyes[0].xy + eyes[1].xy) * 0.5;
      let mh = 0.012 + 0.035 * fx.y;
      let m = sd_box(p - vec2f(face.x * 0.5, 0.2 + (face.y - 0.4) * 0.5), vec2f(0.04, mh), min(0.04, mh));
      ink = max(ink, clamp(0.5 - m / aa, 0.0, 1.0) * min(fx.y * 6.0, 1.0));
      acc = over(acc, mix(uniforms.w[GROUND].rgb, mix(body, uniforms.w[INK].rgb, ink), on), cover);
    }
  }
  // NativeShell takes straight colour and premultiplies it itself.
  if (acc.a <= 0.0) { return vec4f(0.0); }
  return vec4f(acc.rgb / acc.a, acc.a);
}
