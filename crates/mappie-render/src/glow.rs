//! Glowing art ([`mappie_doc::Glow`]): which of its pixels glow, and the
//! colour a glow starts with. The shaders decide the same way
//! (`glow_weight` in common.wgsl); this is for choosing a glow's colour
//! and for checking the rule.

use image::RgbaImage;
use mappie_doc::Color;

/// How closely a pixel's hue must match at a match of 0 and of 1
/// (distance between colours scaled to their brightest channel).
const NEAR_AT_NONE: f32 = 0.05;
const NEAR_AT_ALL: f32 = 1.0;
/// How bright, next to the glow's colour, a pixel of its hue must be to
/// glow at a match of 0; a match of 1 asks nothing.
const BRIGHT_AT_NONE: f32 = 0.8;
/// How bright a pixel as pale as white must be at a match of 0 and of 1:
/// the hottest parts of lava are pale, but so is gray stone, which is
/// darker.
const PALE_AT_NONE: f32 = 1.0;
const PALE_AT_ALL: f32 = 0.6;

fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn smoothstep(lo: f32, hi: f32, x: f32) -> f32 {
    let t = ((x - lo) / (hi - lo)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// How much (0 to 1) a pixel of sRGB colour `c` glows, for a glow of
/// colour `key` matching `matching` ([`mappie_doc::Glow`]). Pixels of the
/// key's hue glow if they're about as bright as it or brighter; paler ones,
/// on the way from it to white, only if they're brighter still, so the
/// white-hot parts of lava glow and gray stone doesn't.
pub fn weight(c: [f32; 3], key: [f32; 3], matching: f32) -> f32 {
    if matching >= 1.0 {
        return 1.0;
    }
    let m = matching.clamp(0.0, 1.0);
    let peak = c[0].max(c[1]).max(c[2]);
    if peak <= 1e-4 {
        return 0.0;
    }
    let key_peak = key[0].max(key[1]).max(key[2]).max(1e-4);
    let hue = c.map(|v| v / peak);
    let key_hue = key.map(|v| v / key_peak);
    // Nearest point on the way from the key's hue to white.
    let seg = key_hue.map(|v| 1.0 - v);
    let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let off = [0, 1, 2].map(|i| hue[i] - key_hue[i]);
    let t = (dot(off, seg) / dot(seg, seg).max(1e-6)).clamp(0.0, 1.0);
    let miss = [0, 1, 2].map(|i| off[i] - seg[i] * t);
    let d = dot(miss, miss).sqrt();
    let tol = mix(NEAR_AT_NONE, NEAR_AT_ALL, m);
    let near = 1.0 - smoothstep(tol * 0.5, tol, d);

    let need_hue = mix(BRIGHT_AT_NONE, 0.0, m);
    let need_pale = mix(PALE_AT_NONE, PALE_AT_ALL, m).max(need_hue);
    let need = mix(need_hue, need_pale, smoothstep(0.0, 0.6, t));
    let bright = ((peak / key_peak - 0.75 * need) / (0.25 * need + 1e-4)).clamp(0.0, 1.0);
    near * bright
}

/// The colour a glow on `img` starts with: its brightest strongly
/// coloured part (the average of the most colourful, brightest pixels it
/// shows), or its brightest part if it has no colour.
pub fn color_of(img: &RgbaImage) -> Color {
    color_of_pixels(img, true)
}

/// [`color_of`] for a terrain texture, whose alpha is its height rather
/// than how much of it shows.
pub fn color_of_ground(img: &RgbaImage) -> Color {
    color_of_pixels(img, false)
}

fn color_of_pixels(img: &RgbaImage, see_through: bool) -> Color {
    let mut scored: Vec<(f32, [f32; 3])> = img
        .pixels()
        .filter(|p| !see_through || p[3] >= 128)
        .map(|p| {
            let c = [p[0], p[1], p[2]].map(|v| v as f32 / 255.0);
            let hi = c[0].max(c[1]).max(c[2]);
            let lo = c[0].min(c[1]).min(c[2]);
            let saturation = if hi > 0.0 { (hi - lo) / hi } else { 0.0 };
            (saturation * hi, c)
        })
        .collect();
    if scored.is_empty() {
        return Color::WHITE;
    }
    if scored.iter().all(|(s, _)| *s < 0.1) {
        for s in &mut scored {
            s.0 = s.1[0].max(s.1[1]).max(s.1[2]);
        }
    }
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    // The top 2%, so a stray pixel doesn't decide.
    let top = &scored[..scored.len().div_ceil(50)];
    let mut sum = [0.0; 3];
    for (_, c) in top {
        for i in 0..3 {
            sum[i] += c[i];
        }
    }
    let [r, g, b] = sum.map(|v| (v / top.len() as f32 * 255.0).round() as u8);
    Color::rgba(r, g, b, 255)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ORANGE: [f32; 3] = [1.0, 0.5, 0.1];

    #[test]
    fn the_glows_own_colour_glows_and_brighter_paler_too() {
        assert_eq!(weight(ORANGE, ORANGE, 0.5), 1.0);
        assert!(weight([1.0, 0.85, 0.3], ORANGE, 0.5) > 0.9, "yellow-hot");
        assert!(weight([1.0, 0.95, 0.75], ORANGE, 0.5) > 0.9, "white-hot");
    }

    #[test]
    fn stone_and_dark_crust_dont() {
        assert_eq!(weight([0.5, 0.5, 0.5], ORANGE, 0.5), 0.0, "gray stone");
        assert_eq!(weight([0.45, 0.38, 0.3], ORANGE, 0.5), 0.0, "brown stone");
        assert_eq!(weight([0.1, 0.1, 0.1], ORANGE, 0.5), 0.0, "charcoal");
        assert_eq!(weight([0.2, 0.3, 1.0], ORANGE, 0.5), 0.0, "blue");
    }

    #[test]
    fn matching_everything_glows_everything() {
        assert_eq!(weight([0.0, 0.0, 0.0], ORANGE, 1.0), 1.0);
        assert_eq!(weight([0.2, 0.3, 1.0], ORANGE, 1.0), 1.0);
        let pale = weight([1.0, 0.9, 0.6], ORANGE, 0.0);
        assert!(pale < weight([1.0, 0.9, 0.6], ORANGE, 0.5));
    }

    #[test]
    fn a_glow_starts_with_the_arts_brightest_colour() {
        let mut img = RgbaImage::from_pixel(20, 20, image::Rgba([60, 60, 60, 255]));
        for x in 0..20 {
            img.put_pixel(x, 0, image::Rgba([255, 128, 20, 255]));
        }
        img.put_pixel(5, 5, image::Rgba([255, 0, 0, 0]));
        assert_eq!(color_of(&img), Color::rgba(255, 128, 20, 255));
        let gray = RgbaImage::from_pixel(4, 4, image::Rgba([200, 200, 200, 255]));
        assert_eq!(color_of(&gray), Color::rgba(200, 200, 200, 255));
        // Terrain's alpha is its height: low ground still counts.
        let low = RgbaImage::from_pixel(4, 4, image::Rgba([255, 128, 20, 10]));
        assert_eq!(color_of(&low), Color::WHITE);
        assert_eq!(color_of_ground(&low), Color::rgba(255, 128, 20, 255));
    }
}
