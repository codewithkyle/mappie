// Bloom: light brighter than a threshold spilling around it. It's worked
// out over the lighting grid (in map space, not on screen), so it looks
// the same at any zoom or export size and needs nothing from neighbouring
// pieces of a big export. `bright` keeps what's over the threshold at half
// the grid's size, `down` halves it again and again (each a wider blur),
// and `up` blends them back from the widest, so near a bright spot the
// spill is strong and it fades out far.

struct Params {
    /// Size of the texture this pass writes.
    size: vec2<u32>,
    /// What the map's brightness is multiplied by (the look's exposure).
    exposure: f32,
    /// How bright light must be to bloom.
    threshold: f32,
    /// How gradually light starts to bloom below and past the threshold.
    knee: f32,
    /// `up`: how much of the wider blur to take, against this size's.
    wide: f32,
    _pad: vec2<f32>,
}

@group(0) @binding(0) var<uniform> params: Params;
/// `bright`: the map's colours over the grid (sRGB-encoded). `down`: the
/// size before. `up`: the wider blur, blended already.
@group(0) @binding(1) var src: texture_2d<f32>;
@group(0) @binding(2) var samp: sampler;
@group(0) @binding(3) var out_tex: texture_storage_2d<rgba16float, write>;
/// `bright`: what glows (linear, premultiplied). `up`: this size's blur.
@group(0) @binding(4) var extra: texture_2d<f32>;
/// `bright`: the light the map is multiplied by.
@group(0) @binding(5) var light: texture_2d<f32>;

fn srgb_to_linear(c: vec3<f32>) -> vec3<f32> {
    return select(pow((c + 0.055) / 1.055, vec3(2.4)), c / 12.92, c <= vec3(0.04045));
}

fn uv_of(id: vec2<u32>) -> vec2<f32> {
    return (vec2<f32>(id) + 0.5) / vec2<f32>(params.size);
}

@compute @workgroup_size(8, 8)
fn bright(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= params.size) {
        return;
    }
    // Each texel here covers 2 x 2 of the grid's; sampling between them
    // averages them.
    let uv = uv_of(id.xy);
    let albedo = srgb_to_linear(clamp(textureSampleLevel(src, samp, uv, 0.0).rgb, vec3(0.0), vec3(1.0)));
    let lit = textureSampleLevel(light, samp, uv, 0.0).rgb;
    let glow = textureSampleLevel(extra, samp, uv, 0.0).rgb;
    let c = (albedo * lit + glow) * params.exposure;
    // A soft knee: light just under the threshold blooms a little, and
    // past it everything over the threshold does.
    let b = max(c.r, max(c.g, c.b));
    let k = max(params.knee, 1e-4);
    var soft = clamp(b - params.threshold + k, 0.0, 2.0 * k);
    soft = soft * soft / (4.0 * k);
    let over = max(soft, b - params.threshold) / max(b, 1e-4);
    textureStore(out_tex, id.xy, vec4(c * over, 1.0));
}

@compute @workgroup_size(8, 8)
fn down(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= params.size) {
        return;
    }
    // The middle, plus four samples half a source texel diagonally out
    // (each the mean of four texels): a smooth halving.
    let uv = uv_of(id.xy);
    let h = 0.5 / vec2<f32>(textureDimensions(src));
    var c = textureSampleLevel(src, samp, uv, 0.0).rgb * 4.0;
    c += textureSampleLevel(src, samp, uv + vec2(-h.x, -h.y) * 2.0, 0.0).rgb;
    c += textureSampleLevel(src, samp, uv + vec2(h.x, -h.y) * 2.0, 0.0).rgb;
    c += textureSampleLevel(src, samp, uv + vec2(-h.x, h.y) * 2.0, 0.0).rgb;
    c += textureSampleLevel(src, samp, uv + vec2(h.x, h.y) * 2.0, 0.0).rgb;
    textureStore(out_tex, id.xy, vec4(c / 8.0, 1.0));
}

@compute @workgroup_size(8, 8)
fn up(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= params.size) {
        return;
    }
    // The wider blur, smoothed by a 3 x 3 tent a texel of this size wide.
    let uv = uv_of(id.xy);
    let d = 1.0 / vec2<f32>(params.size);
    var wide = vec3(0.0);
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let w = f32((2 - abs(x)) * (2 - abs(y)));
            wide += w * textureSampleLevel(src, samp, uv + vec2(f32(x), f32(y)) * d, 0.0).rgb;
        }
    }
    wide /= 16.0;
    let here = textureSampleLevel(extra, samp, uv, 0.0).rgb;
    textureStore(out_tex, id.xy, vec4(mix(here, wide, params.wide), 1.0));
}
