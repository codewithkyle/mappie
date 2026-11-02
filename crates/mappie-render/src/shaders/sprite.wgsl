@group(1) @binding(0) var tex: texture_2d<f32>;
@group(1) @binding(1) var samp: sampler;

struct VsIn {
    @location(0) pos: vec2<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
}

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
}

@vertex
fn vs_main(v: VsIn) -> VsOut {
    return VsOut(globals.view_proj * vec4(v.pos, 0.0, 1.0), v.uv, v.color);
}

@fragment
fn fs_main(v: VsOut) -> @location(0) vec4<f32> {
    // Texture and tint are both premultiplied.
    return textureSample(tex, samp, v.uv) * v.color;
}

/// Light-blocking coverage, for the lighting's occluder mask.
@fragment
fn fs_mask(v: VsOut) -> @location(0) vec4<f32> {
    if textureSample(tex, samp, v.uv).a * v.color.a < 0.5 {
        discard;
    }
    return vec4(1.0);
}
