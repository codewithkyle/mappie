// Walls and paths that stop light from one side only, as a cliff stops
// light from its foot but not from its top. They aren't in the occluder
// mask; each is a run of segments here, in texels, running so that the side
// they stop is on the right (y down). The shader including this declares
// `one_way`, an array of `OneWay`.

struct OneWay {
    a: vec2<f32>,
    b: vec2<f32>,
    /// The segments joined to `a` and to `b` in the same line, or -1 at a
    /// loose end.
    prev: i32,
    next: i32,
}

fn cross2(u: vec2<f32>, v: vec2<f32>) -> f32 {
    return u.x * v.y - u.y * v.x;
}

/// Above 0 when `q` is on the right of `s` (the side it stops), below 0 on
/// the left.
fn one_way_side(s: OneWay, q: vec2<f32>) -> f32 {
    return cross2(s.b - s.a, q - s.a);
}

/// Whether the straight way from `p` to `q` goes across segment `i`.
fn one_way_crosses(i: i32, p: vec2<f32>, q: vec2<f32>) -> bool {
    if i < 0 {
        return false;
    }
    let s = one_way[i];
    let sp = one_way_side(s, p);
    let sq = one_way_side(s, q);
    return sp * sq <= 0.0 && cross2(q - p, s.a - p) * cross2(q - p, s.b - p) <= 0.0;
}

/// How much of the light at `light` gets past one-way lines to `p`, `dist`
/// away: none where a line stopping the light's side lies between them,
/// softening near its loose ends and corners the way the distance field's
/// shadows do.
fn one_way_visibility(p: vec2<f32>, light: vec2<f32>, dist: f32) -> f32 {
    let dir = (light - p) / dist;
    let r = max(grid.light_radius, 0.5);
    var vis = 1.0;
    let n = i32(arrayLength(&one_way));
    for (var i = 0; i < n; i++) {
        let s = one_way[i];
        if all(s.a == s.b) || one_way_side(s, light) <= 0.0 || one_way_side(s, p) >= 0.0 {
            continue;
        }
        let sa = cross2(dir, s.a - p);
        let sb = cross2(dir, s.b - p);
        if sa * sb <= 0.0 {
            return 0.0;
        }
        // It passes beyond an end: that end shades it, unless the way goes
        // across the segment joined there, which decides instead.
        if !one_way_crosses(s.prev, p, light) {
            vis = min(vis, end_shade(s.a, p, dir, dist, r));
        }
        if !one_way_crosses(s.next, p, light) {
            vis = min(vis, end_shade(s.b, p, dir, dist, r));
        }
    }
    return vis;
}

/// How much of a light `dist` along `dir` from `p`, `r` across, the end
/// of a line at `end` leaves showing.
fn end_shade(end: vec2<f32>, p: vec2<f32>, dir: vec2<f32>, dist: f32, r: f32) -> f32 {
    let t = dot(end - p, dir);
    if t <= 0.0 || t >= dist {
        return 1.0;
    }
    let w = max(r * t / dist, 0.5);
    return smoothstep(0.0, 1.0, abs(cross2(dir, end - p)) / w);
}

/// How far from `origin` along `dir`, between `start` and `end`, a one-way
/// line stops light coming back from beyond it; `end` if none does.
fn one_way_cut(origin: vec2<f32>, dir: vec2<f32>, start: f32, end: f32) -> f32 {
    var cut = end;
    let n = arrayLength(&one_way);
    for (var i = 0u; i < n; i++) {
        let s = one_way[i];
        let d = s.b - s.a;
        let denom = cross2(dir, d);
        // Light from beyond comes back across from its right to its left:
        // only a ray going out from left to right meets it that way, and
        // then `denom` is negative.
        if denom >= 0.0 {
            continue;
        }
        let to_a = s.a - origin;
        let t = cross2(to_a, d) / denom;
        let u = cross2(to_a, dir) / denom;
        if u >= 0.0 && u <= 1.0 && t >= start && t < cut {
            cut = t;
        }
    }
    return cut;
}
