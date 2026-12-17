// How much of each light and the sun reaches a spot, with soft shadows, for
// light_direct.wgsl and light_water.wgsl (bindings 5, 6 and up from 10 are
// theirs): every light
// is a disk, and a texel sees the fraction of it not hidden by occluders.
// Occluders lower than the walls stop only rays that pass below their
// tops, on the way up from the floor (or from their own tops) to the
// light's height; those taller than the walls stand in the way of the sun
// and of lights hung above the walls.

struct Light {
    pos: vec2<f32>,
    radius: f32,
    rotation: f32,
    /// sRGB-encoded, intensity included.
    color: vec3<f32>,
    /// Layer of `cookies` holding the light's falloff.
    layer: u32,
    shadows: u32,
    /// How high it hangs, in texels.
    height: f32,
}

@group(0) @binding(2) var<storage, read> lights: array<Light>;
@group(0) @binding(3) var cookies: texture_2d_array<f32>;
@group(0) @binding(4) var cookie_sampler: sampler;
/// Walls and paths that stop light one way (light_one_way.wgsl).
@group(0) @binding(7) var<storage, read> one_way: array<OneWay>;
/// The occluder mask; its green is where the sky is covered
/// (`mesh::COVERED`): roofed as high as the walls, so the sun only comes in
/// through doorways and windows.
@group(0) @binding(8) var occluder_mask: texture_2d<f32>;
/// What's over the level (light_overhead.wgsl).
@group(0) @binding(9) var overhead: texture_2d<f32>;

/// How deep into an occluder a texel can be and still count as lit from
/// above: walls and pillars are lit on top, so rays start where they leave
/// the occluder they're in.
const MAX_SKIP: f32 = 64.0;
/// How far, in texels, a ray from the top of a wall has to be from any wall
/// before it counts what's in its way. The edge of a wall's art is rough,
/// and bumps on it would streak the top with their shadows.
const CLEAR: f32 = 2.5;
/// How far across walls light gets before it starts to fade, to nothing at
/// `MAX_SKIP`: stopping all at once would show as a jagged edge.
const FADE: f32 = 16.0;
const MAX_STEPS: i32 = 256;

/// The light's texture, which spans its whole range.
fn falloff(l: Light, p: vec2<f32>) -> f32 {
    let rel = p - l.pos;
    if dot(rel, rel) >= l.radius * l.radius {
        return 0.0;
    }
    let c = cos(l.rotation);
    let s = sin(l.rotation);
    let local = vec2(c * rel.x + s * rel.y, -s * rel.x + c * rel.y);
    let uv = local / (2.0 * l.radius) + 0.5;
    return textureSampleLevel(cookies, cookie_sampler, uv, l.layer, 0.0).r;
}

/// How far above its own floor (or top) a ray starts, in texels, so the top
/// it leaves from doesn't shadow it.
const LIFT: f32 = 1.0;

/// Distance from `at`, `z` texels up, to the nearest occluder lower than
/// the walls in 3D (across the floor to its outline, and up to its top), or
/// `d` if none is nearer than that; 0 inside one. Only when `low`.
fn low_distance(at: vec2<f32>, z: f32, d: f32, low: bool) -> f32 {
    // The last of their fields holds every lower occluder, so none is
    // nearer than its distance across the floor (give or take the blend,
    // under a texel).
    if !low || sdf_class_at(grid.low_count, at) - 1.5 >= d {
        return d;
    }
    // Of the fields taller than the ray, the lowest is nearest: it holds
    // all the others' occluders. Those lower than the ray are each further
    // above, and once that's further than what's been found, so are the
    // rest.
    var first = 1u;
    for (var k = 2u; k <= grid.low_count; k++) {
        if class_height(k) > z {
            first = k;
        }
    }
    var nearest = d;
    for (var k = first; k <= grid.low_count; k++) {
        let over = z - class_height(k);
        if over >= nearest {
            break;
        }
        let across = sdf_class_smooth(k, at) - 0.5;
        if across <= 0.0 && over <= 0.0 {
            return 0.0;
        }
        nearest = min(nearest, length(max(vec2(across, over), vec2(0.0))));
    }
    return nearest;
}

/// Fraction of a light's disk at `light`, hanging `height` texels up,
/// visible from `p`. Occluders `p` or the light sit in are ignored for up
/// to `max_skip` texels.
fn visibility(p: vec2<f32>, light: vec2<f32>, height: f32, max_skip: f32) -> f32 {
    let to_light = light - p;
    let dist = length(to_light);
    if dist < 1.0 {
        return 1.0;
    }
    let dir = to_light / dist;
    let past_one_way = one_way_visibility(p, light, dist);
    if past_one_way <= 0.0 {
        return 0.0;
    }
    var t = 0.0;
    // Up to the light, as it may be in the same wall.
    while t < dist && blocked(p + dir * t) {
        t += 1.0;
        if t > max_skip {
            return 0.0;
        }
    }
    var across = 1.0;
    if t > 0.0 && max_skip >= MAX_SKIP {
        while t < min(max_skip, dist) && sdf_at(p + dir * t) < CLEAR {
            t += 1.0;
        }
        if t < dist && blocked(p + dir * t) {
            return 0.0;
        }
        across = 1.0 - smoothstep(FADE, MAX_SKIP, min(t, dist));
    }
    // A light inside an occluder (a torch on a wall) shines out of it, from
    // a little clear of its face: right at the face, where in a texel the
    // ray stops would show as grain.
    var end = dist;
    while end > t && dist - end < MAX_SKIP && sdf_smooth(p + dir * end) < 1.0 {
        end -= 1.0;
    }

    // Soft shadows from the distance field: at distance t the cone from p
    // to the light's disk is `w` wide, and an occluder `d` from the ray
    // covers more of it the closer it gets. The disk shrinks to clear the
    // occluder the light is next to (or shines out of): that one would
    // otherwise half-hide it from everywhere, and the tiny gaps it leaves
    // make grain and bands.
    let r = clamp(sdf_smooth(p + dir * end) - 0.5, 0.5, max(grid.light_radius, 0.5));
    // The blended distance keeps penumbras on open floor smooth. A ray
    // from inside an occluder starts at its edge, where the blend is noisy
    // (it depends on where in a texel the ray left); the texel's own
    // distance is steady there.
    let on_floor = t == 0.0;
    // Lower occluders only matter to rays from the floor or from their own
    // tops; from the top of a wall a ray passes over them. The ray climbs
    // from `start` to the light's height.
    let low = grid.low_count > 0u && on_floor;
    let start = select(0.0, low_top(p) + LIFT, low);
    // A light hung above the walls sees over them.
    let over_walls = height > grid.wall_height;
    var vis = 1.0;
    for (var i = 0; i < MAX_STEPS && t < end; i++) {
        let at = p + dir * t;
        let z = start + (height - start) * t / dist;
        var d = select(sdf_at(at), sdf_smooth(at), on_floor) - 0.5;
        if over_walls {
            d = sdf_full_3d(at, z, on_floor);
        }
        if d <= 0.0 {
            return 0.0;
        }
        d = min(d, low_distance(at, z, d, low));
        if d <= 0.0 {
            return 0.0;
        }
        let w = max(r * t / dist, 0.5);
        vis = min(vis, smoothstep(0.0, 1.0, d / w));
        if vis < 0.005 {
            return 0.0;
        }
        t += clamp(d, 0.75, 32.0);
    }
    return min(vis, past_one_way) * across;
}

fn covered_at(p: vec2<f32>) -> bool {
    return in_grid(p) && textureLoad(occluder_mask, vec2<u32>(p), 0).g > 0.5;
}

/// How many samples `roof_visibility` takes across a roof's edge.
const ROOF_SAMPLES: i32 = 8;

/// How much of the sun gets past the roofs on the way from `p`, whose ray
/// towards it climbs from `start` and reaches the walls' height (and the
/// roofs, which are as high) `t_roof` texels across. Whatever is covered
/// there, the ray meets from below: it came in under the roof, through a
/// doorway or a window, or through a wall, which stops it anyway. Its edge
/// is soft as the walls' shadows are: a sample either side of where the
/// ray meets the roof, over as far as the penumbra is wide there.
fn roof_visibility(p: vec2<f32>, t_roof: f32) -> f32 {
    let dir = grid.sun_dir;
    let w = clamp(grid.sun_soft * t_roof, 0.5, min(t_roof, 16.0));
    var open = 0.0;
    for (var i = 0; i < ROOF_SAMPLES; i++) {
        let s = (f32(i) + 0.5) / f32(ROOF_SAMPLES) * 2.0 - 1.0;
        if !covered_at(p + dir * (t_roof + s * w)) {
            open += 1.0;
        }
    }
    return smoothstep(0.0, 1.0, open / f32(ROOF_SAMPLES));
}

/// How many rays `overhead_visibility` sends where a shadow's edge is,
/// spread over the sun, and how many of those, round its rim, it sends
/// first to find out whether one is.
const OVERHEAD_RAYS: i32 = 24;
const OVERHEAD_RIM: i32 = 8;
/// The most steps each takes. Few need many: where nothing's near they go
/// by the coarsest mip.
const OVERHEAD_STEPS: i32 = 96;
/// Turning each point of a spiral this far from the last spreads them
/// evenly over a disk.
const GOLDEN_ANGLE: f32 = 2.39996323;

/// Whether a ray from `p`, `z` texels up, that goes along unit `dir` and
/// climbs `slope` a texel gets past everything overhead. It goes from one
/// square of the mips to the next, into finer ones where it meets
/// something and back to coarser ones where it doesn't.
fn past_overhead(p: vec2<f32>, z: f32, dir: vec2<f32>, slope: f32) -> bool {
    let coarsest = textureNumLevels(overhead) - 1u;
    // Along an axis the ray hardly moves on, the next square is far off.
    let inverse = 1.0 / select(dir, vec2(1e-6), abs(dir) < vec2(1e-6));
    let ahead = step(vec2(0.0), dir);
    var mip = 0u;
    var t = 0.0;
    for (var i = 0; i < OVERHEAD_STEPS; i++) {
        let here = z + slope * t;
        let at = p + dir * t;
        if here >= grid.overhead_top || !in_grid(at) {
            return true;
        }
        let side = f32(1u << mip);
        let square = floor(at / side);
        let out = ((square + ahead) * side - p) * inverse;
        // A little into the next square, or it would never leave this one.
        let next = max(min(out.x, out.y), t) + 0.01;
        let o = overhead_mip(vec2<i32>(square), mip);
        if z + slope * next >= o.bottom && here < o.top {
            if mip == 0u {
                return false;
            }
            mip -= 1u;
            continue;
        }
        t = next;
        mip = min(mip + 1u, coarsest);
    }
    return true;
}

/// How much of the sun `p` sees past what's overhead, from `z` texels up:
/// the share of rays to points all over the sun's disk that get past.
fn overhead_visibility(p: vec2<f32>, z: f32) -> f32 {
    let sun = normalize(vec3(grid.sun_dir, grid.sun_slope));
    let side = vec3(-grid.sun_dir.y, grid.sun_dir.x, 0.0);
    let up = vec3(-grid.sun_dir * sun.z, length(sun.xy));
    var open = 0;
    // From the rim in.
    for (var i = 0; i < OVERHEAD_RAYS; i++) {
        // Where the whole rim sees the sun or none of it does, so does the
        // rest.
        if i == OVERHEAD_RIM && (open == 0 || open == OVERHEAD_RIM) {
            return f32(open / OVERHEAD_RIM);
        }
        let r = sqrt((f32(OVERHEAD_RAYS - i) - 0.5) / f32(OVERHEAD_RAYS));
        let a = f32(i) * GOLDEN_ANGLE;
        let q = vec2(cos(a), sin(a)) * r;
        let ray = sun + (side * q.x + up * q.y) * grid.sun_soft;
        let across = max(length(ray.xy), 1e-4);
        // From all over the texel too, so a small sun's shadows aren't
        // jagged.
        if past_overhead(p + q * 0.5, z, ray.xy / across, max(ray.z / across, 0.02)) {
            open += 1;
        }
    }
    return smoothstep(0.0, 1.0, f32(open) / f32(OVERHEAD_RAYS));
}

fn cloud_hash(x: u32) -> u32 {
    let v = x * 747796405u + 2891336453u;
    let w = ((v >> ((v >> 28u) + 4u)) ^ v) * 277803737u;
    return (w >> 22u) ^ w;
}

/// A random value (0 to 1) at whole point `i` of the cloud pattern.
fn cloud_lattice(i: vec2<i32>, seed: u32) -> f32 {
    let h = cloud_hash(bitcast<u32>(i.x) ^ cloud_hash(bitcast<u32>(i.y) ^ seed));
    return f32(h) / 4294967295.0;
}

/// Smooth noise: the lattice's values blended between whole points.
fn cloud_noise(q: vec2<f32>, seed: u32) -> f32 {
    let i = vec2<i32>(floor(q));
    let f = q - floor(q);
    let u = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
    let a = cloud_lattice(i, seed);
    let b = cloud_lattice(i + vec2(1, 0), seed);
    let c = cloud_lattice(i + vec2(0, 1), seed);
    let d = cloud_lattice(i + vec2(1, 1), seed);
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

/// How wide the soft edge of a cloud's shade is, in pattern values.
const CLOUD_EDGE: f32 = 0.035;
/// How big the gaps between clouds are, in clouds across.
const CLOUD_GAP: f32 = 1.6;
/// How sharply clouds thin out into a gap.
const CLOUD_GAP_SLOPE: f32 = 2.0;

/// How much the pattern at `q` loses to a gap: 0 outside the gaps. The
/// gaps are a coarser pattern of their own, so what's left between them is
/// mostly whole clouds, where they were.
fn cloud_gap(q: vec2<f32>) -> f32 {
    let least = grid.clouds.w;
    if least < 0.0 {
        return 0.0;
    }
    let seed = grid.cloud_seed.x ^ 0x5bd1e995u;
    let g = q / CLOUD_GAP;
    let turned = vec2(1.6 * g.x + 1.2 * g.y, -1.2 * g.x + 1.6 * g.y);
    let there = mix(cloud_noise(g, seed), cloud_noise(turned, seed + 1013u), 0.3);
    return max(least - there, 0.0) * CLOUD_GAP_SLOPE;
}

/// How much sunlight the clouds let through to `p` (1 where there are
/// none). The pattern is five octaves of noise, each turned and twice as
/// fine, spread about 0.5 (Rust's `Sun::cloud_threshold` relies on how);
/// above the threshold it's shade, with a soft edge.
fn cloud_light(p: vec2<f32>) -> f32 {
    let shade = grid.clouds.z;
    if shade <= 0.0 {
        return 1.0;
    }
    var q = (p - grid.cloud_offset.xy) / grid.clouds.y;
    let gap = cloud_gap(q);
    var sum = 0.0;
    var amp = 0.5;
    var total = 0.0;
    for (var o = 0u; o < 5u; o++) {
        sum += amp * cloud_noise(q, grid.cloud_seed.x + o * 1013u);
        total += amp;
        q = vec2(1.6 * q.x + 1.2 * q.y, -1.2 * q.x + 1.6 * q.y);
        amp *= 0.5;
    }
    let t = grid.clouds.x;
    return 1.0 - shade * smoothstep(t - CLOUD_EDGE, t + CLOUD_EDGE, sum / total - gap);
}

/// Fraction of the sun's disk visible from `p`. Under a roof only what
/// comes in through doorways and windows reaches; for a tabletop picture,
/// with no roofs, all of it (`grid.sun_covered`). Tops of walls get all of
/// it that gets past the levels above, unless `max_skip` is too short to leave the wall, as for the light a
/// wall's faces reflect: then only the face towards the sun is lit.
fn sun_visibility(p: vec2<f32>, max_skip: f32) -> f32 {
    let dir = grid.sun_dir;
    let over = grid.overhead_top > 0.0;
    var t = 0.0;
    var start = 0.0;
    if blocked(p) {
        if max_skip >= MAX_SKIP {
            if !over || (grid.sun_covered > 0.0 && covered_at(p)) {
                return 1.0;
            }
            return overhead_visibility(p, full_top(p) + OVER_WALLS);
        }
        while blocked(p + dir * t) {
            t += 1.0;
            if t > max_skip {
                return 0.0;
            }
        }
    } else if grid.sun_covered > 0.0 && covered_at(p) {
        return grid.sun_covered;
    }
    let on_floor = t == 0.0;
    let low = grid.low_count > 0u && on_floor;
    if low {
        start = low_top(p) + LIFT;
    }
    // Past the tallest occluder's height, nothing is in the way.
    let top = tallest();
    if start >= top {
        if over {
            return overhead_visibility(p, start);
        }
        return 1.0;
    }
    let end = t + (top - start) / grid.sun_slope;
    var past_one_way = 1.0;
    if end >= 1.0 {
        past_one_way = one_way_visibility(p, p + dir * end, end);
        if past_one_way <= 0.0 {
            return 0.0;
        }
    }
    var vis = 1.0;
    if over {
        vis = overhead_visibility(p + dir * t, start + grid.sun_slope * t);
        if vis < 0.005 {
            return 0.0;
        }
    } else if grid.sun_covered <= 0.0 && start < grid.wall_height {
        vis = roof_visibility(p, (grid.wall_height - start) / grid.sun_slope);
        if vis < 0.005 {
            return 0.0;
        }
    }
    for (var i = 0; i < MAX_STEPS && t < end; i++) {
        let at = p + dir * t;
        if !in_grid(at) {
            break;
        }
        let z = start + grid.sun_slope * t;
        var d = sdf_full_3d(at, z, on_floor);
        if d <= 0.0 {
            return 0.0;
        }
        d = min(d, low_distance(at, z, d, low));
        if d <= 0.0 {
            return 0.0;
        }
        let w = max(grid.sun_soft * t, 0.5);
        vis = min(vis, smoothstep(0.0, 1.0, d / w));
        if vis < 0.005 {
            return 0.0;
        }
        // `d` is a distance in 3D and the ray climbs as it goes.
        t += clamp(d * grid.sun_step, 0.75, 32.0);
    }
    return min(vis, past_one_way);
}
