// Light from the open sky: how much of the sky each spot sees, which walls,
// roofs and lower occluders hide up to their heights.
//
// Seen from a spot, what's in some direction hides the sky up to the
// steepest angle anything there rises to (its horizon). Sky light falls on
// the ground as the cosine of how steeply it comes, so the share of a
// direction's sky that's open is cos² of its horizon. The horizon is found
// by stepping out further each time and reading the tallest height near
// each step from a max-mip of heights, as wide as the gap between
// directions, so nothing thin falls between them.
//
// Under a roof, the sky is seen only through doorways, windows and cave
// mouths, up to the roof's edge above them.
//
// `heights` makes that height map; `main` works out how open the sky is at
// every other texel (sky light changes slowly, and the direct pass blends
// between them).

/// The occluder mask; green is where the sky is covered (`mesh::COVERED`).
@group(0) @binding(2) var occluder_mask: texture_2d<f32>;
/// `heights` writes heights here (r, in texels); `main` how open the sky is
/// (r, 0 to 1).
@group(0) @binding(3) var out_tex: texture_storage_2d<rgba16float, write>;
/// The heights and their max-mips (light_mip.wgsl's `max_main`).
@group(0) @binding(4) var height_mips: texture_2d<f32>;

const TAU: f32 = 6.28318530718;
const DIRECTIONS: u32 = 16u;
/// How much further each step goes than the last, as a share of the
/// distance so far.
const STEP_GROWTH: f32 = 0.25;
/// Horizons lower than this (as a slope; about 3.5°) hide too little sky to
/// matter.
const MIN_SLOPE: f32 = 0.06;
const MAX_STEPS: i32 = 64;

@compute @workgroup_size(8, 8)
fn heights(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= grid.size) {
        return;
    }
    let p = vec2<f32>(id.xy) + 0.5;
    var h = 0.0;
    // A covered area has a roof as high as the walls around it.
    if blocked(p) || textureLoad(occluder_mask, id.xy, 0).g > 0.5 {
        h = grid.wall_height;
    } else if grid.low_occluders != 0u {
        h = low_top(p);
    }
    textureStore(out_tex, id.xy, vec4(h, 0.0, 0.0, 1.0));
}

/// The steepest slope (rise over distance) anything rises to above `z`,
/// seen from `p` towards `dir`, as far as anything as tall as `top` could
/// still be steeper.
/// From `start` texels out, past which it's open, and only as far as
/// anything could be steeper than `cap`: a horizon that high hides all the
/// sky there is to see. The footprint read is as wide as `cone` (the gap
/// between directions) at the distance from `start`: through a doorway,
/// what's either side of it is out of sight.
fn horizon(p: vec2<f32>, z: f32, dir: vec2<f32>, top: f32, start: f32, cap: f32, cone: f32) -> f32 {
    let levels = i32(textureNumLevels(height_mips));
    var slope = 0.0;
    var t = start;
    for (var i = 0; i < MAX_STEPS; i++) {
        // Nothing further can be steeper than this.
        let steepest = (top - z) / t;
        if steepest <= max(slope, MIN_SLOPE) || slope >= cap {
            break;
        }
        let at = p + dir * t;
        if !in_grid(at) {
            break;
        }
        let across = cone * (t - start + 1.0);
        let lod = clamp(i32(floor(log2(max(across, 1.0)))), 0, levels - 1);
        let h = textureLoad(height_mips, vec2<u32>(at) >> vec2(u32(lod)), lod).r;
        slope = max(slope, (h - z) / t);
        t += max(1.0, (t - start + 1.0) * STEP_GROWTH);
    }
    return slope;
}

fn covered_at(p: vec2<f32>) -> bool {
    return in_grid(p) && textureLoad(occluder_mask, vec2<u32>(p), 0).g > 0.5;
}

/// Directions a spot under a roof looks in: a doorway can be narrow.
const COVERED_DIRECTIONS: u32 = 64u;
/// Roof edges lower than this (as a slope; about 8.5°) let in too little
/// sky to matter.
const MIN_ROOF_SLOPE: f32 = 0.15;

/// How far from `p`, under a roof, towards `dir` it's open overhead: out
/// through a doorway or a window, or where a cave opens. 0 if a wall is in
/// the way first, or it's further than `far`. Walls are stepped around by
/// their distance, so no step passes through one, and where a step comes
/// out from under the roof the edge is found by halving.
fn way_out(p: vec2<f32>, dir: vec2<f32>, far: f32) -> f32 {
    var t = 0.0;
    for (var i = 0; i < 64 && t < far; i++) {
        let at = p + dir * t;
        if !in_grid(at) {
            return 0.0;
        }
        let d = sdf_at(at) - 0.5;
        if d <= 0.0 {
            return 0.0;
        }
        if !covered_at(at) {
            var under = max(t - 1.0, 0.0);
            var out = t;
            for (var j = 0; j < 4; j++) {
                let mid = 0.5 * (under + out);
                if covered_at(p + dir * mid) {
                    under = mid;
                } else {
                    out = mid;
                }
            }
            return out;
        }
        t += max(d, 1.0);
    }
    return 0.0;
}

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= grid.size / 2u) {
        return;
    }
    // One spot per 2x2 texels, at their middle.
    let p = vec2<f32>(id.xy * 2u) + 1.0;
    var z = 0.0;
    var top = grid.wall_height;
    if grid.low_occluders != 0u {
        z = low_top(p);
        top = max(top, class_height(1u));
    }
    // Neighbouring spots look between each other's directions, so blended
    // they see four times as many.
    let offset = f32((id.x & 1u) + 2u * (id.y & 1u)) * 0.25;
    var open = 0.0;
    if !blocked(p) && covered_at(p) {
        if grid.sun_covered > 0.0 {
            textureStore(out_tex, id.xy, vec4(grid.sun_covered, 0.0, 0.0, 1.0));
            return;
        }
        // Under a roof, only through openings: in each direction the sky
        // between the horizon outside and the roof's edge above the way
        // out.
        let roof = grid.wall_height - z;
        for (var k = 0u; k < COVERED_DIRECTIONS; k++) {
            let angle = (f32(k) + offset) * TAU / f32(COVERED_DIRECTIONS);
            let dir = vec2(cos(angle), sin(angle));
            let out = way_out(p, dir, roof / MIN_ROOF_SLOPE);
            if out <= 0.0 {
                continue;
            }
            let edge = roof / out;
            let s = horizon(p, z, dir, top, out, edge, TAU / f32(COVERED_DIRECTIONS));
            if s < edge {
                open += 1.0 / (1.0 + s * s) - 1.0 / (1.0 + edge * edge);
            }
        }
        open /= f32(COVERED_DIRECTIONS);
    } else {
        for (var k = 0u; k < DIRECTIONS; k++) {
            let angle = (f32(k) + offset) * TAU / f32(DIRECTIONS);
            let cone = TAU / f32(DIRECTIONS);
            let s = horizon(p, z, vec2(cos(angle), sin(angle)), top, 1.0, 1e9, cone);
            // cos² of the horizon's angle.
            open += 1.0 / (1.0 + s * s);
        }
        open /= f32(DIRECTIONS);
    }
    textureStore(out_tex, id.xy, vec4(open, 0.0, 0.0, 1.0));
}
