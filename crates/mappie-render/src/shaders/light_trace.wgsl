// Read access to the occluder distance fields.
//
// There is one per height the map's occluders come in (`class_height`):
// field 0 is the occluders as tall as the walls (walls, doors, caves, and
// paths and objects at full height) or taller; then one per height lower
// than the walls, holding every lower occluder at least that tall, so the
// last of them is all of them; then one per height taller than the walls,
// holding everything at least that tall. A ray at some height is stopped
// by a field's occluders only where it's below the field's height; taken
// together, the fields give the distance to the nearest occluder in 3D.

@group(0) @binding(1) var<storage, read> sdf: array<f32>;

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

/// Distance from `p`, `z` texels up, to the nearest occluder as tall as
/// the walls or taller, in 3D: across the floor to its outline and up to
/// its top; 0 inside one. `blend` as in `visibility`.
fn sdf_full_3d(p: vec2<f32>, z: f32, blend: bool) -> f32 {
    let across = select(sdf_at(p), sdf_smooth(p), blend) - 0.5;
    var d = length(max(vec2(across, z - grid.wall_height), vec2(0.0)));
    // Below the walls' tops every one of them is in the way.
    if z <= grid.wall_height || d <= 0.0 {
        return d;
    }
    for (var k = first_tall(); k < first_tall() + grid.tall_count; k++) {
        let over = z - class_height(k);
        // Those taller ones are further across than the walls, and higher
        // still would be further again.
        if over <= 0.0 && across >= d {
            break;
        }
        let a = select(sdf_class_at(k, p), sdf_class_smooth(k, p), blend) - 0.5;
        d = min(d, length(max(vec2(a, over), vec2(0.0))));
    }
    return d;
}

/// Height of the top of the lower-than-the-walls occluder `p` is in, in
/// texels; 0 on open floor.
fn low_top(p: vec2<f32>) -> f32 {
    for (var k = 1u; k <= grid.low_count; k++) {
        if sdf_class_at(k, p) < 0.5 {
            return class_height(k);
        }
    }
    return 0.0;
}

/// Height of the top of the occluder `p` is in, as tall as the walls or
/// taller, in texels.
fn full_top(p: vec2<f32>) -> f32 {
    for (var k = first_tall() + grid.tall_count; k > first_tall(); k--) {
        if sdf_class_at(k - 1u, p) < 0.5 {
            return class_height(k - 1u);
        }
    }
    return grid.wall_height;
}

/// The tallest any occluder is, in texels.
fn tallest() -> f32 {
    if grid.tall_count > 0u {
        return class_height(grid.low_count + grid.tall_count);
    }
    return grid.wall_height;
}
