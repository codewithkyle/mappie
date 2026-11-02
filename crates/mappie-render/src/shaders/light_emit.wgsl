// Light reflected by the lit floor, which the cascades spread around.
// rgb is reflected light times coverage, a is coverage (0 in occluders), so
// mips average the floor only: the floor light of a mip texel is rgb / a.

@group(0) @binding(2) var albedo: texture_2d<f32>;
@group(0) @binding(3) var surface: texture_2d<f32>;
@group(0) @binding(4) var emission_out: texture_storage_2d<rgba16float, write>;

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= grid.size) {
        return;
    }
    if blocked(vec2<f32>(id.xy) + 0.5) {
        textureStore(emission_out, id.xy, vec4(0.0));
        return;
    }
    let e = albedo_to_linear(textureLoad(albedo, id.xy, 0).rgb) * textureLoad(surface, id.xy, 0).rgb * grid.bounce;
    textureStore(emission_out, id.xy, vec4(e, 1.0));
}
