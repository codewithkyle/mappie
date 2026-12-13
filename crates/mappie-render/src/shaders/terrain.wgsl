/// Weights, four slots to a layer: slot `i` is channel `i % 4` of layer `i / 4`.
@group(1) @binding(0) var splat: texture_2d_array<f32>;
/// One layer per slot, all the same size; `params.sizes` says how far each
/// really reaches before it repeats.
@group(1) @binding(1) var layers: texture_2d_array<f32>;
@group(1) @binding(2) var clamp_samp: sampler;
@group(1) @binding(3) var repeat_samp: sampler;

const MAX_SLOTS: u32 = 64u;

struct TerrainParams {
    /// 1 = plain weighted average; 0 = height-based blending.
    smooth_blending: u32,
    count: u32,
    _pad0: u32,
    _pad1: u32,
    /// Each slot's texture size in texels (xy).
    sizes: array<vec4<f32>, MAX_SLOTS>,
}
@group(1) @binding(4) var<uniform> params: TerrainParams;

/// How far below the tallest layer another layer can be and still show.
/// Smaller = crisper transitions.
const HEIGHT_BLEND_DEPTH: f32 = 0.1;

fn weight(uv: vec2<f32>, i: u32) -> f32 {
    let w = textureSampleLevel(splat, clamp_samp, uv, i32(i / 4u), 0.0);
    return w[i % 4u];
}

/// Terrain textures tile at one texel per world unit. Alpha holds height.
/// Gradients are passed in so slots with no weight here can be skipped.
fn slot_sample(i: u32, world: vec2<f32>, dx: vec2<f32>, dy: vec2<f32>) -> vec4<f32> {
    let size = params.sizes[i].xy;
    return textureSampleGrad(layers, repeat_samp, world / size, i32(i), dx / size, dy / size);
}

@fragment
fn fs_main(v: MapVarying) -> @location(0) vec4<f32> {
    let uv = v.world / globals.map_size;
    let dx = dpdx(v.world);
    let dy = dpdy(v.world);
    let count = min(params.count, MAX_SLOTS);

    var total = 0.0;
    for (var i = 0u; i < count; i++) {
        total += weight(uv, i);
    }
    let scale = 1.0 / max(total, 1e-4);

    var c = vec3(0.0);
    if params.smooth_blending == 1u {
        for (var i = 0u; i < count; i++) {
            let w = weight(uv, i) * scale;
            if w > 0.0 {
                c += slot_sample(i, v.world, dx, dy).rgb * w;
            }
        }
        return vec4(c, 1.0);
    }

    // Height blending: each layer's height is raised by its weight, and
    // only layers near the top survive. Painted weight decides *where*,
    // the texture's height map decides the shape of the edge. Layers with
    // no weight never show, whatever their height.
    var top = -1.0;
    for (var i = 0u; i < count; i++) {
        let w = weight(uv, i) * scale;
        if w > 0.0 {
            top = max(top, slot_sample(i, v.world, dx, dy).a + w);
        }
    }
    top -= HEIGHT_BLEND_DEPTH;
    var sum = 0.0;
    for (var i = 0u; i < count; i++) {
        let w = weight(uv, i) * scale;
        if w > 0.0 {
            let s = slot_sample(i, v.world, dx, dy);
            let b = max(s.a + w - top, 0.0);
            c += s.rgb * b;
            sum += b;
        }
    }
    return vec4(c / max(sum, 1e-4), 1.0);
}
