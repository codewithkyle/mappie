// What the light on water comes from, for the glints and caustics it makes
// there (water.wgsl): at every other texel the light that's strongest
// there, and the rest of them added up, each with its colour and the way
// it comes from. So wherever one or two lights shine, they're exact.

/// Linear light from the strongest light.
@group(0) @binding(5) var first_out: texture_storage_2d<rgba16float, write>;
/// Linear light from all the others.
@group(0) @binding(6) var rest_out: texture_storage_2d<rgba16float, write>;
/// How water must slope to mirror each light straight up (`mirror_slope`):
/// the strongest's in xy, the others' on average in zw.
@group(0) @binding(10) var slopes_out: texture_storage_2d<rgba16float, write>;
/// Signed distance to the shore in cells, `grid.pass_arg` samples a cell.
@group(0) @binding(11) var shore: texture_2d<f32>;

/// How far from the water light is still worked out, in cells, for
/// blending between texels at the shore.
const SHORE: f32 = 0.25;
/// The light that's everywhere comes from nowhere in particular; this
/// share of it counts as coming from `AMBIENT_FROM`, so water sparkles a
/// little on maps that are simply bright.
const AMBIENT_SHARE: f32 = 0.35;
const AMBIENT_FROM: vec3<f32> = vec3(-0.45, -0.6, 0.66);

/// The slope of a surface that mirrors light from unit direction `l`
/// straight up, as how far it leans towards the light: the tangent of half
/// the angle the light is from overhead.
fn mirror_slope(l: vec3<f32>) -> vec2<f32> {
    return l.xy / (1.0 + max(l.z, 0.0));
}

fn brightness(c: vec3<f32>) -> f32 {
    return dot(c, vec3(0.2126, 0.7152, 0.0722));
}

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if any(id.xy >= grid.size / 2u) {
        return;
    }
    let p = vec2<f32>(id.xy) * 2.0 + 1.0;
    let at = vec2<i32>(p / grid.cell * f32(grid.pass_arg));
    let last = vec2<i32>(textureDimensions(shore)) - 1;
    if textureLoad(shore, clamp(at, vec2(0), last), 0).r < -SHORE {
        textureStore(first_out, id.xy, vec4(0.0));
        textureStore(rest_out, id.xy, vec4(0.0));
        textureStore(slopes_out, id.xy, vec4(0.0));
        return;
    }

    var first = vec3(0.0);
    var first_slope = vec2(0.0);
    var all = vec3(0.0);
    var leaning = vec2(0.0);
    for (var i = 0u; i <= grid.light_count; i++) {
        var c = vec3(0.0);
        var l_dir = vec3(0.0, 0.0, 1.0);
        if i == grid.light_count {
            // The sun, last.
            if grid.sun_on == 0u {
                break;
            }
            // Its own, not what light_sun.wgsl keeps: that's for the
            // middles of texels, and these are their corners. It's only
            // worked out over water.
            c = grid.sun_color * (sun_visibility(p, MAX_SKIP) * cloud_light(p));
            l_dir = normalize(vec3(grid.sun_dir, grid.sun_slope));
        } else {
            let l = lights[i];
            let f = falloff(l, p);
            if f <= 0.0 {
                continue;
            }
            c = l.color * f;
            if l.shadows != 0u {
                c *= visibility(p, l.pos, l.height, MAX_SKIP);
            }
            l_dir = normalize(vec3(l.pos - p, max(l.height, 1.0)));
        }
        let slope = mirror_slope(l_dir);
        all += c;
        leaning += slope * brightness(c);
        if brightness(c) > brightness(first) {
            first = c;
            first_slope = slope;
        }
    }
    let ambient = light_to_linear(grid.ambient);
    // Each light's share of what they add together (see `light_to_linear`).
    let added = light_to_linear(grid.ambient + all) - ambient;
    let share = added / max(all, vec3(1e-5));
    let others = max(all - first, vec3(0.0));
    let around = ambient * AMBIENT_SHARE;
    let others_lit = others * share;
    let rest = others_lit + around;
    // Their slopes, by how bright each is.
    let weight = max(brightness(others), 1e-5);
    let others_slope = (leaning - first_slope * brightness(first)) / weight;
    let slope = (others_slope * brightness(others_lit)
        + mirror_slope(AMBIENT_FROM) * brightness(around)) / max(brightness(rest), 1e-5);
    textureStore(first_out, id.xy, vec4(first * share, 1.0));
    textureStore(rest_out, id.xy, vec4(rest, 1.0));
    textureStore(slopes_out, id.xy, vec4(first_slope, slope));
}
