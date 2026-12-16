// How much of the sun reaches every texel (light_reach.wgsl). It changes
// with where the sun is and what's in its way, not with lights, colours or
// clouds, so it's kept from one bake to the next (`SunKey` in lighting.rs).

/// Red: the share of the sun's disk that reaches the texel, as shown.
/// Green: the share that reaches its own surface, for bouncing, which
/// differs only inside occluders (light_direct.wgsl).
@group(0) @binding(5) var reach_out: texture_storage_2d<rg32float, write>;

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= grid.size) {
        return;
    }
    let p = vec2<f32>(id.xy) + 0.5;
    let shown = sun_visibility(p, MAX_SKIP);
    var surface = shown;
    if blocked(p) {
        surface = sun_visibility(p, 1.5);
    }
    textureStore(reach_out, id.xy, vec4(shown, surface, 0.0, 1.0));
}
