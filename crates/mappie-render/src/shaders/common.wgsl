struct Globals {
    view_proj: mat4x4<f32>,
    map_size: vec2<f32>,
    cell_size: f32,
    zoom: f32,
    grid_color: vec4<f32>,
    viewport: vec2<f32>,
    /// Seconds, for moving water and smoke; 0 holds them still.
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

/// What the map's shaders draw: its colours (sRGB-encoded, premultiplied),
/// and what glows (linear light, premultiplied), for the light it gives
/// and to show it bright in the dark. What covers a glow without glowing
/// itself draws black there with its coverage.
struct MapOut {
    @location(0) color: vec4<f32>,
    @location(1) glow: vec4<f32>,
}

fn srgb_to_linear(c: vec3<f32>) -> vec3<f32> {
    return select(pow((c + 0.055) / 1.055, vec3(2.4)), c / 12.92, c <= vec3(0.04045));
}

/// How much (0 to 1) a pixel of sRGB colour `c` glows, for a glow of
/// colour `key` matching `matching`. Must match `glow::weight` in glow.rs,
/// which explains it.
fn glow_weight(c: vec3<f32>, key: vec3<f32>, matching: f32) -> f32 {
    if matching >= 1.0 {
        return 1.0;
    }
    let m = clamp(matching, 0.0, 1.0);
    let peak = max(max(c.r, c.g), c.b);
    if peak <= 1e-4 {
        return 0.0;
    }
    let key_peak = max(max(max(key.r, key.g), key.b), 1e-4);
    let hue = c / peak;
    let key_hue = key / key_peak;
    let seg = vec3(1.0) - key_hue;
    let off = hue - key_hue;
    let t = clamp(dot(off, seg) / max(dot(seg, seg), 1e-6), 0.0, 1.0);
    let d = length(off - seg * t);
    let tol = mix(0.05, 1.0, m);
    let near = 1.0 - smoothstep(tol * 0.5, tol, d);
    let need_hue = mix(0.8, 0.0, m);
    let need_pale = max(mix(1.0, 0.6, m), need_hue);
    let need = mix(need_hue, need_pale, smoothstep(0.0, 0.6, t));
    let bright = clamp((peak / key_peak - 0.75 * need) / (0.25 * need + 1e-4), 0.0, 1.0);
    return near * bright;
}

/// The glow of a pixel of premultiplied sRGB colour `c` (linear,
/// premultiplied), for a glow of `params`: colour (rgb) and strength (a).
fn glow_of(c: vec4<f32>, params: vec4<f32>, matching: f32) -> vec3<f32> {
    if c.a <= 0.0 {
        return vec3(0.0);
    }
    let straight = clamp(c.rgb / c.a, vec3(0.0), vec3(1.0));
    let w = glow_weight(straight, params.rgb, matching);
    return srgb_to_linear(straight) * (w * params.a * c.a);
}

/// Taps per side when working out glow over the lighting grid, where a
/// texel covers many of the art's pixels: thin cracks would otherwise
/// blur into the stone around them and stop matching. With a texel 8 of
/// the art's pixels across, thin lava cracks give about 89% of their light
/// with 2 (75% with 1, 94% with 3); 3 made a map where everything glows
/// bake about 9 ms slower, 2 no slower.
const GLOW_TAPS: i32 = 2;
