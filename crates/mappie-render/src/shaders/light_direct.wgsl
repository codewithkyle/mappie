// Light arriving straight from lights, the sun and the sky at every texel
// (light_reach.wgsl).

/// Linear light that reaches the texel from lights, as shown.
@group(0) @binding(5) var direct_out: texture_storage_2d<rgba16float, write>;
/// Light that reaches the texel's own surface, for bouncing. Differs from
/// `direct_out` only inside occluders; see `main`.
@group(0) @binding(6) var surface_out: texture_storage_2d<rgba16float, write>;
/// How open the sky is, per 2x2 texels (light_sky.wgsl).
@group(0) @binding(10) var sky_open: texture_2d<f32>;
/// How much of the sun reaches each texel, and its surface (light_sun.wgsl).
@group(0) @binding(11) var sun_reach: texture_2d<f32>;

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= grid.size) {
        return;
    }
    let p = vec2<f32>(id.xy) + 0.5;
    let inside = blocked(p);
    var shown = vec3(0.0);
    var surface = vec3(0.0);
    for (var i = 0u; i < grid.light_count; i++) {
        let l = lights[i];
        let f = falloff(l, p);
        if f <= 0.0 {
            continue;
        }
        var vis = 1.0;
        var vis_surface = 1.0;
        if l.shadows != 0u {
            vis = visibility(p, l.pos, l.height, MAX_SKIP);
            // Only an occluder's face toward the light reflects it; deeper
            // texels would leak light to the far side.
            vis_surface = select(vis, visibility(p, l.pos, l.height, 1.5), inside);
        }
        shown += l.color * (f * vis);
        surface += l.color * (f * vis_surface);
    }
    if grid.sun_on != 0u {
        let clouds = cloud_light(p);
        let reach = textureLoad(sun_reach, id.xy, 0).rg;
        shown += grid.sun_color * (reach.r * clouds);
        surface += grid.sun_color * (reach.g * clouds);
    }
    if grid.sky_on != 0u {
        // Tops of walls see all the sky; their faces are left out of the
        // bounce, as inside a room they'd light it with sky.
        var open = 1.0;
        if inside {
            if grid.sun_covered <= 0.0 && wall_is_covered(p, full_top(p)) {
                open = 0.0;
            }
        } else {
            let uv = p / vec2<f32>(grid.size);
            open = textureSampleLevel(sky_open, cookie_sampler, uv, 0.0).r;
            surface += grid.sky_color * open;
        }
        shown += grid.sky_color * open;
    }
    let ambient = light_to_linear(grid.ambient);
    shown = light_to_linear(grid.ambient + shown) - ambient;
    surface = light_to_linear(grid.ambient + surface) - ambient;
    textureStore(direct_out, id.xy, vec4(shown, 1.0));
    textureStore(surface_out, id.xy, vec4(surface, 1.0));
}
