//! Soft shadows near the occluder a light stands by. Skipped where there's
//! no GPU.

use glam::{UVec2, Vec2};
use mappie_assets::AssetLibrary;
use mappie_doc::{BlockedSide, Blocks, Cave, Color, Document, Light, Wall};
use mappie_render::headless::Headless;
use mappie_render::{Camera, ViewOptions};

const CELL: f32 = 256.0;
/// Pixels per cell in the test image: the light's grid is 32 texels a cell,
/// so a few pixels each.
const PX: f32 = 128.0;

fn cells(x: f32, y: f32) -> Vec2 {
    Vec2::new(x, y) * CELL
}

/// A dark map with a white floor, a wall down x = 6 and a light at `x`,
/// halfway down.
fn map(x: f32) -> Document {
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
        position: cells(x, 3.0),
        rotation: 0.0,
        range: 6.0,
        intensity: 1.0,
        color: Color::WHITE,
        texture: "res://textures/lights/point.png".to_owned(),
        shadows: true,
        height: Default::default(),
    });
    level.walls.push(Wall {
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
        blocked_side: BlockedSide::Both,
    });
    doc
}

/// Brightness along a slanted line across the floor on the light's side,
/// from near the light out to most of its range.
fn floor_line(gpu: &mut Headless, doc: &Document, light: Vec2) -> Vec<f32> {
    gpu.load_level(doc, 0, &AssetLibrary::new());
    let center = cells(4.0, 3.0);
    let px = UVec2::new(1024, 768);
    let camera = Camera {
        center,
        zoom: PX / CELL,
    };
    let options = ViewOptions {
        show_grid: false,
        show_lighting: true,
        ..ViewOptions::default()
    };
    let img = gpu.render(&camera, px, &options);
    let to_px = |w: Vec2| ((w - center) * PX / CELL + px.as_vec2() * 0.5).as_uvec2();
    (0..200)
        .map(|i| {
            let t = 0.3 + 2.0 * i as f32 / 200.0;
            let w = light + Vec2::new(-0.8, -0.6) * t * CELL;
            let p = to_px(w);
            let [r, g, b, _] = img.get_pixel(p.x, p.y).0;
            (f32::from(r) + f32::from(g) + f32::from(b)) / 3.0
        })
        .collect()
}

#[test]
fn a_light_by_a_wall_lights_the_floor_smoothly() {
    let mut gpu = match Headless::new() {
        Ok(gpu) => gpu,
        Err(e) => {
            eprintln!("no GPU ({e}); skipping");
            return;
        }
    };
    // Well clear of the wall, then just short of its face (which starts
    // half a cell out, where the untextured wall's width puts it).
    let clear = cells(4.5, 3.0);
    let by = cells(5.46, 3.0);
    let open = floor_line(&mut gpu, &map(4.5), clear);
    let near = floor_line(&mut gpu, &map(5.46), by);
    let jump = |line: &[f32]| {
        line.windows(2)
            .map(|w| (w[0] - w[1]).abs())
            .fold(0.0, f32::max)
    };
    eprintln!(
        "largest step: clear {}, by the wall {}",
        jump(&open),
        jump(&near)
    );
    assert!(
        jump(&near) <= jump(&open) + 3.0,
        "no bands or grain: {} vs {}",
        jump(&near),
        jump(&open)
    );
    // The wall it's by doesn't dim it: each point is as far from its
    // light, so about as bright.
    for (i, (a, b)) in open.iter().zip(&near).enumerate() {
        assert!(
            (a - b).abs() < 12.0,
            "point {i}: {b} by the wall, {a} clear"
        );
    }
}
