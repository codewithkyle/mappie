// How much of the ground around each spot drifting clouds cover, over the
// map at a quarter of the light's resolution, for the blit to shade
// bounced light and what's blurred by (clouds.rs). Prefixed with
// clouds.wgsl.

struct Params {
    /// How far the cloud pattern is moved by now, in world units.
    offset: vec2<f32>,
    /// World units to a texel here.
    texel: f32,
    /// World units to a cloud.
    size: f32,
    /// The pattern's threshold (`Sun::cloud_threshold`).
    threshold: f32,
    /// The gaps' threshold (`Sun::cloud_gap_threshold`).
    gaps: f32,
    /// How far bounced light carries, in world units.
    reach: f32,
    seed: u32,
}
@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var around_out: texture_storage_2d<rgba16float, write>;

/// How much of the cloud pattern's shade falls about `world`, without its
/// detail, which would only show as copies of the pattern.
fn cover_about(world: vec2<f32>) -> f32 {
    let q = (world - params.offset) / params.size;
    return cloud_cover_soft(q, params.seed, params.threshold, params.gaps, 0.1);
}

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= textureDimensions(around_out)) {
        return;
    }
    let world = (vec2<f32>(id.xy) + 0.5) * params.texel;
    // Bounced light fades with distance, so it's mostly from near here:
    // this, and two rings of six, turned from each other, half a reach
    // and one and a half out (what matches still clouds best).
    var sum = cover_about(world);
    let reach = params.reach;
    for (var i = 0; i < 6; i++) {
        let a = f32(i) * 1.0471976;
        sum += cover_about(world + vec2(cos(a), sin(a)) * (0.5 * reach)) * 0.5;
        let b = a + 0.5235988;
        sum += cover_about(world + vec2(cos(b), sin(b)) * (1.5 * reach)) * 0.5;
    }
    textureStore(around_out, id.xy, vec4(sum / 7.0, 0.0, 0.0, 1.0));
}
