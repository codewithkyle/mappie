//! The shade paths throw, drawn on the GPU. Skipped where there's no GPU.

use glam::{UVec2, Vec2};
use image::RgbaImage;
use mappie_assets::AssetLibrary;
use mappie_doc::{Color, Document, PathElement, PathShadow, ShadowSide, Tiles, Transform};
use mappie_render::headless::Headless;
use mappie_render::{Camera, ViewOptions};

const CELL: f32 = 256.0;
/// Pixels per cell in the test images.
const PX: f32 = 32.0;
const GROUND: u8 = 200;

/// A 12 x 8 map of plain light floor.
fn map(paths: Vec<PathElement>) -> Document {
    let mut doc = Document::new(12, 8);
    let size = doc.grid.world_size();
    let level = &mut doc.levels[0];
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
        color: Color::rgba(GROUND, GROUND, GROUND, 255),
        origin: Vec2::ZERO,
        rotation: 0.0,
        wall: None,
    });
    level.paths = paths;
    doc
}

/// A white path half a cell wide through `points` (cells), which throws
/// all the shade there can be for a cell around it, and has none on it.
fn path(id: u64, points: &[[f32; 2]]) -> PathElement {
    PathElement {
        shadow: Some(PathShadow {
            side: ShadowSide::Both,
            strength: 1.0,
            reach: 1.0,
            on_art: 0.0,
        }),
        glow: None,
        id,
        transform: Transform::default(),
        points: points.iter().map(|&p| Vec2::from(p) * CELL).collect(),
        closed: false,
        smoothness: 0.0,
        texture: "mappie:white".to_owned(),
        width: CELL * 0.5,
        layer: 100,
        fade_in: false,
        fade_out: false,
        grow: false,
        shrink: false,
        blocks: Default::default(),
        blocked_side: Default::default(),
        height: Default::default(),
    }
}

/// The map as drawn, unlit.
fn draw(gpu: &mut Headless, doc: &Document) -> RgbaImage {
    gpu.load_level(doc, 0, &AssetLibrary::default());
    let size = doc.grid.world_size();
    let camera = Camera {
        center: size * 0.5,
        zoom: PX / CELL,
    };
    let options = ViewOptions {
        show_grid: false,
        show_lighting: false,
        time: 0.0,
        ..ViewOptions::default()
    };
    gpu.render(&camera, (size * PX / CELL).round().as_uvec2(), &options)
}

/// How dark the floor is at a spot (cells): 0 as it is, 1 black.
fn shade(img: &RgbaImage, x: f32, y: f32) -> f32 {
    let p = (Vec2::new(x, y) * PX).as_uvec2();
    let p = p.min(UVec2::new(img.width(), img.height()) - 1);
    1.0 - f32::from(img.get_pixel(p.x, p.y)[0]) / f32::from(GROUND)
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
fn shade_fades_from_the_paths_edge_on_the_sides_asked_for() {
    let Some(mut gpu) = gpu() else { return };
    // Its edges are at 3.75 and 4.25.
    let line = |side| {
        let mut p = path(1, &[[3.0, 4.0], [9.0, 4.0]]);
        p.shadow.as_mut().unwrap().side = side;
        map(vec![p])
    };
    let both = draw(&mut gpu, &line(ShadowSide::Both));
    for way in [-1.0, 1.0] {
        let at = |out: f32| shade(&both, 6.0, 4.0 + way * (0.25 + out));
        assert!(at(0.05) > 0.9, "{}", at(0.05));
        assert!((at(0.5) - 0.5).abs() < 0.08, "{}", at(0.5));
        assert!(at(0.9) < 0.1, "{}", at(0.9));
        assert!(at(1.1).abs() < 0.01, "{}", at(1.1));
    }
    // It goes round the end the same way.
    let past = shade(&both, 9.5, 4.0);
    assert!((past - 0.5).abs() < 0.08, "{past}");
    let corner = shade(&both, 9.75, 4.25 + 0.75);
    assert!(corner < 0.02, "{corner}");

    // Right is down, going right.
    for (side, down) in [(ShadowSide::Right, 1.0), (ShadowSide::Left, -1.0)] {
        let img = draw(&mut gpu, &line(side));
        let at = |way: f32, out: f32| shade(&img, 6.0, 4.0 + way * (0.25 + out));
        assert!((at(down, 0.5) - 0.5).abs() < 0.08);
        assert!(at(-down, 0.05).abs() < 0.01);
        // Nor past its ends on that side.
        assert!(shade(&img, 9.3, 4.0 - down * 0.1).abs() < 0.01);
    }

    // Without any, only the path is drawn.
    let mut none = line(ShadowSide::Both);
    none.levels[0].paths[0].shadow = None;
    let none = draw(&mut gpu, &none);
    assert!(shade(&none, 6.0, 4.3).abs() < 0.01);
    assert!(shade(&both, 6.0, 4.0) < 0.0, "the path itself isn't shaded");
}

#[test]
fn shade_joins_up_where_paths_meet() {
    let Some(mut gpu) = gpu() else { return };
    let bent = [[3.0, 2.0], [8.0, 2.0], [8.0, 6.0]];
    let one = draw(&mut gpu, &map(vec![path(1, &bent)]));
    let two = draw(
        &mut gpu,
        &map(vec![path(1, &bent[..2]), path(2, &bent[1..])]),
    );
    // As one path round the corner, but for the art's own missing corner.
    for (x, y) in [(7.4, 2.6), (6.9, 3.1), (8.7, 1.5), (8.5, 1.2), (8.9, 2.0)] {
        let (a, b) = (shade(&one, x, y), shade(&two, x, y));
        assert!((a - b).abs() < 0.03, "{x},{y}: {a} {b}");
    }
    // No darker where they cross than along one of them.
    let cross = draw(
        &mut gpu,
        &map(vec![
            path(1, &[[2.0, 4.0], [10.0, 4.0]]),
            path(2, &[[6.0, 1.0], [6.0, 7.0]]),
        ]),
    );
    let (along, beside) = (shade(&cross, 3.5, 4.75), shade(&cross, 6.75, 4.75));
    assert!((along - beside).abs() < 0.03, "{along} {beside}");
    // And neither shades the other.
    assert!(shade(&cross, 5.5, 4.0) < 0.0 && shade(&cross, 6.0, 4.5) < 0.0);
}

#[test]
fn shade_falls_on_whats_beneath_the_path_only() {
    let Some(mut gpu) = gpu() else { return };
    let wall = path(2, &[[2.0, 4.0], [10.0, 4.0]]);
    let mut road = path(1, &[[6.0, 1.0], [6.0, 7.0]]);
    road.shadow = None;
    // On the road at 6, 4.5, right by the wall.
    let under = draw(&mut gpu, &map(vec![road.clone(), wall.clone()]));
    assert!(shade(&under, 6.0, 4.4) > 0.8);
    let over = draw(&mut gpu, &map(vec![wall.clone(), road.clone()]));
    assert!(shade(&over, 6.0, 4.4) < 0.0);
    // A layer up, it shades paths that have shade of their own.
    let mut low = path(1, &[[6.0, 1.0], [6.0, 7.0]]);
    let mut high = wall;
    let same = draw(&mut gpu, &map(vec![low.clone(), high.clone()]));
    assert!(shade(&same, 6.0, 4.4) < 0.0);
    high.layer = 300;
    low.layer = 200;
    let apart = draw(&mut gpu, &map(vec![high, low]));
    assert!(shade(&apart, 6.0, 4.4) > 0.8);
}

#[test]
fn the_path_itself_darkens_towards_the_side_the_shade_is_on() {
    let Some(mut gpu) = gpu() else { return };
    // Two cells across, from 3 to 5, with shade reaching half a cell in.
    let line = |side, reach, on_art| {
        let mut p = path(1, &[[3.0, 4.0], [9.0, 4.0]]);
        p.width = CELL * 2.0;
        p.shadow = Some(PathShadow {
            side,
            strength: 0.0,
            reach,
            on_art,
        });
        p
    };
    // Of the path's own white, not the floor's grey.
    let dark = |img: &RgbaImage, y: f32| {
        let p = (Vec2::new(6.0, y) * PX).as_uvec2();
        1.0 - f32::from(img.get_pixel(p.x, p.y)[0]) / 255.0
    };
    let lit = |y: f32, img: &RgbaImage| assert!(dark(img, y) < 0.01, "{y}: {}", dark(img, y));
    let close = |got: f32, want: f32| assert!((got - want).abs() < 0.08, "{got} {want}");

    // Right is down, going right.
    let right = draw(&mut gpu, &map(vec![line(ShadowSide::Right, 0.5, 0.8)]));
    close(dark(&right, 4.95), 0.8);
    close(dark(&right, 4.75), 0.4);
    for y in [3.05, 4.0, 4.4] {
        lit(y, &right);
    }
    assert!(shade(&right, 6.0, 5.1).abs() < 0.01, "only the path is");
    let left = draw(&mut gpu, &map(vec![line(ShadowSide::Left, 0.5, 0.8)]));
    close(dark(&left, 3.05), 0.8);
    lit(4.95, &left);

    // However far it reaches, the middle or the far side stays as it was.
    let both = draw(&mut gpu, &map(vec![line(ShadowSide::Both, 4.0, 0.8)]));
    close(dark(&both, 3.05), 0.8);
    close(dark(&both, 4.95), 0.8);
    lit(4.0, &both);
    let far = draw(&mut gpu, &map(vec![line(ShadowSide::Right, 4.0, 0.8)]));
    close(dark(&far, 4.0), 0.4);
    lit(3.05, &far);

    // At none, the path is left as it was.
    let none = draw(&mut gpu, &map(vec![line(ShadowSide::Both, 0.5, 0.0)]));
    lit(4.95, &none);
}
