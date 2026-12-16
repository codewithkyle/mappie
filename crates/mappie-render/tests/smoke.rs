//! Smoke, fog and haze drawn on the GPU. Skipped where there's no GPU.

use glam::{UVec2, Vec2};
use image::RgbaImage;
use mappie_assets::AssetLibrary;
use mappie_doc::smoke::Style;
use mappie_doc::{Color, Document, Glow, Light, Pattern, Smoke, Transform};
use mappie_render::headless::Headless;
use mappie_render::{Camera, ViewOptions};

const CELL: f32 = 256.0;
/// Pixels per cell in the test images.
const PX: f32 = 16.0;
const GREEN: Color = Color::rgba(40, 120, 40, 255);

fn gpu() -> Option<Headless> {
    match Headless::new() {
        Ok(gpu) => Some(gpu),
        Err(e) => {
            eprintln!("no GPU ({e}); skipping");
            None
        }
    }
}

fn square(id: u64, from: Vec2, to: Vec2, layer: i32, color: Color) -> Pattern {
    Pattern {
        id,
        transform: Transform::default(),
        shape_rotation: 0.0,
        points: [from, Vec2::new(to.x, from.y), to, Vec2::new(from.x, to.y)]
            .map(|p| p * CELL)
            .to_vec(),
        layer,
        color,
        outline: false,
        texture: "mappie:white".into(),
        glow: None,
    }
}

/// A 24 x 12 map of plain green, with `smoke`, in full light.
fn map(smoke: Option<Smoke>) -> Document {
    let mut doc = Document::new(24, 12);
    let level = &mut doc.levels[0];
    level.ambient_light = Color::WHITE;
    let floor = square(1, Vec2::splat(-1.0), Vec2::new(25.0, 13.0), 0, GREEN);
    level.patterns.push(floor);
    level.smoke = smoke;
    doc
}

/// Smoke painted over the left half of [`map`], made of `style`.
fn left_half(style: Style) -> Smoke {
    let mut smoke = style.apply(Smoke::new(&map(None).grid));
    let half = [(0.0, 0.0), (12.0, 0.0), (12.0, 12.0), (0.0, 12.0)];
    let half = half.map(|(x, y)| Vec2::new(x, y) * CELL).to_vec();
    smoke.area.fill(&[half], true, CELL);
    smoke
}

/// An even sheet that hides everything, in `color`.
fn sheet(color: Color) -> Style {
    Style {
        color,
        thickness: 1.0,
        patchiness: 0.0,
        edge: 1.0,
        ..Style::SMOKE
    }
}

fn picture(gpu: &mut Headless, doc: &Document, shift: Vec2, options: ViewOptions) -> RgbaImage {
    gpu.load_level(doc, 0, &AssetLibrary::new());
    let size = doc.grid.world_size();
    let camera = Camera {
        center: size * 0.5 + shift * CELL / PX,
        zoom: PX / CELL,
    };
    gpu.render(&camera, (size * PX / CELL).as_uvec2(), &options)
}

fn view(lit: bool) -> ViewOptions {
    ViewOptions {
        show_grid: false,
        show_lighting: lit,
        time: 0.0,
        ..ViewOptions::default()
    }
}

/// The colour at `(x, y)` in cells.
fn at(img: &RgbaImage, x: f32, y: f32) -> [i32; 3] {
    let p = (Vec2::new(x, y) * PX).as_uvec2();
    let [r, g, b, _] = img.get_pixel(p.x, p.y).0;
    [r, g, b].map(i32::from)
}

fn near(a: [i32; 3], b: [i32; 3], by: i32) -> bool {
    a.iter().zip(b).all(|(a, b)| (a - b).abs() <= by)
}

#[test]
fn it_hides_what_its_painted_over_and_fades_out_at_the_edge() {
    let Some(mut gpu) = gpu() else { return };
    let plain = picture(&mut gpu, &map(None), Vec2::ZERO, view(false));
    let white = map(Some(left_half(sheet(Color::WHITE))));
    for lit in [false, true] {
        let img = picture(&mut gpu, &white, Vec2::ZERO, view(lit));
        // All of it inside, right up to the map's edge.
        for x in [0.1, 4.0, 11.0] {
            let c = at(&img, x, 6.0);
            assert!(near(c, [255; 3], 12), "lit {lit}, {x}: {c:?}");
        }
        // Halfway at the paint's edge, and none past it.
        let edge = at(&img, 12.0, 6.0)[0];
        assert!((100..200).contains(&edge), "lit {lit}: {edge}");
        for x in [13.0, 20.0] {
            let (c, want) = (at(&img, x, 6.0), at(&plain, x, 6.0));
            assert!(near(c, want, 4), "lit {lit}, {x}: {c:?} vs {want:?}");
        }
    }
}

#[test]
fn the_whole_map_can_be_covered_as_thinly_as_set() {
    let Some(mut gpu) = gpu() else { return };
    let mut last = at(
        &picture(&mut gpu, &map(None), Vec2::ZERO, view(false)),
        5.0,
        5.0,
    )[0];
    for everywhere in [0.25, 0.5, 1.0] {
        let smoke = Smoke {
            everywhere,
            ..sheet(Color::WHITE).apply(Smoke::new(&map(None).grid))
        };
        let img = picture(&mut gpu, &map(Some(smoke)), Vec2::ZERO, view(false));
        let here = at(&img, 5.0, 5.0);
        assert!(near(here, at(&img, 20.0, 10.0), 2), "even all over");
        // White over green: the red channel says how much.
        let want = 40.0 + 215.0 * everywhere;
        assert!((here[0] as f32 - want).abs() < 4.0, "{here:?} vs {want}");
        assert!(here[0] > last);
        last = here[0];
    }
}

#[test]
fn a_fire_lights_it_and_the_dark_hides_it() {
    let Some(mut gpu) = gpu() else { return };
    let smoke = Smoke {
        everywhere: 1.0,
        ..sheet(Color::rgba(150, 150, 150, 255)).apply(Smoke::new(&map(None).grid))
    };
    let mut doc = map(Some(smoke));
    doc.levels[0].ambient_light = Color::rgba(10, 10, 10, 255);
    doc.levels[0].lights.push(Light {
        id: 9,
        position: Vec2::new(5.0, 6.0) * CELL,
        rotation: 0.0,
        range: 6.0,
        intensity: 1.0,
        color: Color::rgba(255, 140, 40, 255),
        texture: "res://textures/lights/point.png".into(),
        shadows: true,
        height: Default::default(),
    });
    let img = picture(&mut gpu, &doc, Vec2::ZERO, view(true));
    let (fire, dark) = (at(&img, 6.0, 6.0), at(&img, 21.0, 6.0));
    // Grey smoke turns orange by the fire.
    assert!(fire[0] > fire[1] + 20 && fire[1] > fire[2] + 20, "{fire:?}");
    assert!(dark[0] * 3 < fire[0], "{dark:?} vs {fire:?}");
}

#[test]
fn it_hides_what_glows_and_lies_under_the_grid() {
    let Some(mut gpu) = gpu() else { return };
    let mut doc = map(Some(left_half(sheet(Color::BLACK))));
    for (id, x) in [(2, 4.0), (3, 18.0)] {
        let (from, to) = (Vec2::new(x, 4.0), Vec2::new(x + 3.0, 7.0));
        let mut pool = square(id, from, to, 100, Color::rgba(255, 128, 20, 255));
        pool.glow = Some(Glow::of(pool.color));
        doc.levels[0].patterns.push(pool);
    }
    let img = picture(&mut gpu, &doc, Vec2::ZERO, view(true));
    assert!(at(&img, 5.5, 5.5)[0] < 30, "{:?}", at(&img, 5.5, 5.5));
    assert!(at(&img, 19.5, 5.5)[0] > 200);

    doc.grid.color = Color::WHITE;
    let with_grid = ViewOptions {
        show_grid: true,
        ..view(false)
    };
    let img = picture(&mut gpu, &doc, Vec2::ZERO, with_grid);
    let brightest = (0..32).map(|i| at(&img, 7.0 + i as f32 / PX, 9.5)[0]).max();
    assert!(brightest > Some(120), "{brightest:?}");
}

#[test]
fn billows_stay_with_the_map_and_move_when_asked() {
    let Some(mut gpu) = gpu() else { return };
    let smoke = Smoke {
        everywhere: 0.6,
        ..Smoke::new(&map(None).grid)
    };
    let doc = map(Some(smoke.clone()));
    let still = picture(&mut gpu, &doc, Vec2::ZERO, view(false));
    let reds = still.pixels().map(|p| p.0[0]);
    let spread = reds.clone().max().unwrap() - reds.min().unwrap();
    assert!(spread > 25, "it's broken up: {spread}");
    // The same spots of the map look the same seen from elsewhere, so a
    // big export's pieces join.
    let aside = picture(&mut gpu, &doc, Vec2::new(40.0, 24.0), view(false));
    let mean_difference = |a: &RgbaImage, b: &RgbaImage, by: UVec2| {
        let (mut sum, mut n) = (0u32, 0u32);
        for y in 0..a.height() - by.y {
            for x in 0..a.width() - by.x {
                let (p, q) = (a.get_pixel(x + by.x, y + by.y), b.get_pixel(x, y));
                sum += u32::from(p.0[0].abs_diff(q.0[0]));
                n += 1;
            }
        }
        sum as f32 / n as f32
    };
    let same = mean_difference(&still, &aside, UVec2::new(40, 24));
    assert!(same < 0.6, "{same}");

    // Moved by its offset, all of it moves by just that.
    let moved = Smoke {
        offset: Vec2::new(2.0, 0.0),
        ..smoke.clone()
    };
    let moved = picture(&mut gpu, &map(Some(moved)), Vec2::ZERO, view(false));
    let by = UVec2::new(2 * PX as u32, 0);
    assert!(mean_difference(&moved, &still, by) < 0.6);
    assert!(mean_difference(&moved, &still, UVec2::ZERO) > 2.0);

    // Another seed is other billows, and time moves them.
    let other = Smoke { seed: 1, ..smoke };
    let other = picture(&mut gpu, &map(Some(other)), Vec2::ZERO, view(false));
    assert!(mean_difference(&other, &still, UVec2::ZERO) > 2.0);
    let later = ViewOptions {
        time: 10.0,
        ..view(false)
    };
    let later = picture(&mut gpu, &doc, Vec2::ZERO, later);
    assert!(mean_difference(&later, &still, UVec2::ZERO) > 2.0);
}

#[test]
fn strokes_redo_the_blur_only_near_them_and_look_no_different() {
    use mappie_doc::area::{Stroke, StrokeMode};
    use mappie_doc::terrain::Brush;
    let (Some(mut gpu), Some(mut fresh)) = (gpu(), gpu()) else {
        return;
    };
    let assets = AssetLibrary::new();
    let mut doc = map(Some(left_half(sheet(Color::rgba(200, 200, 200, 255)))));
    let size = doc.grid.world_size();
    let camera = Camera {
        center: size * 0.5,
        zoom: PX / CELL,
    };
    let px = (size * PX / CELL).as_uvec2();
    gpu.load_level(&doc, 0, &assets);
    let began = doc.levels[0].smoke.clone();
    // The most any channel of any pixel is off by. A blur redone from
    // somewhere else may round a sample the other way, and no more.
    let mut check = |gpu: &mut Headless, doc: &Document, what: &str| {
        let drawn = gpu.render(&camera, px, &view(false));
        fresh.load_level(doc, 0, &assets);
        let expected = fresh.render(&camera, px, &view(false));
        let channels = drawn.as_raw().iter().zip(expected.as_raw());
        let worst = channels.map(|(a, b)| a.abs_diff(*b)).max().unwrap_or(0);
        assert!(worst <= 1, "{what}: off by {worst}");
    };
    // Thin and thick, across the edge of what's there, off the corner, and
    // with the edge as wide as it goes.
    let strokes = [
        (StrokeMode::Paint, (16.0, 3.0), (21.0, 5.0), 1.5, 0.4, 1.0),
        (StrokeMode::Erase, (8.0, 6.0), (14.0, 6.0), 2.0, 1.0, 1.0),
        (StrokeMode::Smooth, (12.0, 0.0), (12.0, 12.0), 2.0, 1.0, 3.0),
        (StrokeMode::Paint, (23.0, 11.0), (26.0, 14.0), 2.5, 0.7, 8.0),
        (StrokeMode::Paint, (18.0, 9.0), (18.1, 9.0), 0.5, 1.0, 0.0),
    ];
    for (i, (mode, from, to, radius, strength, edge)) in strokes.into_iter().enumerate() {
        doc.levels[0].smoke.as_mut().unwrap().edge = edge;
        gpu.time_rebuilds(&doc, 0, &assets, 1);
        let brush = Brush {
            radius: radius * CELL,
            strength,
            softness: 0.5,
        };
        let area = &doc.levels[0].smoke.as_ref().unwrap().area;
        let mut stroke = Stroke::begin(area, CELL, mode);
        for step in 0..4 {
            let (from, to) = (Vec2::from(from) * CELL, Vec2::from(to) * CELL);
            let part = |t: f32| from.lerp(to, t / 4.0);
            let area = &mut doc.levels[0].smoke.as_mut().unwrap().area;
            stroke.paint(area, part(step as f32), part(step as f32 + 1.0), &brush);
            gpu.time_rebuilds(&doc, 0, &assets, 1);
        }
        check(&mut gpu, &doc, &format!("stroke {i}"));
    }
    doc.levels[0].smoke = began;
    gpu.time_rebuilds(&doc, 0, &assets, 1);
    check(&mut gpu, &doc, "undone");
}
