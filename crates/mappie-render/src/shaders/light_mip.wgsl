// Halves a texture by averaging 2x2 blocks.

@group(0) @binding(0) var src: texture_2d<f32>;
@group(0) @binding(1) var dst: texture_storage_2d<rgba16float, write>;

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= textureDimensions(dst)) {
        return;
    }
    let p = id.xy * 2u;
    let sum = textureLoad(src, p, 0) + textureLoad(src, p + vec2(1u, 0u), 0)
        + textureLoad(src, p + vec2(0u, 1u), 0) + textureLoad(src, p + vec2(1u, 1u), 0);
    textureStore(dst, id.xy, sum * 0.25);
}

/// Halves a texture by keeping the largest of each 2x2 block: for heights.
@compute @workgroup_size(8, 8)
fn max_main(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= textureDimensions(dst)) {
        return;
    }
    let p = id.xy * 2u;
    let last = textureDimensions(src) - 1u;
    let a = textureLoad(src, min(p, last), 0);
    let b = textureLoad(src, min(p + vec2(1u, 0u), last), 0);
    let c = textureLoad(src, min(p + vec2(0u, 1u), last), 0);
    let d = textureLoad(src, min(p + vec2(1u, 1u), last), 0);
    textureStore(dst, id.xy, max(max(a, b), max(c, d)));
}
