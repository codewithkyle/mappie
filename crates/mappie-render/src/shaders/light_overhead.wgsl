// What's over the level being lit: its roofs, and the levels above it
// (mesh.rs `Overhead`). Each texel holds how high the underside, negated,
// and the top are of everything over it together, in texels; its max-mips
// the lowest underside and the highest top in their part of the map. Only
// there when `grid.overhead_top` isn't 0.

struct Overhead {
    bottom: f32,
    top: f32,
}

/// The underside of nothing at all.
const NOTHING: f32 = 30000.0;

fn overhead_mip(q: vec2<i32>, mip: u32) -> Overhead {
    let o = textureLoad(overhead, q, mip).rg;
    return Overhead(-o.r, o.g);
}

fn overhead_at(p: vec2<f32>) -> Overhead {
    if grid.overhead_top <= 0.0 || !in_grid(p) {
        return Overhead(NOTHING, 0.0);
    }
    return overhead_mip(vec2<i32>(p), 0u);
}

/// How far over a wall's top a ray from it starts, in texels: clear of the
/// level's own roof, which lies on it, but not of a floor that does
/// (mesh.rs `ROOF_TEXELS`, `FLOOR_TEXELS`).
const OVER_WALLS: f32 = 1.5;

/// Whether the wall `p` is in, `top` texels tall, has something on it.
fn wall_is_covered(p: vec2<f32>, top: f32) -> bool {
    return overhead_at(p).top > top + OVER_WALLS;
}
