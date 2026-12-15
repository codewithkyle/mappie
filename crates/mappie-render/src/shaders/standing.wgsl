// How far water is from the objects standing in it, in cells, negative
// inside them. The nearest object wins.

/// World units from the art's outline.
@group(1) @binding(0) var outline: texture_2d<f32>;
@group(1) @binding(1) var samp: sampler;

struct Varying {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) stretch: f32,
}

@vertex
fn vs_standing(
    @location(0) pos: vec2<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) stretch: f32,
) -> Varying {
    return Varying(globals.view_proj * vec4(pos, 0.0, 1.0), uv, stretch);
}

@fragment
fn fs_standing(v: Varying) -> @location(0) vec4<f32> {
    let d = textureSample(outline, samp, v.uv).r * v.stretch / globals.cell_size;
    return vec4(d, 0.0, 0.0, 1.0);
}
