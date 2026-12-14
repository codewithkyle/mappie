@group(0) @binding(0) var src: texture_2d<f32>;
@group(0) @binding(1) var samp: sampler;

struct Params {
    /// 1 if the output target expects already-encoded sRGB values.
    encode_srgb: u32,
    /// 1 to multiply the map by `light`.
    lit: u32,
    /// The camera, to find the world position of each pixel.
    zoom: f32,
    _pad: f32,
    center: vec2<f32>,
    viewport: vec2<f32>,
    map_size: vec2<f32>,
    /// World size `light` covers, from (0, 0).
    light_size: vec2<f32>,
}
@group(0) @binding(2) var<uniform> params: Params;
@group(0) @binding(3) var light: texture_2d<f32>;
@group(0) @binding(4) var light_sampler: sampler;
/// What glows over the map (linear, premultiplied): it shows however
/// dark it is there.
@group(0) @binding(5) var glow: texture_2d<f32>;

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

@fragment
fn fs_main(v: VsOut) -> @location(0) vec4<f32> {
    // The scene is blended in sRGB terms, like DD; light works in linear.
    var rgb = srgb_to_linear(clamp(textureSample(src, samp, v.uv).rgb, vec3(0.0), vec3(1.0)));
    if params.lit == 1u {
        let world = params.center + (v.uv - 0.5) * params.viewport / params.zoom;
        if all(world >= vec2(0.0)) && all(world < params.map_size) {
            let l = textureSampleLevel(light, light_sampler, world / params.light_size, 0.0).rgb;
            let g = textureSampleLevel(glow, samp, v.uv, 0.0).rgb;
            rgb = shoulder(rgb * l + g);
        }
    }
    rgb = clamp(rgb, vec3(0.0), vec3(1.0));
    if params.encode_srgb == 1u {
        return vec4(linear_to_srgb(rgb), 1.0);
    }
    return vec4(rgb, 1.0);
}
