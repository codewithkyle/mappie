// The shade paths throw on what's beneath them (path_shadows.rs): first how
// dark each spot is, the darkest of a stack of paths winning, then that laid
// under the stack.

/// A path's outline (`path_shadows::bake_outline`), or the shade drawn.
@group(1) @binding(0) var tex: texture_2d<f32>;
@group(1) @binding(1) var samp: sampler;

/// Must match path_shadows.rs.
const PAD: f32 = 0.5;
const FURTHEST: f32 = 1.25;

/// Nothing past the end of a segment: the path ends there.
const FREE: f32 = 1e6;
/// The most a corner sticks out for each unit across.
const SHARPEST: f32 = 4.0;

struct Shade {
    @builtin(position) clip: vec4<f32>,
    /// Along the segment, and across it.
    @location(0) at: vec2<f32>,
    /// The segment's length, how far along the path it starts, how far
    /// along the art repeats, and how far across it is.
    @location(1) @interpolate(flat) segment: vec4<f32>,
    /// What's past the segment's start and its end, how far the shade
    /// reaches, and which side it's on.
    @location(2) @interpolate(flat) shade: vec4<f32>,
    @location(3) @interpolate(flat) strength: vec4<f32>,
}

@vertex
fn vs_shade(
    @location(0) pos: vec2<f32>,
    @location(1) at: vec2<f32>,
    @location(2) segment: vec4<f32>,
    @location(3) shade: vec4<f32>,
    @location(4) strength: vec4<f32>,
) -> Shade {
    return Shade(globals.view_proj * vec4(pos, 0.0, 1.0), at, segment, shade, strength);
}

/// How far a spot is from the art's outline, and to the right of its
/// middle, both in heights of the art: `u` repeats along it, `across` is
/// from its centerline.
fn outline_at(u: f32, across: f32) -> vec2<f32> {
    let t = textureSample(tex, samp, vec2(u, (across + 0.5 + PAD) / (1.0 + 2.0 * PAD)));
    // Off the texture, the distance in its last row and the way back to it.
    let last = (0.5 + PAD) * (1.0 - 1.0 / f32(textureDimensions(tex).y));
    let off = max(abs(across) - last, 0.0);
    return vec2((t.a + t.g / 255.0) * FURTHEST + off, t.r * 2.0 - 1.0);
}

@fragment
fn fs_shade(v: Shade) -> @location(0) vec4<f32> {
    let length_along = v.segment.x;
    let width = v.segment.w;
    let along = clamp(v.at.x, 0.0, length_along);
    let across = v.at.y / width;
    let outline = outline_at((v.segment.y + along) / v.segment.z, across);
    // Inside a bend the segments crowd together, and so would the outline's
    // bumps, in streaks. Further from the art it's followed at the pace the
    // bend goes round at instead.
    let room = -min(v.shade.xy, vec2(0.0)) * abs(v.at.y);
    let share = clamp((along - room.x) / max(length_along - room.x - room.y, 1e-3), 0.0, 1.0);
    let paced = outline_at((v.segment.y + share * length_along) / v.segment.z, across);
    let beside = mix(outline.x, paced.x, smoothstep(0.0, 0.25, outline.x)) * width;
    let past = abs(v.at.x - along);
    let corner = select(v.shade.x, v.shade.y, v.at.x > length_along);
    let free = corner >= FREE;
    // The art reaches past the segment's end to the tip of a corner.
    let sharp = select(clamp(corner, 0.0, SHARPEST), 0.0, free);
    let tip = max(abs(v.at.y) - beside, 0.0) * sharp;
    let d = length(vec2(beside, max(past - tip, 0.0)));
    var shade = 1.0 - smoothstep(0.0, 1.0, d / max(v.shade.z, 1e-3));
    let side = v.shade.w;
    if side != 0.0 {
        // Hidden under the art, but softer past its end.
        let soft = width / 32.0 + select(0.0, past, free) * 1.5;
        let into = outline.y * side * width;
        shade *= smoothstep(0.0, soft, into);
    }
    return v.strength * shade;
}

struct Laid {
    @builtin(position) clip: vec4<f32>,
    @location(0) @interpolate(flat) channel: vec4<f32>,
}

/// Over the part of the map a stack's shade is in, as a sprite's vertices.
@vertex
fn vs_lay(@location(0) pos: vec2<f32>, @location(2) channel: vec4<f32>) -> Laid {
    return Laid(globals.view_proj * vec4(pos, 0.0, 1.0), channel);
}

/// Like other shadows, it doesn't hide glows.
@fragment
fn fs_lay(v: Laid) -> MapOut {
    let shade = textureLoad(tex, vec2<i32>(v.clip.xy), 0);
    return MapOut(vec4(0.0, 0.0, 0.0, dot(shade, v.channel)), vec4(0.0));
}
