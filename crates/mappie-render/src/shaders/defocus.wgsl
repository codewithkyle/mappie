// Puts a picture out of focus: each pixel's light spread around it, along
// the rows and then down the columns, as `backdrop::blurred` does for
// exports.

struct Params {
    /// The first and last pixels of the map. Past them its edges go on as
    /// they end.
    first: vec2<i32>,
    last: vec2<i32>,
    /// The Gaussian's standard deviation, in pixels, and how far from a
    /// pixel it's read.
    sigma: f32,
    reach: i32,
    /// 1 if `src` reads as sRGB-encoded values instead of light.
    encoded: u32,
    _pad: u32,
}

@group(0) @binding(0) var src: texture_2d<f32>;
@group(0) @binding(1) var<uniform> params: Params;

@vertex
fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    // One triangle covering the picture.
    let uv = vec2(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4(uv * vec2(2.0, -2.0) + vec2(-1.0, 1.0), 0.0, 1.0);
}

fn srgb_to_linear(c: vec3<f32>) -> vec3<f32> {
    return select(pow((c + 0.055) / 1.055, vec3(2.4)), c / 12.92, c <= vec3(0.04045));
}

fn linear_to_srgb(c: vec3<f32>) -> vec3<f32> {
    let hi = 1.055 * pow(max(c, vec3(0.0)), vec3(1.0 / 2.4)) - 0.055;
    return select(hi, c * 12.92, c <= vec3(0.0031308));
}

/// The light around pixel `at`, along `way`.
fn spread(at: vec2<i32>, way: vec2<i32>, encoded: bool) -> vec3<f32> {
    var sum = vec3(0.0);
    var weights = 0.0;
    for (var i = -params.reach; i <= params.reach; i++) {
        let d = f32(i) / params.sigma;
        let w = exp(-0.5 * d * d);
        let p = clamp(at + way * i, params.first, params.last);
        var c = textureLoad(src, p, 0).rgb;
        if encoded {
            c = srgb_to_linear(c);
        }
        sum += c * w;
        weights += w;
    }
    return sum / weights;
}

@fragment
fn fs_across(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    return vec4(spread(vec2<i32>(at.xy), vec2(1, 0), params.encoded == 1u), 1.0);
}

fn hash(x: u32) -> u32 {
    let v = x * 747796405u + 2891336453u;
    let w = ((v >> ((v >> 28u) + 4u)) ^ v) * 277803737u;
    return (w >> 22u) ^ w;
}

/// Encoded, with grain of up to half a level of the 256 it's kept in, so
/// smooth gradients don't band.
@fragment
fn fs_down(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let p = vec2<u32>(at.xy);
    let seed = hash(p.x ^ hash(p.y));
    let noise = vec3(f32(seed & 0x3ffu), f32((seed >> 10u) & 0x3ffu), f32((seed >> 20u) & 0x3ffu));
    // A little less of it, so an even colour keeps its level.
    let grain = (noise / 1023.0 - 0.5) * 0.95;
    let light = spread(vec2<i32>(at.xy), vec2(0, 1), false);
    return vec4(linear_to_srgb(light) + grain / 255.0, 1.0);
}
