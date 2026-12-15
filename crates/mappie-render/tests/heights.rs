//! Paths and objects lower than full height, lit on the GPU: their shadows
//! end. Skipped where there's no GPU.

use glam::{UVec2, Vec2};
use mappie_assets::AssetLibrary;
use mappie_doc::{Blocks, Cave, Color, Document, Height, Light, PathElement, Pattern, Transform};
use mappie_render::headless::Headless;
use mappie_render::{Camera, ViewOptions};

const CELL: f32 = 256.0;
/// Pixels per cell in the test images.
const PX: f32 = 16.0;

fn cells(x: f32, y: f32) -> Vec2 {
    Vec2::new(x, y) * CELL
}

/// A dark 12 x 6 map with a white floor (a cave that blocks nothing) and a
/// light at (3, 3), hanging at the map's light height (1.5 cells) unless
/// `light_height` says otherwise.
fn map(light_height: Option<f32>) -> Document {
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
    // Bounced light would fill the shadows in and blur what's measured.
    doc.lighting.bounce = 0.0;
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
        height: light_height,
    });
    doc
}

/// A light-blocking fence a cell right of the light, from top to bottom,
/// a quarter of a cell wide.
fn fence(height: Height) -> PathElement {
    PathElement {
        shadow: None,
        glow: Default::default(),
        id: 2,
        transform: Transform::default(),
        points: vec![cells(4.0, -1.0), cells(4.0, 7.0)],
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
        blocked_side: Default::default(),
        height,
    }
}

/// How bright the map is at each of `at`, lit.
fn brightness(gpu: &mut Headless, doc: &Document, at: &[Vec2]) -> Vec<f32> {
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
            (f32::from(r) + f32::from(g) + f32::from(b)) / 3.0
        })
        .collect()
}

#[test]
fn lower_blockers_cast_shadows_that_end() {
    let mut gpu = match Headless::new() {
        Ok(gpu) => gpu,
        Err(e) => {
            eprintln!("no GPU ({e}); skipping");
            return;
        }
    };
    // Shadows are measured from the fence's far side, 1.125 cells from
    // the light: one `h` tall under a light `l` high runs on for
    // 1.125 h / (l - h) cells. Spots: just past it, 0.6 cells past, and 3
    // cells past.
    let spots = [cells(4.4, 3.0), cells(4.7, 3.0), cells(7.0, 3.0)];
    let lit_under = |gpu: &mut Headless, height: Option<Height>, light: Option<f32>, map_light| {
        let mut doc = map(light);
        doc.lighting.light_height = map_light;
        doc.levels[0].paths.extend(height.map(fence));
        brightness(gpu, &doc, &spots)
    };
    let lit = |gpu: &mut Headless, height, light| lit_under(gpu, height, light, 1.5);
    let open = lit(&mut gpu, None, None);
    assert!(
        open.iter().all(|&b| b > 40.0),
        "the light reaches: {open:?}"
    );

    let full = lit(&mut gpu, Some(Height::Full), None);
    let three_quarters = lit(&mut gpu, Some(Height::Cells(1.125)), None);
    let half = lit(&mut gpu, Some(Height::Cells(0.75)), None);
    let quarter = lit(&mut gpu, Some(Height::Cells(0.375)), None);
    let half_high_light = lit(&mut gpu, Some(Height::Cells(0.75)), Some(3.0));
    let half_low_light = lit(&mut gpu, Some(Height::Cells(0.75)), Some(0.5));
    // The map's lights all hanging higher.
    let half_high_map = lit_under(&mut gpu, Some(Height::Cells(0.75)), None, 3.0);
    eprintln!(
        "open {open:?}, full {full:?}, ¾ {three_quarters:?}, half {half:?}, \
         quarter {quarter:?}, half under a high light {half_high_light:?}, \
         under a low one {half_low_light:?}, with the map's lights high \
         {half_high_map:?}"
    );
    let dark = |b: &[f32]| b.iter().all(|&b| b < 5.0);
    let near = |b: f32, open: f32| b > open * 0.95;
    // Full blocks everything behind it, as it always has.
    assert!(dark(&full), "full: {full:?}");
    // ¾: 3.4 cells.
    assert!(dark(&three_quarters), "¾: {three_quarters:?}");
    // ½: 1.1 cells.
    assert!(dark(&half[..2]), "½: {half:?}");
    assert!(near(half[2], open[2]), "well past ½: {half:?} vs {open:?}");
    // ¼: 0.4 cells.
    assert!(quarter[0] < 5.0, "just past ¼: {quarter:?}");
    assert!(
        near(quarter[1], open[1]) && near(quarter[2], open[2]),
        "past ¼: {quarter:?} vs {open:?}"
    );
    // ½ under a light twice as high as the map's: 0.4 cells.
    assert!(half_high_light[0] < 5.0, "{half_high_light:?}");
    assert!(near(half_high_light[1], open[1]), "{half_high_light:?}");
    // The same with every light hung that high.
    assert!(half_high_map[0] < 5.0, "{half_high_map:?}");
    assert!(near(half_high_map[1], open[1]), "{half_high_map:?}");
    // A light lower than the fence: no end.
    assert!(dark(&half_low_light), "{half_low_light:?}");
}

/// `fence` of `height`, `id`, from `a` to `b`.
fn fence_from(id: u64, height: Height, a: Vec2, b: Vec2) -> PathElement {
    PathElement {
        shadow: None,
        id,
        points: vec![a, b],
        ..fence(height)
    }
}

#[test]
fn any_height_casts_a_shadow_as_long_as_it_is_tall() {
    let mut gpu = match Headless::new() {
        Ok(gpu) => gpu,
        Err(e) => {
            eprintln!("no GPU ({e}); skipping");
            return;
        }
    };
    let lit = |gpu: &mut Headless, doc: &Document, spots: &[Vec2]| brightness(gpu, doc, spots);

    // A fence a cell tall under the light at 1.5 cells: its shadow runs
    // 1.125 × 1 / 0.5 = 2.25 cells past its far side, to 6.375, then fades
    // over a cell or so. Before and after that, and the same with eight
    // other heights about the map (more than are told apart, so some are
    // rounded), away from the light's row.
    let spots = [cells(6.0, 3.0), cells(7.5, 3.0)];
    let mut doc = map(None);
    doc.levels[0].paths.push(fence(Height::Cells(1.0)));
    let one = lit(&mut gpu, &doc, &spots);
    for (i, h) in [0.2, 0.4, 0.5, 1.3, 1.4, 2.0, 3.0, 6.0]
        .into_iter()
        .enumerate()
    {
        let x = 7.0 + i as f32 * 0.5;
        let path = fence_from(
            10 + i as u64,
            Height::Cells(h),
            cells(x, 5.6),
            cells(x, 6.0),
        );
        doc.levels[0].paths.push(path);
    }
    let one_among_many = lit(&mut gpu, &doc, &spots);
    let open = lit(&mut gpu, &map(None), &spots);
    eprintln!("a cell tall {one:?}, among others {one_among_many:?}, open {open:?}");
    for b in [&one, &one_among_many] {
        assert!(b[0] < 5.0, "in its shadow: {b:?}");
        assert!(b[1] > open[1] * 0.95, "past its shadow: {b:?} vs {open:?}");
    }

    // In the sun from the west at 45°, with no light: a fence as tall as
    // the walls (2.5 cells) shades 2.5 cells past its far side, to 6.625;
    // one 5 cells tall, to 9.125.
    let sunny = |height| {
        let mut doc = map(None);
        let level = &mut doc.levels[0];
        level.lights.clear();
        // A cave counts as roofed; a plain floor is in the open.
        level.cave = None;
        level.patterns.push(Pattern {
            glow: Default::default(),
            id: 1,
            transform: Transform::default(),
            shape_rotation: 0.0,
            points: vec![
                cells(-1.0, -1.0),
                cells(13.0, -1.0),
                cells(13.0, 7.0),
                cells(-1.0, 7.0),
            ],
            layer: 0,
            color: Color::WHITE,
            outline: false,
            texture: "mappie:white".into(),
        });
        level.sun.enabled = true;
        level.sun.direction = 270.0;
        level.sun.angle = 45.0;
        level.sun.color = Color::WHITE;
        level.paths.push(fence(height));
        doc
    };
    let spots = [
        cells(6.3, 3.0),
        cells(7.0, 3.0),
        cells(8.8, 3.0),
        cells(9.5, 3.0),
    ];
    let full = lit(&mut gpu, &sunny(Height::Full), &spots);
    let tall = lit(&mut gpu, &sunny(Height::Cells(5.0)), &spots);
    eprintln!("in the sun: full {full:?}, 5 cells {tall:?}");
    assert!(full[0] < 5.0 && full[1] > 200.0, "full: {full:?}");
    assert!(tall[..3].iter().all(|&b| b < 5.0), "5 cells: {tall:?}");
    assert!(tall[3] > 200.0, "past 5 cells: {tall:?}");

    // A light hung at 4 cells, above the walls, sees over a full fence: its
    // shadow runs 1.125 × 2.5 / 1.5 = 1.875 cells, to 6. Over one 6 cells
    // tall, it doesn't.
    let spots = [cells(5.6, 3.0), cells(7.0, 3.0)];
    let high = |height| {
        let mut doc = map(Some(4.0));
        doc.levels[0].paths.push(fence(height));
        doc
    };
    let open = lit(&mut gpu, &map(Some(4.0)), &spots);
    let full = lit(&mut gpu, &high(Height::Full), &spots);
    let tower = lit(&mut gpu, &high(Height::Cells(6.0)), &spots);
    eprintln!("a light above the walls: open {open:?}, full {full:?}, 6 cells {tower:?}");
    assert!(full[0] < 5.0, "full: {full:?}");
    assert!(full[1] > open[1] * 0.95, "past full: {full:?} vs {open:?}");
    assert!(tower.iter().all(|&b| b < 5.0), "6 cells: {tower:?}");
}
