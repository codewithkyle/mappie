// Shared by the lighting passes. Lighting is computed on a grid of texels
// laid over the map (texel (0, 0) starts at world (0, 0)); distances and
// positions here are in texels unless noted.

struct LightGrid {
    size: vec2<u32>,
    /// World units per texel.
    texel: f32,
    light_count: u32,
    /// Light everywhere, in sRGB-encoded terms like the lights (see
    /// `light_to_linear`).
    ambient: vec3<f32>,
    /// Radius of every light's glowing core.
    light_radius: f32,
    /// Fraction of bounced light absorbed per texel travelled.
    extinction: f32,
    bounce: f32,
    /// Pass-specific: the jump distance for flooding, the cascade index...
    pass_arg: u32,
    cascade_count: u32,
    /// Texels per cell.
    cell: f32,
    /// How many heights lower than the walls occluders come in, each with
    /// a distance field of its own (see light_trace.wgsl).
    low_count: u32,
    /// How tall full occluders (walls) are, in texels.
    wall_height: f32,
    /// Whether the sun shines (light_direct.wgsl).
    sun_on: u32,
    /// Unit vector towards the sun across the grid.
    sun_dir: vec2<f32>,
    /// How much a ray towards the sun climbs per texel across.
    sun_slope: f32,
    /// How fast the sun's penumbras widen per texel from what casts them.
    sun_soft: f32,
    /// sRGB-encoded, intensity included, like a light's.
    sun_color: vec3<f32>,
    /// Texels across per texel travelled towards the sun (the cosine of
    /// its angle), for stepping by distances in 3D.
    sun_step: f32,
    /// How much sun (and sky) reaches where the sky is covered: none, or
    /// all of it for a tabletop picture.
    sun_covered: f32,
    /// Whether light from the open sky shines (light_sky.wgsl).
    sky_on: u32,
    /// How many heights taller than the walls occluders come in.
    tall_count: u32,
    /// How high the highest of what's overhead is, in texels; 0 when
    /// nothing but rooms' own roofs is, which the mask's green tells of
    /// (light_overhead.wgsl).
    overhead_top: f32,
    /// sRGB-encoded, intensity included, like a light's.
    sky_color: vec3<f32>,
    /// The heights of the distance fields after the first (see
    /// `class_height`), in texels, four to a vector.
    class_heights: array<vec4<f32>, 3>,
    /// Clouds' shade on the sun (light_direct.wgsl `cloud_light`): the
    /// pattern's threshold, texels per pattern unit, how much a cloud
    /// takes away (0: no clouds), and the value the gaps' pattern has to
    /// pass for there to be clouds (below 0: no gaps).
    clouds: vec4<f32>,
    /// How far the cloud pattern is moved, in texels; then 1 if the clouds
    /// drift (`cloud_light` in light_reach.wgsl), then unused.
    cloud_offset: vec4<f32>,
    /// The cloud pattern's seed in x.
    cloud_seed: vec4<u32>,
}

@group(0) @binding(0) var<uniform> grid: LightGrid;

fn texel_index(p: vec2<u32>) -> u32 {
    return p.y * grid.size.x + p.x;
}

/// How much red, green and blue count towards brightness.
const LUMA: vec3<f32> = vec3(0.2126, 0.7152, 0.0722);

/// Lights are added up in sRGB-encoded terms, as Dungeondraft does: maps
/// are authored by eye that way, and it keeps warm lights from turning
/// deeply saturated. This turns such a total into linear light.
fn light_to_linear(c: vec3<f32>) -> vec3<f32> {
    return pow(max(c, vec3(0.0)), vec3(2.2));
}

/// The map's colors are sRGB-encoded (the scene is blended that way); this
/// gives the linear reflectance that bounced light needs.
fn albedo_to_linear(c: vec3<f32>) -> vec3<f32> {
    return select(pow((c + 0.055) / 1.055, vec3(2.4)), c / 12.92, c <= vec3(0.04045));
}

fn in_grid(p: vec2<f32>) -> bool {
    return all(p >= vec2(0.0)) && all(p < vec2<f32>(grid.size));
}

/// Height of distance field `k`'s occluders, in texels. Field 0 is the
/// walls and everything as tall (`grid.wall_height`); 1 to `low_count` are
/// lower occluders at least each height, tallest first; then come those
/// taller than the walls at least each height, lowest first.
fn class_height(k: u32) -> f32 {
    if k == 0u {
        return grid.wall_height;
    }
    return grid.class_heights[(k - 1u) / 4u][(k - 1u) % 4u];
}

/// The first distance field of those taller than the walls.
fn first_tall() -> u32 {
    return grid.low_count + 1u;
}

/// How far heights may be from a field's and still count as it: half a
/// step of the occluder mask's (`mesh::HEIGHT_STEPS`).
fn height_slack() -> f32 {
    return grid.cell / 32.0;
}

/// How tall an occluder mask texel is, in texels: red is as tall as the
/// walls, blue its own height in sixteenths of a cell; 0 where nothing
/// blocks light.
fn mask_height(m: vec4<f32>) -> f32 {
    let own = round(m.b * 255.0) / 16.0 * grid.cell;
    return select(own, max(own, grid.wall_height), m.r > 0.5);
}
