// Total light per texel: ambient + direct + bounced.

@group(0) @binding(1) var direct: texture_2d<f32>;
@group(0) @binding(2) var indirect: texture_2d<f32>;
@group(0) @binding(3) var indirect_sampler: sampler;
@group(0) @binding(4) var light_out: texture_storage_2d<rgba16float, write>;

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= grid.size) {
        return;
    }
    // Indirect texels sit at cascade 0's probes, one per 2x2 texels.
    let uv = (vec2<f32>(id.xy) + 0.5) / vec2<f32>(grid.size);
    let bounced = textureSampleLevel(indirect, indirect_sampler, uv, 0.0).rgb;
    let direct = textureLoad(direct, id.xy, 0);
    let light = light_to_linear(grid.ambient) + direct.rgb + bounced;
    // Alpha: the share of the light that comes straight here a drifting
    // cloud's full shade takes away (light_direct.wgsl), for the blit to
    // lay the clouds on with. What it takes from the bounced light is in
    // `indirect`'s.
    let share = clamp(direct.a / max(dot(light, LUMA), 1e-6), 0.0, 1.0);
    textureStore(light_out, id.xy, vec4(light, share));
}
