@group(1) @binding(0) var splat: texture_2d<f32>;
@group(1) @binding(1) var slot0: texture_2d<f32>;
@group(1) @binding(2) var slot1: texture_2d<f32>;
@group(1) @binding(3) var slot2: texture_2d<f32>;
@group(1) @binding(4) var slot3: texture_2d<f32>;
@group(1) @binding(5) var clamp_samp: sampler;
@group(1) @binding(6) var repeat_samp: sampler;

struct TerrainParams {
    /// 1 = plain weighted average; 0 = height-based blending.
    smooth_blending: u32,
    _pad0: u32,
    _pad1: u32,
    _pad2: u32,
}
@group(1) @binding(7) var<uniform> params: TerrainParams;

/// How far below the tallest layer another layer can be and still show.
/// Smaller = crisper transitions.
const HEIGHT_BLEND_DEPTH: f32 = 0.1;

/// Terrain textures tile at one texel per world unit. Alpha holds height.
fn slot_sample(t: texture_2d<f32>, world: vec2<f32>) -> vec4<f32> {
    return textureSample(t, repeat_samp, world / vec2<f32>(textureDimensions(t)));
}

@fragment
fn fs_main(v: MapVarying) -> @location(0) vec4<f32> {
    var w = textureSample(splat, clamp_samp, v.world / globals.map_size);
    w = w / max(w.x + w.y + w.z + w.w, 1e-4);
    let s0 = slot_sample(slot0, v.world);
    let s1 = slot_sample(slot1, v.world);
    let s2 = slot_sample(slot2, v.world);
    let s3 = slot_sample(slot3, v.world);

    var b = w;
    if params.smooth_blending == 0u {
        // Height blending: each layer's height is raised by its weight, and
        // only layers near the top survive. Painted weight decides *where*,
        // the texture's height map decides the shape of the edge.
        let h = vec4(s0.a, s1.a, s2.a, s3.a) + w;
        // Layers with no weight never show, whatever their height.
        let hm = select(vec4(-1.0), h, w > vec4(0.0));
        let top = max(max(hm.x, hm.y), max(hm.z, hm.w)) - HEIGHT_BLEND_DEPTH;
        b = max(hm - vec4(top), vec4(0.0));
        b = b / max(b.x + b.y + b.z + b.w, 1e-4);
    }
    let c = s0.rgb * b.x + s1.rgb * b.y + s2.rgb * b.z + s3.rgb * b.w;
    return vec4(c, 1.0);
}
