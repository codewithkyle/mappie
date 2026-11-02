// Read access to the occluder distance field.

@group(0) @binding(1) var<storage, read> sdf: array<f32>;

/// Distance to the nearest occluder texel; 0 inside one.
fn sdf_at(p: vec2<f32>) -> f32 {
    let q = clamp(vec2<i32>(floor(p)), vec2(0), vec2<i32>(grid.size) - 1);
    return sdf[texel_index(vec2<u32>(q))];
}

fn blocked(p: vec2<f32>) -> bool {
    return sdf_at(p) < 0.5;
}
