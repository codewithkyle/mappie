// Distance from every texel to the nearest light-blocking texel, by jump
// flooding: each texel tracks the nearest occluder it has heard of, and
// checks its neighbors' guesses at halving distances. Run once per height
// (see light_trace.wgsl): `init` and `finish` take which as `pass_arg`.

@group(0) @binding(1) var mask: texture_2d<f32>;
@group(0) @binding(2) var<storage, read> seeds_in: array<u32>;
@group(0) @binding(3) var<storage, read_write> seeds_out: array<u32>;
@group(0) @binding(4) var<storage, read_write> sdf: array<f32>;

const NONE: u32 = 0xffffffffu;
const FAR: f32 = 1e6;

fn pack(p: vec2<u32>) -> u32 {
    return p.x | (p.y << 16u);
}

fn dist_to(p: vec2<i32>, seed: u32) -> f32 {
    if seed == NONE {
        return FAR;
    }
    let s = vec2(i32(seed & 0xffffu), i32(seed >> 16u));
    return length(vec2<f32>(p - s));
}

@compute @workgroup_size(8, 8)
fn init(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= grid.size) {
        return;
    }
    // Field 0 is what's as tall as the walls or taller; the lower ones
    // each those at least their height, but lower than the walls; the
    // taller ones each those at least their height (see `class_height`).
    let height = mask_height(textureLoad(mask, id.xy, 0));
    let k = grid.pass_arg;
    let slack = height_slack();
    let full = height >= grid.wall_height - slack;
    var blocked = full;
    if k > 0u {
        let tall_enough = height >= class_height(k) - slack;
        blocked = tall_enough && select(height > 0.0 && !full, true, k >= first_tall());
    }
    seeds_out[texel_index(id.xy)] = select(NONE, pack(id.xy), blocked);
}

@compute @workgroup_size(8, 8)
fn flood(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= grid.size) {
        return;
    }
    let p = vec2<i32>(id.xy);
    let jump = i32(grid.pass_arg);
    var best = seeds_in[texel_index(id.xy)];
    var best_d = dist_to(p, best);
    for (var dy = -1; dy <= 1; dy++) {
        for (var dx = -1; dx <= 1; dx++) {
            let q = p + vec2(dx, dy) * jump;
            if any(q < vec2(0)) || any(q >= vec2<i32>(grid.size)) {
                continue;
            }
            let s = seeds_in[texel_index(vec2<u32>(q))];
            let d = dist_to(p, s);
            if d < best_d {
                best = s;
                best_d = d;
            }
        }
    }
    seeds_out[texel_index(id.xy)] = best;
}

@compute @workgroup_size(8, 8)
fn finish(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= grid.size) {
        return;
    }
    let i = texel_index(id.xy);
    sdf[grid.pass_arg * grid.size.x * grid.size.y + i] = dist_to(vec2<i32>(id.xy), seeds_in[i]);
}
