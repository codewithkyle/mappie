//! Caves drawn and lit on the GPU. Skipped where there's no GPU.

use glam::{UVec2, Vec2};
use mappie_assets::AssetLibrary;
use mappie_doc::{Blocks, Cave, Color, Document, Light};
use mappie_render::headless::Headless;
use mappie_render::{Camera, ViewOptions};

const CELL: f32 = 256.0;
/// Pixels per cell in the test images.
const PX: f32 = 16.0;

fn cells(x: f32, y: f32) -> Vec2 {
    Vec2::new(x, y) * CELL
}

/// A dark 12 x 6 map with a walled cave over cells 1..5 each way and a
/// light outside it to the right.
fn map() -> Document {
    let mut doc = Document::new(12, 6);
    let level = &mut doc.levels[0];
    level.ambient_light = Color::BLACK;
    let mut cave = Cave {
        ground_color: Color::WHITE,
        shading: 0.0,
        ..Cave::new(&doc.grid)
    };
    let square = vec![
        cells(1.0, 1.0),
        cells(5.0, 1.0),
        cells(5.0, 5.0),
        cells(1.0, 5.0),
    ];
    cave.area.fill(&[square], true, CELL);
    level.cave = Some(cave);
    level.lights.push(Light {
        id: 1,
        position: cells(8.0, 3.0),
        rotation: 0.0,
        range: 10.0,
        intensity: 1.0,
        color: Color::WHITE,
        texture: "res://textures/lights/point.png".to_owned(),
        shadows: true,
        height: Default::default(),
    });
    doc
}

/// How bright the map is at `at`, lit.
fn brightness(gpu: &mut Headless, doc: &Document, at: Vec2) -> f32 {
    gpu.load_level(doc, 0, &AssetLibrary::new());
    let size = doc.grid.world_size();
    let camera = Camera {
        center: size * 0.5,
        zoom: PX / CELL,
    };
    let px = (size * PX / CELL).as_uvec2();
    let options = ViewOptions {
        show_grid: false,
        show_lighting: true,
        ..ViewOptions::default()
    };
    let img = gpu.render(&camera, px, &options);
    let p = (at * PX / CELL).as_uvec2().min(px - UVec2::ONE);
    let [r, g, b, _] = img.get_pixel(p.x, p.y).0;
    (f32::from(r) + f32::from(g) + f32::from(b)) / 3.0
}

#[test]
fn cave_walls_block_light_except_at_entrances() {
    let mut gpu = match Headless::new() {
        Ok(gpu) => gpu,
        Err(e) => {
            eprintln!("no GPU ({e}); skipping");
            return;
        }
    };
    let inside = cells(3.0, 3.0);
    let mut open = map();
    open.levels[0].cave.as_mut().unwrap().blocks = Blocks::None;
    let unblocked = brightness(&mut gpu, &open, inside);
    let walled = brightness(&mut gpu, &map(), inside);
    assert!(unblocked > 60.0, "the light reaches the cave: {unblocked}");
    assert!(
        walled < unblocked * 0.4,
        "walls block it: {walled} vs {unblocked}"
    );

    // An entrance in the wall facing the light lets it in again.
    let mut entrance = map();
    let cave = entrance.levels[0].cave.as_mut().unwrap();
    let gap = vec![
        cells(4.5, 2.0),
        cells(5.5, 2.0),
        cells(5.5, 4.0),
        cells(4.5, 4.0),
    ];
    cave.entrances.fill(&[gap], true, CELL);
    let through = brightness(&mut gpu, &entrance, inside);
    eprintln!("unblocked {unblocked}, walled {walled}, through an entrance {through}");
    assert!(
        through > walled * 2.0,
        "light gets in: {through} vs {walled}"
    );
}
