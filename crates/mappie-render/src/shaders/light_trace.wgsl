// Read access to the occluder distance fields.
//
// There is one per height class: class 0 is the occluders that block light
// completely (walls, doors, caves, and paths and objects at full height);
// class k (1 to 3) is every lower occluder at least `class_height(k)`
// tall, so class 3 is all of them. A ray at some height is stopped by
// class k's occluders only where it's below `class_height(k)`; taken
// together, the classes give the distance to the nearest occluder in 3D.
// Classes 1 to 3 are only filled when `grid.low_occluders` is set.

@group(0) @binding(1) var<storage, read> sdf: array<f32>;

/// Height of class `k`'s occluders (1 to 3), in texels: ¾, ½ and ¼ of the
/// standard light height.
fn class_height(k: u32) -> f32 {
    return (1.0 - 0.25 * f32(k)) * grid.standard_height;
}

/// Distance to the nearest occluder texel of class `k`; 0 inside one.
fn sdf_class_at(k: u32, p: vec2<f32>) -> f32 {
    let q = clamp(vec2<i32>(floor(p)), vec2(0), vec2<i32>(grid.size) - 1);
    return sdf[k * grid.size.x * grid.size.y + texel_index(vec2<u32>(q))];
}

/// `sdf_class_at` blended between the four nearest texel centers, for soft
/// shadows: the nearest texel's distance steps, which shows as bands.
fn sdf_class_smooth(k: u32, p: vec2<f32>) -> f32 {
    let q = p - 0.5;
    let f = fract(q);
    let a = floor(q) + 0.5;
    let top = mix(sdf_class_at(k, a), sdf_class_at(k, a + vec2(1.0, 0.0)), f.x);
    let bottom = mix(sdf_class_at(k, a + vec2(0.0, 1.0)), sdf_class_at(k, a + vec2(1.0, 1.0)), f.x);
    return mix(top, bottom, f.y);
}

/// Distance to the nearest occluder that blocks light completely; 0 inside
/// one.
fn sdf_at(p: vec2<f32>) -> f32 {
    return sdf_class_at(0u, p);
}

fn blocked(p: vec2<f32>) -> bool {
    return sdf_at(p) < 0.5;
}

fn sdf_smooth(p: vec2<f32>) -> f32 {
    return sdf_class_smooth(0u, p);
}

/// Distance from `p`, `z` texels up, to the nearest full occluder in 3D:
/// across the floor to its outline and up to its top, at
/// `grid.wall_height`; 0 inside one. `blend` as in `visibility`.
fn sdf_full_3d(p: vec2<f32>, z: f32, blend: bool) -> f32 {
    let across = select(sdf_at(p), sdf_smooth(p), blend) - 0.5;
    return length(max(vec2(across, z - grid.wall_height), vec2(0.0)));
}

/// Height of the top of the lower-than-full occluder `p` is in, in texels;
/// 0 on open floor.
fn low_top(p: vec2<f32>) -> f32 {
    for (var k = 1u; k <= 3u; k++) {
        if sdf_class_at(k, p) < 0.5 {
            return class_height(k);
        }
    }
    return 0.0;
}
