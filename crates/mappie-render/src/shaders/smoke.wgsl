// Smoke, fog and haze, drawn over the whole map from how much of it is
// painted at each point and some noise: no textures. It's drawn in full
// light like the rest of the map; `cover` then tells the last pass how much
// of what's seen is smoke, which is lit by softer light than the ground.

struct SmokeParams {
    /// Its colour (sRGB), and how much the thickest of it hides (a).
    color: vec4<f32>,
    /// How far the billows are moved, in cells.
    offset: vec2<f32>,
    /// A unit vector pointing where the wind blows.
    blows: vec2<f32>,
    /// How much lies over the whole map, 0..1.
    everywhere: f32,
    /// 0 an even haze, 1 separate billows.
    patchiness: f32,
    /// Cells a billow is across.
    size: f32,
    /// How many times longer than wide billows are.
    stretch: f32,
    /// Cells a second.
    drift: f32,
    seed: u32,
    _pad0: f32,
    _pad1: f32,
}

/// How much is painted, 0..1, its edges already soft.
@group(1) @binding(0) var painted: texture_2d<f32>;
@group(1) @binding(1) var painted_samp: sampler;
@group(1) @binding(2) var<uniform> smoke: SmokeParams;

const TAU: f32 = 6.2831853;
const OCTAVES: i32 = 5;

fn hash(p: vec2<i32>, seed: u32) -> f32 {
    var h = (bitcast<u32>(p.x) * 0x8da6b343u) ^ (bitcast<u32>(p.y) * 0xd8163841u) ^ (seed * 0xcb1ab31fu);
    h = (h ^ (h >> 15u)) * 0x2c1b3c6du;
    h = (h ^ (h >> 12u)) * 0x297a2d39u;
    h = h ^ (h >> 15u);
    return f32(h) / 4294967295.0;
}

fn gradient(i: vec2<i32>, seed: u32) -> vec2<f32> {
    let a = hash(i, seed) * TAU;
    return vec2(cos(a), sin(a));
}

/// Smooth gradient noise, about -0.7..0.7.
fn noise(p: vec2<f32>, seed: u32) -> f32 {
    let i = vec2<i32>(floor(p));
    let f = fract(p);
    let u = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
    let n00 = dot(gradient(i, seed), f);
    let n10 = dot(gradient(i + vec2(1, 0), seed), f - vec2(1.0, 0.0));
    let n01 = dot(gradient(i + vec2(0, 1), seed), f - vec2(0.0, 1.0));
    let n11 = dot(gradient(i + vec2(1, 1), seed), f - vec2(1.0, 1.0));
    return mix(mix(n00, n10, u.x), mix(n01, n11, u.x), u.y);
}

/// How high the smoke billows at `q` (in billows), about 0..1: big shapes
/// with smaller ones on them. `px` is billows per pixel; what would be
/// smaller than a pixel or two is left out instead of shimmering.
fn billows(q: vec2<f32>, px: f32) -> f32 {
    var p = q;
    var amp = 0.5;
    var sum = 0.0;
    var width = px;
    for (var o = 0; o < OCTAVES; o++) {
        let shown = clamp(1.0 / (width * 2.0) - 1.0, 0.0, 1.0);
        if shown <= 0.0 {
            break;
        }
        sum += amp * shown * noise(p, smoke.seed + u32(o) * 101u);
        // Turned each time, so the layers' grids don't line up.
        p = vec2(p.x * 1.62 - p.y * 1.2, p.x * 1.2 + p.y * 1.62) + 7.3;
        width *= 2.02;
        amp *= 0.5;
    }
    return 0.5 + sum * 1.1;
}

struct SmokeOut {
    @location(0) color: vec4<f32>,
    @location(1) glow: vec4<f32>,
    /// How much of what's seen here is smoke.
    @location(2) cover: vec4<f32>,
}

@fragment
fn fs_smoke(v: MapVarying) -> SmokeOut {
    let here = textureSampleLevel(painted, painted_samp, v.world / globals.map_size, 0.0).r;
    // Both together: what's painted adds to what's everywhere.
    let amount = 1.0 - (1.0 - clamp(here, 0.0, 1.0)) * (1.0 - smoke.everywhere);
    if amount <= 0.002 {
        return SmokeOut(vec4(0.0), vec4(0.0), vec4(0.0));
    }

    // In billows, along the wind and across it.
    let size = max(smoke.size, 0.05);
    let px = 1.0 / (globals.zoom * globals.cell_size * size);
    let t = globals.time;
    let p = v.world / globals.cell_size - smoke.offset - smoke.blows * (smoke.drift * t);
    let across = vec2(-smoke.blows.y, smoke.blows.x);
    var q = vec2(dot(p, smoke.blows) / smoke.stretch, dot(p, across)) / size;
    // Pushed about by slower, bigger noise, the way smoke curls. While it
    // moves, that changes too, so it churns rather than sliding along.
    let churn = t * smoke.drift * 0.12 / size;
    let push = vec2(
        noise(q * 0.9 + vec2(churn, 3.7), smoke.seed + 911u),
        noise(q * 0.9 + vec2(9.2, -churn), smoke.seed + 1217u),
    );
    q += push * 0.5;

    let height = billows(q, px);
    // Where there's little of it, only the highest billows are left, as
    // wisps; where there's most, the gaps between them nearly close.
    let low = 0.5 - 0.45 * amount;
    let broken = smoothstep(low, low + 0.5, height);
    let a = min(amount * (1.0 + smoke.patchiness), 1.0)
        * mix(1.0, broken, smoke.patchiness) * smoke.color.a;

    // Lit from the top left, as the rest of the map's art is.
    let side = vec2(-0.6, -0.8);
    let toward = vec2(dot(side, smoke.blows), dot(side, across)) * 0.12;
    let slope = clamp((height - billows(q + toward, px)) * 5.0, -1.0, 1.0);
    let shade = 1.0 + (slope * 0.22 + (height - 0.5) * 0.45) * smoke.patchiness;
    let c = clamp(smoke.color.rgb * shade, vec3(0.0), vec3(1.0));
    // It hides what glows beneath it, as it hides its colour.
    return SmokeOut(vec4(c * a, a), vec4(0.0, 0.0, 0.0, a), vec4(a));
}
