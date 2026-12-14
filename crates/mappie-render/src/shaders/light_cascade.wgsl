// One radiance cascade: gathers bounced light from every direction.
//
// Cascade i has a probe every 2^(i+1) texels and 4^(i+1) directions per
// probe, stored as a 2^(i+1)-square block of texels, so every cascade is the
// grid's size. Each probe direction only looks along its own distance
// interval (4x longer per cascade, with 4x the directions), then adds what
// the next cascade saw beyond it.
//
// The floor is treated as a thin glowing haze: light carries `1 /
// extinction` texels before fading. Occluders stop it, glowing with what
// lights their faces and with their own glow.

@group(0) @binding(2) var emission: texture_2d<f32>;
@group(0) @binding(3) var emission_sampler: sampler;
@group(0) @binding(4) var albedo: texture_2d<f32>;
@group(0) @binding(5) var surface: texture_2d<f32>;
@group(0) @binding(6) var upper: texture_2d<f32>;
@group(0) @binding(7) var cascade_out: texture_storage_2d<rgba16float, write>;
/// Walls and paths that stop light one way (light_one_way.wgsl).
@group(0) @binding(8) var<storage, read> one_way: array<OneWay>;
/// What glows (light_emit.wgsl).
@group(0) @binding(9) var glow: texture_2d<f32>;

const TAU: f32 = 6.28318530718;
/// Length of cascade 0's interval.
const BASE_INTERVAL: f32 = 2.0;
/// Steps per interval through open floor.
const INTERVAL_STEPS: f32 = 12.0;
const MAX_STEPS: i32 = 128;

fn interval_start(i: u32) -> f32 {
    return BASE_INTERVAL * (pow(4.0, f32(i)) - 1.0) / 3.0;
}

/// Light arriving at `origin` from `dir` between distances `start` and
/// `end` (rgb), and how much of what's beyond still gets through (a).
fn trace(origin: vec2<f32>, dir: vec2<f32>, start: f32, end: f32) -> vec4<f32> {
    let max_step = max((end - start) / INTERVAL_STEPS, 1.0);
    // A one-way line stopping light from beyond it ends the interval
    // there, with nothing getting through; one before the interval starts
    // hides all of it.
    let stop = one_way_cut(origin, dir, 0.0, end);
    if stop < start {
        return vec4(0.0);
    }
    var light = vec3(0.0);
    var through = 1.0;
    var t = start;
    for (var i = 0; i < MAX_STEPS && t < stop; i++) {
        let p = origin + dir * t;
        if !in_grid(p) {
            break;
        }
        let d = sdf_at(p) - 0.5;
        if d <= 0.0 {
            let q = vec2<u32>(p);
            // Lit faces reflect, and glowing ones give off their own.
            let e = albedo_to_linear(textureLoad(albedo, q, 0).rgb) * textureLoad(surface, q, 0).rgb * grid.bounce
                + textureLoad(glow, q, 0).rgb;
            return vec4(light + through * e, 0.0);
        }
        // Never step past the nearest occluder, so thin walls aren't skipped.
        let dt = min(clamp(d, 1.0, max_step), stop - t);
        let mid = (p + dir * (dt * 0.5)) / vec2<f32>(grid.size);
        let m = textureSampleLevel(emission, emission_sampler, mid, log2(dt));
        let absorbed = 1.0 - exp(-grid.extinction * dt);
        light += through * absorbed * m.rgb / max(m.a, 0.05);
        through *= 1.0 - absorbed;
        t += dt;
    }
    return vec4(light, select(through, 0.0, stop < end));
}

/// Average of the 4 directions in cascade `block`'s probe that refine
/// direction `k` of the cascade below.
fn upper_probe(probe: vec2<i32>, k: u32, block: u32) -> vec3<f32> {
    var sum = vec3(0.0);
    for (var j = 0u; j < 4u; j++) {
        let kk = 4u * k + j;
        let texel = vec2<u32>(probe) * block + vec2(kk % block, kk / block);
        sum += textureLoad(upper, texel, 0).rgb;
    }
    return sum * 0.25;
}

/// What the next cascade up sees past this interval, interpolated between
/// its four probes nearest `origin`. Probes a one-way line stops light from
/// are left out, as the line is too thin to keep them apart otherwise.
fn merge(origin: vec2<f32>, k: u32, block: u32) -> vec3<f32> {
    let probes = vec2<i32>(grid.size / block);
    let g = origin / f32(block) - 0.5;
    let base = vec2<i32>(floor(g));
    let f = g - floor(g);
    let hi = probes - 1;
    let p00 = clamp(base, vec2(0), hi);
    let p11 = clamp(base + 1, vec2(0), hi);
    let p10 = vec2(p11.x, p00.y);
    let p01 = vec2(p00.x, p11.y);
    let w = vec4(
        (1.0 - f.x) * (1.0 - f.y) * seen_from(p00, origin, block),
        f.x * (1.0 - f.y) * seen_from(p10, origin, block),
        (1.0 - f.x) * f.y * seen_from(p01, origin, block),
        f.x * f.y * seen_from(p11, origin, block),
    );
    let total = w.x + w.y + w.z + w.w;
    if total <= 0.0 {
        return vec3(0.0);
    }
    let sum = w.x * upper_probe(p00, k, block) + w.y * upper_probe(p10, k, block)
        + w.z * upper_probe(p01, k, block) + w.w * upper_probe(p11, k, block);
    return sum / total;
}

/// 1 if light from upper probe `probe` reaches `origin` past one-way lines,
/// otherwise 0.
fn seen_from(probe: vec2<i32>, origin: vec2<f32>, block: u32) -> f32 {
    let to = (vec2<f32>(probe) + 0.5) * f32(block) - origin;
    let dist = length(to);
    if dist < 1e-3 {
        return 1.0;
    }
    return select(0.0, 1.0, one_way_cut(origin, to / dist, 0.0, dist) >= dist);
}

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= grid.size) {
        return;
    }
    let i = grid.pass_arg;
    let block = 2u << i;
    let probe = id.xy / block;
    let cell = id.xy % block;
    let k = cell.y * block + cell.x;
    let angle = (f32(k) + 0.5) * TAU / f32(block * block);
    let dir = vec2(cos(angle), sin(angle));
    let origin = (vec2<f32>(probe) + 0.5) * f32(block);

    var r = trace(origin, dir, interval_start(i), interval_start(i + 1u));
    if i + 1u < grid.cascade_count && r.a > 0.001 {
        r = vec4(r.rgb + r.a * merge(origin, k, block * 2u), 0.0);
    }
    textureStore(cascade_out, id.xy, r);
}
