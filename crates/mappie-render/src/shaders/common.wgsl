struct Globals {
    view_proj: mat4x4<f32>,
    map_size: vec2<f32>,
    cell_size: f32,
    zoom: f32,
    grid_color: vec4<f32>,
    viewport: vec2<f32>,
    /// Seconds, for moving water; 0 holds it still.
    time: f32,
    /// 1 while drawing the colours the lighting bounces.
    bake: f32,
}

@group(0) @binding(0) var<uniform> globals: Globals;

/// Corner `i` (0..6) of the map rectangle as two triangles, in world units.
fn map_corner(i: u32) -> vec2<f32> {
    var corners = array<vec2<f32>, 6>(
        vec2(0.0, 0.0), vec2(1.0, 0.0), vec2(1.0, 1.0),
        vec2(0.0, 0.0), vec2(1.0, 1.0), vec2(0.0, 1.0),
    );
    return corners[i] * globals.map_size;
}

struct MapVarying {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec2<f32>,
}

@vertex
fn vs_map(@builtin(vertex_index) i: u32) -> MapVarying {
    let world = map_corner(i);
    return MapVarying(globals.view_proj * vec4(world, 0.0, 1.0), world);
}
