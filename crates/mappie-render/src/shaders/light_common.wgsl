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
    /// The standard light height (`mappie_doc::STANDARD_LIGHT_HEIGHT`), in
    /// texels. Lower occluders are a share of it.
    standard_height: f32,
    /// Whether there are occluders lower than full, which have distance
    /// fields of their own (see light_trace.wgsl).
    low_occluders: u32,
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
    /// sRGB-encoded, intensity included, like a light's.
    sky_color: vec3<f32>,
}

@group(0) @binding(0) var<uniform> grid: LightGrid;

fn texel_index(p: vec2<u32>) -> u32 {
    return p.y * grid.size.x + p.x;
}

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
