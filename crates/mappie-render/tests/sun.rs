//! Sunlight, lit on the GPU: shadows as long as what casts them is tall,
//! none inside rooms but what comes in through doorways. Skipped where
//! there's no GPU.

use glam::{UVec2, Vec2};
use mappie_assets::AssetLibrary;
use mappie_doc::{
    Blocks, Color, Document, Height, PathElement, Pattern, Portal, Transform, Wall, WallAttachment,
};
use mappie_render::headless::Headless;
use mappie_render::{Camera, ViewOptions};

const CELL: f32 = 256.0;
/// Pixels per cell in the test images.
const PX: f32 = 16.0;

fn cells(x: f32, y: f32) -> Vec2 {
    Vec2::new(x, y) * CELL
}

/// A dark 24 x 10 map with a white floor, a room walled from (4, 3) to
/// (8, 7) (its walls a cell thick, as they have no texture) and a fence
/// across the map at x = 16, a quarter of a cell thick and half height. The
/// sun is in the west, 45° up, and nothing bounces.
fn map() -> Document {
    let mut doc = Document::new(24, 10);
    doc.lighting.bounce = 0.0;
    let level = &mut doc.levels[0];
    level.ambient_light = Color::BLACK;
    level.sun.enabled = true;
    level.sun.direction = 270.0;
    level.sun.angle = 45.0;
    level.sun.color = Color::WHITE;
    level.patterns.push(Pattern {
        glow: Default::default(),
        id: 1,
        transform: Transform::default(),
        shape_rotation: 0.0,
        points: vec![
            cells(-1.0, -1.0),
            cells(25.0, -1.0),
            cells(25.0, 11.0),
            cells(-1.0, 11.0),
        ],
        layer: 0,
        color: Color::WHITE,
        outline: false,
        texture: "mappie:white".into(),
    });
    level.walls.push(Wall {
        id: 2,
        points: vec![
            cells(4.0, 3.0),
            cells(8.0, 3.0),
            cells(8.0, 7.0),
            cells(4.0, 7.0),
        ],
        closed: true,
        texture: String::new(),
        color: Color::WHITE,
        kind: 0,
        joint: 0,
        normalize_uv: false,
        shadow: false,
        blocks: Blocks::LightAndVision,
        blocked_side: Default::default(),
    });
    level.paths.push(PathElement {
        shadow: None,
        glow: Default::default(),
        id: 3,
        transform: Transform::default(),
        points: vec![cells(16.0, -1.0), cells(16.0, 11.0)],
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
        height: Height::Cells(0.75),
    });
    doc
}

/// How bright the map is at each of `at`, as it's lit now.
fn brightness(gpu: &mut Headless, doc: &Document, at: &[Vec2]) -> Vec<f32> {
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
fn the_sun_casts_shadows_as_long_as_walls_are_tall_and_not_into_rooms() {
    let mut gpu = match Headless::new() {
        Ok(gpu) => gpu,
        Err(e) => {
            eprintln!("no GPU ({e}); skipping");
            return;
        }
    };
    let assets = AssetLibrary::new();
    // Open ground west of the room; inside it; then east of it, where the
    // room's shadow falls from its wall's outer face at 8.5. At 45° a
    // 2.5-cell wall's runs to 11; at 60°, 1.44 cells, to 9.94.
    let spots = [
        cells(2.0, 5.0),
        cells(6.0, 5.0),
        cells(9.5, 5.0),
        cells(10.6, 5.0),
        cells(11.6, 5.0),
        // Past the half-height fence (0.75 cells tall, far side 16.125):
        // its shadow runs to 16.875 at 45°.
        cells(16.5, 5.0),
        cells(17.2, 5.0),
    ];
    let mut lit = |doc: &Document| {
        gpu.load_level(doc, 0, &assets);
        brightness(&mut gpu, doc, &spots)
    };
    let noon = lit(&map());
    let mut doc = map();
    doc.levels[0].sun.angle = 60.0;
    let higher = lit(&doc);
    let mut doc = map();
    doc.lighting.wall_height = 4.0;
    let taller = lit(&doc);
    let mut doc = map();
    doc.levels[0].sun.enabled = false;
    let off = lit(&doc);
    eprintln!("45° {noon:?}, 60° {higher:?}, walls 4 tall {taller:?}, no sun {off:?}");

    let (bright, dark) = (150.0, 20.0);
    let [open, room, near, end, past, fence, past_fence] = noon[..] else {
        unreachable!()
    };
    assert!(open > bright, "open ground is sunlit: {noon:?}");
    assert!(room < dark, "the room is covered: {noon:?}");
    assert!(near < dark && end < dark, "its shadow: {noon:?}");
    assert!(past > bright, "and where it ends: {noon:?}");
    assert!(fence < dark && past_fence > bright, "the fence's: {noon:?}");
    // Higher, the room's shadow is shorter.
    assert!(higher[2] < dark && higher[3] > bright, "{higher:?}");
    // Taller walls, longer.
    assert!(taller[4] < dark, "{taller:?}");
    // Without the sun only the ambient light is left.
    assert!(off.iter().all(|&b| b < dark), "{off:?}");

    // For a tabletop picture the room is as bright as sunlit ground, with
    // no shadows in it, as the app's lights can't brighten the picture.
    let doc = map();
    gpu.load_level(&doc, 0, &assets);
    gpu.relight_with(&doc, 0, &assets, false);
    let picture = brightness(
        &mut gpu,
        &doc,
        &[cells(4.7, 5.0), cells(6.0, 5.0), cells(9.5, 5.0)],
    );
    eprintln!("picture {picture:?}");
    assert!(picture[0] > bright && picture[1] > bright, "{picture:?}");
    assert!(picture[2] < dark, "{picture:?}");
}

#[test]
fn sky_light_fills_open_ground_less_by_walls_and_not_in_rooms() {
    let mut gpu = match Headless::new() {
        Ok(gpu) => gpu,
        Err(e) => {
            eprintln!("no GPU ({e}); skipping");
            return;
        }
    };
    let assets = AssetLibrary::new();
    let mut doc = map();
    let level = &mut doc.levels[0];
    level.sun.enabled = false;
    level.sky.intensity = 1.0;
    level.sky.color = Color::WHITE;
    // Open ground, well away from the room and the low fence; inside the
    // room; then east of it, from right by its wall's outer face (8.5)
    // outwards.
    let spots = [
        cells(21.0, 5.0),
        cells(6.0, 5.0),
        cells(8.6, 5.0),
        cells(9.5, 5.0),
        cells(12.0, 5.0),
    ];
    gpu.load_level(&doc, 0, &assets);
    let sky = brightness(&mut gpu, &doc, &spots);
    eprintln!("sky {sky:?}");
    let [open, room, by_wall, near, further] = sky[..] else {
        unreachable!()
    };
    assert!(open > 230.0, "open ground sees nearly all the sky: {sky:?}");
    assert!(room < 20.0, "the room is roofed: {sky:?}");
    assert!(
        (60.0..200.0).contains(&by_wall),
        "the wall hides about half the sky: {sky:?}"
    );
    assert!(by_wall < near && near < further, "{sky:?}");

    // For a tabletop picture the room is as bright as open ground.
    gpu.relight_with(&doc, 0, &assets, false);
    let picture = brightness(&mut gpu, &doc, &[cells(6.0, 5.0)]);
    assert!(picture[0] > 235.0, "{picture:?}");
}

#[test]
fn the_sun_comes_into_rooms_through_doorways_as_far_as_the_roof_lets_it() {
    let mut gpu = match Headless::new() {
        Ok(gpu) => gpu,
        Err(e) => {
            eprintln!("no GPU ({e}); skipping");
            return;
        }
    };
    let assets = AssetLibrary::new();
    // An open door a cell wide in the room's west wall (its last side, from
    // (4, 7) to (4, 3)), facing the sun. The wall is a cell thick, so its
    // inner face is at 4.5 and the doorway's jambs end at 4.5 and 5.5.
    let mut doc = map();
    doc.levels[0].portals.push(Portal {
        id: 9,
        transform: Transform::default(),
        direction: None,
        texture: "door".into(),
        radius: 0.5 * CELL,
        closed: false,
        kind: None,
        wall: Some(WallAttachment {
            wall: 2,
            segment: 3,
            t: 0.5,
        }),
    });
    // Just inside the doorway, and further in: the sun, 45° up, meets the
    // roof (2.5 cells up) above the doorway at 2.5 cells in, at 6.5. Then
    // beside the doorway, behind a jamb, and beyond where the roof shades.
    let spots = [
        cells(5.0, 5.0),
        cells(6.0, 5.0),
        cells(5.0, 3.9),
        cells(7.3, 5.0),
    ];
    gpu.load_level(&doc, 0, &assets);
    let lit = brightness(&mut gpu, &doc, &spots);
    eprintln!("through the doorway {lit:?}");
    let [inside, further, jamb, roofed] = lit[..] else {
        unreachable!()
    };
    assert!(inside > 150.0 && further > 150.0, "{lit:?}");
    assert!(jamb < 20.0 && roofed < 20.0, "{lit:?}");

    // Shut, the door keeps it out.
    doc.levels[0].portals[0].closed = true;
    gpu.load_level(&doc, 0, &assets);
    let shut = brightness(&mut gpu, &doc, &spots);
    assert!(shut.iter().all(|&b| b < 20.0), "{shut:?}");

    // The sky's light comes in too, made much of as eyes do in a room:
    // about as bright just inside as in the doorway, less the further in
    // and less again out of the doorway's sight, in the corner beside it.
    // It's never brighter than the ground outside the door.
    doc.levels[0].portals[0].closed = false;
    let level = &mut doc.levels[0];
    level.sun.enabled = false;
    level.sky.intensity = 1.0;
    level.sky.color = Color::WHITE;
    let sky_spots = [
        cells(3.2, 5.0),
        cells(4.8, 5.0),
        cells(5.5, 5.0),
        cells(7.0, 5.0),
        cells(5.5, 3.7),
    ];
    gpu.load_level(&doc, 0, &assets);
    let sky = brightness(&mut gpu, &doc, &sky_spots);
    eprintln!("sky through the doorway {sky:?}");
    let [outside, door, near, far, corner] = sky[..] else {
        unreachable!()
    };
    assert!(door > 60.0 && (door - near).abs() < 10.0, "{sky:?}");
    assert!(far < near - 5.0 && corner < far - 5.0, "{sky:?}");
    assert!(sky[1..].iter().all(|&b| b < outside), "{sky:?}");
    doc.levels[0].portals[0].closed = true;
    gpu.load_level(&doc, 0, &assets);
    let shut = brightness(&mut gpu, &doc, &sky_spots);
    assert!(shut[1..].iter().all(|&b| b < 5.0), "{shut:?}");
}

#[test]
fn a_closed_door_thinner_than_its_wall_leaves_the_floor_beside_it_dark() {
    let Ok(mut gpu) = Headless::new() else {
        eprintln!("no GPU; skipping");
        return;
    };
    let pck = concat!(env!("CARGO_MANIFEST_DIR"), "/../../dd/Dungeondraft.pck");
    let mut assets = AssetLibrary::new();
    if assets.add_pack(pck).is_err() {
        eprintln!("no {pck}; skipping");
        return;
    }
    // A door a cell wide and at most a quarter of a cell thick, in the
    // middle of the room's west wall, which is a cell thick (3.5 to 4.5).
    let mut doc = map();
    doc.levels[0].portals.push(Portal {
        id: 9,
        transform: Transform {
            position: cells(4.0, 5.0),
            ..Transform::default()
        },
        direction: Some(Vec2::new(0.0, -1.0)),
        texture: "res://textures/portals/door_00.png".into(),
        radius: 0.5 * CELL,
        closed: true,
        kind: None,
        wall: Some(WallAttachment {
            wall: 2,
            segment: 3,
            t: 0.5,
        }),
    });
    // In front of the door, behind it, and in the room, where the floor's
    // white.
    let spots = [cells(3.65, 5.0), cells(4.3, 5.0), cells(5.5, 5.0)];
    gpu.load_level(&doc, 0, &assets);
    let lit = brightness(&mut gpu, &doc, &spots);
    eprintln!("by the closed door {lit:?}");
    assert!(lit[0] > 150.0, "the sun reaches the doorstep: {lit:?}");
    assert!(lit[1] < 20.0 && lit[2] < 20.0, "and stops there: {lit:?}");
}
