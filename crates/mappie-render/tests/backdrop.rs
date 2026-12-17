//! Pictures of a level over the lower ones. Skipped where there's no GPU.

use glam::{UVec2, Vec2};
use image::RgbaImage;
use mappie_assets::AssetLibrary;
use mappie_doc::{Color, Document, Level, Pattern, Transform, Water};
use mappie_render::backdrop::Picture;
use mappie_render::headless::Headless;
use mappie_render::{Camera, ViewOptions, vtt};

const CELL: f32 = 256.0;
/// Pixels per cell in the test images.
const PX: u32 = 32;

/// Where things are, in cells.
const ON_FLOOR: (f32, f32) = (2.0, 4.0);
const IN_THE_OPEN: (f32, f32) = (13.0, 4.0);

fn cells(x: f32, y: f32) -> Vec2 {
    Vec2::new(x, y) * CELL
}

fn floor(x0: f32, x1: f32, color: Color) -> Pattern {
    Pattern {
        glow: None,
        id: 1,
        transform: Transform::default(),
        shape_rotation: 0.0,
        points: vec![
            cells(x0, -1.0),
            cells(x1, -1.0),
            cells(x1, 9.0),
            cells(x0, 9.0),
        ],
        layer: 0,
        color,
        outline: false,
        texture: "mappie:white".into(),
    }
}

/// A 16 x 8 map. Upstairs (0) is dim, with a floor over its left half.
/// The ground (1) is bright, red on the left and blue from 12 on, and
/// nothing between.
fn house() -> Document {
    let mut doc = Document::new(16, 8);
    doc.lighting.bounce = 0.0;
    let level = |name: &str, elevation, ambient: u8, patterns| Level {
        id: elevation as i32,
        elevation,
        ambient_light: Color::rgba(ambient, ambient, ambient, 255),
        patterns,
        ..Level::named(name)
    };
    doc.levels = vec![
        level("Upstairs", 3.0, 80, vec![floor(-1.0, 8.0, Color::WHITE)]),
        level(
            "Ground",
            0.0,
            255,
            vec![
                floor(-1.0, 10.0, Color::rgba(200, 40, 40, 255)),
                floor(12.0, 17.0, Color::rgba(40, 60, 200, 255)),
            ],
        ),
    ];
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

    fn picture(&mut self, doc: &Document, level: usize, below: Option<f32>) -> RgbaImage {
        self.0.load_level(doc, level, &self.1);
        self.sized(doc, level, below, PX, None)
    }

    /// Of the loaded level, `px` pixels to a cell.
    fn sized(
        &mut self,
        doc: &Document,
        level: usize,
        below: Option<f32>,
        px: u32,
        tabletop: Option<&vtt::Options>,
    ) -> RgbaImage {
        self.0.picture(&Picture {
            doc,
            level,
            assets: &self.1,
            camera: Camera {
                center: doc.grid.world_size() * 0.5,
                zoom: px as f32 / CELL,
            },
            size: UVec2::new(doc.grid.width, doc.grid.height) * px,
            options: ViewOptions {
                show_grid: false,
                ..Default::default()
            },
            tabletop,
            below,
        })
    }
}

fn at(image: &RgbaImage, (x, y): (f32, f32)) -> [u8; 3] {
    let px = image.width() as f32 / 16.0;
    let [r, g, b, a] = image.get_pixel((x * px) as u32, (y * px) as u32).0;
    assert_eq!(a, 255);
    [r, g, b]
}

fn near(a: [u8; 3], b: [u8; 3], by: u8) -> bool {
    a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= by)
}

#[test]
fn each_level_shows_in_its_own_light() {
    let Some(mut gpu) = Gpu::new() else { return };
    let doc = house();
    let ground = gpu.picture(&doc, 1, Some(0.1));
    assert_eq!(ground, gpu.picture(&doc, 1, None), "nothing's under it");
    let alone = gpu.picture(&doc, 0, None);
    let over = gpu.picture(&doc, 0, Some(0.0));
    for (x, y, p) in over.enumerate_pixels() {
        let (from, cell) = (if x < 8 * PX { &alone } else { &ground }, x / PX);
        assert_eq!(p, from.get_pixel(x, y), "{x}, {y} in cell {cell}");
    }
    assert_ne!(at(&alone, IN_THE_OPEN), at(&over, IN_THE_OPEN));

    // The level that was loaded still is.
    let again = gpu.sized(&doc, 0, None, PX, None);
    assert_eq!(again, alone);
}

#[test]
fn only_the_lower_levels_blur() {
    let Some(mut gpu) = Gpu::new() else { return };
    let doc = house();
    let sharp = gpu.picture(&doc, 0, Some(0.0));
    let soft = gpu.picture(&doc, 0, Some(0.25));
    // Beside, on and past the edge of the blue floor.
    let edge = [11.0, 11.8, 12.2, 13.5].map(|x| (x, 4.0));
    let [far, out, into, inside] = edge.map(|p| at(&soft, p)[2]);
    assert!(far < out && out < into && into < inside, "{soft:?}");
    assert!(near(at(&soft, (15.9, 0.1)), at(&sharp, (15.9, 0.1)), 2));
    // The floor upstairs ends where it did, as sharply.
    for x in 0..8 * PX {
        assert_eq!(soft.get_pixel(x, 99), sharp.get_pixel(x, 99));
    }
    // The blur is as wide at any size.
    gpu.0.load_level(&doc, 0, &gpu.1);
    let big = gpu.sized(&doc, 0, Some(0.25), PX * 3, None);
    for p in edge {
        let (a, b) = (at(&soft, p), at(&big, p));
        assert!(near(a, b, 8), "at {p:?}: {a:?}, {b:?}");
    }
}

#[test]
fn what_is_thin_lets_the_lower_level_through_unlit_by_its_own_light() {
    let Some(mut gpu) = Gpu::new() else { return };
    let mut doc = house();
    let ground = gpu.picture(&doc, 1, None);
    let solid = gpu.picture(&doc, 0, None);
    doc.levels[0].patterns[0].color = Color::rgba(255, 255, 255, 128);
    let thin = gpu.picture(&doc, 0, Some(0.0));
    let (a, b) = (at(&solid, ON_FLOOR), at(&ground, ON_FLOOR));
    let half = std::array::from_fn(|c| ((u16::from(a[c]) + u16::from(b[c])) / 2) as u8);
    let got = at(&thin, ON_FLOOR);
    assert!(near(got, half, 2), "{got:?}, not {half:?}");

    // Water with nothing under it does too.
    let mut water = Water::new(&doc.grid);
    let pond = [(9.0, 1.0), (15.0, 1.0), (15.0, 7.0), (9.0, 7.0)];
    let pond = pond.map(|(x, y)| cells(x, y)).to_vec();
    water.area.fill(&[pond], true, CELL);
    for c in [&mut water.deep_color, &mut water.shallow_color] {
        c.a = 60;
    }
    doc.levels[0].water = Some(water);
    let wet = gpu.picture(&doc, 0, Some(0.0));
    let (seen, dry) = (at(&wet, IN_THE_OPEN), at(&ground, IN_THE_OPEN));
    assert!(
        seen[2] > 110 && seen != dry,
        "{seen:?} under water, {dry:?}"
    );
}

#[test]
fn levels_further_down_show_past_the_next_and_blur_more() {
    let Some(mut gpu) = Gpu::new() else { return };
    let mut doc = house();
    // A cellar: green, with an edge at 11.
    let mut cellar = doc.levels[1].clone();
    cellar.elevation = -3.0;
    cellar.id = -3;
    cellar.patterns = vec![floor(11.0, 17.0, Color::rgba(40, 200, 40, 255))];
    doc.levels.push(cellar);
    let green = |image: &RgbaImage, x| at(image, (x, 4.0))[1];
    let over = gpu.picture(&doc, 0, Some(0.0));
    assert!(green(&over, 11.5) > 150 && green(&over, 10.5) < 60);
    let twice = gpu.picture(&doc, 0, Some(0.1));
    let once = gpu.picture(&doc, 1, Some(0.1));
    let (a, b) = (green(&twice, 10.75), green(&once, 10.75));
    assert!(a > b && b > 25, "{a} from two floors up, {b} from one");
}

#[test]
fn pieces_of_a_big_picture_meet() {
    let Some(mut gpu) = Gpu::new() else { return };
    let mut doc = house();
    // An edge right across where two pieces meet, at 4096.
    doc.levels[1].patterns[1].points = vec![
        cells(9.0, 2.0),
        cells(17.0, 5.0),
        cells(17.0, 8.0),
        cells(9.0, 8.0),
    ];
    for blur in [0.0, 0.004, 0.1] {
        gpu.0.load_level(&doc, 0, &gpu.1);
        let big = gpu.sized(&doc, 0, Some(blur), 300, None);
        // The same, around the join, in one piece.
        let size = UVec2::new(600, 2400);
        let corner = UVec2::new(4096 - 300, 0);
        let part = gpu.0.picture(&Picture {
            doc: &doc,
            level: 0,
            assets: &gpu.1,
            camera: Camera {
                center: (corner + size / 2).as_vec2() * CELL / 300.0,
                zoom: 300.0 / CELL,
            },
            size,
            options: ViewOptions {
                show_grid: false,
                ..Default::default()
            },
            tabletop: None,
            below: Some(blur),
        });
        // Away from the part's own edges, where its blur ends.
        let mut worst = 0;
        for y in 150..size.y - 150 {
            for x in 150..size.x - 150 {
                let (a, b) = (part.get_pixel(x, y), big.get_pixel(corner.x + x, y));
                worst = (0..3).fold(worst, |w, c| w.max(a[c].abs_diff(b[c])));
            }
        }
        eprintln!("blur {blur}: {worst}");
        // Antialiasing lands a hair differently, and so may grain.
        assert!(worst <= if blur == 0.1 { 4 } else { 12 }, "{blur}: {worst}");
    }
}

#[test]
fn tabletop_pictures_light_every_level_their_way() {
    let Some(mut gpu) = Gpu::new() else { return };
    let mut doc = house();
    let options = vtt::Options::default();
    assert!(!options.baked_lighting);
    for level in &mut doc.levels {
        level.sun.enabled = true;
        level.ambient_light = Color::rgba(60, 60, 60, 255);
    }
    gpu.0.load_level(&doc, 1, &gpu.1);
    let ground = gpu.sized(&doc, 1, None, PX, Some(&options));
    gpu.0.load_level(&doc, 0, &gpu.1);
    let shown = gpu.sized(&doc, 0, None, PX, None);
    let alone = gpu.sized(&doc, 0, None, PX, Some(&options));
    let over = gpu.sized(&doc, 0, Some(0.0), PX, Some(&options));
    assert_eq!(at(&over, IN_THE_OPEN), at(&ground, IN_THE_OPEN));
    assert_eq!(at(&over, ON_FLOOR), at(&alone, ON_FLOOR));
    assert!(at(&over, ON_FLOOR)[0] > 220, "as bright as sunlit ground");
    // The map itself is lit as it was.
    assert_eq!(gpu.sized(&doc, 0, None, PX, None), shown);
}

/// The export dialog shows the blur in the window, drawn another way than
/// exports are.
#[test]
fn the_window_shows_lower_levels_as_a_picture_does() {
    let Some(mut gpu) = Gpu::new() else { return };
    let mut doc = house();
    let mut cellar = doc.levels[1].clone();
    cellar.elevation = -3.0;
    cellar.id = -3;
    cellar.patterns = vec![floor(11.0, 17.0, Color::rgba(40, 200, 40, 255))];
    doc.levels.push(cellar);
    doc.levels[0].patterns[0].color = Color::rgba(255, 255, 255, 200);
    gpu.0.load_level(&doc, 0, &gpu.1);
    let plain = gpu.sized(&doc, 0, None, PX, None);
    let look = |gpu: &mut Gpu, center, px: f32, size, blur, lit| {
        let camera = Camera {
            center,
            zoom: px / CELL,
        };
        let options = ViewOptions {
            show_grid: false,
            show_lighting: lit,
            lower_blur: blur,
            ..Default::default()
        };
        gpu.0.render(&camera, size, &options)
    };
    let whole = UVec2::new(16, 8) * PX;
    let middle = cells(8.0, 4.0);
    let nothing = look(&mut gpu, middle, PX as f32, whole, Some(0.1), true);
    assert_eq!(nothing, plain, "they aren't loaded yet");

    // Over everything, close up, and past the map's corner.
    let views = [
        (middle, PX as f32, whole),
        (cells(11.0, 4.0), 200.0, UVec2::new(901, 640)),
        (cells(14.0, 1.0), 60.0, UVec2::new(500, 400)),
    ];
    for (center, px, size) in views {
        for blur in [0.0, 0.01, 0.05, 0.25, 0.5] {
            for lit in [true, false] {
                gpu.0.load_level(&doc, 0, &gpu.1);
                gpu.0.load_lower(&doc, 0, &gpu.1);
                let shown = look(&mut gpu, center, px, size, Some(blur), lit);
                // Of the whole map, to have what's around the view too.
                let map = UVec2::new(16, 8) * px as u32;
                let picture = gpu.0.picture(&Picture {
                    doc: &doc,
                    level: 0,
                    assets: &gpu.1,
                    camera: Camera {
                        center: middle,
                        zoom: px / CELL,
                    },
                    size: map,
                    options: ViewOptions {
                        show_grid: false,
                        show_lighting: lit,
                        ..Default::default()
                    },
                    tabletop: None,
                    below: Some(blur),
                });
                let corner = center / CELL * px - size.as_vec2() * 0.5;
                let (mut worst, mut sum, mut count) = (0, 0u64, 0u64);
                for (x, y, p) in shown.enumerate_pixels() {
                    let on_map = corner + Vec2::new(x as f32, y as f32) + 0.5;
                    if on_map.cmplt(Vec2::ZERO).any() || on_map.cmpge(map.as_vec2()).any() {
                        continue;
                    }
                    let q = picture.get_pixel(on_map.x as u32, on_map.y as u32);
                    for c in 0..3 {
                        let off = p[c].abs_diff(q[c]);
                        worst = worst.max(off);
                        sum += u64::from(off);
                        count += 1;
                    }
                }
                let mean = sum as f32 / count as f32;
                eprintln!("{px} px, blur {blur}, lit {lit}: worst {worst}, mean {mean}");
                assert!(mean < 0.5, "{px} px, blur {blur}, lit {lit}: {mean}");
                assert!(
                    blur == 0.0 || blur * px < 2.0 || worst <= 8,
                    "{px} px, blur {blur}, lit {lit}: {worst}"
                );
            }
        }
    }

    // Around the map there's only the background, and the level that was
    // loaded still is, relit from its own walls.
    gpu.0.load_level(&doc, 0, &gpu.1);
    gpu.0.load_lower(&doc, 0, &gpu.1);
    let (center, px, size) = views[2];
    let past = look(&mut gpu, center, px, size, Some(0.5), true);
    let bare = *past.get_pixel(size.x - 1, 0);
    for x in 0..size.x {
        assert_eq!(*past.get_pixel(x, 0), bare, "at {x}");
    }
    assert!(bare[0].abs_diff(bare[1]) < 4, "{bare:?}");
    gpu.0.relight(&doc, 0, &gpu.1);
    assert_eq!(look(&mut gpu, middle, PX as f32, whole, None, true), plain);
}
