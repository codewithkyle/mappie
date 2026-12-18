// Prefixed with clouds.wgsl.

@group(0) @binding(0) var src: texture_2d<f32>;
@group(0) @binding(1) var samp: sampler;

struct Params {
    /// 1 if the output target expects already-encoded sRGB values.
    encode_srgb: u32,
    /// 1 to multiply the map by `light` and finish it with the look.
    lit: u32,
    /// The camera, to find the world position of each pixel.
    zoom: f32,
    /// What the lit map's brightness is multiplied by.
    exposure: f32,
    center: vec2<f32>,
    viewport: vec2<f32>,
    map_size: vec2<f32>,
    /// World size `light` (and `bloom`) covers, from (0, 0).
    light_size: vec2<f32>,
    /// White balance: what each channel is multiplied by.
    white: vec3<f32>,
    /// 1 as lit; more spreads brightness further from mid grey.
    contrast: f32,
    /// What dark parts are multiplied by.
    shadow_tint: vec3<f32>,
    /// 1 as lit, 0 grey.
    saturation: f32,
    /// What bright parts are multiplied by.
    light_tint: vec3<f32>,
    /// How much of `bloom` is added.
    bloom_strength: f32,
    /// 1 where `smoke` and `soft_light` hold something.
    smoky: u32,
    /// 1 when the level below shows through where `src` isn't opaque:
    /// only as much as is opaque is lit.
    layered: u32,
    /// 1 to lay the map over `backdrop`, which shows where `src` isn't
    /// opaque. `src` has nothing else there.
    backed: u32,
    /// How much of what `lut` does shows; 0 without one.
    lut_strength: f32,
    /// Where the view's top-left corner is on `backdrop`, and how much of
    /// it the view covers.
    backdrop_from: vec2<f32>,
    backdrop_span: vec2<f32>,
    /// What's around the map, sRGB-encoded, when `clipped` is 1 and the
    /// backdrop shows only on the map.
    background: vec3<f32>,
    clipped: u32,
    /// Drifting clouds (clouds.wgsl), laid over the light here rather than
    /// worked into it: the pattern's threshold, world units to a cloud,
    /// the gaps' threshold, and 1 if there are any.
    clouds: vec4<f32>,
    /// How far the cloud pattern is moved by now, in world units.
    cloud_offset: vec2<f32>,
    cloud_seed: u32,
}
@group(0) @binding(2) var<uniform> params: Params;
@group(0) @binding(3) var light: texture_2d<f32>;
@group(0) @binding(4) var light_sampler: sampler;
/// What glows over the map (linear, premultiplied): it shows however
/// dark it is there.
@group(0) @binding(5) var glow: texture_2d<f32>;
/// Light spilling from what's brightest (bloom.wgsl), over the same part
/// of the map as `light`, exposure included.
@group(0) @binding(6) var bloom: texture_2d<f32>;
/// How much of what's seen is smoke.
@group(0) @binding(7) var smoke: texture_2d<f32>;
/// `light`, blurred: what lights smoke, which hangs over the ground and
/// takes in light from all around, so no sharp shadows fall on it.
@group(0) @binding(8) var soft_light: texture_2d<f32>;
/// A finished picture of what's behind the map, sRGB-encoded.
@group(0) @binding(9) var backdrop: texture_2d<f32>;
/// What each colour becomes, by its red, green and blue, all
/// sRGB-encoded.
@group(0) @binding(10) var lut: texture_3d<f32>;
/// The part of `light` that's bounced, with in alpha how much of it a
/// cloud's full shade takes away.
@group(0) @binding(11) var bounced: texture_2d<f32>;
/// How much of the ground around each spot drifting clouds cover, over
/// the same part of the map as `light` (clouds_around.wgsl).
@group(0) @binding(12) var clouds_around: texture_2d<f32>;

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn vs_main(@builtin(vertex_index) i: u32) -> VsOut {
    // One triangle covering the viewport.
    let uv = vec2(f32((i << 1u) & 2u), f32(i & 2u));
    return VsOut(vec4(uv * vec2(2.0, -2.0) + vec2(-1.0, 1.0), 0.0, 1.0), uv);
}

fn srgb_to_linear(c: vec3<f32>) -> vec3<f32> {
    return select(pow((c + 0.055) / 1.055, vec3(2.4)), c / 12.92, c <= vec3(0.04045));
}

fn linear_to_srgb(c: vec3<f32>) -> vec3<f32> {
    let lo = c * 12.92;
    let hi = 1.055 * pow(c, vec3(1.0 / 2.4)) - 0.055;
    return select(hi, lo, c <= vec3(0.0031308));
}

/// Leaves colors up to `KNEE` alone and eases brighter ones toward white
/// instead of clipping, so bright light doesn't flatten detail.
const KNEE: f32 = 0.8;
fn shoulder(c: vec3<f32>) -> vec3<f32> {
    let over = max(c - KNEE, vec3(0.0)) / (1.0 - KNEE);
    let eased = KNEE + (1.0 - KNEE) * (1.0 - exp(-over));
    return select(c, eased, c > vec3(KNEE));
}

fn luma(c: vec3<f32>) -> f32 {
    return dot(c, vec3(0.2126, 0.7152, 0.0722));
}

/// Fits light of any brightness onto the screen. Up to `KNEE`, colours
/// show as they are (the map's art in full light looks as drawn). Brighter,
/// they're eased down keeping their hue, so firelight stays orange instead
/// of turning yellow; much brighter still (towards 16 times white) each
/// colour saturates on its own, so orange glares yellow and then white,
/// the way a fire's core does.
fn tone(c: vec3<f32>) -> vec3<f32> {
    let m = max(c.r, max(c.g, c.b));
    if m <= KNEE {
        return c;
    }
    let eased = KNEE + (1.0 - KNEE) * (1.0 - exp(-(m - KNEE) / (1.0 - KNEE)));
    let held = c * (eased / m);
    var w = clamp(log2(m) / 4.0, 0.0, 1.0);
    w *= w;
    return mix(held, shoulder(c), w);
}

/// What the LUT makes of `c`. It's made for finished pictures, so it takes
/// and gives colours as they'd be saved.
fn looked_up(c: vec3<f32>) -> vec3<f32> {
    if params.lut_strength <= 0.0 {
        return c;
    }
    let encoded = linear_to_srgb(clamp(c, vec3(0.0), vec3(1.0)));
    // The first and last steps are at the middles of the outer texels.
    let steps = f32(textureDimensions(lut).x);
    let at = (encoded * (steps - 1.0) + 0.5) / steps;
    let found = textureSampleLevel(lut, light_sampler, at, 0.0).rgb;
    return srgb_to_linear(mix(encoded, found, params.lut_strength));
}

/// The look (`mappie_doc::Look`) given to lit light `c`: white balance,
/// contrast, the tone curve, saturation, tints for dark and bright, then
/// the LUT.
fn finish(c_in: vec3<f32>) -> vec3<f32> {
    var c = max(c_in * params.white, vec3(0.0));
    // Contrast spreads brightness about mid grey, keeping colours.
    let y = luma(c);
    if params.contrast != 1.0 && y > 1e-5 {
        c *= pow(y / 0.18, params.contrast - 1.0);
    }
    c = tone(c);
    let y2 = luma(c);
    c = max(vec3(y2) + (c - vec3(y2)) * params.saturation, vec3(0.0));
    // How bright it looks, 0 to 1, picks between the tints.
    let t = smoothstep(0.05, 0.4, pow(luma(c), 1.0 / 2.2));
    return looked_up(c * mix(params.shadow_tint, params.light_tint, t));
}

fn dither_hash(x: u32) -> u32 {
    let v = x * 747796405u + 2891336453u;
    let w = ((v >> ((v >> 28u) + 4u)) ^ v) * 277803737u;
    return (w >> 22u) ^ w;
}

/// Noise from -1 to 1 (most often near 0) fixed to pixel `p` of the whole
/// picture, so pieces of a big export match. Added before light is cut
/// to 256 levels, it breaks smooth gradients' bands into fine grain.
fn dither(p: vec2<i32>) -> f32 {
    let h = dither_hash(bitcast<u32>(p.x) ^ dither_hash(bitcast<u32>(p.y)));
    let a = f32(h & 0xffffu) / 65535.0;
    let b = f32(h >> 16u) / 65535.0;
    return a + b - 1.0;
}

/// Where `world` is in the cloud pattern.
fn cloud_pattern_at(world: vec2<f32>) -> vec2<f32> {
    return (world - params.cloud_offset) / params.clouds.y;
}

/// How much of `lit`, the light at `world` (`at` on the light texture),
/// drifting clouds leave: x as it is there, y as blurred over the ground
/// around. They're laid over the light here rather than lit into it.
/// `lit`'s alpha is the share of it their full shade takes from the light
/// that comes straight there (light_combine.wgsl), and `bounced`'s alpha
/// what it takes from the bounced light, which comes from the ground
/// around, so that's shaded as much as the clouds cover of it.
fn under_clouds(world: vec2<f32>, at: vec2<f32>, lit: vec4<f32>) -> vec2<f32> {
    let q = cloud_pattern_at(world);
    let here = cloud_cover(q, params.cloud_seed, params.clouds.x, params.clouds.z);
    let cut = textureSampleLevel(bounced, light_sampler, at, 0.0).a / max(luma(lit.rgb), 1e-6);
    let around = textureSampleLevel(clouds_around, light_sampler, at, 0.0).r;
    return max(vec2(1.0 - here * lit.a - around * cut, 1.0 - around * (lit.a + cut)), vec2(0.0));
}

@fragment
fn fs_main(v: VsOut) -> @location(0) vec4<f32> {
    // The scene is blended in sRGB terms, like DD; light works in linear.
    let drawn = textureSample(src, samp, v.uv);
    // Over a backdrop, the level's own colours are lit and finished first
    // and laid over it after, so what's thin is neither lit nor dimmed by
    // light that isn't there.
    var cover = 1.0;
    var thin = 1.0;
    if params.backed == 1u {
        cover = clamp(drawn.a, 0.0, 1.0);
        thin = 1.0 / max(cover, 1e-3);
    }
    var rgb = srgb_to_linear(clamp(drawn.rgb * thin, vec3(0.0), vec3(1.0)));
    var grain = 0.0;
    // Light that spills over the backdrop.
    var spill = vec3(0.0);
    if params.lit == 1u {
        let world = params.center + (v.uv - 0.5) * params.viewport / params.zoom;
        if all(world >= vec2(0.0)) && all(world < params.map_size) {
            let at = world / params.light_size;
            let lit = textureSampleLevel(light, light_sampler, at, 0.0);
            var l = lit.rgb;
            var b = textureSampleLevel(bloom, light_sampler, at, 0.0).rgb;
            var soft = vec3(0.0);
            if params.smoky == 1u {
                soft = textureSampleLevel(soft_light, light_sampler, at, 0.0).rgb;
            }
            if params.clouds.w > 0.0 {
                let kept = under_clouds(world, at, lit);
                l *= kept.x;
                // What's bloomed and the light on smoke were made without
                // the clouds, and blurred, so they're shaded as blurred.
                b *= kept.y;
                soft *= kept.y;
            }
            if params.smoky == 1u {
                l = mix(l, soft, textureSampleLevel(smoke, samp, v.uv, 0.0).r);
            }
            let g = textureSampleLevel(glow, samp, v.uv, 0.0).rgb * thin;
            let below = rgb;
            rgb = finish((rgb * l + g) * params.exposure + b * params.bloom_strength);
            if params.layered == 1u {
                rgb = mix(below, rgb, clamp(drawn.a, 0.0, 1.0));
            }
            // Where none spills a LUT may still turn black into something.
            let none = looked_up(vec3(0.0));
            spill = clamp(finish(b * params.bloom_strength) - none, vec3(0.0), vec3(1.0));
            grain = dither(vec2<i32>(floor(world * params.zoom)));
        }
    }
    rgb = clamp(rgb, vec3(0.0), vec3(1.0));
    // Grain of up to one level of the 256 the picture is saved with, in
    // the encoded values it's saved as.
    var encoded = clamp(linear_to_srgb(rgb) + grain / 255.0, vec3(0.0), vec3(1.0));
    if params.backed == 1u {
        let at = params.backdrop_from + v.uv * params.backdrop_span;
        let behind = srgb_to_linear(textureSampleLevel(backdrop, light_sampler, at, 0.0).rgb);
        var seen = linear_to_srgb(1.0 - (1.0 - behind) * (1.0 - spill));
        if params.clipped == 1u {
            let world = params.center + (v.uv - 0.5) * params.viewport / params.zoom;
            if any(world < vec2(0.0)) || any(world >= params.map_size) {
                seen = params.background;
            }
        }
        encoded = mix(seen, encoded, cover);
    }
    if params.encode_srgb == 1u {
        return vec4(encoded, 1.0);
    }
    return vec4(srgb_to_linear(encoded), 1.0);
}
