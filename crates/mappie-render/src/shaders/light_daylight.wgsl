// Daylight under roofs: how much of the sky's light comes in through
// doorways, windows and cave mouths, gathered by radiance cascades
// (light_gather.wgsl), so a small opening far off counts as surely as a
// wide one close by.
//
// A spot under a roof looks all round. Where the way is clear to somewhere
// open overhead, it gets the sky light there, less the further off that is:
// as the sine of the angle the roof's edge above the opening stands at,
// which is how much of the light through an opening that tall reaches a
// spot whichever way its surfaces face.
//
// That share is small, as it is in a real room, where eyes make up for it.
// `finish` does the same (the response of an eye used to `ADAPTED`): a spot
// is lit as the open ground outside its openings is, less the smaller the
// share of its surroundings they take up. So a room with windows is well
// lit near them and dimmer in its corners, and never brighter than outside.

/// The occluder mask; green is where the sky is covered (`mesh::COVERED`).
@group(0) @binding(5) var occluder_mask: texture_2d<f32>;
/// How open the sky is where it isn't covered, per 2x2 texels
/// (light_sky.wgsl); for `finish`, what's written is the same with the
/// covered spots filled in.
@group(0) @binding(6) var sky_open: texture_2d<f32>;
/// What's over the level (light_overhead.wgsl).
@group(0) @binding(7) var overhead: texture_2d<f32>;

/// The share of a covered spot's surroundings that openings take up at
/// which it's lit half as well as the ground outside them.
const ADAPTED: f32 = 0.012;
/// How far past where a ray comes out from under a roof the sky's light is
/// read: the spots right at the edge are partly under it.
const OUTSIDE: f32 = 2.0;
/// The most steps `in_sight` takes, each as long as the nearest occluder is
/// far: past that, what's between counts as blocked.
const SIGHT_STEPS: i32 = 24;

fn covered_at(p: vec2<f32>) -> bool {
    return textureLoad(occluder_mask, vec2<u32>(p), 0).g > 0.5;
}

/// How open the sky is at `p`.
fn open_at(p: vec2<f32>) -> f32 {
    let q = min(vec2<u32>(max(p, vec2(0.0))) / 2u, textureDimensions(sky_open) - 1u);
    return textureLoad(sky_open, q, 0).r;
}

/// How high an opening is for a ray along `dir` that comes out from under a
/// roof at `p`: up to that roof's edge, or to `first`, the roof over where
/// the ray came from, if that's lower.
fn edge_height(p: vec2<f32>, dir: vec2<f32>, first: f32) -> f32 {
    if grid.overhead_top <= 0.0 {
        return grid.wall_height;
    }
    return min(overhead_at(p - dir * OUTSIDE).bottom, first);
}

/// Whether nothing blocks light between `a` and `b`. Daylight is made
/// much of where there's little, so none may come by a probe on the other
/// side of a wall: a room without openings stays dark.
fn in_sight(a: vec2<f32>, b: vec2<f32>) -> bool {
    let dist = distance(a, b);
    let dir = (b - a) / max(dist, 1e-3);
    var t = 0.0;
    for (var i = 0; i < SIGHT_STEPS && t < dist; i++) {
        let d = sdf_at(a + dir * t) - 0.5;
        if d <= 0.0 {
            return false;
        }
        t += max(d, 1.0);
    }
    return t >= dist && !blocked(b);
}

/// Daylight arriving at `origin` from `dir` between distances `start` and
/// `end`: how much of an opening's light gets this far (g), that times how
/// open the sky is outside it (r), and whether what's beyond still gets
/// through (a).
fn trace(origin: vec2<f32>, dir: vec2<f32>, start: f32, end: f32) -> vec4<f32> {
    let max_step = max((end - start) / INTERVAL_STEPS, 1.0);
    let stop = one_way_cut(origin, dir, 0.0, end);
    // A probe's interval starts some way off, and what's before it was
    // clear for the probe below that takes this, not for this one: a wall
    // there would let the far side's light through.
    if stop < start || !in_sight(origin, origin + dir * start) {
        return vec4(0.0);
    }
    var t = start;
    var roof = overhead_at(origin).bottom;
    if roof >= NOTHING {
        roof = grid.wall_height;
    }
    for (var i = 0; i < MAX_STEPS && t < stop; i++) {
        let p = origin + dir * t;
        if !in_grid(p) {
            return vec4(0.0);
        }
        let d = sdf_at(p) - 0.5;
        if d <= 0.0 {
            return vec4(0.0);
        }
        if !covered_at(p) {
            let height = edge_height(p, dir, roof);
            let reaches = height / length(vec2(height, t));
            return vec4(open_at(p + dir * OUTSIDE) * reaches, reaches, 0.0, 0.0);
        }
        // Never step past the nearest occluder, so thin walls aren't skipped.
        t += min(clamp(d, 1.0, max_step), stop - t);
    }
    return vec4(0.0, 0.0, 0.0, select(1.0, 0.0, stop < end));
}

/// Fills in the covered spots of `sky_open` from cascade 0 (as `upper`):
/// the average over a probe's 4 directions, as an eye would see it.
@compute @workgroup_size(8, 8)
fn finish(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= grid.size / 2u) {
        return;
    }
    let texel = id.xy * 2u;
    let p = vec2<f32>(texel) + 1.0;
    var open = textureLoad(sky_open, id.xy, 0).r;
    if !blocked(p) && covered_at(p) {
        let sum = textureLoad(upper, texel, 0) + textureLoad(upper, texel + vec2(1u, 0u), 0)
            + textureLoad(upper, texel + vec2(0u, 1u), 0) + textureLoad(upper, texel + vec2(1u, 1u), 0);
        open = sum.r / (sum.g + 4.0 * ADAPTED);
    }
    textureStore(cascade_out, id.xy, vec4(open, 0.0, 0.0, 1.0));
}
