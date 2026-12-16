@group(1) @binding(0) var tex: texture_2d<f32>;
@group(1) @binding(1) var samp: sampler;

/// How deep into a path's art each spot is (`path_shadows::bake_depths`).
@group(2) @binding(0) var depths: texture_2d<f32>;
@group(2) @binding(1) var depths_samp: sampler;

struct VsIn {
    @location(0) pos: vec2<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
    @location(3) recolor: vec4<f32>,
    @location(4) rule: vec4<f32>,
    @location(5) glow: vec4<f32>,
    @location(6) glow_match: f32,
}

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) recolor: vec4<f32>,
    @location(3) rule: vec4<f32>,
    @location(4) glow: vec4<f32>,
    @location(5) glow_match: f32,
}

@vertex
fn vs_main(v: VsIn) -> VsOut {
    let clip = globals.view_proj * vec4(v.pos, 0.0, 1.0);
    return VsOut(clip, v.uv, v.color, v.recolor, v.rule, v.glow, v.glow_match);
}

/// Replaces the red part of reddish pixels with the custom color, keeping
/// their shading: a pixel is gray `lo` plus red `r - lo`, and the red part
/// becomes `(r - lo) * custom`. Colors are sRGB-encoded, as the pack rules
/// expect.
fn recolor(s: vec4<f32>, custom: vec4<f32>, rule: vec4<f32>) -> vec4<f32> {
    if custom.a <= 0.0 || s.a <= 0.0 {
        return s;
    }
    let c = s.rgb / s.a;
    let hi = max(c.g, c.b);
    let lo = min(c.g, c.b);
    let redness = c.r - hi;
    let saturation = select(0.0, (c.r - lo) / c.r, c.r > 0.0);
    // Distance from pure red in turns of hue.
    let hue = abs(c.g - c.b) / max(c.r - lo, 1e-5) / 6.0;
    if redness < rule.x || redness <= 0.0 || saturation < rule.y - 1e-3 || hue > rule.z + 1e-4 {
        return s;
    }
    let tinted = vec3(lo) + (c.r - lo) * custom.rgb;
    return vec4(mix(c, tinted, custom.a) * s.a, s.a);
}

/// Samples along a drop shadow smeared away from the sun.
const SMEAR_TAPS: i32 = 16;

/// A blurred silhouette smeared by `smear` (texture coordinates): the most
/// of it anywhere from `uv` back along the smear, fading a little towards
/// the far end the way a shadow's tip softens.
fn smeared(uv: vec2<f32>, smear: vec2<f32>) -> f32 {
    let dx = dpdx(uv);
    let dy = dpdy(uv);
    var a = 0.0;
    for (var i = 0; i <= SMEAR_TAPS; i++) {
        let s = f32(i) / f32(SMEAR_TAPS);
        let q = uv - smear * s;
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
    let sample = textureSample(tex, samp, v.uv);
    let dx = dpdx(v.uv);
    let dy = dpdy(v.uv);
    // A drop shadow cast by the sun (`SceneMesh::smeared_shadow`) has its
    // smear in `rule` and no recolor. Shadows don't hide glows.
    if v.rule.w > 0.5 {
        return MapOut(smeared(v.uv, v.rule.xy) * v.color, vec4(0.0));
    }
    // Texture and tint are both premultiplied.
    let c = recolor(sample, v.recolor, v.rule) * v.color;
    return MapOut(c, sprite_glow(v, c, dx, dy));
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
            let f = (vec2(f32(i), f32(j)) + 0.5) / n - 0.5;
            let s = textureSampleGrad(tex, samp, v.uv + dx * f.x + dy * f.y, dx / n, dy / n);
            sum += glow_of(recolor(s, v.recolor, v.rule) * v.color, v.glow, v.glow_match);
        }
    }
    return vec4(sum / (n * n), c.a);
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
