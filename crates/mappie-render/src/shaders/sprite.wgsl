@group(1) @binding(0) var tex: texture_2d<f32>;
@group(1) @binding(1) var samp: sampler;

/// How deep into a path's art each spot is (`path_shadows::bake_depths`).
@group(2) @binding(0) var depths: texture_2d<f32>;
@group(2) @binding(1) var depths_samp: sampler;

/// Or where a custom colour goes over it (`TextureKind::Red`).
@group(2) @binding(0) var reds: texture_2d<f32>;
@group(2) @binding(1) var reds_samp: sampler;

struct VsIn {
    @location(0) pos: vec2<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
    @location(3) recolor: vec4<f32>,
    @location(4) rule: vec4<f32>,
    @location(5) glow: vec4<f32>,
    @location(6) glow_match: f32,
    @location(7) wiggle: vec4<f32>,
}

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) recolor: vec4<f32>,
    @location(3) rule: vec4<f32>,
    @location(4) glow: vec4<f32>,
    @location(5) glow_match: f32,
    @location(6) wiggle: vec4<f32>,
}

@vertex
fn vs_main(v: VsIn) -> VsOut {
    let clip = globals.view_proj * vec4(v.pos, 0.0, 1.0);
    return VsOut(clip, v.uv, v.color, v.recolor, v.rule, v.glow, v.glow_match, v.wiggle);
}

/// How far apart, in cells, the waves of a breeze through art that wiggles.
const WIGGLE_WAVE: f32 = 1.4;
/// Seconds the wiggling takes to start, so a still picture (time 0) shows
/// the art as it is and moving ones start gently.
const WIGGLE_START: f32 = 1.5;

/// Where to sample art that wiggles (`mesh::wiggle`), for what shows at
/// `uv`: a little way off, in waves that sway to and fro across it. `w` is
/// the texture's span in cells (xy), how far the art moves at most, in
/// cells (z), and where it is in the breeze (w). Nothing wiggles in the
/// colours the lighting bounces.
fn wiggled(uv: vec2<f32>, w: vec4<f32>) -> vec2<f32> {
    if w.z <= 0.0 || globals.time <= 0.0 || globals.bake > 0.5 {
        return uv;
    }
    let t = globals.time;
    let p = (uv - 0.5) * w.xy * (6.2831853 / WIGGLE_WAVE);
    let d = vec2(
        sin(1.7 * t + p.y + w.w) + 0.6 * sin(2.9 * t + 0.8 * p.x + 0.5 * p.y + 1.3 * w.w),
        sin(1.3 * t + p.x + 1.7 * w.w + 1.0)
            + 0.6 * sin(2.3 * t - 0.6 * p.x + 0.9 * p.y + 0.7 * w.w + 2.0),
    ) / 1.6;
    let start = smoothstep(0.0, WIGGLE_START, t);
    return uv - d * (w.z * start) / max(w.xy, vec2(1e-6));
}

/// 0 where art that wiggles samples past its texture's edges (into the
/// room left round it to sway into), otherwise 1.
fn in_texture(uv: vec2<f32>, w: vec4<f32>) -> f32 {
    if w.z > 0.0 && (any(uv < vec2(0.0)) || any(uv > vec2(1.0))) {
        return 0.0;
    }
    return 1.0;
}

/// Art in a custom colour: `rest` of it, with the colour as much as `red`
/// says over it where it was red. The colour's alpha is how far it goes from
/// the art's own red. Colors are sRGB-encoded.
fn recolored(rest: vec4<f32>, red: vec4<f32>, custom: vec4<f32>) -> vec4<f32> {
    let color = mix(vec3(1.0, 0.0, 0.0), custom.rgb, custom.a);
    return vec4(rest.rgb + red.r * color, rest.a);
}

/// Samples along a drop shadow smeared away from the sun.
const SMEAR_TAPS: i32 = 16;

/// A blurred silhouette smeared by `smear` (texture coordinates): the most
/// of it anywhere from `uv` back along the smear, fading a little towards
/// the far end the way a shadow's tip softens.
/// `w` is how its object wiggles, if it does.
fn smeared(uv: vec2<f32>, smear: vec2<f32>, w: vec4<f32>) -> f32 {
    let dx = dpdx(uv);
    let dy = dpdy(uv);
    var a = 0.0;
    for (var i = 0; i <= SMEAR_TAPS; i++) {
        let s = f32(i) / f32(SMEAR_TAPS);
        let q = wiggled(uv - smear * s, w);
        var here = textureSampleGrad(tex, samp, q, dx, dy).a;
        // Clamped sampling would repeat the edge past the texture.
        if any(q < vec2(0.0)) || any(q > vec2(1.0)) {
            here = 0.0;
        }
        a = max(a, here * (1.0 - 0.3 * s));
    }
    return a;
}

@fragment
fn fs_main(v: VsOut) -> MapOut {
    // Sampled before branching, where derivatives are still defined.
    let uv = wiggled(v.uv, v.wiggle);
    let sample = textureSample(tex, samp, uv) * in_texture(uv, v.wiggle);
    let dx = dpdx(v.uv);
    let dy = dpdy(v.uv);
    // A drop shadow cast by the sun (`SceneMesh::smeared_shadow`) has its
    // smear in `rule`. Shadows don't hide glows.
    if v.rule.w > 0.5 {
        return MapOut(smeared(v.uv, v.rule.xy, v.wiggle) * v.color, vec4(0.0));
    }
    // Texture and tint are both premultiplied.
    let c = sample * v.color;
    return MapOut(c, sprite_glow(v, c, dx, dy));
}

/// Art in a custom colour.
@fragment
fn fs_recolored(v: VsOut) -> MapOut {
    let uv = wiggled(v.uv, v.wiggle);
    let rest = textureSample(tex, samp, uv) * in_texture(uv, v.wiggle);
    let red = textureSample(reds, reds_samp, uv) * in_texture(uv, v.wiggle);
    let dx = dpdx(v.uv);
    let dy = dpdy(v.uv);
    let c = recolored(rest, red, v.recolor) * v.color;
    if v.glow.a <= 0.0 || globals.bake < 0.5 {
        return MapOut(c, sprite_glow(v, c, dx, dy));
    }
    // As in `sprite_glow`.
    var sum = vec3(0.0);
    let n = f32(GLOW_TAPS);
    for (var i = 0; i < GLOW_TAPS; i++) {
        for (var j = 0; j < GLOW_TAPS; j++) {
            let uv = v.uv + glow_tap(i, j, dx, dy);
            let inside = in_texture(uv, v.wiggle);
            let rest = textureSampleGrad(tex, samp, uv, dx / n, dy / n) * inside;
            let red = textureSampleGrad(reds, reds_samp, uv, dx / n, dy / n) * inside;
            sum += glow_of(recolored(rest, red, v.recolor) * v.color, v.glow, v.glow_match);
        }
    }
    return MapOut(c, vec4(sum / (n * n), c.a));
}

/// Where glow sample `i`, `j` of a texel is from its middle.
fn glow_tap(i: i32, j: i32, dx: vec2<f32>, dy: vec2<f32>) -> vec2<f32> {
    let f = (vec2(f32(i), f32(j)) + 0.5) / f32(GLOW_TAPS) - 0.5;
    return dx * f.x + dy * f.y;
}

/// How dark the shade on a path's own art is (`path_shadows::on_art`):
/// darkest at its outline, and gone by the far side of it or, with shade from
/// both, by the middle, however narrow it is.
fn on_art(uv: vec2<f32>, side: f32, reach: f32, strength: f32) -> f32 {
    let d = textureSample(depths, depths_samp, uv).rg;
    var depth = min(d.r, d.g);
    var room = (d.r + d.g) * 0.5;
    if side != 0.0 {
        depth = select(d.r, d.g, side > 0.0);
        room = d.r + d.g;
    }
    return strength * (1.0 - smoothstep(0.0, 1.0, depth / max(min(reach, room), 1e-3)));
}

/// A path's art with shade on it, which doesn't hide glows.
@fragment
fn fs_path(v: VsOut) -> MapOut {
    let c = textureSample(tex, samp, v.uv) * v.color;
    let shade = on_art(v.uv, v.rule.x, v.rule.y, v.rule.z);
    let glow = sprite_glow(v, c, dpdx(v.uv), dpdy(v.uv));
    return MapOut(vec4(c.rgb * (1.0 - shade), c.a), glow);
}

/// What of the sprite glows, where it shows as `c`; `dx` and `dy` are
/// its texture coordinates' derivatives.
fn sprite_glow(v: VsOut, c: vec4<f32>, dx: vec2<f32>, dy: vec2<f32>) -> vec4<f32> {
    if v.glow.a <= 0.0 {
        return vec4(0.0, 0.0, 0.0, c.a);
    }
    if globals.bake < 0.5 {
        return vec4(glow_of(c, v.glow, v.glow_match), c.a);
    }
    // Over the lighting grid, each texel's glow is the average of its
    // pixels' (`GLOW_TAPS`).
    var sum = vec3(0.0);
    let n = f32(GLOW_TAPS);
    for (var i = 0; i < GLOW_TAPS; i++) {
        for (var j = 0; j < GLOW_TAPS; j++) {
            let uv = v.uv + glow_tap(i, j, dx, dy);
            let s = textureSampleGrad(tex, samp, uv, dx / n, dy / n) * in_texture(uv, v.wiggle);
            sum += glow_of(s * v.color, v.glow, v.glow_match);
        }
    }
    return vec4(sum / (n * n), c.a);
}

/// Samples per side of a [`fs_glow`] picture in each texel of the lighting
/// grid, so its smaller versions, averaged as they're encoded, dim little.
const GLOW_PICTURE_TAPS: i32 = 4;

/// A picture of what glows, added to what's there: its colours as light,
/// times the glow's strength.
@fragment
fn fs_glow(v: VsOut) -> MapOut {
    let dx = dpdx(v.uv);
    let dy = dpdy(v.uv);
    var n = 1;
    if globals.bake > 0.5 {
        n = GLOW_PICTURE_TAPS;
    }
    let each = 1.0 / f32(n);
    var sum = vec3(0.0);
    for (var i = 0; i < n; i++) {
        for (var j = 0; j < n; j++) {
            let f = (vec2(f32(i), f32(j)) + 0.5) * each - 0.5;
            let uv = v.uv + dx * f.x + dy * f.y;
            sum += srgb_to_linear(textureSampleGrad(tex, samp, uv, dx * each, dy * each).rgb);
        }
    }
    return MapOut(vec4(0.0), vec4(sum * each * each * v.glow.a, 0.0));
}

/// Light-blocking coverage, for the lighting's occluder mask: red where
/// it's as tall as the walls, otherwise its height in blue
/// (`mesh::occluder_color`). The pipeline keeps the largest of each.
@fragment
fn fs_mask(v: VsOut) -> @location(0) vec4<f32> {
    if textureSample(tex, samp, v.uv).a * v.color.a < 0.5 {
        discard;
    }
    let c = v.color.rgb / v.color.a;
    if c.r > 0.5 {
        return vec4(1.0, 0.0, 0.0, 1.0);
    }
    return vec4(0.0, 0.0, c.b, 1.0);
}

/// Where the sky is covered, for sunlight: the occluder mask's green
/// (`mesh::COVERED`), kept where it overlaps occluders.
@fragment
fn fs_covered(v: VsOut) -> @location(0) vec4<f32> {
    if textureSample(tex, samp, v.uv).a * v.color.a < 0.5 {
        discard;
    }
    return vec4(0.0, v.color.g / v.color.a, 0.0, 1.0);
}

/// What's overhead, for the sun and the sky: how high its underside
/// (negated) and its top are (`mesh::Overhead`), in texels, as light_reach
/// reads them. The pipeline keeps the largest of each, so what overlaps
/// reaches from the lowest underside to the highest top.
@fragment
fn fs_overhead(v: VsOut) -> @location(0) vec4<f32> {
    if textureSample(tex, samp, v.uv).a * v.color.a < 0.5 {
        discard;
    }
    let cell = globals.cell_size * globals.zoom;
    return vec4(-v.rule.x * cell, v.rule.y * cell, 0.0, 1.0);
}
