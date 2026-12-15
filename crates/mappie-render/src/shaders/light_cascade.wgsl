// Bounced light, gathered by radiance cascades (light_gather.wgsl).
//
// The floor is treated as a thin glowing haze: light carries `1 /
// extinction` texels before fading. Occluders stop it, glowing with what
// lights their faces and with their own glow.

@group(0) @binding(5) var emission: texture_2d<f32>;
@group(0) @binding(6) var emission_sampler: sampler;
@group(0) @binding(7) var albedo: texture_2d<f32>;
@group(0) @binding(8) var surface: texture_2d<f32>;
/// What glows (light_emit.wgsl).
@group(0) @binding(9) var glow: texture_2d<f32>;

/// Bounced light fades too soon for what a probe takes from one just across
/// a wall to show, so they aren't kept apart.
fn in_sight(a: vec2<f32>, b: vec2<f32>) -> bool {
    return true;
}

/// Light arriving at `origin` from `dir` between distances `start` and
/// `end` (rgb), and how much of what's beyond still gets through (a).
fn trace(origin: vec2<f32>, dir: vec2<f32>, start: f32, end: f32) -> vec4<f32> {
    let max_step = max((end - start) / INTERVAL_STEPS, 1.0);
    // A one-way line stopping light from beyond it ends the interval
    // there, with nothing getting through; one before the interval starts
    // hides all of it.
    let stop = one_way_cut(origin, dir, 0.0, end);
    if stop < start {
        return vec4(0.0);
    }
    var light = vec3(0.0);
    var through = 1.0;
    var t = start;
    for (var i = 0; i < MAX_STEPS && t < stop; i++) {
        let p = origin + dir * t;
        if !in_grid(p) {
            break;
        }
        let d = sdf_at(p) - 0.5;
        if d <= 0.0 {
            let q = vec2<u32>(p);
            // Lit faces reflect, and glowing ones give off their own.
            let e = albedo_to_linear(textureLoad(albedo, q, 0).rgb) * textureLoad(surface, q, 0).rgb * grid.bounce
                + textureLoad(glow, q, 0).rgb;
            return vec4(light + through * e, 0.0);
        }
        // Never step past the nearest occluder, so thin walls aren't skipped.
        let dt = min(clamp(d, 1.0, max_step), stop - t);
        let mid = (p + dir * (dt * 0.5)) / vec2<f32>(grid.size);
        let m = textureSampleLevel(emission, emission_sampler, mid, log2(dt));
        let absorbed = 1.0 - exp(-grid.extinction * dt);
        light += through * absorbed * m.rgb / max(m.a, 0.05);
        through *= 1.0 - absorbed;
        t += dt;
    }
    return vec4(light, select(through, 0.0, stop < end));
}

