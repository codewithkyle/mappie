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
// `heights` makes that height map; `main` works out how open the sky is at
// every other texel (sky light changes slowly, and the direct pass blends
// between them). Under a roof it's left at none: what comes in through
// doorways, windows and cave mouths is light_daylight.wgsl's to fill in.

/// The occluder mask; green is where the sky is covered (`mesh::COVERED`).
@group(0) @binding(2) var occluder_mask: texture_2d<f32>;
/// `heights` writes heights here (r, in texels); `main` how open the sky is
/// (r, 0 to 1).
@group(0) @binding(3) var out_tex: texture_storage_2d<rgba16float, write>;
/// The heights and their max-mips (light_mip.wgsl's `max_main`).
@group(0) @binding(4) var height_mips: texture_2d<f32>;
/// What's over the level (light_overhead.wgsl).
@group(0) @binding(5) var overhead: texture_2d<f32>;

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
    if blocked(p) {
        h = full_top(p);
    } else if textureLoad(occluder_mask, id.xy, 0).g > 0.5 {
        // A covered area has a roof as high as the walls around it.
        h = grid.wall_height;
    } else if grid.low_count > 0u {
        h = low_top(p);
    }
    h = max(h, overhead_at(p).top);
    textureStore(out_tex, id.xy, vec4(h, 0.0, 0.0, 1.0));
}

/// The steepest slope (rise over distance) anything rises to above `z`,
/// seen from `p` towards `dir`, as far as anything as tall as `top` could
/// still be steeper. The footprint read is as wide as `cone` (the gap
/// between directions).
fn horizon(p: vec2<f32>, z: f32, dir: vec2<f32>, top: f32, cone: f32) -> f32 {
    let levels = i32(textureNumLevels(height_mips));
    var slope = 0.0;
    var t = 1.0;
    for (var i = 0; i < MAX_STEPS; i++) {
        // Nothing further can be steeper than this.
        let steepest = (top - z) / t;
        if steepest <= max(slope, MIN_SLOPE) {
            break;
        }
        let at = p + dir * t;
        if !in_grid(at) {
            break;
        }
        let across = cone * t;
        let lod = clamp(i32(floor(log2(max(across, 1.0)))), 0, levels - 1);
        let h = textureLoad(height_mips, vec2<u32>(at) >> vec2(u32(lod)), lod).r;
        slope = max(slope, (h - z) / t);
        t += max(1.0, t * STEP_GROWTH);
    }
    return slope;
}

fn covered_at(p: vec2<f32>) -> bool {
    return in_grid(p) && textureLoad(occluder_mask, vec2<u32>(p), 0).g > 0.5;
}

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= grid.size / 2u) {
        return;
    }
    // One spot per 2x2 texels, at their middle.
    let p = vec2<f32>(id.xy * 2u) + 1.0;
    var z = 0.0;
    let top = max(tallest(), grid.overhead_top);
    if grid.low_count > 0u {
        z = low_top(p);
    }
    // Neighbouring spots look between each other's directions, so blended
    // they see four times as many.
    let offset = f32((id.x & 1u) + 2u * (id.y & 1u)) * 0.25;
    var open = 0.0;
    if !blocked(p) && covered_at(p) {
        // Under a roof, all of it for a tabletop picture; otherwise what
        // comes in through openings, which light_daylight.wgsl fills in.
        open = grid.sun_covered;
    } else {
        for (var k = 0u; k < DIRECTIONS; k++) {
            let angle = (f32(k) + offset) * TAU / f32(DIRECTIONS);
            let cone = TAU / f32(DIRECTIONS);
            let s = horizon(p, z, vec2(cos(angle), sin(angle)), top, cone);
            // cos² of the horizon's angle.
            open += 1.0 / (1.0 + s * s);
        }
        open /= f32(DIRECTIONS);
    }
    textureStore(out_tex, id.xy, vec4(open, 0.0, 0.0, 1.0));
}
