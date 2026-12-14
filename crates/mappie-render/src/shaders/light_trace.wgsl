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

/// `sdf_at` blended between the four nearest texel centers, for soft
/// shadows: the nearest texel's distance steps, which shows as bands.
fn sdf_smooth(p: vec2<f32>) -> f32 {
    let q = p - 0.5;
    let f = fract(q);
    let a = floor(q) + 0.5;
    let top = mix(sdf_at(a), sdf_at(a + vec2(1.0, 0.0)), f.x);
    let bottom = mix(sdf_at(a + vec2(0.0, 1.0)), sdf_at(a + vec2(1.0, 1.0)), f.x);
    return mix(top, bottom, f.y);
}
