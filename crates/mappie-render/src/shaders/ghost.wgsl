// The level below the one being edited, faintly: it's drawn as usual, and
// this puts it back dimmed and greyed for the rest to go over.

/// What was drawn, over the view.
@group(1) @binding(0) var drawn: texture_2d<f32>;

/// How much of its brightness and of its colour it keeps.
const BRIGHTNESS: f32 = 0.45;
const COLOUR: f32 = 0.5;

/// Its alpha is 0 so that what's drawn over it tells how much of it there
/// is: only that is lit (blit.wgsl `layered`).
@fragment
fn fs_ghost(v: MapVarying) -> MapOut {
    let c = textureLoad(drawn, vec2<i32>(v.clip.xy), 0).rgb;
    let grey = vec3(dot(c, vec3(0.299, 0.587, 0.114)));
    return MapOut(vec4(mix(grey, c, COLOUR) * BRIGHTNESS, 0.0), vec4(0.0));
}
