//! Roofs, openings and levels over one another, lit on the GPU. Skipped
//! where there's no GPU.

use glam::{UVec2, Vec2};
use mappie_assets::AssetLibrary;
use mappie_doc::{
    BlockedSide, Blocks, Color, Document, Height, Pattern, Roof, RoofKind, Terrain, Transform,
    Wall, levels,
};
use mappie_render::headless::Headless;
use mappie_render::{Camera, ViewOptions};

const CELL: f32 = 256.0;
/// Pixels per cell in the test images.
const PX: f32 = 16.0;

fn cells(x: f32, y: f32) -> Vec2 {
    Vec2::new(x, y) * CELL
}

fn rect(x0: f32, y0: f32, x1: f32, y1: f32) -> Vec<Vec2> {
    vec![cells(x0, y0), cells(x1, y0), cells(x1, y1), cells(x0, y1)]
}

fn floor(points: Vec<Vec2>) -> Pattern {
    Pattern {
        glow: None,
        id: 1,
        transform: Transform::default(),
        shape_rotation: 0.0,
        points,
        layer: 0,
        color: Color::WHITE,
        outline: false,
        texture: "mappie:white".into(),
    }
}

/// Walls a cell thick, as they have no texture.
fn room(points: Vec<Vec2>) -> Wall {
    Wall {
        id: 2,
        points,
        closed: true,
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

fn roof(points: Vec<Vec2>, kind: RoofKind, height: Height) -> Roof {
    Roof {
        id: 3,
        outline: points,
        holes: Vec::new(),
        kind,
        height,
    }
}

/// An empty 24 x 10 map with a white floor, the sun in the west 45° up, and
/// nothing bouncing.
fn yard() -> Document {
    let mut doc = Document::new(24, 10);
    doc.lighting.bounce = 0.0;
    let level = &mut doc.levels[0];
    level.ambient_light = Color::BLACK;
    level.sun.enabled = true;
    level.sun.direction = 270.0;
    level.sun.angle = 45.0;
    level.sun.color = Color::WHITE;
    level.patterns.push(floor(rect(-1.0, -1.0, 25.0, 11.0)));
    doc
}

/// [`yard`] with a room from (4, 3) to (8, 7), and a level over it, whose
/// index is 0, at the height of its walls. The yard's is then 1.
fn house() -> Document {
    let mut doc = yard();
    doc.levels[0].walls.push(room(rect(4.0, 3.0, 8.0, 7.0)));
    levels::add(&mut doc, 0, levels::Side::Above);
    assert_eq!(doc.levels[0].elevation, 2.5);
    doc
}

struct Gpu(Headless, AssetLibrary);

impl Gpu {
    fn new() -> Option<Self> {
        match Headless::new() {
            Ok(gpu) => Some(Self(gpu, AssetLibrary::new())),
            Err(e) => {
                eprintln!("no GPU ({e}); skipping");
                None
            }
        }
    }

    /// How bright level `level` is at each of `at`, in cells.
    fn lit<const N: usize>(
        &mut self,
        doc: &Document,
        level: usize,
        at: [(f32, f32); N],
    ) -> [f32; N] {
        self.0.load_level(doc, level, &self.1);
        self.shown(doc, at, false)
    }

    fn shown<const N: usize>(
        &mut self,
        doc: &Document,
        at: [(f32, f32); N],
        show_below: bool,
    ) -> [f32; N] {
        let size = doc.grid.world_size();
        let camera = Camera {
            center: size * 0.5,
            zoom: PX / CELL,
        };
        let px = (size * PX / CELL).as_uvec2();
        let options = ViewOptions {
            show_grid: false,
            show_below,
            ..ViewOptions::default()
        };
        let img = self.0.render(&camera, px, &options);
        at.map(|(x, y)| {
            let p = (Vec2::new(x, y) * PX).as_uvec2().min(px - UVec2::ONE);
            let [r, g, b, _] = img.get_pixel(p.x, p.y).0;
            (f32::from(r) + f32::from(g) + f32::from(b)) / 3.0
        })
    }
}

const BRIGHT: f32 = 150.0;
const DARK: f32 = 25.0;

#[test]
fn a_porch_shades_the_ground_and_the_sun_reaches_in_under_it() {
    let Some(mut gpu) = Gpu::new() else { return };
    let porch = |height| {
        let mut doc = yard();
        let r = roof(rect(4.0, 3.0, 8.0, 7.0), RoofKind::Roof, height);
        doc.levels[0].roofs.push(r);
        doc
    };
    // At 45° a roof's shadow lies as far east as it is high. So 2.5 up,
    // it's from 6.5 to 10.5; 1 up, from 5 to 9.
    let at = [2.0, 4.5, 6.0, 7.0, 10.0, 11.0].map(|x| (x, 5.0));
    let full = gpu.lit(&porch(Height::Full), 0, at);
    let low = gpu.lit(&porch(Height::Cells(1.0)), 0, at);
    eprintln!("porch {full:?}, low {low:?}");
    let [open, west, in_reach, under, beyond, past] = full;
    assert!(open > BRIGHT && past > BRIGHT, "{full:?}");
    assert!(west > BRIGHT && in_reach > BRIGHT, "{full:?}");
    assert!(under < DARK && beyond < DARK, "{full:?}");
    assert!(low[1] > BRIGHT && low[2] < DARK && low[3] < DARK, "{low:?}");
    assert!(low[4] > BRIGHT, "{low:?}");

    // The sky gets in under it from the edges, less the lower it is.
    let mut sky = |height| {
        let mut doc = porch(height);
        doc.levels[0].sun.enabled = false;
        doc.levels[0].sky.intensity = 1.0;
        doc.levels[0].sky.color = Color::WHITE;
        gpu.lit(&doc, 0, [(6.0, 5.0), (20.0, 5.0)])
    };
    let (high, low) = (sky(Height::Full), sky(Height::Cells(0.3)));
    eprintln!("sky under a porch {high:?}, under a low one {low:?}");
    assert!(high[1] > 220.0 && high[0] < high[1], "{high:?}");
    assert!(low[0] < high[0] - 10.0, "{low:?} {high:?}");
}

#[test]
fn a_skylight_lets_a_patch_of_sun_into_a_room() {
    let Some(mut gpu) = Gpu::new() else { return };
    let mut doc = yard();
    let level = &mut doc.levels[0];
    level.sun.angle = 60.0;
    level.walls.push(room(rect(4.0, 3.0, 9.0, 7.0)));
    let at = [(5.0, 5.0), (7.0, 5.0), (7.0, 3.8), (12.0, 5.0)];
    let shut = gpu.lit(&doc, 0, at);
    assert!(shut[1] < DARK && shut[3] > BRIGHT, "{shut:?}");
    let hole = rect(5.0, 4.2, 7.0, 6.0);
    let opening = roof(hole, RoofKind::Opening, Height::Full);
    doc.levels[0].roofs.push(opening);
    // The sun comes in 2.5 / tan 60° = 1.44 cells east of the opening.
    let open = gpu.lit(&doc, 0, at);
    eprintln!("shut {shut:?}, open {open:?}");
    assert!(open[1] > BRIGHT, "the patch: {open:?}");
    assert!(open[0] < DARK && open[2] < DARK, "around it: {open:?}");

    // With a floor over it the opening leads nowhere.
    levels::add(&mut doc, 0, levels::Side::Above);
    let upstairs = floor(rect(4.0, 3.0, 9.0, 7.0));
    doc.levels[0].patterns.push(upstairs);
    let covered = gpu.lit(&doc, 1, at);
    assert!(covered[1] < DARK, "{covered:?}");
}

#[test]
fn a_second_floor_doubles_the_houses_shadow_unless_its_as_high_as_the_first() {
    let Some(mut gpu) = Gpu::new() else { return };
    let mut doc = house();
    doc.levels[0].walls.push(room(rect(4.0, 3.0, 8.0, 7.0)));
    // From the walls' outer face at 8.5, the ground floor's shadow runs to
    // 11 and both floors' to 13.5. Then the top of a ground floor wall.
    let at = [
        (10.0, 5.0),
        (12.0, 5.0),
        (13.0, 5.0),
        (14.2, 5.0),
        (4.2, 5.0),
    ];
    let two = gpu.lit(&doc, 1, at);
    let alone = {
        let mut doc = doc.clone();
        levels::remove(&mut doc, 0);
        gpu.lit(&doc, 0, at)
    };
    levels::set_elevation(&mut doc, 0, 0.0);
    let alternates = gpu.lit(&doc, 1, at);
    eprintln!("two floors {two:?}, one {alone:?}, alternates {alternates:?}");
    assert!(two[0] < DARK && two[1] < DARK && two[2] < DARK, "{two:?}");
    assert!(two[3] > BRIGHT, "{two:?}");
    assert!(alone[0] < DARK && alone[1] > BRIGHT, "{alone:?}");
    // Walls with no texture are drawn dark, so even lit they're no brighter.
    assert!(
        two[4] < 5.0 && alone[4] > 20.0,
        "tops of walls: {two:?} {alone:?}"
    );
    assert_eq!(alternates, alone, "a level as high changes nothing");
    // Seen from upstairs, nothing's over it.
    levels::set_elevation(&mut doc, 0, 2.5);
    doc.levels[0]
        .patterns
        .push(floor(rect(-1.0, -1.0, 25.0, 11.0)));
    let up = gpu.lit(&doc, 0, at);
    assert!(up[0] < DARK && up[1] > BRIGHT, "{up:?}");

    // Low sun, long shadow: 5 cells up at 20° is 13.7 cells.
    let mut low = house();
    low.levels[0].walls.push(room(rect(4.0, 3.0, 8.0, 7.0)));
    low.levels[1].sun.angle = 20.0;
    let long = gpu.lit(&low, 1, [(20.0, 5.0), (23.0, 5.0)]);
    assert!(long[0] < DARK && long[1] > BRIGHT, "{long:?}");
}

#[test]
fn a_floor_that_sticks_out_shades_the_ground_and_sky_light_dims_by_tall_houses() {
    let Some(mut gpu) = Gpu::new() else { return };
    let mut doc = house();
    let balcony = floor(rect(8.0, 3.0, 12.0, 7.0));
    doc.levels[0].patterns.push(balcony);
    let at = [(13.0, 5.0), (15.5, 5.0), (13.0, 1.0)];
    let balcony = gpu.lit(&doc, 1, at);
    eprintln!("balcony {balcony:?}");
    assert!(balcony[0] < DARK, "{balcony:?}");
    assert!(balcony[1] > BRIGHT && balcony[2] > BRIGHT, "{balcony:?}");

    let mut sky = |two: bool| {
        let mut doc = house();
        let l = &mut doc.levels[1];
        l.sun.enabled = false;
        l.sky.intensity = 1.0;
        l.sky.color = Color::WHITE;
        if two {
            doc.levels[0].walls.push(room(rect(4.0, 3.0, 8.0, 7.0)));
        }
        gpu.lit(&doc, 1, [(10.5, 5.0), (6.0, 5.0)])
    };
    let (one, two) = (sky(false), sky(true));
    eprintln!("sky by one floor {one:?}, by two {two:?}");
    assert!(two[0] < one[0] - 3.0, "{two:?} {one:?}");
    assert!(two[1] < DARK && one[1] < DARK, "indoors");
}

#[test]
fn a_cellar_under_ground_gets_no_sun_or_sky() {
    let Some(mut gpu) = Gpu::new() else { return };
    let mut doc = yard();
    doc.levels[0].sky.intensity = 1.0;
    let mut terrain = Terrain::new(&doc.grid, Vec::new());
    terrain.enabled = true;
    levels::add(&mut doc, 0, levels::Side::Below);
    let cellar = floor(rect(-1.0, -1.0, 25.0, 11.0));
    doc.levels[1].patterns.push(cellar);
    let at = [(0.2, 5.0), (12.0, 5.0), (23.5, 9.5)];
    // Under a level of nothing but a floor all over, with light getting in
    // from past the map's edges.
    let edge = gpu.lit(&doc, 1, at);
    assert!(edge[1] < DARK, "{edge:?}");
    doc.levels[0].terrain = Some(terrain);
    let buried = gpu.lit(&doc, 1, at);
    eprintln!("under a floor {edge:?}, under ground {buried:?}");
    assert!(buried.iter().all(|&b| b < 2.0), "{buried:?}");
}

#[test]
fn the_level_below_shows_faintly_where_this_one_is_empty() {
    let Some(mut gpu) = Gpu::new() else { return };
    let mut doc = house();
    // Dark outside, so the level's own light can't be what shows.
    doc.levels[0].sun.enabled = false;
    doc.levels[0].ambient_light = Color::rgba(60, 60, 60, 255);
    doc.levels[0].patterns.push(floor(rect(4.0, 3.0, 8.0, 7.0)));
    let at = [(6.0, 5.0), (15.0, 5.0)];
    let plain = gpu.lit(&doc, 0, at);
    gpu.0.load_below(&doc, 0, &gpu.1);
    let hidden = gpu.shown(&doc, at, false);
    let shown = gpu.shown(&doc, at, true);
    eprintln!("plain {plain:?}, shown {shown:?}");
    assert_eq!(plain, hidden, "only when it's asked for");
    assert_eq!(shown[0], plain[0], "the level itself is lit as it was");
    assert!((90.0..140.0).contains(&shown[1]), "dimmed: {shown:?}");
    assert!(plain[1] < 40.0, "{plain:?}");
    // There's nothing below the lowest.
    gpu.0.load_level(&doc, 1, &gpu.1);
    gpu.0.load_below(&doc, 1, &gpu.1);
    let lowest = gpu.shown(&doc, at, false);
    assert_eq!(gpu.shown(&doc, at, true), lowest);
}

#[test]
fn the_level_below_keeps_up_with_the_maps_shadow_settings() {
    let Some(mut gpu) = Gpu::new() else { return };
    // Only real art throws a shadow.
    let pck = concat!(env!("CARGO_MANIFEST_DIR"), "/../../dd/Dungeondraft.pck");
    if gpu.1.add_pack(pck).is_err() {
        eprintln!("no {pck}; skipping");
        return;
    }
    let mut doc = house();
    // Something on the ground that throws a shadow, seen from upstairs.
    doc.levels[1].objects.push(mappie_doc::Object {
        id: 9,
        transform: Transform {
            position: cells(15.0, 5.0),
            scale: Vec2::splat(2.0),
            ..Transform::default()
        },
        mirror: false,
        texture: "res://textures/portals/door_00.png".into(),
        layer: 100,
        shadow: true,
        blocks: Blocks::None,
        custom_color: None,
        height: Default::default(),
        glow: None,
        in_water: false,
        wiggle: 0.0,
    });
    doc.object_shadows.enabled = true;
    doc.object_shadows.color = Color::rgba(0, 0, 0, 255);
    doc.object_shadows.offset = Vec2::splat(CELL * 0.5);
    let size = doc.grid.world_size();
    let camera = Camera {
        center: size * 0.5,
        zoom: PX / CELL,
    };
    let px = (size * PX / CELL).as_uvec2();
    let options = ViewOptions {
        show_grid: false,
        show_below: true,
        ..ViewOptions::default()
    };
    let differ = |a: &image::RgbaImage, b: &image::RgbaImage| {
        a.pixels().zip(b.pixels()).filter(|(p, q)| p != q).count()
    };
    gpu.0.load_level(&doc, 0, &gpu.1);
    gpu.0.load_below(&doc, 0, &gpu.1);
    let with = gpu.0.render(&camera, px, &options);

    // The shadows are turned off, and the map is redrawn as after any edit.
    doc.object_shadows.enabled = false;
    gpu.0.time_rebuilds(&doc, 0, &gpu.1, 1);
    let without = gpu.0.render(&camera, px, &options);
    assert!(differ(&with, &without) > 20, "the shadow was there to lose");

    // It's what loading the map afresh shows.
    let mut fresh = Headless::new().unwrap();
    fresh.load_level(&doc, 0, &gpu.1);
    fresh.load_below(&doc, 0, &gpu.1);
    let expected = fresh.render(&camera, px, &options);
    assert_eq!(
        differ(&without, &expected),
        0,
        "the level below was left stale"
    );

    // So are they as the sun moves, when the levels share one.
    doc.object_shadows.enabled = true;
    let mut shots = Vec::new();
    for direction in [0.0, 90.0] {
        doc.levels[0].sun = mappie_doc::Sun {
            enabled: true,
            direction,
            ..Default::default()
        };
        mappie_doc::levels::share(&mut doc, 0);
        gpu.0.time_rebuilds(&doc, 0, &gpu.1, 1);
        gpu.0.relight(&doc, 0, &gpu.1);
        shots.push(gpu.0.render(&camera, px, &options));
        fresh.load_level(&doc, 0, &gpu.1);
        fresh.load_below(&doc, 0, &gpu.1);
        let expected = fresh.render(&camera, px, &options);
        assert_eq!(differ(&shots[shots.len() - 1], &expected), 0, "{direction}");
    }
    assert!(differ(&shots[0], &shots[1]) > 20, "its shadow turned");
}

#[test]
fn what_the_sun_reaches_is_kept_only_until_something_in_its_way_changes() {
    /// The levels of the map below, from the top.
    const TOP: usize = 0;
    const UPPER: usize = 1;
    const GROUND: usize = 2;
    let Some(mut kept) = Gpu::new() else { return };
    // One that has lit nothing yet, so it has nothing kept.
    let fresh = || Gpu::new().expect("the GPU there was a moment ago");
    // Two floors with a balcony, a porch and a skylight, and sky light,
    // which is kept the same way.
    let mut doc = house();
    doc.levels[0].walls.push(room(rect(4.0, 3.0, 8.0, 7.0)));
    doc.levels[0]
        .patterns
        .push(floor(rect(8.0, 3.0, 10.0, 7.0)));
    // And a third far above with something small on it, so the highest
    // thing overhead stays where it is whatever the second does.
    levels::add(&mut doc, 0, levels::Side::Above);
    levels::set_elevation(&mut doc, TOP, 9.0);
    doc.levels[TOP]
        .patterns
        .push(floor(rect(22.0, 8.0, 23.0, 9.0)));
    assert_eq!(doc.levels[UPPER].elevation, 2.5);
    let ground = &mut doc.levels[GROUND];
    ground.sky.intensity = 0.5;
    ground.sun.softness = 2.0;
    let porch = roof(rect(4.0, 7.0, 8.0, 9.0), RoofKind::Roof, Height::Cells(1.5));
    let skylight = roof(rect(5.0, 4.0, 7.0, 6.0), RoofKind::Opening, Height::Full);
    ground.roofs.extend([porch, skylight]);
    // Fences that stop light from one side, each from another: whichever
    // the sun is behind, its shadow is as soft as lights are big.
    for (side, x) in [(BlockedSide::Left, 17.0), (BlockedSide::Right, 20.0)] {
        ground.walls.push(Wall {
            points: vec![cells(x, 6.5), cells(x + 2.0, 9.5)],
            closed: false,
            blocked_side: side,
            ..room(Vec::new())
        });
    }

    let size = doc.grid.world_size();
    let camera = Camera {
        center: size * 0.5,
        zoom: PX / CELL,
    };
    let px = (size * PX / CELL).as_uvec2();
    let options = ViewOptions {
        show_grid: false,
        ..ViewOptions::default()
    };
    kept.0.load_level(&doc, GROUND, &kept.1);
    let mut last = kept.0.render(&camera, px, &options);
    // Each change is relit by a renderer that has lit everything before
    // it, and must look as it does to one that hasn't. `rebuild` is for
    // what the app rebuilds the level for.
    type Change = (&'static str, bool, bool, fn(&mut Document));
    let changes: [Change; 14] = [
        ("nothing", false, false, |_| {}),
        ("how big lights are", false, true, |d| {
            d.lighting.light_size *= 6.0;
        }),
        ("the sun's colour and clouds", false, true, |d| {
            d.levels[GROUND].sun.color = Color::rgba(255, 180, 120, 255);
            d.levels[GROUND].sun.clouds = 0.5;
        }),
        ("where the sun is", false, true, |d| {
            d.levels[GROUND].sun.direction = 200.0;
        }),
        ("how high the sun is", false, true, |d| {
            d.levels[GROUND].sun.angle = 25.0;
        }),
        ("how soft its shadows are", false, true, |d| {
            d.levels[GROUND].sun.softness = 6.0;
        }),
        ("how high walls are", false, true, |d| {
            d.lighting.wall_height = 3.5;
        }),
        ("how high the floor above is", false, true, |d| {
            levels::set_elevation(d, UPPER, 4.5);
        }),
        ("how high this floor is", false, true, |d| {
            levels::set_elevation(d, GROUND, -1.0);
        }),
        ("a wall", true, true, |d| {
            let wall = room(rect(14.0, 3.0, 16.0, 6.0));
            d.levels[GROUND].walls.push(wall);
        }),
        ("a roof", true, true, |d| {
            let over = roof(
                rect(17.0, 2.0, 21.0, 5.0),
                RoofKind::Roof,
                Height::Cells(3.0),
            );
            d.levels[GROUND].roofs.push(over);
        }),
        ("how high that roof is", true, true, |d| {
            d.levels[GROUND].roofs[2].height = Height::Cells(1.0);
        }),
        ("the porch", true, true, |d| {
            d.levels[GROUND].roofs.remove(0);
        }),
        ("the sun going out and coming back", false, false, |d| {
            d.levels[GROUND].sun.enabled = !d.levels[GROUND].sun.enabled;
        }),
    ];
    for (what, rebuild, shows, change) in changes {
        change(&mut doc);
        if what.starts_with("the sun going") {
            kept.0.relight(&doc, GROUND, &kept.1);
            change(&mut doc);
        }
        if rebuild {
            kept.0.time_rebuilds(&doc, GROUND, &kept.1, 1);
        }
        kept.0.relight(&doc, GROUND, &kept.1);
        let now = kept.0.render(&camera, px, &options);
        let mut fresh = fresh();
        fresh.0.load_level(&doc, GROUND, &fresh.1);
        let expected = fresh.0.render(&camera, px, &options);
        assert!(now == expected, "after changing {what}");
        assert_eq!(now != last, shows, "changing {what} shows");
        last = now;
    }
    // A tabletop picture's light, then the usual again.
    kept.0.relight_with(&doc, GROUND, &kept.1, false);
    let picture = kept.0.render(&camera, px, &options);
    let mut other = fresh();
    other.0.load_level(&doc, GROUND, &other.1);
    other.0.relight_with(&doc, GROUND, &other.1, false);
    let expected = other.0.render(&camera, px, &options);
    assert!(picture == expected, "a tabletop picture");
    assert!(picture != last, "a tabletop picture is lit differently");
    kept.0.relight(&doc, GROUND, &kept.1);
    let back = kept.0.render(&camera, px, &options);
    assert!(back == last, "after a tabletop picture");
    // The floor above is taken away.
    levels::remove(&mut doc, UPPER);
    kept.0.relight(&doc, GROUND - 1, &kept.1);
    let alone = kept.0.render(&camera, px, &options);
    let mut other = fresh();
    other.0.load_level(&doc, GROUND - 1, &other.1);
    let expected = other.0.render(&camera, px, &options);
    assert!(alone == expected, "without the floor above");
    assert!(alone != last, "the floor above cast a shadow");
}
