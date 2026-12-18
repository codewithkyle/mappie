//! Water drawn on the GPU. Skipped where there's no GPU.

use glam::{UVec2, Vec2};
use image::RgbaImage;
use mappie_assets::AssetLibrary;
use mappie_doc::{
    Blocks, Color, Document, Light, Object, Tiles, Transform, Wall, Water, WaterEffects,
};
use mappie_render::headless::Headless;
use mappie_render::{Camera, ViewOptions};

const CELL: f32 = 256.0;
/// Pixels per cell in the test images.
const PX: f32 = 32.0;
const GROUND: Color = Color::rgba(196, 172, 122, 255);

fn cells(x: f32, y: f32) -> Vec2 {
    Vec2::new(x, y) * CELL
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

/// A 12 x 8 map of plain sandy floor with a pond over cells 2..10 x 2..6.
fn map() -> Document {
    let mut doc = Document::new(12, 8);
    let level = &mut doc.levels[0];
    let size = doc.grid.world_size();
    level.tiles.push(Tiles {
        id: 1,
        outline: vec![
            Vec2::ZERO,
            Vec2::new(size.x, 0.0),
            size,
            Vec2::new(0.0, size.y),
        ],
        holes: Vec::new(),
        tileset: "mappie:white".to_owned(),
        color: GROUND,
        origin: Vec2::ZERO,
        rotation: 0.0,
        wall: None,
    });
    let mut water = Water::new(&doc.grid);
    let pond = vec![
        cells(2.0, 2.0),
        cells(10.0, 2.0),
        cells(10.0, 6.0),
        cells(2.0, 6.0),
    ];
    water.area.fill(&[pond], true, CELL);
    level.water = Some(water);
    doc
}

fn object(id: u64, at: Vec2, layer: i32) -> Object {
    Object {
        in_water: false,
        wiggle: 0.0,
        glow: Default::default(),
        id,
        transform: Transform {
            position: at,
            scale: Vec2::splat(0.5),
            ..Transform::default()
        },
        mirror: false,
        // Missing, so it draws as the checker.
        texture: "res://textures/objects/nowhere.png".to_owned(),
        layer,
        shadow: false,
        blocks: Blocks::None,
        custom_color: None,
        height: Default::default(),
    }
}

fn light(position: Vec2, color: Color) -> Light {
    Light {
        id: 9,
        position,
        rotation: 0.0,
        range: 12.0,
        intensity: 1.0,
        color,
        texture: "res://textures/lights/point.png".to_owned(),
        shadows: true,
        height: Default::default(),
    }
}

fn wall(points: Vec<Vec2>) -> Wall {
    Wall {
        id: 50,
        points,
        texture: "res://textures/walls/nowhere.png".to_owned(),
        closed: false,
        color: Color::WHITE,
        kind: 0,
        joint: 0,
        normalize_uv: false,
        shadow: false,
        blocks: Blocks::LightAndVision,
        blocked_side: Default::default(),
    }
}

const NO_EFFECTS: WaterEffects = WaterEffects {
    refraction: 0.0,
    caustics: 0.0,
    caustic_size: 1.0,
    glints: 0.0,
};

/// [`map`] with clear, lively water.
fn clear() -> Document {
    let mut doc = map();
    let water = doc.levels[0].water.as_mut().unwrap();
    water.ripples = 1.0;
    water.deep_color = Color::rgba(22, 96, 126, 60);
    water.shallow_color = Color::rgba(56, 160, 190, 40);
    doc.water_effects = NO_EFFECTS;
    doc
}

/// How far the two pictures' pixels in a box of cells differ: most and on
/// average, summed over the channels.
fn differences(a: &RgbaImage, b: &RgbaImage, min: Vec2, max: Vec2) -> (f32, f32) {
    let (min, max) = (min * PX, max * PX);
    let (mut most, mut sum, mut n) = (0.0f32, 0.0, 0.0);
    for y in min.y as u32..max.y as u32 {
        for x in min.x as u32..max.x as u32 {
            let d = difference_of(a.get_pixel(x, y).0, b.get_pixel(x, y).0);
            most = most.max(d);
            sum += d;
            n += 1.0;
        }
    }
    (most, sum / n)
}

fn difference_of(a: [u8; 4], b: [u8; 4]) -> f32 {
    (0..3).map(|i| f32::from(a[i].abs_diff(b[i]))).sum()
}

fn render(gpu: &mut Headless, doc: &Document, lit: bool, name: &str) -> RgbaImage {
    gpu.load_level(doc, 0, &AssetLibrary::new());
    let size = doc.grid.world_size();
    let camera = Camera {
        center: size * 0.5,
        zoom: PX / CELL,
    };
    let options = ViewOptions {
        show_grid: false,
        show_lighting: lit,
        ..ViewOptions::default()
    };
    let img = gpu.render(&camera, (size * PX / CELL).as_uvec2(), &options);
    if let Ok(dir) = std::env::var("MAPPIE_TEST_IMAGES") {
        img.save(std::path::Path::new(&dir).join(format!("{name}.png")))
            .unwrap();
    }
    img
}

/// The colour at cell point `at`, averaged over a few pixels.
fn color(img: &RgbaImage, at: Vec2) -> [f32; 3] {
    let p = (at * PX / CELL).as_uvec2();
    let mut sum = [0.0; 3];
    for dy in 0..3 {
        for dx in 0..3 {
            let q = (p + UVec2::new(dx, dy)).min(UVec2::new(img.width(), img.height()) - 1);
            let px = img.get_pixel(q.x, q.y).0;
            for i in 0..3 {
                sum[i] += f32::from(px[i]) / 9.0;
            }
        }
    }
    sum
}

fn brightness(c: [f32; 3]) -> f32 {
    (c[0] + c[1] + c[2]) / 3.0
}

fn difference(a: [f32; 3], b: [f32; 3]) -> f32 {
    (0..3).map(|i| (a[i] - b[i]).abs()).sum()
}

#[test]
fn water_is_deep_in_the_middle_with_wet_ground_and_things_beneath() {
    let Some(mut gpu) = gpu() else { return };
    let mut doc = map();
    let level = &mut doc.levels[0];
    // One crate under the water, one over it.
    level.objects.push(object(2, cells(4.0, 4.0), -100));
    level.objects.push(object(3, cells(8.0, 4.0), 100));
    let img = render(&mut gpu, &doc, false, "water");
    if let Ok(dir) = std::env::var("MAPPIE_TEST_IMAGES") {
        let camera = Camera {
            center: cells(3.5, 3.0),
            zoom: 128.0 / CELL,
        };
        let close = gpu.render(&camera, UVec2::new(512, 384), &ViewOptions::default());
        close
            .save(std::path::Path::new(&dir).join("water-close.png"))
            .unwrap();
    }

    let ground = color(&img, cells(0.5, 0.5));
    let shallow = color(&img, cells(2.6, 3.0));
    let deep = color(&img, cells(6.0, 3.9));
    let wet = color(&img, cells(1.9, 3.0));
    // Water is bluer than the sandy ground, and darker where it's deep.
    let blueness = |c: [f32; 3]| c[2] / c[0];
    for c in [shallow, deep] {
        assert!(blueness(c) > blueness(ground) + 0.3, "{c:?} vs {ground:?}");
    }
    assert!(deep[2] > deep[0], "{deep:?}");
    assert!(
        brightness(deep) < brightness(shallow),
        "{deep:?} vs {shallow:?}"
    );
    // The ground just outside is darker, as if wet.
    assert!(
        brightness(wet) < brightness(ground) - 8.0,
        "{wet:?} vs {ground:?}"
    );

    // The crate over the water looks the same as one on dry ground would;
    // the one beneath is tinted.
    let mut dry = map();
    dry.levels[0].water = None;
    dry.levels[0].objects.push(object(3, cells(8.0, 4.0), 100));
    dry.levels[0].objects.push(object(2, cells(4.0, 4.0), -100));
    let dry = render(&mut gpu, &dry, false, "dry");
    let over = (color(&img, cells(8.0, 4.0)), color(&dry, cells(8.0, 4.0)));
    let under = (color(&img, cells(4.0, 4.0)), color(&dry, cells(4.0, 4.0)));
    assert!(difference(over.0, over.1) < 6.0, "{over:?}");
    assert!(difference(under.0, under.1) > 30.0, "{under:?}");
    // ...but still shows through: it differs from water with nothing under it.
    let nothing = color(&img, cells(4.0, 4.6));
    assert!(
        difference(under.0, nothing) > 10.0,
        "{under:?} vs {nothing:?}"
    );
}

#[test]
fn water_does_not_block_light() {
    let Some(mut gpu) = gpu() else { return };
    let mut doc = map();
    let level = &mut doc.levels[0];
    level.ambient_light = Color::BLACK;
    level.lights.push(light(cells(6.0, 0.5), Color::WHITE));
    let img = render(&mut gpu, &doc, true, "water-lit");
    // Across the pond the ground is lit.
    let beyond = color(&img, cells(6.0, 7.2));
    assert!(brightness(beyond) > 30.0, "{beyond:?}");
    let mut dry = doc.clone();
    dry.levels[0].water = None;
    let dry = render(&mut gpu, &dry, true, "dry-lit");
    let dry_beyond = color(&dry, cells(6.0, 7.2));
    assert!(
        (brightness(beyond) - brightness(dry_beyond)).abs() < 12.0,
        "{beyond:?} vs {dry_beyond:?}"
    );
}

#[test]
fn water_bends_what_is_beneath_it_and_nothing_else() {
    let Some(mut gpu) = gpu() else { return };
    let mut doc = clear();
    for (i, x) in [3.0, 4.5, 6.0, 7.5, 9.0].into_iter().enumerate() {
        let level = &mut doc.levels[0];
        level
            .objects
            .push(object(20 + i as u64, cells(x, 4.0), -100));
        level
            .objects
            .push(object(30 + i as u64, cells(x, 7.0), -100));
    }
    let flat = render(&mut gpu, &doc, false, "water-flat");
    doc.water_effects.refraction = 1.0;
    let bent = render(&mut gpu, &doc, false, "water-bent");
    let (most, _) = differences(&flat, &bent, Vec2::new(2.5, 2.5), Vec2::new(9.5, 5.5));
    assert!(most > 60.0, "{most}");
    // Dry ground and what lies on it stay as they are.
    let (most, _) = differences(&flat, &bent, Vec2::new(0.0, 6.2), Vec2::new(12.0, 8.0));
    assert_eq!(most, 0.0);
    // So does all of it under still water.
    doc.levels[0].water.as_mut().unwrap().ripples = 0.0;
    let bent = render(&mut gpu, &doc, false, "water-still-bent");
    doc.water_effects.refraction = 0.0;
    let flat = render(&mut gpu, &doc, false, "water-still");
    assert_eq!(
        differences(&flat, &bent, Vec2::ZERO, Vec2::new(12.0, 8.0)).0,
        0.0
    );
}

#[test]
fn caustics_and_glints_come_from_the_lights() {
    let Some(mut gpu) = gpu() else { return };
    let effects = [
        WaterEffects {
            caustics: 1.0,
            ..NO_EFFECTS
        },
        WaterEffects {
            glints: 1.0,
            ..NO_EFFECTS
        },
    ];
    for (effects, name) in effects.into_iter().zip(["caustics", "glints"]) {
        let mut doc = clear();
        doc.levels[0].ambient_light = Color::BLACK;
        let (min, max) = (Vec2::new(2.3, 2.3), Vec2::new(5.5, 5.7));
        let mut with = |doc: &mut Document, what: &str| {
            doc.water_effects = NO_EFFECTS;
            let plain = render(&mut gpu, doc, true, &format!("{name}-{what}-without"));
            doc.water_effects = effects;
            let img = render(&mut gpu, doc, true, &format!("{name}-{what}"));
            (plain, img)
        };
        // No light, nothing to see.
        let (plain, dark) = with(&mut doc, "dark");
        assert!(differences(&plain, &dark, min, max).0 <= 3.0, "{name}");

        // A red light west of the pond, a blue one east of it: each makes
        // its own near it.
        let level = &mut doc.levels[0];
        level
            .lights
            .push(light(cells(1.0, 4.0), Color::rgba(255, 60, 30, 255)));
        level
            .lights
            .push(light(cells(11.0, 4.0), Color::rgba(30, 60, 255, 255)));
        let (plain, lit) = with(&mut doc, "lit");
        let (most, _) = differences(&plain, &lit, min, max);
        assert!(most > 40.0, "{name}: {most}");
        let added = |min: Vec2, max: Vec2| {
            let (min, max) = (min * PX, max * PX);
            let mut sum = [0.0; 3];
            for y in min.y as u32..max.y as u32 {
                for x in min.x as u32..max.x as u32 {
                    let (a, b) = (lit.get_pixel(x, y).0, plain.get_pixel(x, y).0);
                    (0..3).for_each(|i| sum[i] += f32::from(a[i].saturating_sub(b[i])));
                }
            }
            sum
        };
        let west = added(min, Vec2::new(4.0, max.y));
        let east = added(Vec2::new(8.0, min.y), Vec2::new(9.7, max.y));
        assert!(west[0] > west[2] * 1.5, "{name} {west:?}");
        assert!(east[2] > east[0] * 1.5, "{name} {east:?}");

        // A wall between the red light and the pond keeps them off it.
        let level = &mut doc.levels[0];
        level.lights.truncate(1);
        level
            .walls
            .push(wall(vec![cells(1.6, 0.0), cells(1.6, 8.0)]));
        let (plain, shaded) = with(&mut doc, "shaded");
        let (most, _) = differences(&plain, &shaded, min, max);
        assert!(most <= 6.0, "{name}: {most}");
    }
}

#[test]
fn caustics_gather_light_without_adding_much() {
    let Some(mut gpu) = gpu() else { return };
    // Dim enough that no line is cut off at white.
    let mut doc = clear();
    doc.levels[0].ambient_light = Color::rgba(110, 110, 110, 255);
    let plain = render(&mut gpu, &doc, true, "gathered-without");
    doc.water_effects.caustics = 1.0;
    let img = render(&mut gpu, &doc, true, "gathered");
    let mean = |img: &RgbaImage| {
        let linear = |v: u8| (f32::from(v) / 255.0).powf(2.2);
        let (mut sum, mut n) = (0.0, 0.0);
        for y in (2.8 * PX) as u32..(5.2 * PX) as u32 {
            for x in (2.8 * PX) as u32..(9.2 * PX) as u32 {
                sum += linear(img.get_pixel(x, y).0[1]);
                n += 1.0;
            }
        }
        sum / n
    };
    let (plain, with) = (mean(&plain), mean(&img));
    assert!((with / plain - 1.0).abs() < 0.12, "{plain} {with}");
}

#[test]
fn pieces_of_a_big_picture_match_where_water_bends_across_them() {
    let Some(mut gpu) = gpu() else { return };
    let mut doc = clear();
    doc.water_effects = WaterEffects::default();
    doc.water_effects.refraction = 1.0;
    for i in 0..14 {
        let at = cells(2.5 + 0.5 * i as f32, 4.0);
        doc.levels[0].objects.push(object(40 + i, at, -100));
    }
    gpu.load_level(&doc, 0, &AssetLibrary::new());
    let options = ViewOptions {
        show_grid: false,
        ..ViewOptions::default()
    };
    // Wide enough for two pieces, which meet at about 4096 pixels.
    let camera = Camera {
        center: cells(4.5, 4.0),
        zoom: 420.0 / CELL,
    };
    let wide = gpu.render(&camera, UVec2::new(5000, 300), &options);
    // The same part of the map in one piece.
    let middle = Vec2::new(4000.0 - 2500.0, 0.0) / camera.zoom;
    let whole = Camera {
        center: camera.center + middle,
        ..camera
    };
    let whole = gpu.render(&whole, UVec2::new(1000, 300), &options);
    let mut most = 0.0f32;
    for y in 0..300 {
        for x in 100..900 {
            let (a, b) = (wide.get_pixel(3500 + x, y).0, whole.get_pixel(x, y).0);
            most = most.max(difference_of(a, b));
        }
    }
    assert!(most <= 12.0, "{most}");
}

#[test]
fn water_stops_at_what_stands_in_it_and_foams_around_it() {
    let Some(mut gpu) = gpu() else { return };
    let mut doc = map();
    doc.water_effects = NO_EFFECTS;
    let level = &mut doc.levels[0];
    level.water.as_mut().unwrap().wet_edge = false;
    // A sunken crate half a cell wide, one over the water, and one ashore.
    level.objects.push(object(2, cells(4.0, 4.0), -100));
    level.objects.push(object(3, cells(8.0, 4.0), 100));
    level.objects.push(object(4, cells(6.0, 7.2), 100));
    let without = render(&mut gpu, &doc, false, "standing-without");
    for o in &mut doc.levels[0].objects {
        o.in_water = true;
    }
    let with = render(&mut gpu, &doc, false, "standing");

    // The sunken crate now stands clear of the water: in its middle it
    // looks as it would on dry ground.
    let mut dry = doc.clone();
    dry.levels[0].water = None;
    let dry = render(&mut gpu, &dry, false, "standing-dry");
    let crate_at = |img: &RgbaImage| color(img, cells(4.0, 4.0));
    let (tinted, clear, plain) = (crate_at(&without), crate_at(&with), crate_at(&dry));
    assert!(difference(tinted, plain) > 30.0, "{tinted:?} {plain:?}");
    assert!(difference(clear, plain) < 3.0, "{clear:?} {plain:?}");

    // Beside each there's foam, so it's brighter than the water was.
    let beside = |img: &RgbaImage, x: f32| {
        let around = [(-0.3, 0.0), (0.3, 0.0), (0.0, -0.3), (0.0, 0.3)];
        let sum: f32 = around
            .iter()
            .map(|(dx, dy)| brightness(color(img, cells(x + dx, 4.0 + dy))))
            .sum();
        sum / 4.0
    };
    for x in [4.0, 8.0] {
        let (before, after) = (beside(&without, x), beside(&with, x));
        assert!(after > before + 10.0, "{x}: {before} {after}");
    }

    // Further off nothing changes, not even where the distances kept
    // around each of them end; nor does anything ashore.
    for (min, max) in [
        (Vec2::new(0.0, 0.0), Vec2::new(2.7, 8.0)),
        (Vec2::new(5.3, 0.0), Vec2::new(6.7, 8.0)),
        (Vec2::new(9.3, 0.0), Vec2::new(12.0, 8.0)),
        (Vec2::new(0.0, 0.0), Vec2::new(12.0, 2.7)),
        (Vec2::new(0.0, 5.3), Vec2::new(12.0, 8.0)),
    ] {
        let (most, _) = differences(&without, &with, min, max);
        assert!(most <= 1.0, "{min} {max}: {most}");
    }
}

#[test]
fn foam_and_rings_follow_the_water_and_its_settings() {
    let Some(mut gpu) = gpu() else { return };
    let mut doc = map();
    doc.water_effects = NO_EFFECTS;
    doc.levels[0].objects.push(object(3, cells(6.0, 4.0), 100));
    let around = (Vec2::new(4.6, 2.6), Vec2::new(7.4, 5.4));
    let mut change = |doc: &Document, name: &str| {
        let mut doc = doc.clone();
        let without = render(&mut gpu, &doc, false, &format!("{name}-without"));
        doc.levels[0].objects[0].in_water = true;
        let with = render(&mut gpu, &doc, false, name);
        differences(&without, &with, around.0, around.1).1
    };
    let both = change(&doc, "standing-both");
    doc.levels[0].water.as_mut().unwrap().foam = false;
    let rings = change(&doc, "standing-rings");
    doc.levels[0].water.as_mut().unwrap().ripples = 0.0;
    let shallows = change(&doc, "standing-shallows");
    assert!(
        both > rings && rings > shallows,
        "{both} {rings} {shallows}"
    );
    assert!(shallows > 0.0);
    // Without water there's nothing to stand in.
    doc.levels[0].water = None;
    assert_eq!(change(&doc, "standing-nowhere"), 0.0);
}

/// The most any channel of any pixel differs between two pictures.
fn worst_difference(a: &RgbaImage, b: &RgbaImage) -> u8 {
    assert_eq!(a.dimensions(), b.dimensions());
    let channels = a.as_raw().iter().zip(b.as_raw());
    channels.map(|(a, b)| a.abs_diff(*b)).max().unwrap_or(0)
}

#[test]
fn strokes_redo_the_shore_only_near_them_and_look_no_different() {
    use mappie_doc::area::{Stroke, StrokeMode};
    use mappie_doc::terrain::Brush;
    let (Some(mut gpu), Some(mut fresh)) = (gpu(), gpu()) else {
        return;
    };
    let assets = AssetLibrary::new();
    // Big enough that most of it is far from any one stroke.
    let mut doc = Document::new(96, 60);
    let size = doc.grid.world_size();
    let level = &mut doc.levels[0];
    level.tiles.push(Tiles {
        id: 1,
        outline: vec![
            Vec2::ZERO,
            Vec2::new(size.x, 0.0),
            size,
            Vec2::new(0.0, size.y),
        ],
        holes: Vec::new(),
        tileset: "mappie:white".to_owned(),
        color: GROUND,
        origin: Vec2::ZERO,
        rotation: 0.0,
        wall: None,
    });
    let mut water = Water::new(&doc.grid);
    let pond = vec![
        cells(30.0, 20.0),
        cells(60.0, 20.0),
        cells(60.0, 40.0),
        cells(30.0, 40.0),
    ];
    water.area.fill(&[pond], true, CELL);
    level.water = Some(water);
    level.lights.push(light(cells(50.0, 30.0), Color::WHITE));
    doc.water_effects = WaterEffects {
        refraction: 0.5,
        caustics: 0.5,
        glints: 0.5,
        ..WaterEffects::default()
    };
    let camera = Camera {
        center: size * 0.5,
        zoom: 8.0 / CELL,
    };
    let px = (size * 8.0 / CELL).as_uvec2();
    let unlit = ViewOptions {
        show_grid: false,
        show_lighting: false,
        ..ViewOptions::default()
    };
    gpu.load_level(&doc, 0, &assets);
    let began = doc.levels[0].water.clone();

    // In the open, across the pond's edge, off the map's corner, and a
    // puddle a long way from everything.
    let strokes = [
        (StrokeMode::Paint, (5.0, 5.0), (12.0, 9.0), 1.5),
        (StrokeMode::Erase, (28.0, 30.0), (40.0, 30.0), 2.0),
        (StrokeMode::Smooth, (60.0, 19.0), (60.0, 41.0), 3.0),
        (StrokeMode::Paint, (94.0, 58.0), (99.0, 62.0), 2.5),
        (StrokeMode::Paint, (80.0, 8.0), (80.2, 8.0), 0.6),
    ];
    for (i, (mode, from, to, radius)) in strokes.into_iter().enumerate() {
        let area = &mut doc.levels[0].water.as_mut().unwrap().area;
        let brush = Brush {
            radius: radius * CELL,
            strength: 1.0,
            softness: 0.4,
        };
        let mut stroke = Stroke::begin(area, CELL, mode);
        // In a few goes, each drawn, as the tool does.
        for step in 0..4 {
            let part = |t: f32| cells(from.0, from.1).lerp(cells(to.0, to.1), t / 4.0);
            let area = &mut doc.levels[0].water.as_mut().unwrap().area;
            stroke.paint(area, part(step as f32), part(step as f32 + 1.0), &brush);
            gpu.time_rebuilds(&doc, 0, &assets, 1);
        }
        let drawn = gpu.render(&camera, px, &unlit);
        fresh.load_level(&doc, 0, &assets);
        let expected = fresh.render(&camera, px, &unlit);
        assert_eq!(worst_difference(&drawn, &expected), 0, "stroke {i}");
    }
    // Light plays on it as on the same water loaded afresh.
    let lit = ViewOptions {
        show_lighting: true,
        ..unlit
    };
    gpu.relight(&doc, 0, &assets);
    fresh.relight(&doc, 0, &assets);
    let (drawn, expected) = (
        gpu.render(&camera, px, &lit),
        fresh.render(&camera, px, &lit),
    );
    assert_eq!(worst_difference(&drawn, &expected), 0, "lit");

    // Undoing all of it is a change like any other.
    doc.levels[0].water = began;
    gpu.time_rebuilds(&doc, 0, &assets, 1);
    fresh.load_level(&doc, 0, &assets);
    let (drawn, expected) = (
        gpu.render(&camera, px, &unlit),
        fresh.render(&camera, px, &unlit),
    );
    assert_eq!(worst_difference(&drawn, &expected), 0, "undone");
}
