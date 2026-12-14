@group(1) @binding(0) var tex: texture_2d<f32>;
@group(1) @binding(1) var samp: sampler;

struct VsIn {
    @location(0) pos: vec2<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
    @location(3) recolor: vec4<f32>,
    @location(4) rule: vec4<f32>,
}

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) recolor: vec4<f32>,
    @location(3) rule: vec4<f32>,
}

@vertex
fn vs_main(v: VsIn) -> VsOut {
    let clip = globals.view_proj * vec4(v.pos, 0.0, 1.0);
    return VsOut(clip, v.uv, v.color, v.recolor, v.rule);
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

@fragment
fn fs_main(v: VsOut) -> @location(0) vec4<f32> {
    // Texture and tint are both premultiplied.
    let s = recolor(textureSample(tex, samp, v.uv), v.recolor, v.rule);
    return s * v.color;
}

/// Light-blocking coverage, for the lighting's occluder mask: red is the
/// occluder's height as a share of the standard light height, 1 for full
/// (`mesh::occluder_color`). The pipeline keeps the largest.
@fragment
fn fs_mask(v: VsOut) -> @location(0) vec4<f32> {
    if textureSample(tex, samp, v.uv).a * v.color.a < 0.5 {
        discard;
    }
    return vec4(v.color.r / v.color.a, 1.0, 1.0, 1.0);
}
