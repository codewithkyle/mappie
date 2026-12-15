//! Walls and paths that stop light one way, lit on the GPU. Skipped where
//! there's no GPU.

use glam::{UVec2, Vec2};
use mappie_assets::AssetLibrary;
use mappie_doc::{BlockedSide, Blocks, Cave, Color, Document, Light, PathElement, Transform, Wall};
use mappie_render::headless::Headless;
use mappie_render::{Camera, ViewOptions};

const CELL: f32 = 256.0;
/// Pixels per cell in the test images.
const PX: f32 = 16.0;

fn cells(x: f32, y: f32) -> Vec2 {
    Vec2::new(x, y) * CELL
}

/// A dark 12 x 6 map with a white floor (a cave that blocks nothing) and a
/// light at the left, (3, 3).
fn map() -> Document {
    let mut doc = Document::new(12, 6);
    let mut floor = Cave {
        ground_color: Color::WHITE,
        shading: 0.0,
        blocks: Blocks::None,
        ..Cave::new(&doc.grid)
    };
    let all = vec![
        cells(-1.0, -1.0),
        cells(13.0, -1.0),
        cells(13.0, 7.0),
        cells(-1.0, 7.0),
    ];
    floor.area.fill(&[all], true, CELL);
    let level = &mut doc.levels[0];
    level.cave = Some(floor);
    level.ambient_light = Color::BLACK;
    level.lights.push(Light {
        id: 1,
        position: cells(3.0, 3.0),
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

/// A wall straight down the middle of the map, from top to bottom: its
/// right is the light's side.
fn wall(side: BlockedSide) -> Wall {
    Wall {
        id: 2,
        points: vec![cells(6.0, -1.0), cells(6.0, 7.0)],
        closed: false,
        texture: String::new(),
        color: Color::WHITE,
        kind: 0,
        joint: 1,
        normalize_uv: true,
        shadow: false,
        blocks: Blocks::LightAndVision,
        blocked_side: side,
    }
}

/// The same as a path.
fn path(side: BlockedSide) -> PathElement {
    PathElement {
        shadow: None,
        glow: Default::default(),
        id: 3,
        transform: Transform::default(),
        points: vec![cells(6.0, -1.0), cells(6.0, 7.0)],
        closed: false,
        smoothness: 0.0,
        texture: String::new(),
        width: 64.0,
        layer: 0,
        fade_in: false,
        fade_out: false,
        grow: false,
        shrink: false,
        blocks: Blocks::LightAndVision,
        blocked_side: side,
        height: Default::default(),
    }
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
fn one_way_walls_and_paths_stop_light_from_one_side() {
    let mut gpu = match Headless::new() {
        Ok(gpu) => gpu,
        Err(e) => {
            eprintln!("no GPU ({e}); skipping");
            return;
        }
    };
    let far = cells(9.0, 3.0);
    let open = brightness(&mut gpu, &map(), far);
    assert!(open > 60.0, "the light reaches across: {open}");

    let lit =
        |gpu: &mut Headless, wall_side: Option<BlockedSide>, path_side: Option<BlockedSide>| {
            let mut doc = map();
            let level = &mut doc.levels[0];
            level.walls.extend(wall_side.map(wall));
            level.paths.extend(path_side.map(path));
            brightness(gpu, &doc, far)
        };
    for (name, wall_side, path_side) in [
        ("wall", Some(BlockedSide::Both), None),
        ("path", None, Some(BlockedSide::Both)),
    ] {
        let both = lit(&mut gpu, wall_side, path_side);
        let stops = lit(
            &mut gpu,
            wall_side.map(|_| BlockedSide::Right),
            path_side.map(|_| BlockedSide::Right),
        );
        let lets_through = lit(
            &mut gpu,
            wall_side.map(|_| BlockedSide::Left),
            path_side.map(|_| BlockedSide::Left),
        );
        eprintln!("{name}: open {open}, both {both}, stops {stops}, lets through {lets_through}");
        assert!(both < open * 0.4, "a {name} blocking both ways: {both}");
        assert!(
            stops < open * 0.4,
            "a {name} stopping the light's side: {stops}"
        );
        assert!(
            lets_through > open * 0.8,
            "a {name} stopping the other side: {lets_through} vs {open}"
        );
    }
}
