// Bounced light at each cascade 0 probe: the average over its 4 directions.

@group(0) @binding(1) var cascade0: texture_2d<f32>;
@group(0) @binding(2) var indirect_out: texture_storage_2d<rgba16float, write>;

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= grid.size / 2u) {
        return;
    }
    let p = id.xy * 2u;
    let sum = textureLoad(cascade0, p, 0) + textureLoad(cascade0, p + vec2(1u, 0u), 0)
        + textureLoad(cascade0, p + vec2(0u, 1u), 0) + textureLoad(cascade0, p + vec2(1u, 1u), 0);
    textureStore(indirect_out, id.xy, vec4(sum.rgb * 0.25, 1.0));
}
