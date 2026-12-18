//! Objects that wiggle, drawn on the GPU. Skipped where there's no GPU.

use glam::Vec2;
use image::RgbaImage;
use mappie_assets::AssetLibrary;
use mappie_doc::{Blocks, Color, Document, Object, Tiles, Transform};
use mappie_render::headless::Headless;
use mappie_render::mesh::WIGGLE_REACH;
use mappie_render::{Camera, ViewOptions};

const CELL: f32 = 256.0;
/// Pixels per cell in the test images.
const PX: f32 = 64.0;

fn gpu() -> Option<Headless> {
    match Headless::new() {
        Ok(gpu) => Some(gpu),
        Err(e) => {
            eprintln!("no GPU ({e}); skipping");
            None
        }
    }
}

/// A 6 x 6 map of plain floor with a 2 x 2 object in the middle, wiggling
/// as much as `wiggle`. Its art is missing, so it draws as the checker,
/// which is solid right to its edges.
fn map(wiggle: f32) -> Document {
    let mut doc = Document::new(6, 6);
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
        color: Color::rgba(196, 172, 122, 255),
        origin: Vec2::ZERO,
        rotation: 0.0,
        wall: None,
    });
    level.objects.push(Object {
        in_water: false,
        wiggle,
        glow: Default::default(),
        id: 2,
        transform: Transform {
            position: Vec2::splat(3.0 * CELL),
            scale: Vec2::splat(2.0),
            ..Transform::default()
        },
        mirror: false,
        texture: "res://textures/objects/nowhere.png".to_owned(),
        layer: 100,
        shadow: false,
        blocks: Blocks::None,
        custom_color: None,
        height: Default::default(),
    });
    doc
}

fn render(gpu: &mut Headless, doc: &Document, time: f32) -> RgbaImage {
    gpu.load_level(doc, 0, &AssetLibrary::new());
    let size = doc.grid.world_size();
    let camera = Camera {
        center: size * 0.5,
        zoom: PX / CELL,
    };
    let options = ViewOptions {
        show_grid: false,
        show_lighting: false,
        time,
        ..ViewOptions::default()
    };
    gpu.render(&camera, (size * PX / CELL).as_uvec2(), &options)
}

/// How far the two pictures' pixels differ, on average, in the box of
/// cells from `min` to `max`, and whether any differ outside it.
fn differences(a: &RgbaImage, b: &RgbaImage, min: f32, max: f32) -> (f32, bool) {
    let (lo, hi) = (min * PX, max * PX);
    let (mut sum, mut n, mut outside) = (0.0, 0.0, false);
    for (x, y, p) in a.enumerate_pixels() {
        let q = b.get_pixel(x, y);
        let d: f32 = (0..3).map(|i| f32::from(p[i].abs_diff(q[i]))).sum();
        let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
        if fx > lo && fx < hi && fy > lo && fy < hi {
            sum += d;
            n += 1.0;
        } else if d > 0.0 {
            outside = true;
        }
    }
    (sum / n, outside)
}

#[test]
fn wiggling_art_sways_only_while_time_runs_and_only_so_far() {
    let Some(mut gpu) = gpu() else { return };
    let still = render(&mut gpu, &map(0.0), 0.0);
    // Something that doesn't wiggle holds still.
    assert_eq!(still, render(&mut gpu, &map(0.0), 3.0));

    // One that does is as it is with time held still...
    let wiggly = map(1.0);
    let (held, outside) = differences(&still, &render(&mut gpu, &wiggly, 0.0), 2.0, 4.0);
    assert!(held < 0.5 && !outside, "{held}");

    // ...and sways when it runs, a little past its edges but no further.
    let reach = WIGGLE_REACH + 1.5 / PX;
    let (a, b) = (
        render(&mut gpu, &wiggly, 3.0),
        render(&mut gpu, &wiggly, 4.0),
    );
    for frame in [&a, &b] {
        let (swayed, outside) = differences(&still, frame, 2.0 - reach, 4.0 + reach);
        assert!(swayed > 10.0 && !outside, "{swayed}");
    }
    let (between, _) = differences(&a, &b, 2.0 - reach, 4.0 + reach);
    assert!(between > 10.0, "{between}");
}
