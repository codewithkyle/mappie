//! Water drawn on the GPU. Skipped where there's no GPU.

use glam::{UVec2, Vec2};
use image::RgbaImage;
use mappie_assets::AssetLibrary;
use mappie_doc::{Blocks, Color, Document, Light, Object, Tiles, Transform, Water};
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
    level.lights.push(Light {
        id: 9,
        position: cells(6.0, 0.5),
        rotation: 0.0,
        range: 12.0,
        intensity: 1.0,
        color: Color::WHITE,
        texture: "res://textures/lights/point.png".to_owned(),
        shadows: true,
        height: Default::default(),
    });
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
