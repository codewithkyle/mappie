// The pattern of clouds' shade on the ground, shared by the lighting
// (light_reach.wgsl), which works still clouds into the light, and the
// blit (blit.wgsl), which lays drifting ones over it as it's drawn.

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

/// How much the pattern at `q` loses to a gap: 0 outside the gaps, and
/// everywhere when `least` (the gaps' threshold) is below 0. The gaps are
/// a coarser pattern of their own, so what's left between them is mostly
/// whole clouds, where they were.
fn cloud_gap(q: vec2<f32>, seed: u32, least: f32) -> f32 {
    if least < 0.0 {
        return 0.0;
    }
    let gap_seed = seed ^ 0x5bd1e995u;
    let g = q / CLOUD_GAP;
    let turned = vec2(1.6 * g.x + 1.2 * g.y, -1.2 * g.x + 1.6 * g.y);
    let there = mix(cloud_noise(g, gap_seed), cloud_noise(turned, gap_seed + 1013u), 0.3);
    return max(least - there, 0.0) * CLOUD_GAP_SLOPE;
}

/// How much of a cloud's shade falls at `q` (in pattern units, a cloud's
/// size to one), 0 to 1. The pattern is five octaves of noise, each turned
/// and twice as fine, spread about 0.5 (Rust's `Sun::cloud_threshold`
/// relies on how); above `threshold` it's shade, with a soft edge. `least`
/// is the gaps' threshold (`Sun::cloud_gap_threshold`).
fn cloud_cover(at: vec2<f32>, seed: u32, threshold: f32, least: f32) -> f32 {
    var q = at;
    let gap = cloud_gap(q, seed, least);
    var sum = 0.0;
    var amp = 0.5;
    var total = 0.0;
    for (var o = 0u; o < 5u; o++) {
        sum += amp * cloud_noise(q, seed + o * 1013u);
        total += amp;
        q = vec2(1.6 * q.x + 1.2 * q.y, -1.2 * q.x + 1.6 * q.y);
        amp *= 0.5;
    }
    return smoothstep(threshold - CLOUD_EDGE, threshold + CLOUD_EDGE, sum / total - gap);
}

/// `cloud_cover` with no detail: only the two coarsest octaves, the
/// finer ones taken at their average, and an edge `edge` wide each side
/// of the threshold (pattern values): about the pattern blurred, for
/// light that comes from the ground around a spot.
fn cloud_cover_soft(at: vec2<f32>, seed: u32, threshold: f32, least: f32, edge: f32) -> f32 {
    let gap = cloud_gap(at, seed, least);
    let turned = vec2(1.6 * at.x + 1.2 * at.y, -1.2 * at.x + 1.6 * at.y);
    // The finer octaves' amplitudes add up to 0.21875, about 0.5 each.
    let sum = 0.5 * cloud_noise(at, seed) + 0.25 * cloud_noise(turned, seed + 1013u) + 0.109375;
    return smoothstep(threshold - edge, threshold + edge, sum / 0.96875 - gap);
}
