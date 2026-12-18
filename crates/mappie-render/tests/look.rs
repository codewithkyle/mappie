//! A level's look (exposure, colour grading, bloom) and cloud shade, on
//! the GPU. Skipped where there's no GPU.

use glam::{UVec2, Vec2};
use image::RgbaImage;
use mappie_assets::AssetLibrary;
use mappie_doc::lut::Cube;
use mappie_doc::{Color, Document, Glow, Look, Pattern, Transform};
use mappie_render::headless::Headless;
use mappie_render::{Camera, ViewOptions};

const CELL: f32 = 256.0;
/// Pixels per cell in the test images.
const PX: f32 = 16.0;
const ORANGE: Color = Color::rgba(255, 128, 20, 255);

fn cells(x: f32, y: f32) -> Vec2 {
    Vec2::new(x, y) * CELL
}

fn square(id: u64, from: Vec2, to: Vec2, layer: i32, color: Color) -> Pattern {
    Pattern {
        id,
        transform: Transform::default(),
        shape_rotation: 0.0,
        points: vec![
            cells(from.x, from.y),
            cells(to.x, from.y),
            cells(to.x, to.y),
            cells(from.x, to.y),
        ],
        layer,
        color,
        outline: false,
        texture: "mappie:white".into(),
        glow: None,
    }
}

/// A 16 x 8 map with a grey floor in dim light and a 2-cell glowing orange
/// pool from (3, 3) to (5, 5), with `look`.
fn map(look: Look) -> Document {
    let mut doc = Document::new(16, 8);
    let level = &mut doc.levels[0];
    level.ambient_light = Color::rgba(60, 60, 60, 255);
    level.look = look;
    let floor = square(
        1,
        Vec2::new(-1.0, -1.0),
        Vec2::new(17.0, 9.0),
        0,
        Color::rgba(128, 128, 128, 255),
    );
    level.patterns.push(floor);
    let mut pool = square(2, Vec2::new(3.0, 3.0), Vec2::new(5.0, 5.0), 100, ORANGE);
    pool.glow = Some(Glow {
        strength: 4.0,
        ..Glow::of(ORANGE)
    });
    level.patterns.push(pool);
    doc
}

/// The whole map, lit, seen by a camera `shift` pixels off centre (so
/// the image is `extra` pixels bigger each way).
fn picture(gpu: &mut Headless, doc: &Document, shift: Vec2, extra: UVec2) -> RgbaImage {
    gpu.load_level(doc, 0, &AssetLibrary::new());
    let size = doc.grid.world_size();
    let camera = Camera {
        center: size * 0.5 + shift * CELL / PX,
        zoom: PX / CELL,
    };
    let px = (size * PX / CELL).as_uvec2() + extra;
    let options = ViewOptions {
        show_grid: false,
        show_lighting: true,
        ..ViewOptions::default()
    };
    gpu.render(&camera, px, &options)
}

fn at(img: &RgbaImage, cell: Vec2) -> [f32; 3] {
    let p = (cell * PX).as_uvec2();
    let [r, g, b, _] = img.get_pixel(p.x, p.y).0;
    [r, g, b].map(f32::from)
}

fn brightness(c: [f32; 3]) -> f32 {
    c.iter().sum::<f32>() / 3.0
}

fn gpu() -> Option<Headless> {
    match Headless::new() {
        Ok(gpu) => Some(gpu),
        Err(e) => {
            eprintln!("no GPU ({e}); skipping");
            None
        }
    }
}

#[test]
fn bloom_spills_bright_light_around_it_and_fades() {
    let Some(mut gpu) = gpu() else { return };
    let plain = picture(&mut gpu, &map(Look::default()), Vec2::ZERO, UVec2::ZERO);
    let bloom = Look {
        bloom: 0.6,
        bloom_size: 1.5,
        ..Look::default()
    };
    let bloomed = picture(&mut gpu, &map(bloom), Vec2::ZERO, UVec2::ZERO);
    let gain = |x: f32| {
        brightness(at(&bloomed, Vec2::new(x, 4.0))) - brightness(at(&plain, Vec2::new(x, 4.0)))
    };
    let [near, mid, far, away] = [5.2, 5.8, 7.0, 13.0].map(gain);
    println!("bloom adds {near} {mid} {far} {away}");
    assert!(near > 8.0, "{near}");
    assert!(near > mid && mid > far, "{near} {mid} {far}");
    assert!(away.abs() <= 1.0, "{away}");
    // It's orange, like the light it spills from.
    let [r, g, b] = at(&bloomed, Vec2::new(5.3, 4.0));
    let [r0, g0, b0] = at(&plain, Vec2::new(5.3, 4.0));
    assert!(
        r - r0 > g - g0 && g - g0 >= b - b0,
        "{r0} {g0} {b0} -> {r} {g} {b}"
    );
}

#[test]
fn bloom_and_grain_belong_to_the_map_not_the_screen() {
    let Some(mut gpu) = gpu() else { return };
    let look = Look {
        bloom: 0.8,
        ..Look::default()
    };
    let doc = map(look);
    let a = picture(&mut gpu, &doc, Vec2::ZERO, UVec2::ZERO);
    // The same map 8 pixels further right in a wider picture.
    let b = picture(&mut gpu, &doc, Vec2::new(-4.0, -4.0), UVec2::new(8, 8));
    let mut worst = 0;
    for y in 0..a.height() {
        for x in 0..a.width() {
            let pa = a.get_pixel(x, y).0;
            let pb = b.get_pixel(x + 8, y + 8).0;
            for c in 0..3 {
                worst = worst.max(pa[c].abs_diff(pb[c]));
            }
        }
    }
    assert!(worst <= 1, "differs by {worst}");
}

#[test]
fn exposure_contrast_saturation_and_warmth_change_the_picture_as_named() {
    let Some(mut gpu) = gpu() else { return };
    let floor = Vec2::new(10.0, 4.0);
    let pool = Vec2::new(4.0, 4.0);
    let shot = |gpu: &mut Headless, look: Look| picture(gpu, &map(look), Vec2::ZERO, UVec2::ZERO);
    let plain = shot(&mut gpu, Look::default());
    let base = brightness(at(&plain, floor));

    let brighter = shot(
        &mut gpu,
        Look {
            exposure: 1.0,
            ..Look::default()
        },
    );
    let darker = shot(
        &mut gpu,
        Look {
            exposure: -1.0,
            ..Look::default()
        },
    );
    let (up, down) = (
        brightness(at(&brighter, floor)),
        brightness(at(&darker, floor)),
    );
    println!("floor {base}: +1 stop {up}, -1 stop {down}");
    assert!(up > base * 1.25 && down < base * 0.8, "{down} {base} {up}");

    // The floor is darker than mid grey: more contrast darkens it.
    let contrast = shot(
        &mut gpu,
        Look {
            contrast: 1.4,
            ..Look::default()
        },
    );
    assert!(brightness(at(&contrast, floor)) < base - 3.0);

    // The pool's orange: no saturation makes it grey, more makes it more so.
    let spread = |c: [f32; 3]| {
        c.iter().cloned().fold(0.0, f32::max) - c.iter().cloned().fold(255.0, f32::min)
    };
    let grey = shot(
        &mut gpu,
        Look {
            saturation: 0.0,
            ..Look::default()
        },
    );
    assert!(spread(at(&grey, pool)) <= 2.0, "{:?}", at(&grey, pool));
    let muted = shot(
        &mut gpu,
        Look {
            saturation: 0.5,
            ..Look::default()
        },
    );
    assert!(spread(at(&muted, pool)) < spread(at(&plain, pool)));

    // Warm reddens grey and cool blues it.
    let warm = at(
        &shot(
            &mut gpu,
            Look {
                warmth: 1.0,
                ..Look::default()
            },
        ),
        floor,
    );
    let cool = at(
        &shot(
            &mut gpu,
            Look {
                warmth: -1.0,
                ..Look::default()
            },
        ),
        floor,
    );
    assert!(
        warm[0] > warm[2] + 4.0 && cool[2] > cool[0] + 4.0,
        "{warm:?} {cool:?}"
    );

    // Tints colour the dark and the bright parts apart.
    let blue = Color::rgba(120, 150, 255, 255);
    let shadows = shot(
        &mut gpu,
        Look {
            shadow_tint: blue,
            ..Look::default()
        },
    );
    let f = at(&shadows, floor);
    assert!(f[2] > f[0] + 2.0, "{f:?}");
}

#[test]
fn bright_light_keeps_its_colour_until_it_glares() {
    let Some(mut gpu) = gpu() else { return };
    let pool = Vec2::new(4.0, 4.0);
    let shot = |gpu: &mut Headless, exposure: f32| {
        at(
            &picture(
                gpu,
                &map(Look {
                    exposure,
                    ..Look::default()
                }),
                Vec2::ZERO,
                UVec2::ZERO,
            ),
            pool,
        )
    };
    // Lit about 4 times white, the orange pool stays orange rather than
    // turning yellow; 8 times brighter, it glares yellow-white.
    let [r, g, b] = shot(&mut gpu, 0.0);
    println!("pool {r} {g} {b}");
    assert!(r > 240.0 && g < 200.0 && b < 120.0, "{r} {g} {b}");
    let [r, g, b] = shot(&mut gpu, 3.0);
    println!("8x brighter {r} {g} {b}");
    assert!(r > 250.0 && g > 230.0 && b > 100.0, "{r} {g} {b}");
}

/// A 32 x 32 open field in sunlight, with 4-cell clouds.
fn field(clouds: f32, seed: u32) -> Document {
    let mut doc = Document::new(32, 32);
    let level = &mut doc.levels[0];
    level.ambient_light = Color::rgba(40, 40, 40, 255);
    level.sun.enabled = true;
    level.sun.clouds = clouds;
    level.sun.cloud_size = 4.0;
    level.sun.cloud_seed = seed;
    level.patterns.push(square(
        1,
        Vec2::new(-1.0, -1.0),
        Vec2::new(33.0, 33.0),
        0,
        Color::rgba(160, 160, 160, 255),
    ));
    doc
}

#[test]
fn clouds_shade_about_as_much_of_the_ground_as_asked() {
    let Some(mut gpu) = gpu() else { return };
    // Away from the edges, which get less bounced light.
    let spots: Vec<Vec2> = (0..14)
        .flat_map(|y| (0..14).map(move |x| Vec2::new(x as f32 * 2.0 + 3.0, y as f32 * 2.0 + 3.0)))
        .collect();
    let mut levels = |doc: &Document| {
        let img = picture(&mut gpu, doc, Vec2::ZERO, UVec2::ZERO);
        spots
            .iter()
            .map(|&s| brightness(at(&img, s)))
            .collect::<Vec<f32>>()
    };
    let clear = levels(&field(0.0, 0));
    let sunlit = clear.iter().cloned().fold(0.0, f32::max);
    assert!(clear.iter().all(|&b| b > sunlit - 4.0), "{clear:?}");
    for cover in [0.3, 0.6] {
        // Shaded is past halfway between full sun and a cloud's full shade.
        let cloudy = levels(&field(cover, 0));
        let dark = cloudy.iter().cloned().fold(255.0, f32::min);
        let half = (sunlit + dark) / 2.0;
        let shaded = cloudy.iter().filter(|&&b| b < half).count() as f32 / spots.len() as f32;
        println!("sun {sunlit}, cloud {dark}");
        println!("{cover} asked, {shaded} shaded");
        assert!((shaded - cover).abs() < 0.2, "{cover}: {shaded}");
    }
    // Another pattern puts them elsewhere.
    let a = levels(&field(0.5, 0));
    let b = levels(&field(0.5, 7));
    let differ = a
        .iter()
        .zip(&b)
        .filter(|(a, b)| (*a - *b).abs() > 10.0)
        .count();
    assert!(differ > spots.len() / 5, "{differ}");
}

#[test]
fn clouds_can_be_moved() {
    let Some(mut gpu) = gpu() else { return };
    let mut doc = field(0.4, 3);
    doc.levels[0].sun.cloud_gaps = 0.4;
    let still = picture(&mut gpu, &doc, Vec2::ZERO, UVec2::ZERO);
    doc.levels[0].sun.cloud_offset = Vec2::new(5.0, -3.0);
    let moved = picture(&mut gpu, &doc, Vec2::ZERO, UVec2::ZERO);
    // Everything is 5 cells further right and 3 further up.
    let (mut off, mut differ, mut n) = (0.0f32, 0, 0);
    for y in 6..29 {
        for x in 3..24 {
            let p = Vec2::new(x as f32, y as f32);
            let was = brightness(at(&still, p));
            off += (brightness(at(&moved, p + Vec2::new(5.0, -3.0))) - was).abs();
            differ += u32::from((brightness(at(&moved, p)) - was).abs() > 10.0);
            n += 1;
        }
    }
    println!(
        "off by {} on average, {differ} of {n} differ",
        off / n as f32
    );
    assert!(off / (n as f32) < 2.0, "{}", off / n as f32);
    assert!(differ > n / 10, "{differ}");
}

#[test]
fn drifting_clouds_look_as_still_ones_and_move_with_the_wind() {
    let Some(mut gpu) = gpu() else { return };
    let mut doc = field(0.4, 3);
    doc.levels[0].sun.cloud_gaps = 0.3;
    let still = picture(&mut gpu, &doc, Vec2::ZERO, UVec2::ZERO);
    doc.levels[0].sun.cloud_offset = Vec2::new(-4.0, 3.0);
    let moved = picture(&mut gpu, &doc, Vec2::ZERO, UVec2::ZERO);
    // Up and to the right, a cell a second: in 5 seconds as far as moved.
    doc.levels[0].sun.cloud_offset = Vec2::ZERO;
    doc.levels[0].sun.cloud_wind = (-4.0f32).atan2(-3.0).to_degrees().rem_euclid(360.0);
    doc.levels[0].sun.cloud_drift = 1.0;
    let drifting = |gpu: &mut Headless, time: f32| {
        gpu.load_level(&doc, 0, &AssetLibrary::new());
        let size = doc.grid.world_size();
        let camera = Camera {
            center: size * 0.5,
            zoom: PX / CELL,
        };
        let options = ViewOptions {
            show_grid: false,
            time,
            ..ViewOptions::default()
        };
        gpu.render(&camera, (size * PX / CELL).as_uvec2(), &options)
    };
    let (now, later) = (drifting(&mut gpu, 0.0), drifting(&mut gpu, 5.0));
    let compare = |a: &RgbaImage, b: &RgbaImage| {
        let (mut off, mut worst, mut n) = (0.0f32, 0.0f32, 0);
        for y in 2..30 {
            for x in 2..30 {
                let p = Vec2::new(x as f32 + 0.5, y as f32 + 0.5);
                let d = (brightness(at(a, p)) - brightness(at(b, p))).abs();
                off += d;
                worst = worst.max(d);
                n += 1;
            }
        }
        (off / n as f32, worst)
    };
    let sunlit = still.pixels().map(|p| p.0[0]).max().unwrap() as f32;
    let shaded = still.pixels().map(|p| p.0[0]).min().unwrap() as f32;
    println!("sun {sunlit}, cloud {shaded}");
    // They're laid over the light rather than lit into it, with what's
    // bounced shaded by how much of the ground around they cover: near
    // enough the same, but for the softness of their edges.
    for (name, a, b) in [("now", &still, &now), ("later", &moved, &later)] {
        let (mean, worst) = compare(a, b);
        println!("{name}: off by {mean} on average, {worst} at most");
        assert!(mean < 4.0, "{name}: {mean}");
        assert!(worst < (sunlit - shaded) * 0.3, "{name}: {worst}");
    }
    // and they did move.
    let (mean, _) = compare(&now, &later);
    assert!(mean > 5.0, "{mean}");
}

#[test]
fn gaps_leave_out_clouds_and_keep_the_rest_as_they_were() {
    let Some(mut gpu) = gpu() else { return };
    let mut shades = |gaps: f32, seed: u32| {
        let mut doc = field(0.35, seed);
        doc.levels[0].sun.cloud_gaps = gaps;
        let img = picture(&mut gpu, &doc, Vec2::ZERO, UVec2::ZERO);
        (0..900)
            .map(|i| Vec2::new((i % 30) as f32 + 1.0, (i / 30) as f32 + 1.0))
            .map(|p| brightness(at(&img, p)))
            .collect::<Vec<f32>>()
    };
    let (mut all, mut some, mut few, mut none) = (0, 0, 0, 0);
    for seed in 0..4 {
        let whole = shades(0.0, seed);
        let sunlit = whole.iter().cloned().fold(0.0, f32::max);
        let dark = whole.iter().cloned().fold(255.0, f32::min);
        let half = (sunlit + dark) / 2.0;
        let count = |v: &[f32]| v.iter().filter(|&&b| b < half).count();
        let half_gone = shades(0.5, seed);
        // Only light is added: no cloud moves, grows or appears.
        for (a, b) in whole.iter().zip(&half_gone) {
            assert!(*b > a - 4.0, "{a} then {b}");
        }
        // What's left is about as dark as it was: the sunlit ground around
        // it bounces a little more light in.
        let darkest = half_gone.iter().cloned().fold(255.0, f32::min);
        assert!(
            darkest < (dark * 2.0 + sunlit) / 3.0,
            "{dark} then {darkest}"
        );
        all += count(&whole);
        some += count(&half_gone);
        few += count(&shades(0.85, seed));
        none += count(&shades(1.0, seed));
    }
    println!("shaded: {all}, half left out {some}, most {few}, all {none}");
    let left = some as f32 / all as f32;
    assert!((0.3..0.7).contains(&left), "{left}");
    assert!(few > 0 && few < some / 2, "{few}");
    assert_eq!(none, 0);
}

/// A LUT as a strip of squares, 32 steps a side, from what it makes of a
/// colour (0 to 1).
fn lut(grade: impl Fn([f32; 3]) -> [f32; 3]) -> Cube {
    let n = 32;
    let strip = image::RgbImage::from_fn(n * n, n, |x, y| {
        let steps = [x % n, y, x / n].map(|s| s as f32 / (n - 1) as f32);
        image::Rgb(grade(steps).map(|c| (c * 255.0).round() as u8))
    });
    let mut png = std::io::Cursor::new(Vec::new());
    strip.write_to(&mut png, image::ImageFormat::Png).unwrap();
    Cube::from_picture(&png.into_inner()).unwrap()
}

#[test]
fn a_lut_changes_the_finished_colours_as_it_says() {
    let Some(mut gpu) = gpu() else { return };
    let bloom = Look {
        bloom: 0.5,
        ..Look::default()
    };
    let plain = picture(&mut gpu, &map(bloom), Vec2::ZERO, UVec2::ZERO);
    let swap = |[r, g, b]: [f32; 3]| [b, r, 0.2 + 0.5 * g];
    let mut doc = map(bloom);
    let swapped = doc.add_lut("Swapped", lut(swap));
    let same = doc.add_lut("Same", lut(|c| c));
    doc.levels[0].look.lut = Some(swapped);

    // Off by a step for each time it's rounded, and the grain.
    let check = |img: &RgbaImage, want: &dyn Fn([f32; 3]) -> [f32; 3], what: &str| {
        for (p, q) in plain.pixels().zip(img.pixels()) {
            let [r, g, b, _] = p.0.map(|c| f32::from(c) / 255.0);
            let want = want([r, g, b]).map(|c| c * 255.0);
            let off = (0..3).map(|i| (want[i] - f32::from(q[i])).abs());
            assert!(off.fold(0.0, f32::max) <= 3.0, "{what}: {p:?} {q:?}");
        }
    };
    let shot = |gpu: &mut Headless, doc: &Document| picture(gpu, doc, Vec2::ZERO, UVec2::ZERO);
    check(&shot(&mut gpu, &doc), &swap, "all of it");
    doc.levels[0].look.lut_strength = 0.5;
    let half = |c: [f32; 3]| {
        let to = swap(c);
        std::array::from_fn(|i| (c[i] + to[i]) * 0.5)
    };
    check(&shot(&mut gpu, &doc), &half, "half of it");
    doc.levels[0].look.lut_strength = 1.0;
    doc.levels[0].look.lut = Some(same);
    check(&shot(&mut gpu, &doc), &|c| c, "one that changes nothing");

    // Another map's LUT with the same id isn't taken for this one's.
    let mut other = map(bloom);
    let id = other.add_lut("Swapped", lut(|[r, g, b]| [g, b, r]));
    assert_eq!(id, swapped);
    other.levels[0].look.lut = Some(id);
    check(&shot(&mut gpu, &other), &|[r, g, b]| [g, b, r], "another");

    other.remove_lut(id);
    assert_eq!(shot(&mut gpu, &other), plain);
}

#[test]
fn a_lut_that_lifts_black_puts_no_haze_over_the_level_below() {
    let Some(mut gpu) = gpu() else { return };
    let assets = AssetLibrary::new();
    let mut doc = map(Look::default());
    let mut below = doc.levels[0].clone();
    below.id = 7;
    below.elevation = -1.5;
    below.own_settings = true;
    below.patterns.truncate(1);
    doc.levels.push(below);
    // Only the pool is on the upper level, and it blooms.
    doc.levels[0].patterns.remove(0);
    doc.levels[0].look.bloom = 0.5;
    doc.levels[0].own_settings = true;
    let shot = |gpu: &mut Headless, doc: &Document| {
        gpu.load_level(doc, 0, &assets);
        gpu.load_lower(doc, 0, &assets);
        let size = doc.grid.world_size();
        let camera = Camera {
            center: size * 0.5,
            zoom: PX / CELL,
        };
        let options = ViewOptions {
            show_grid: false,
            show_lighting: true,
            lower_blur: Some(0.1),
            ..ViewOptions::default()
        };
        gpu.render(&camera, (size * PX / CELL).as_uvec2(), &options)
    };
    let plain = shot(&mut gpu, &doc);
    let id = doc.add_lut("Faded", lut(|c| c.map(|c| 0.3 + 0.7 * c)));
    doc.levels[0].look.lut = Some(id);
    let faded = shot(&mut gpu, &doc);

    let (pool, far) = (Vec2::new(4.0, 4.0), Vec2::new(14.0, 4.0));
    println!("{:?} {:?}", at(&plain, pool), at(&faded, pool));
    assert!(at(&faded, pool)[2] > at(&plain, pool)[2] + 10.0);
    let off = brightness(at(&faded, far)) - brightness(at(&plain, far));
    assert!(off.abs() <= 1.0, "{off}");
}
