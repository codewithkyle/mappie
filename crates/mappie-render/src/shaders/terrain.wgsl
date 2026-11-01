@group(1) @binding(0) var splat: texture_2d<f32>;
@group(1) @binding(1) var slot0: texture_2d<f32>;
@group(1) @binding(2) var slot1: texture_2d<f32>;
@group(1) @binding(3) var slot2: texture_2d<f32>;
@group(1) @binding(4) var slot3: texture_2d<f32>;
@group(1) @binding(5) var clamp_samp: sampler;
@group(1) @binding(6) var repeat_samp: sampler;

/// Terrain textures tile at one texel per world unit.
fn slot_sample(t: texture_2d<f32>, world: vec2<f32>) -> vec3<f32> {
    return textureSample(t, repeat_samp, world / vec2<f32>(textureDimensions(t))).rgb;
}

@fragment
fn fs_main(v: MapVarying) -> @location(0) vec4<f32> {
    var w = textureSample(splat, clamp_samp, v.world / globals.map_size);
    w = w / max(w.x + w.y + w.z + w.w, 1e-4);
    let c = slot_sample(slot0, v.world) * w.x
          + slot_sample(slot1, v.world) * w.y
          + slot_sample(slot2, v.world) * w.z
          + slot_sample(slot3, v.world) * w.w;
    return vec4(c, 1.0);
}
