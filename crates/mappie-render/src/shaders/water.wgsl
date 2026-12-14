// Water, drawn over the whole map from how far each point is from the
// shore. Everything here is worked out from that distance and some noise:
// no textures.

struct WaterParams {
    /// Colours, sRGB with straight alpha (how much they hide beneath).
    deep: vec4<f32>,
    shallow: vec4<f32>,
    /// Alpha 0 when the wet edge is off.
    wet: vec4<f32>,
    /// Alpha 0 when there's no foam.
    foam: vec4<f32>,
    /// Cells from the shore to the deep colour.
    depth: f32,
    /// Cells the wet ground reaches.
    wet_width: f32,
    /// Cells of foam along the shore.
    foam_width: f32,
    /// 0..1.
    ripples: f32,
    /// 0..1: how much brighter water is to the lighting's bounce.
    shine: f32,
    _pad0: f32,
    _pad1: f32,
    _pad2: f32,
}

/// Signed distance to the shore in cells: positive in the water.
@group(1) @binding(0) var shore: texture_2d<f32>;
@group(1) @binding(1) var shore_samp: sampler;
@group(1) @binding(2) var<uniform> water: WaterParams;

const TAU: f32 = 6.2831853;

fn hash(p: vec2<i32>) -> f32 {
    var h = (u32(p.x) * 0x8da6b343u) ^ (u32(p.y) * 0xd8163841u);
    h = (h ^ (h >> 15u)) * 0x2c1b3c6du;
    h = (h ^ (h >> 12u)) * 0x297a2d39u;
    h = h ^ (h >> 15u);
    return f32(h) / 4294967295.0;
}

fn gradient(i: vec2<i32>) -> vec2<f32> {
    let a = hash(i) * TAU;
    return vec2(cos(a), sin(a));
}

/// Smooth gradient noise, about -0.7..0.7, crossing zero along winding
/// lines roughly a unit apart.
fn noise(p: vec2<f32>) -> f32 {
    let i = vec2<i32>(floor(p));
    let f = fract(p);
    let u = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
    let n00 = dot(gradient(i), f);
    let n10 = dot(gradient(i + vec2(1, 0)), f - vec2(1.0, 0.0));
    let n01 = dot(gradient(i + vec2(0, 1)), f - vec2(0.0, 1.0));
    let n11 = dot(gradient(i + vec2(1, 1)), f - vec2(1.0, 1.0));
    return mix(mix(n00, n10, u.x), mix(n01, n11, u.x), u.y);
}

/// The surface's height at `p` (cells): two layers of swell drifting
/// different ways.
fn swell(p: vec2<f32>, t: f32) -> f32 {
    let a = noise(p * 1.7 + vec2(t * 0.21, t * 0.13));
    let b = noise(p * 3.9 + vec2(-t * 0.31, t * 0.27) + 11.3);
    return a + b * 0.45;
}

/// Thin bright lines where light gathers on the bottom: where noise
/// crosses zero. `p` is in cells; `px` is cells per pixel, so lines stay
/// at least a pixel wide instead of shimmering.
fn caustics(p: vec2<f32>, t: f32, px: f32) -> f32 {
    let s1 = 1.1;
    let s2 = 1.1 * 1.43;
    let n1 = noise(p * s1 + vec2(t * 0.09, -t * 0.06));
    let n2 = noise(p * s2 + vec2(-t * 0.07, -t * 0.1) + 5.7);
    let l1 = 1.0 - smoothstep(0.0, max(0.025, px * s1 * 0.8), abs(n1));
    let l2 = 1.0 - smoothstep(0.0, max(0.025, px * s2 * 0.8), abs(n2));
    // Brightest where the two sets cross.
    return l1 * 0.6 + l2 * 0.45 + l1 * l2 * 0.8;
}

@fragment
fn fs_water(v: MapVarying) -> MapOut {
    let uv = v.world / globals.map_size;
    let d = textureSample(shore, shore_samp, uv).r;
    let p = v.world / globals.cell_size;
    // How big a pixel is, in cells.
    let px = max(length(fwidth(p)), 1e-5);
    let aa = max(fwidth(d), 1e-4);
    let t = globals.time;
    let bake = globals.bake > 0.5;
    // Fine detail fades out as it gets too small to see.
    let detail = 1.0 - smoothstep(0.04, 0.15, px);
    let ripples = select(water.ripples * detail, 0.0, bake);

    // The surface's slope, for shading and bending what's seen beneath.
    var slope = vec2(0.0);
    if ripples > 0.0 {
        let e = 0.04;
        let h = swell(p, t);
        slope = vec2(swell(p + vec2(e, 0.0), t) - h, swell(p + vec2(0.0, e), t) - h) / e;
    }

    // Deep in the middle, shallow at the shore; the ripples wobble the line
    // between them a little.
    let wobble = (noise(p * 0.9 + 3.1) * 0.6 + dot(slope, vec2(0.02))) * min(water.depth, 1.0);
    let depth = smoothstep(0.0, max(water.depth, 0.01), d + wobble * 0.35);
    let body = mix(water.shallow, water.deep, depth);
    var c = vec4(body.rgb * body.a, body.a);

    if ripples > 0.0 {
        // Light from the top left.
        let lit = dot(slope, vec2(-0.6, -0.8)) * 0.08;
        c = vec4(c.rgb * (1.0 + lit * ripples), c.a);
        // Light gathered on the bottom shows best where it's shallow.
        let bent = p + slope * 0.05;
        let light = caustics(bent, t, px) * ripples * (1.0 - depth * 0.85) * 0.13;
        // A glint where the surface faces the light.
        let glint = pow(clamp(lit * 3.0, 0.0, 1.0), 4.0) * ripples * 0.2;
        c = vec4(c.rgb + vec3(light + glint), c.a);
    }

    if water.foam.a > 0.0 && water.foam_width > 0.0 {
        let width = water.foam_width;
        let broken = noise(p * 5.0 + vec2(t * 0.15, 0.0)) + noise(p * 11.0 - t * 0.1) * 0.5;
        let near = 1.0 - smoothstep(0.0, width, d + max(broken, 0.0) * width * 1.5);
        // Thinner and patchier away from the very edge.
        let f = near * near * (0.55 + 0.45 * smoothstep(-0.3, 0.3, -broken)) * water.foam.a;
        c = vec4(water.foam.rgb * f, f) + c * (1.0 - f);
    }

    if bake {
        // Water throws more light back than its colour alone would.
        c = vec4(c.rgb * (1.0 + water.shine * 1.5), c.a);
    }

    // Wet ground outside, fading away from the shore.
    var wet = vec4(0.0);
    if water.wet.a > 0.0 && water.wet_width > 0.0 {
        let fade = 1.0 - smoothstep(0.0, water.wet_width, -d);
        let a = fade * fade * water.wet.a;
        wet = vec4(water.wet.rgb * a, a);
    }

    let inside = smoothstep(-aa, aa, d);
    let out = c * inside + wet * (1.0 - inside);
    // Water hides some of what glows under it, as it hides its colour.
    return MapOut(out, vec4(0.0, 0.0, 0.0, out.a));
}
