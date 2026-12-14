//! Glowing art, lit on the GPU: it shows in the dark and lights what's
//! near it, as far as what blocks light lets it. Skipped where there's no
//! GPU.

use glam::{UVec2, Vec2};
use mappie_assets::AssetLibrary;
use mappie_doc::{Blocks, Color, Document, Glow, Pattern, Transform, Wall};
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

/// A 16 x 6 map in the dark with a white floor and a 2-cell pool of orange
/// from (2, 2) to (4, 4), glowing as `glow` says.
fn map(glow: Option<Glow>) -> Document {
    let mut doc = Document::new(16, 6);
    let level = &mut doc.levels[0];
    level.ambient_light = Color::BLACK;
    let floor = square(
        1,
        Vec2::new(-1.0, -1.0),
        Vec2::new(17.0, 7.0),
        0,
        Color::WHITE,
    );
    level.patterns.push(floor);
    let mut pool = square(2, Vec2::new(2.0, 2.0), Vec2::new(4.0, 4.0), 100, ORANGE);
    pool.glow = glow;
    level.patterns.push(pool);
    doc
}

/// A light-blocking wall from top to bottom at x = `x`, with no texture.
fn wall(x: f32) -> Wall {
    Wall {
        id: 9,
        points: vec![cells(x, -1.0), cells(x, 7.0)],
        closed: false,
        texture: String::new(),
        color: Color::WHITE,
        kind: 0,
        joint: 0,
        normalize_uv: false,
        shadow: false,
        blocks: Blocks::LightAndVision,
        blocked_side: Default::default(),
    }
}

/// The map's colour at each of `at`, lit.
fn colors(gpu: &mut Headless, doc: &Document, at: &[Vec2]) -> Vec<[u8; 3]> {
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
    at.iter()
        .map(|&at| {
            let p = (at * PX / CELL).as_uvec2().min(px - UVec2::ONE);
            let [r, g, b, _] = img.get_pixel(p.x, p.y).0;
            [r, g, b]
        })
        .collect()
}

fn brightness(c: [u8; 3]) -> f32 {
    c.iter().map(|&v| f32::from(v)).sum::<f32>() / 3.0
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
fn glowing_art_shows_in_the_dark_and_lights_whats_near() {
    let Some(mut gpu) = gpu() else { return };
    let at = [
        cells(3.0, 3.0),  // the pool
        cells(4.5, 3.0),  // just beside it
        cells(6.5, 3.0),  // further
        cells(13.0, 3.0), // far away
    ];
    let dark = colors(&mut gpu, &map(None), &at);
    println!("without glow: {dark:?}");
    assert!(dark.iter().all(|&c| brightness(c) < 2.0), "{dark:?}");

    let lit = colors(&mut gpu, &map(Some(Glow::of(ORANGE))), &at);
    println!("glowing: {lit:?}");
    let [pool, beside, further, far] = [0, 1, 2, 3].map(|i| brightness(lit[i]));
    // The pool shows in its own colours, as in full light.
    let [r, g, b] = lit[0];
    assert!(r > 230 && (100..200).contains(&g) && b < 80, "{:?}", lit[0]);
    // Its light is orange, and fades with distance.
    let [r, g, b] = lit[1];
    assert!(r > g && g > b, "{:?}", lit[1]);
    assert!(
        pool > beside && beside > further && further > far,
        "{lit:?}"
    );
    assert!(beside > 20.0, "{lit:?}");
    assert!(far < 3.0, "{lit:?}");

    let brighter = colors(
        &mut gpu,
        &map(Some(Glow {
            strength: 3.0,
            ..Glow::of(ORANGE)
        })),
        &at,
    );
    println!("brighter: {brighter:?}");
    // Not 3 times: the brightest colours are eased towards white.
    assert!(brightness(brighter[1]) > beside * 1.5, "{brighter:?}");
}

#[test]
fn what_blocks_light_stops_a_glow() {
    let Some(mut gpu) = gpu() else { return };
    // Untextured, the wall is drawn a cell thick: from x = 6 to 7.
    let at = [cells(5.5, 3.0), cells(7.5, 3.0)];
    let mut open = map(Some(Glow::of(ORANGE)));
    let walled = {
        let mut doc = open.clone();
        doc.levels[0].walls.push(wall(6.5));
        doc
    };
    // The same wall, letting light through, so only blocking differs.
    open.levels[0].walls.push(Wall {
        blocks: Blocks::None,
        ..wall(6.5)
    });
    let open = colors(&mut gpu, &open, &at);
    let walled = colors(&mut gpu, &walled, &at);
    println!("open {open:?}, walled {walled:?}");
    assert!(brightness(walled[0]) > 5.0, "lit in front: {walled:?}");
    assert!(brightness(open[1]) > 3.0, "lit past it when open: {open:?}");
    assert!(brightness(walled[1]) < 1.0, "dark behind: {walled:?}");
}

#[test]
fn only_the_glows_colour_glows_and_covering_it_hides_it() {
    let Some(mut gpu) = gpu() else { return };
    let mut doc = map(Some(Glow::of(ORANGE)));
    let level = &mut doc.levels[0];
    // Gray stone set to glow orange doesn't.
    let mut stone = square(
        3,
        Vec2::new(10.0, 2.0),
        Vec2::new(12.0, 4.0),
        100,
        Color::rgba(128, 128, 128, 255),
    );
    stone.glow = Some(Glow::of(ORANGE));
    level.patterns.push(stone);
    // A dark rug over half the pool, on a higher layer, hides it there.
    level.patterns.push(square(
        4,
        Vec2::new(2.0, 3.0),
        Vec2::new(4.0, 4.0),
        200,
        Color::rgba(10, 10, 10, 255),
    ));
    let at = [cells(11.0, 3.0), cells(3.0, 2.5), cells(3.0, 3.5)];
    let c = colors(&mut gpu, &doc, &at);
    println!("stone, pool, rug: {c:?}");
    assert!(brightness(c[0]) < 3.0, "stone: {c:?}");
    assert!(brightness(c[1]) > 100.0, "pool: {c:?}");
    assert!(brightness(c[2]) < 15.0, "rug: {c:?}");
}
