// Water, drawn over the whole map from how far each point is from the
// shore, some noise and waves, what's beneath it and the light it's in.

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

/// How far each pixel is from the objects standing in the water, in cells,
/// negative inside them (standing.wgsl). A single texel where there are none.
@group(2) @binding(0) var standing: texture_2d<f32>;

/// How water plays with light, on every level (`mappie_doc::WaterEffects`).
struct Effects {
    /// World size the light textures cover, from (0, 0).
    light_size: vec2<f32>,
    /// All 0..1.
    refraction: f32,
    caustics: f32,
    glints: f32,
    /// How wide the caustics' meshes are, in cells.
    caustic_size: f32,
    /// Whether the map is lit; if not, plain daylight makes the glints and
    /// caustics.
    lit: f32,
    _pad: f32,
}

@group(3) @binding(0) var<uniform> effects: Effects;
/// The map under the water as already drawn, pixel for pixel: its colours
/// and what glows.
@group(3) @binding(1) var beneath: texture_2d<f32>;
@group(3) @binding(2) var beneath_glow: texture_2d<f32>;
/// The light the water is in (light_water.wgsl): the strongest at each
/// spot, the rest, and how the water must slope to mirror them.
@group(3) @binding(3) var first_light: texture_2d<f32>;
@group(3) @binding(4) var rest_light: texture_2d<f32>;
@group(3) @binding(5) var light_slopes: texture_2d<f32>;
@group(3) @binding(6) var clamp_samp: sampler;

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

/// `noise` and its slope: value in x, slope in yz.
fn noise_slope(p: vec2<f32>) -> vec3<f32> {
    let i = vec2<i32>(floor(p));
    let f = fract(p);
    let u = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
    let du = 30.0 * f * f * (f * (f - 2.0) + 1.0);
    let g00 = gradient(i);
    let g10 = gradient(i + vec2(1, 0));
    let g01 = gradient(i + vec2(0, 1));
    let g11 = gradient(i + vec2(1, 1));
    let n00 = dot(g00, f);
    let n10 = dot(g10, f - vec2(1.0, 0.0));
    let n01 = dot(g01, f - vec2(0.0, 1.0));
    let n11 = dot(g11, f - vec2(1.0, 1.0));
    let top = mix(n00, n10, u.x);
    let bottom = mix(n01, n11, u.x);
    let across = mix(g00, g10, u.x) + (mix(g01, g11, u.x) - mix(g00, g10, u.x)) * u.y;
    return vec3(
        mix(top, bottom, u.y),
        across.x + du.x * mix(n10 - n00, n11 - n01, u.y),
        across.y + du.y * (bottom - top),
    );
}

/// The slope of the surface at `p` (cells): two layers of swell drifting
/// different ways.
fn swell_slope(p: vec2<f32>, t: f32) -> vec2<f32> {
    let a = noise_slope(p * 1.7 + vec2(t * 0.21, t * 0.13)).yz * 1.7;
    let b = noise_slope(p * 3.9 + vec2(-t * 0.31, t * 0.27) + 11.3).yz * (3.9 * 0.45);
    return a + b;
}

/// The finer ripples' slope, which breaks up glints. `px` is cells per
/// pixel: ripples too small to see are left out.
fn ripple_slope(p: vec2<f32>, t: f32, px: f32) -> vec2<f32> {
    var s = vec2(0.0);
    for (var k = 0; k < 2; k++) {
        let f = select(2.9, 6.1, k == 1);
        let seen = 1.0 - smoothstep(0.15, 0.4, px * f);
        if seen <= 0.0 {
            break;
        }
        let drift = select(vec2(0.5, -0.36), vec2(-0.6, -0.7), k == 1) * t;
        s += noise_slope(p * f + drift + 4.7).yz * seen;
    }
    return s;
}

/// The most water bends what's beneath it, in cells. Must match
/// `water::MAX_BEND`.
const MAX_BEND: f32 = 0.15;

/// How far water at its wildest bends what's seen through it at `p`, in
/// cells, up to `MAX_BEND` each way. Only its longer waves: shorter ones
/// would bend neighbouring spots past each other, and fold what's beneath.
fn bend_at(p: vec2<f32>, t: f32) -> vec2<f32> {
    let a = noise_slope(p * 0.9 + vec2(t * 0.11, t * 0.07) + 23.1).yz;
    let b = noise_slope(p * 2.1 + vec2(-t * 0.17, t * 0.14) + 5.9).yz;
    return clamp(a * 0.1 + b * 0.05, vec2(-MAX_BEND), vec2(MAX_BEND));
}

const WAVES: i32 = 7;
/// How strongly each wave bends light: a little more, and neighbouring
/// rays would cross before the bottom.
const BEND: f32 = 0.42;

/// Widths of a mesh the waves make, as they're numbered below.
const MESHES: f32 = 1.5;

/// How bright light through the waves is at `p` on the bottom, in widths
/// of the caustics' mesh: 1 on average, more where it gathers.
///
/// A few waves running all ways bend the light down through them. The spot
/// on the surface whose light lands at `p` is found by stepping towards
/// it; how much the light around there is squeezed together is how bright
/// it is. That's what draws real caustics, and why they look alike.
fn caustic(p_in: vec2<f32>, t: f32) -> f32 {
    // Winding the bottom a little hides that the waves are straight.
    let q = p_in * MESHES;
    let p = q + vec2(noise(q * 0.6 + 7.3), noise(q * 0.6 + vec2(31.7, 9.1))) * 0.8;
    var at = p;
    var squeeze = vec3(0.0);
    for (var step = 0; step < 4; step++) {
        var moved = vec2(0.0);
        squeeze = vec3(0.0);
        for (var i = 0; i < WAVES; i++) {
            let n = f32(i);
            let a = n * 2.39996 + 0.4;
            let k = (2.6 + n * 0.83) * vec2(cos(a), sin(a));
            let long = dot(k, k);
            let phase = dot(k, at) + n * 1.7 + t * sqrt(sqrt(long)) * 0.55;
            moved += k * (cos(phase) * BEND / long);
            squeeze -= vec3(k.x * k.x, k.y * k.y, k.x * k.y) * (sin(phase) * BEND / long);
        }
        at = p - moved;
    }
    let area = (1.0 + squeeze.x) * (1.0 + squeeze.y) - squeeze.z * squeeze.z;
    return 1.0 / sqrt(area * area + 0.03);
}

/// How much of a light shines back up off a surface sloping `slope`, if
/// `mirror` is the slope that would mirror all of it. `blur` is how much
/// the slope changes across a pixel.
fn glint(slope: vec2<f32>, mirror: vec2<f32>, blur: f32) -> f32 {
    let off = slope - mirror;
    let sharp = 0.1;
    let wide = sharp * sharp + blur * blur;
    let spark = exp(-dot(off, off) / wide) * sharp * sharp / wide;
    // A soft sheen around the sparks.
    let sheen = exp(-dot(off, off) / 0.35) * 0.035;
    return spark + sheen;
}

/// How much of the water glints around `p`: breezes ruffle it in patches,
/// and between them it lies too smooth to.
fn patches(p: vec2<f32>, t: f32) -> f32 {
    let drift = vec2(t * 0.05, -t * 0.035);
    let n = noise(p * 0.55 + drift + 17.3) + noise(p * 1.3 - drift + 3.9) * 0.5;
    return smoothstep(-0.15, 0.45, n);
}

/// The daylight over an unlit map, and how it's mirrored.
const PLAIN_LIGHT: vec3<f32> = vec3(0.6);
const PLAIN_SLOPE: vec2<f32> = vec2(-0.27, -0.36);

fn linear_to_srgb(c: vec3<f32>) -> vec3<f32> {
    let lo = c * 12.92;
    let hi = 1.055 * pow(max(c, vec3(0.0)), vec3(1.0 / 2.4)) - 0.055;
    return select(hi, lo, c <= vec3(0.0031308));
}

/// How far pixel `at` is from the nearest object standing in the water.
fn standing_at(at: vec2<i32>) -> f32 {
    let last = vec2<i32>(textureDimensions(standing)) - 1;
    return textureLoad(standing, clamp(at, vec2(0), last), 0).r;
}

/// How far ripples and shallows reach around objects, in cells. Must match
/// `RINGS` in standing.rs.
const RINGS: f32 = 1.0;

/// 0 to 1 across the line where `d` is 0, about two pixels wide.
fn edge(d: f32) -> f32 {
    let aa = max(fwidth(d), 1e-4);
    return smoothstep(-aa, aa, d);
}

/// How much of a pixel is water, `from_shore` and `from_object` cells from
/// what ends it. Each edge is smoothed by itself, and the objects' only
/// near them: their distances stop short further out, which would pass for
/// an edge.
fn water_in(from_shore: f32, from_object: f32) -> f32 {
    return edge(from_shore) * edge(min(from_object, RINGS));
}

/// What the colour goes by for `d`, the cells from the shore, at `o` cells
/// from an object: water is shallower beside one.
fn shallower(d: f32, o: f32) -> f32 {
    return d * mix(0.55, 1.0, smoothstep(0.0, 0.45, o));
}

/// How high the rings spreading from objects are at `p`, `o` cells from the
/// nearest: the waves' slope away from it in x, their height in y, both
/// about -1..1.
fn rings_at(p: vec2<f32>, o: f32, t: f32, px: f32) -> vec2<f32> {
    if o <= 0.0 || o >= RINGS {
        return vec2(0.0);
    }
    let seen = 1.0 - smoothstep(0.03, 0.1, px);
    // Not quite even, and broken up, as other waves cross them.
    let phase = o * 26.0 + noise(p * 1.6 + 2.7) * 3.0 - t * 2.6;
    let broken = smoothstep(-0.5, 0.35, noise(p * 2.3 + vec2(t * 0.06, -t * 0.05) + 41.0));
    let fade = 1.0 - o / RINGS;
    let high = seen * broken * fade * fade * smoothstep(0.0, 0.06, o);
    return vec2(cos(phase), sin(phase)) * high;
}

struct Body {
    /// Premultiplied, without what's beneath.
    color: vec4<f32>,
    /// 0 at the shore, 1 where it's fully deep.
    depth: f32,
}

/// The water's own colour `d` cells from the shore, where its surface
/// slopes `slope`.
fn body_at(p: vec2<f32>, d: f32, slope: vec2<f32>) -> Body {
    // Deep in the middle, shallow at the shore; the ripples wobble the line
    // between them a little.
    let wobble = (noise(p * 0.9 + 3.1) * 0.6 + dot(slope, vec2(0.02))) * min(water.depth, 1.0);
    let depth = smoothstep(0.0, max(water.depth, 0.01), d + wobble * 0.35);
    let c = mix(water.shallow, water.deep, depth);
    return Body(vec4(c.rgb * c.a, c.a), depth);
}

/// How much foam there is `d` cells from the shore.
fn foam_at(p: vec2<f32>, d: f32, t: f32) -> f32 {
    let width = water.foam_width;
    if water.foam.a <= 0.0 || width <= 0.0 {
        return 0.0;
    }
    let broken = noise(p * 5.0 + vec2(t * 0.15, 0.0)) + noise(p * 11.0 - t * 0.1) * 0.5;
    let near = 1.0 - smoothstep(0.0, width, d + max(broken, 0.0) * width * 1.5);
    // Thinner and patchier away from the very edge.
    return near * near * (0.55 + 0.45 * smoothstep(-0.3, 0.3, -broken)) * water.foam.a;
}

/// The widest foam around objects goes by; must match `MOST_FOAM` in
/// standing.rs.
const MOST_FOAM: f32 = 1.5;

/// How much foam there is `o` cells from an object. Water breaks against
/// it, so this is more ragged than along the shore: here wide, there hardly
/// any, with scraps drifting off. Reaches 2.5 times the foam's width.
fn foam_around(p: vec2<f32>, o: f32, t: f32) -> f32 {
    let width = min(water.foam_width, MOST_FOAM);
    if water.foam.a <= 0.0 || width <= 0.0 || o >= width * 2.5 {
        return 0.0;
    }
    let clumps = noise(p * 2.7 + vec2(t * 0.12, -t * 0.09) + 13.7);
    let bubbles = noise(p * 9.0 - t * 0.1 + 5.1) + noise(p * 21.0 + t * 0.13) * 0.6;
    let wide = width * clamp(0.45 + clumps * 1.9, 0.08, 1.4);
    let edge = 1.0 - smoothstep(wide * 0.5, wide, o + bubbles * width * 0.5);
    let holes = 0.4 + 0.6 * smoothstep(-0.35, 0.25, -bubbles);
    // A scrap of a line further out.
    let at = (o - width * 1.45 - bubbles * width * 0.35) / (width * 0.2);
    let scraps = exp(-at * at) * smoothstep(0.02, 0.3, clumps) * 0.55
        * (1.0 - smoothstep(2.1, 2.5, o / width));
    return max(edge * holes, scraps) * water.foam.a;
}

/// Wet ground `out` cells outside the water, fading away from the shore.
fn wet_at(out: f32) -> vec4<f32> {
    if water.wet.a <= 0.0 || water.wet_width <= 0.0 {
        return vec4(0.0);
    }
    let fade = 1.0 - smoothstep(0.0, water.wet_width, out);
    let a = fade * fade * water.wet.a;
    return vec4(water.wet.rgb * a, a);
}

/// The water's colours for light to bounce off: still, and without what
/// comes of the light it's in.
@fragment
fn fs_bake(v: MapVarying) -> MapOut {
    let from_shore = textureSample(shore, shore_samp, v.world / globals.map_size).r;
    let from_object = standing_at(vec2<i32>(v.clip.xy));
    let d = min(from_shore, from_object);
    let p = v.world / globals.cell_size;
    let inside = water_in(from_shore, from_object);
    let f = max(foam_at(p, from_shore, 0.0), foam_around(p, from_object, 0.0));
    var c = body_at(p, shallower(from_shore, from_object), vec2(0.0)).color;
    c = vec4(water.foam.rgb * f, f) + c * (1.0 - f);
    // Water throws more light back than its colour alone would.
    c = vec4(c.rgb * (1.0 + water.shine * 1.5), c.a);
    let out = c * inside + wet_at(-d) * (1.0 - inside);
    // Water hides some of what glows under it, as it hides its colour.
    return MapOut(out, vec4(0.0, 0.0, 0.0, out.a));
}

/// What's drawn inside the water replaces what's beneath, which it has
/// taken from `beneath`, bent.
@fragment
fn fs_water(v: MapVarying) -> MapOut {
    let from_shore = textureSample(shore, shore_samp, v.world / globals.map_size).r;
    let from_object = standing_at(vec2<i32>(v.clip.xy));
    let d = min(from_shore, from_object);
    let p = v.world / globals.cell_size;
    // How big a pixel is, in cells.
    let px = 1.0 / (globals.zoom * globals.cell_size);
    let inside = water_in(from_shore, from_object);
    let wet = wet_at(-d);
    if inside <= 0.0 {
        return MapOut(wet, vec4(0.0, 0.0, 0.0, wet.a));
    }
    let t = globals.time;
    // Fine detail fades out as it gets too small to see.
    let ripples = water.ripples * (1.0 - smoothstep(0.04, 0.15, px));
    // What's on the bottom is only bent or lit by waves with some water
    // under them.
    let under = smoothstep(0.0, clamp(water.depth * 0.3, 0.1, 0.6), d);

    var slope = vec2(0.0);
    if ripples > 0.0 {
        slope = swell_slope(p, t);
    }
    var rings = vec2(0.0);
    if ripples > 0.0 && from_object < RINGS {
        rings = rings_at(p, from_object, t, px) * min(from_shore * 4.0, 1.0);
        let at = vec2<i32>(v.clip.xy);
        let away = vec2(
            standing_at(at + vec2(1, 0)) - standing_at(at - vec2(1, 0)),
            standing_at(at + vec2(0, 1)) - standing_at(at - vec2(0, 1)),
        );
        slope += away / max(length(away), 1e-5) * rings.x * 1.6;
    }
    let body = body_at(p, shallower(from_shore, from_object), slope);
    // Light from the top left.
    let facing = dot(slope, vec2(-0.6, -0.8)) * 0.08;
    let crest = rings.y * 0.22 * min(ripples * 2.0, 1.0);
    let shaded = body.color.rgb * (1.0 + facing * ripples + crest)
        + water.shallow.rgb * crest * 0.4;
    let through = 1.0 - body.color.a;

    let bend = effects.refraction * under * min(ripples * 1.5, 1.0);
    let bent = clamp(
        p + bend_at(p, t) * bend,
        vec2(0.0),
        globals.map_size / globals.cell_size,
    );
    let pixel = v.clip.xy + (bent - p) / px;
    let at = clamp(pixel, vec2(0.5), globals.viewport - 0.5) / globals.viewport;
    let bottom = textureSampleLevel(beneath, clamp_samp, at, 0.0).rgb;
    let bottom_glow = textureSampleLevel(beneath_glow, clamp_samp, at, 0.0).rgb;
    var c = shaded + bottom * through * (1.0 + crest);
    var glow = bottom_glow * through;

    // Waves gather light on the bottom and mirror it on top.
    let waves = min(ripples * 2.0, 1.0);
    // Water hides them with depth, but they light it up a little too.
    let shown = min(2.0 * effects.caustics * waves, 1.6) * under * (1.0 - 0.75 * body.color.a);
    let shine = effects.glints * waves * smoothstep(0.0, 0.15, d) * patches(p, t);
    if shown > 0.0 || shine > 0.0 {
        var light = array<vec3<f32>, 2>(PLAIN_LIGHT, vec3(0.0));
        var mirror = array<vec2<f32>, 2>(PLAIN_SLOPE, vec2(0.0));
        if effects.lit > 0.5 {
            let uv = v.world / effects.light_size;
            light[0] = textureSampleLevel(first_light, clamp_samp, uv, 0.0).rgb;
            light[1] = textureSampleLevel(rest_light, clamp_samp, uv, 0.0).rgb;
            let slopes = textureSampleLevel(light_slopes, clamp_samp, uv, 0.0);
            mirror[0] = slopes.xy;
            mirror[1] = slopes.zw;
        }
        let fine = slope * 0.12 + ripple_slope(p, t, px) * 0.55;
        let lit_color = srgb_to_linear(clamp(c, vec3(0.0), vec3(1.0)));
        var more = vec3(0.0);
        for (var i = 0; i < 2; i++) {
            let l = light[i];
            if max(l.r, max(l.g, l.b)) < 0.002 {
                continue;
            }
            if shown > 0.0 {
                // Light coming in aslant lands further from where it came.
                let q = (bent - mirror[i] * 0.5) / effects.caustic_size;
                more += l * lit_color * (shown * (caustic(q, t) - 1.0));
            }
            if shine > 0.0 {
                more += l * (shine * 3.0 * glint(fine * (0.5 + waves * 0.5), mirror[i] * 0.8, px * 4.0));
            }
        }
        if effects.lit > 0.5 {
            // Light of its own, over what the map's light will make of the
            // colours; below 0 between the caustics' lines, which get less.
            glow += more;
        } else {
            c = linear_to_srgb(max(lit_color + more, vec3(0.0)));
        }
    }

    let f = max(foam_at(p, from_shore, t), foam_around(p, from_object, t));
    c = mix(c, water.foam.rgb, f);
    glow *= 1.0 - f;

    let color = vec4(c, 1.0) * inside + wet * (1.0 - inside);
    return MapOut(color, vec4(glow * inside, color.a));
}
