// Bounced light at each cascade 0 probe: the average over its 4 directions.

@group(0) @binding(1) var cascade0: texture_2d<f32>;
/// Alpha: how much of the bounced light (its luma) a drifting cloud's
/// full shade takes away, for the blit to lay the clouds on with.
@group(0) @binding(2) var indirect_out: texture_storage_2d<rgba16float, write>;
/// The light on surfaces, with in alpha how much of what they bounce a
/// drifting cloud's full shade leaves (light_direct.wgsl).
@group(0) @binding(3) var surface: texture_2d<f32>;

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= grid.size / 2u) {
        return;
    }
    let p = id.xy * 2u;
    let sum = textureLoad(cascade0, p, 0) + textureLoad(cascade0, p + vec2(1u, 0u), 0)
        + textureLoad(cascade0, p + vec2(0u, 1u), 0) + textureLoad(cascade0, p + vec2(1u, 1u), 0);
    let bounced = sum.rgb * 0.25;
    // It's taken to come from ground under the same cloud as this.
    let kept = textureLoad(surface, p, 0).a + textureLoad(surface, p + vec2(1u, 0u), 0).a
        + textureLoad(surface, p + vec2(0u, 1u), 0).a + textureLoad(surface, p + vec2(1u, 1u), 0).a;
    let cut = dot(bounced, LUMA) * (1.0 - kept * 0.25);
    textureStore(indirect_out, id.xy, vec4(bounced, cut));
}
