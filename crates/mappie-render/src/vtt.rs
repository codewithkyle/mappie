//! A level as a Universal VTT file ([`mappie_doc::vtt`]): what blocks sight,
//! its doors and windows, and its lights, for tabletop apps.
//!
//! What blocks light here is the same as what Mappie lights with
//! ([`crate::mesh::build_occluders`]): the same walls, the same openings in
//! them, the same paths and cave edges. The format knows only lines that
//! block everything, both ways and at any height, so that's what one-way
//! and low blockers become, and what blocks only vision too unless it's
//! left out ([`Options::vision_only`]).
//!
//! Loose ends just short of another line are moved onto it, and ones a
//! little further off are reported ([`seal`]).

mod seal;

pub use seal::{Gap, NEAR, SNAP};

use std::borrow::Cow;

use glam::{UVec2, Vec2};
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::codecs::webp::WebPEncoder;
use image::{ExtendedColorType, ImageEncoder, RgbaImage};
use mappie_doc::edit::{ElementRef, Kind};
use mappie_doc::geom::{distance_to_segment, signed_area};
use mappie_doc::mvtt::LineKind;
use mappie_doc::vtt::{self, Line, Point, Uvtt};
use mappie_doc::{
    BlockedSide, Blocks, Color, Document, ElementId, Grid, Height, Level, Lighting, Object, Portal,
    PortalKind, Wall, area,
};

use crate::mesh::{self, path_centerline};
use crate::textures::AlphaMask;
pub(crate) use seal::{Piece, seal};

/// The longest side a WebP picture can have.
pub const MAX_WEBP_SIDE: u32 = 16384;
/// Object outlines are simplified until they have at most this many points.
const MAX_OUTLINE_POINTS: usize = 24;
/// Parts of a sprite smaller than this share of its biggest part are left
/// out of its outline, in case of specks.
const SPECK: f32 = 0.02;
/// How far a cave's edge may move when its many points are thinned, in
/// cells.
const CAVE_SIMPLIFY: f32 = 0.02;
/// Assumed for sprites whose texture isn't loaded, as when drawing.
const MISSING_SIZE: Vec2 = Vec2::splat(256.0);

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Options {
    pub pixels_per_grid: u32,
    /// The picture is lit.
    pub baked_lighting: bool,
    /// Walls and cave rock.
    pub walls: bool,
    /// Doors and windows.
    pub portals: bool,
    pub lights: bool,
    /// Paths and objects set to block.
    pub paths_and_objects: bool,
    /// What blocks only vision, as ordinary walls, which stop light too.
    /// Off, it's left out, and players see past it.
    pub vision_only: bool,
    /// Objects set to block go with the walls. Off, they go in the list the
    /// format has for objects, which Roll20 stops movement at but not sight,
    /// and Foundry's importer leaves out.
    pub objects_as_walls: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            pixels_per_grid: 140,
            baked_lighting: false,
            walls: true,
            portals: true,
            lights: true,
            paths_and_objects: true,
            vision_only: true,
            objects_as_walls: true,
        }
    }
}

/// What's known of a sprite's texture.
#[derive(Debug, Clone, Copy)]
pub struct Sprite<'a> {
    pub size: UVec2,
    pub alpha: Option<&'a AlphaMask>,
}

/// A tabletop file and what was found making it.
#[derive(Debug, Clone)]
pub struct Export {
    pub file: Uvtt,
    /// How many loose ends were moved onto the line they nearly met.
    pub sealed: usize,
    /// Loose ends that come close to a line without meeting it.
    pub gaps: Vec<Gap>,
}

/// `level` as a tabletop file, without its picture yet
/// ([`Uvtt::set_picture`]). `lighting` is the map's. `sprite` gives what's
/// loaded of a texture, for tracing objects' outlines. Give a cellar as
/// [`mappie_doc::roofs::as_lit`] has it, as no sun gets in.
///
/// With the map's lighting off, it's shown fully lit, so the file has white
/// ambient light and no lights.
pub fn build<'a>(
    level: &Level,
    grid: &Grid,
    lighting: &Lighting,
    options: &Options,
    sprite: impl Fn(&str) -> Option<Sprite<'a>>,
) -> Export {
    let cell = grid.cell_size;
    let size = Vec2::new(grid.width as f32, grid.height as f32);
    let mut file = Uvtt::new(size, options.pixels_per_grid);
    let lit = lighting.enabled;
    file.environment.baked_lighting = options.baked_lighting && lit;
    if lit {
        file.environment.ambient_light = vtt::hex(level.ambient_light);
        if outdoor_light(level) && !options.baked_lighting {
            // The picture shows open, sunlit ground at its own colours
            // ([`picture_lighting`]): the light there is the ambient
            // light, the sun and the sky together.
            file.environment.ambient_light = vtt::hex(sunlit(level));
        }
    }
    let wanted = |blocks: Blocks| match blocks {
        Blocks::None => false,
        Blocks::Vision => options.vision_only,
        Blocks::LightAndVision => true,
    };
    let of_kind = |kind| match kind {
        LineKind::Wall | LineKind::Cave => options.walls,
        LineKind::Path | LineKind::Object => options.paths_and_objects,
    };
    let mut pieces: Vec<Piece> = blockers(level, cell, |k, b| of_kind(k) && wanted(b), sprite)
        .into_iter()
        .map(|b| b.piece)
        .collect();
    let doors: Vec<(&Portal, Opening)> = level
        .portals
        .iter()
        .filter_map(|p| Some((p, opening(p, level, wanted)?)))
        .collect();
    let ends: Vec<Vec2> = doors.iter().flat_map(|(_, o)| o.ends()).collect();
    let map = size * cell;
    let (sealed, gaps) = seal(&mut pieces, &ends, map, cell);
    for piece in &pieces {
        let mut line: Line = (piece.points.iter())
            .map(|&p| Point::cells(p, cell))
            .collect();
        line.dedup();
        if line.len() < 2 {
            continue;
        }
        if piece.object && !options.objects_as_walls {
            file.objects_line_of_sight.push(line);
        } else {
            file.line_of_sight.push(line);
        }
    }

    if options.portals {
        let portals = doors.iter().filter_map(|(p, o)| portal(p, o, cell));
        file.portals.extend(portals);
    }
    if options.lights && lit {
        file.lights.extend(level.lights.iter().map(|l| vtt::Light {
            position: Point::cells(l.position, cell),
            range: vtt::round(l.range as f64),
            intensity: vtt::round((l.intensity * lighting.brightness) as f64),
            color: vtt::hex(l.color),
            shadows: l.shadows,
        }));
    }
    Export { file, sealed, gaps }
}

/// Something that blocks sight, and what it is.
pub(crate) struct Blocker {
    pub id: Option<ElementId>,
    pub kind: LineKind,
    pub blocks: Blocks,
    pub side: BlockedSide,
    pub height: Height,
    pub piece: Piece,
}

/// What blocks sight on `level` and is `wanted`, as lines: walls, open where
/// their doors are, then the cave, paths and objects.
pub(crate) fn blockers<'a>(
    level: &Level,
    cell: f32,
    wanted: impl Fn(LineKind, Blocks) -> bool,
    sprite: impl Fn(&str) -> Option<Sprite<'a>>,
) -> Vec<Blocker> {
    let mut out = Vec::new();
    let mut add = |points: Vec<Vec2>, id, kind, blocks, side, height| {
        if points.len() >= 2 {
            let object = kind == LineKind::Object;
            out.push(Blocker {
                id,
                kind,
                blocks,
                side,
                height,
                piece: Piece { points, object },
            });
        }
    };
    let both = BlockedSide::Both;
    let walls = level.walls.iter();
    for w in walls.filter(|w| wanted(LineKind::Wall, w.blocks)) {
        let gaps = mesh::wall_gaps(w, &level.portals);
        for line in wall_lines(w, &gaps) {
            let (id, side) = (Some(w.id), w.blocked_side);
            add(line, id, LineKind::Wall, w.blocks, side, Height::Full);
        }
    }
    let cave = level.cave.as_ref();
    if let Some(cave) =
        cave.filter(|c| c.blocks != Blocks::None && wanted(LineKind::Cave, c.blocks))
    {
        let loops = cave.area.outlines(cell);
        for (run, closed) in mesh::cave_edges(cave, &loops, cell) {
            let mut line = simplify_line(&run, CAVE_SIMPLIFY * cell);
            if closed {
                line.push(line[0]);
            }
            add(line, None, LineKind::Cave, cave.blocks, both, Height::Full);
        }
    }
    let paths = level.paths.iter();
    for p in paths.filter(|p| wanted(LineKind::Path, p.blocks)) {
        let (id, side) = (Some(p.id), p.blocked_side);
        add(path_line(p), id, LineKind::Path, p.blocks, side, p.height);
    }
    let objects = level.objects.iter();
    for o in objects.filter(|o| wanted(LineKind::Object, o.blocks)) {
        for ring in object_outlines(o, sprite(&o.texture)) {
            add(ring, Some(o.id), LineKind::Object, o.blocks, both, o.height);
        }
    }
    out
}

/// Whether `level` has light from outside: the sun or the sky.
fn outdoor_light(level: &Level) -> bool {
    level.sun.enabled || level.sky.is_on()
}

/// The ambient light, the sun (if on) and the sky on `level`, each as an
/// sRGB-encoded colour with its intensity in it.
fn light_parts(level: &Level) -> [[f32; 3]; 3] {
    let rgb = |c: Color, i: f32| {
        let [r, g, b, _] = c.to_f32();
        [r * i, g * i, b * i]
    };
    let sun = if level.sun.enabled {
        level.sun.intensity.max(0.0)
    } else {
        0.0
    };
    [
        rgb(level.ambient_light, 1.0),
        rgb(level.sun.color, sun),
        rgb(level.sky.color, level.sky.intensity.max(0.0)),
    ]
}

/// How bright open, sunlit ground is on `level`: its ambient light plus
/// the sun and the sky, as lights add up (in sRGB-encoded terms), at most
/// white.
fn sunlit(level: &Level) -> Color {
    let [a, s, k] = light_parts(level);
    let byte = |c: usize| ((a[c] + s[c] + k[c]).clamp(0.0, 1.0) * 255.0).round() as u8;
    Color::rgba(byte(0), byte(1), byte(2), 255)
}

/// How a tabletop file's picture of `doc`'s level `level` is lit: `None`
/// for not at all, or the document to light it with. Baked, that's `doc`
/// itself. Otherwise the sun's shadows and the sky's shade are still baked
/// in, as no tabletop app has them: the level without its lights, with the
/// ambient light, the sun and the sky scaled so open, sunlit ground shows
/// at its own colours (the file's
/// ambient light is then how bright that is, see [`build`]) and its
/// shadows darker by as much as they are on the map. Light it with
/// [`crate::Renderer::relight_with`] and `covered` false: indoors stays as
/// bright as sunlit ground, since the app's own lights can only reveal the
/// picture, not brighten it.
pub fn picture_lighting<'a>(
    doc: &'a Document,
    level: usize,
    options: &Options,
) -> Option<Cow<'a, Document>> {
    let lit = doc.lighting.enabled;
    if !lit {
        return None;
    }
    if options.baked_lighting {
        return Some(Cow::Borrowed(doc));
    }
    // In a cellar the sun and sky it's set to never get in.
    let as_lit = mappie_doc::roofs::as_lit(doc, level)?;
    if !outdoor_light(&as_lit) {
        return None;
    }
    let mut doc = doc.clone();
    let l = &mut doc.levels[level];
    l.lights.clear();
    let [a, s, k] = light_parts(l);
    let (mut ambient, mut sun, mut sky) = ([0u8; 3], [0u8; 3], [0u8; 3]);
    let byte = |v: f32| (v * 255.0).round() as u8;
    for c in 0..3 {
        let total = a[c] + s[c] + k[c];
        if total > 0.0 {
            ambient[c] = byte(a[c] / total);
            sun[c] = byte(s[c] / total);
            sky[c] = byte(k[c] / total);
        } else {
            ambient[c] = 255;
        }
    }
    let color = |c: [u8; 3]| Color::rgba(c[0], c[1], c[2], 255);
    l.ambient_light = color(ambient);
    l.sun.color = color(sun);
    l.sun.intensity = 1.0;
    l.sky.color = color(sky);
    l.sky.intensity = if l.sky.is_on() { 1.0 } else { 0.0 };
    Some(Cow::Owned(doc))
}

/// Where things that block only vision are, as lines in world space, for
/// showing them in the editor (Mappie's lighting can't). `show` picks which
/// walls, paths and objects; the cave asks for `None`. Walls are whole,
/// doors and all.
pub fn vision_only_lines<'a>(
    level: &Level,
    cell: f32,
    show: impl Fn(Option<ElementRef>) -> bool,
    sprite: impl Fn(&str) -> Option<Sprite<'a>>,
) -> Vec<Vec<Vec2>> {
    let vision = |b: Blocks| b == Blocks::Vision;
    let shown = |kind, id| show(Some(ElementRef { kind, id }));
    let mut out = Vec::new();
    for w in level.walls.iter().filter(|w| vision(w.blocks)) {
        if shown(Kind::Wall, w.id) {
            let mut line = w.points.clone();
            if w.closed && line.len() > 2 {
                line.push(line[0]);
            }
            out.push(line);
        }
    }
    for p in level.paths.iter().filter(|p| vision(p.blocks)) {
        if shown(Kind::Path, p.id) {
            out.push(path_line(p));
        }
    }
    for o in level.objects.iter().filter(|o| vision(o.blocks)) {
        if shown(Kind::Object, o.id) {
            out.extend(object_outlines(o, sprite(&o.texture)));
        }
    }
    if let Some(cave) = level.cave.as_ref().filter(|c| vision(c.blocks))
        && show(None)
    {
        let loops = cave.area.outlines(cell);
        for (mut run, closed) in mesh::cave_edges(cave, &loops, cell) {
            if closed {
                run.push(run[0]);
            }
            out.push(run);
        }
    }
    out
}

/// Walls and paths that block one way, as lines in world space whose
/// points run so that the side they stop is on the right (y down), for
/// showing which way in the editor. `show` picks which. Walls are whole,
/// doors and all.
pub fn one_way_lines(level: &Level, show: impl Fn(ElementRef) -> bool) -> Vec<Vec<Vec2>> {
    let shown = |kind, id| show(ElementRef { kind, id });
    let mut out = Vec::new();
    for w in &level.walls {
        if w.blocks != Blocks::None && w.blocked_side.one_way() && shown(Kind::Wall, w.id) {
            let mut line = w.points.clone();
            if w.closed && line.len() > 2 {
                line.push(line[0]);
            }
            out.push(mesh::blocked_on_right(line, w.blocked_side));
        }
    }
    for p in &level.paths {
        if p.blocks != Blocks::None && p.blocked_side.one_way() && shown(Kind::Path, p.id) {
            out.push(mesh::blocked_on_right(path_line(p), p.blocked_side));
        }
    }
    out
}

/// `p`'s centre line in world space, back to its start if it's closed.
fn path_line(p: &mappie_doc::PathElement) -> Vec<Vec2> {
    let mut line = path_centerline(p);
    if p.closed && line.len() > 2 && line.first() != line.last() {
        line.push(line[0]);
    }
    line
}

impl crate::Renderer {
    /// What's loaded of a sprite, for [`build`].
    pub fn vtt_sprite(&self, path: &str) -> Option<Sprite<'_>> {
        self.sprite(path).map(|t| Sprite {
            size: t.size,
            alpha: t.alpha.as_ref(),
        })
    }
}

/// What kind of picture goes in the file. Both are lossless.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PictureFormat {
    /// Every app reads it.
    Png,
    /// Quicker to write, but Roll20 doesn't list it among the pictures it
    /// takes. At most [`MAX_WEBP_SIDE`] pixels across.
    WebP,
}

/// `image` as a file to go in [`Uvtt::set_picture`].
pub fn encode_picture(image: &RgbaImage, format: PictureFormat) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let (width, height) = image.dimensions();
    let color = ExtendedColorType::Rgba8;
    match format {
        PictureFormat::Png => {
            PngEncoder::new_with_quality(&mut out, CompressionType::Default, FilterType::Adaptive)
                .write_image(image, width, height, color)
        }
        PictureFormat::WebP => {
            WebPEncoder::new_lossless(&mut out).write_image(image, width, height, color)
        }
    }
    .map_err(|e| e.to_string())?;
    Ok(out)
}

/// The parts of `w` between its openings (`gaps`, as distances along it,
/// sorted). A wall that goes all the way round comes out as one line from
/// the end of its last opening round to the start of its first, then the
/// rest, as Dungeondraft writes it; without openings it ends on its first
/// point.
pub(crate) fn wall_lines(w: &Wall, gaps: &[(f32, f32)]) -> Vec<Vec<Vec2>> {
    let n = w.points.len();
    if n < 2 {
        return Vec::new();
    }
    let closed = w.closed && n > 2;
    let mut points = w.points.clone();
    if closed {
        points.push(points[0]);
    }
    let along = mesh::wall_distances(w);
    let total = along[along.len() - 1];
    // Openings across a closed wall's first point open both ends.
    let mut cut = Vec::with_capacity(gaps.len() + 1);
    for &(a, b) in gaps {
        if closed && a < 0.0 {
            cut.extend([(0.0, b), (a + total, total)]);
        } else if closed && b > total {
            cut.extend([(0.0, b - total), (a, total)]);
        } else {
            cut.push((a, b));
        }
    }
    cut.sort_by(|a, b| a.0.total_cmp(&b.0));
    let runs = mesh::subtract_gaps(0.0, total, &cut);
    let mut lines: Vec<Vec<Vec2>> = runs
        .iter()
        .map(|&(a, b)| slice(&points, &along, a, b))
        .collect();
    let wraps = |runs: &[(f32, f32)]| {
        runs.len() >= 2 && runs[0].0 == 0.0 && runs[runs.len() - 1].1 == total
    };
    if closed && !cut.is_empty() && wraps(&runs) {
        let first = lines.remove(0);
        let mut last = lines.pop().unwrap_or_default();
        last.extend(first.into_iter().skip(1));
        lines.insert(0, last);
    }
    lines
}

/// The part of the polyline `points` from distance `a` along it to `b`.
/// `along` is the distance at each point.
fn slice(points: &[Vec2], along: &[f32], a: f32, b: f32) -> Vec<Vec2> {
    let at = |d: f32| {
        let i = along
            .windows(2)
            .position(|s| d <= s[1])
            .unwrap_or(along.len().saturating_sub(2));
        let length = along[i + 1] - along[i];
        let t = if length > 0.0 {
            ((d - along[i]) / length).clamp(0.0, 1.0)
        } else {
            0.0
        };
        points[i].lerp(points[i + 1], t)
    };
    let mut out = vec![at(a)];
    out.extend(
        points
            .iter()
            .zip(along)
            .filter(|&(_, &d)| d > a && d < b)
            .map(|(&p, _)| p),
    );
    out.push(at(b));
    out
}

/// Where a portal opens, in world space.
pub(crate) struct Opening {
    center: Vec2,
    /// Along it, from its first end to its second.
    direction: Vec2,
    radius: f32,
    freestanding: bool,
}

impl Opening {
    pub(crate) fn ends(&self) -> [Vec2; 2] {
        [
            self.center - self.direction * self.radius,
            self.center + self.direction * self.radius,
        ]
    }
}

/// Where `p` opens, or nothing if it's in a wall that isn't `wanted`.
pub(crate) fn opening(
    p: &Portal,
    level: &Level,
    wanted: impl Fn(Blocks) -> bool,
) -> Option<Opening> {
    let in_wall = p.wall.and_then(|at| {
        let w = level.walls.iter().find(|w| w.id == at.wall)?;
        let n = w.points.len();
        let segments = mesh::wall_distances(w).len() - 1;
        let i = at.segment as usize;
        (i < segments).then(|| {
            let (a, b) = (w.points[i], w.points[(i + 1) % n]);
            (w.blocks, a.lerp(b, at.t), (b - a).normalize_or(Vec2::X))
        })
    });
    let (center, direction, radius, freestanding) = match in_wall {
        Some((blocks, _, _)) if !wanted(blocks) => return None,
        Some((_, center, direction)) => (center, direction, p.radius, false),
        None => {
            let angle = p.direction.map_or(p.transform.rotation, |d| d.y.atan2(d.x));
            let radius = p.radius * p.transform.scale.x.abs();
            (p.transform.position, Vec2::from_angle(angle), radius, true)
        }
    };
    Some(Opening {
        center,
        direction,
        radius,
        freestanding,
    })
}

/// `p`, which opens at `o`, as the file has it, or nothing for an archway,
/// which is only an opening.
///
/// The format has no kinds: importers make a `closed` portal a door, and
/// any other a window that stops movement. So a door is written closed even
/// when it stands open on the map (a window couldn't be walked through), and
/// an archway isn't written at all, unless it's shut, as a door.
fn portal(p: &Portal, o: &Opening, cell: f32) -> Option<vtt::Portal> {
    let closed = match p.kind() {
        PortalKind::Door => true,
        PortalKind::Window => p.closed,
        PortalKind::Archway if p.closed => true,
        PortalKind::Archway => return None,
    };
    let [a, b] = o.ends();
    Some(vtt::Portal {
        position: Point::cells(o.center, cell),
        bounds: [Point::cells(a, cell), Point::cells(b, cell)],
        rotation: vtt::round(o.direction.y.atan2(o.direction.x) as f64),
        closed,
        freestanding: o.freestanding,
    })
}

/// The outline of what's drawn of `o`, as closed loops in world space: its
/// sprite's alpha traced, or its rectangle if that isn't loaded.
fn object_outlines(o: &Object, sprite: Option<Sprite>) -> Vec<Vec<Vec2>> {
    let size = sprite.map_or(MISSING_SIZE, |s| s.size.as_vec2());
    let half = size * 0.5 * o.transform.scale;
    let turn = Vec2::from_angle(o.transform.rotation);
    let to_world = |mut uv: Vec2| {
        if o.mirror {
            uv.x = 1.0 - uv.x;
        }
        o.transform.position + turn.rotate((uv * 2.0 - 1.0) * half)
    };
    let mut rings = sprite
        .and_then(|s| s.alpha)
        .map(mask_outlines)
        .unwrap_or_default();
    if rings.is_empty() {
        rings.push(vec![Vec2::ZERO, Vec2::X, Vec2::ONE, Vec2::Y]);
    }
    rings
        .into_iter()
        .map(|ring| {
            let mut ring: Vec<Vec2> = ring.into_iter().map(to_world).collect();
            ring.push(ring[0]);
            ring
        })
        .collect()
}

/// The outer edges of what's opaque in `mask`, in texture coordinates
/// (0..1, y down), each simplified to a handful of points. Holes and specks
/// are left out.
fn mask_outlines(mask: &AlphaMask) -> Vec<Vec<Vec2>> {
    let grid = area::Mask {
        samples_per_cell: 1,
        width: mask.size.x,
        height: mask.size.y,
        data: mask.data.clone(),
    };
    // One unit per texel, so points are in texels.
    let rings: Vec<(Vec<Vec2>, f32)> = grid
        .outlines(1.0)
        .into_iter()
        .map(|r| {
            let a = signed_area(&r);
            (r, a)
        })
        // Inside is on the right going round, so outer edges go clockwise
        // on screen, which is positive here; holes go the other way.
        .filter(|(_, a)| *a > 0.0)
        .collect();
    let biggest = rings.iter().map(|(_, a)| *a).fold(0.0, f32::max);
    let scale = mask.size.as_vec2();
    rings
        .into_iter()
        .filter(|(_, a)| *a >= biggest * SPECK && *a >= 2.0)
        .map(|(ring, _)| {
            let mut tolerance = 0.5;
            let mut simple = area::simplify_ring(&ring, tolerance);
            while simple.len() > MAX_OUTLINE_POINTS && tolerance < 16.0 {
                tolerance *= 1.5;
                simple = area::simplify_ring(&ring, tolerance);
            }
            simple.into_iter().map(|p| p / scale).collect()
        })
        .collect()
}

/// The area `ring` encloses: positive when it goes clockwise on screen
/// (y down).
/// An open polyline with points dropped wherever that moves it less than
/// `tolerance` (Douglas-Peucker). The ends stay.
pub(crate) fn simplify_line(line: &[Vec2], tolerance: f32) -> Vec<Vec2> {
    let n = line.len();
    if n < 3 {
        return line.to_vec();
    }
    let mut keep = vec![false; n];
    keep[0] = true;
    keep[n - 1] = true;
    let mut stack = vec![(0, n - 1)];
    while let Some((a, b)) = stack.pop() {
        let (pa, pb) = (line[a], line[b]);
        let worst = (a + 1..b)
            .map(|i| (i, distance_to_segment(line[i], pa, pb)))
            .max_by(|x, y| x.1.total_cmp(&y.1));
        if let Some((i, d)) = worst
            && d > tolerance
        {
            keep[i] = true;
            stack.push((a, i));
            stack.push((i, b));
        }
    }
    (0..n).filter(|&i| keep[i]).map(|i| line[i]).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use mappie_doc::{Cave, Light, PathElement, Transform, WallAttachment};

    const CELL: f32 = 256.0;

    fn grid() -> Grid {
        Grid {
            cell_size: CELL,
            width: 10,
            height: 8,
            color: Color::WHITE,
            texture: None,
        }
    }

    fn wall(id: u64, points: &[(f32, f32)], closed: bool) -> Wall {
        Wall {
            id,
            points: points
                .iter()
                .map(|&(x, y)| Vec2::new(x, y) * CELL)
                .collect(),
            closed,
            texture: "wall".into(),
            color: Color::WHITE,
            kind: 0,
            joint: 1,
            normalize_uv: true,
            shadow: false,
            blocks: Blocks::LightAndVision,
            blocked_side: Default::default(),
        }
    }

    fn door(wall: u64, segment: u32, t: f32, radius: f32, closed: bool) -> Portal {
        Portal {
            id: 100 + u64::from(segment),
            transform: Transform::default(),
            direction: None,
            texture: "door".into(),
            radius: radius * CELL,
            closed,
            kind: None,
            wall: Some(WallAttachment { wall, segment, t }),
        }
    }

    fn path(points: &[(f32, f32)], closed: bool, blocks: Blocks) -> PathElement {
        PathElement {
            shadow: None,
            glow: Default::default(),
            id: 50,
            transform: Transform::default(),
            points: points
                .iter()
                .map(|&(x, y)| Vec2::new(x, y) * CELL)
                .collect(),
            closed,
            smoothness: 0.0,
            texture: "hedge".into(),
            width: 64.0,
            layer: 100,
            fade_in: false,
            fade_out: false,
            grow: false,
            shrink: false,
            blocks,
            blocked_side: Default::default(),
            height: Default::default(),
        }
    }

    fn object(blocks: Blocks) -> Object {
        Object {
            in_water: false,
            wiggle: 0.0,
            glow: Default::default(),
            id: 60,
            transform: Transform {
                position: Vec2::new(4.0, 4.0) * CELL,
                ..Default::default()
            },
            mirror: false,
            texture: "shelf".into(),
            layer: 100,
            shadow: false,
            blocks,
            custom_color: None,
            height: Default::default(),
        }
    }

    fn file(level: &Level, options: Options) -> Uvtt {
        build(level, &grid(), &Lighting::default(), &options, |_| None).file
    }

    fn points(line: &Line) -> Vec<(f64, f64)> {
        line.iter().map(|p| (p.x, p.y)).collect()
    }

    #[test]
    fn a_door_splits_its_wall_and_its_ends_meet_the_wall() {
        let level = Level {
            walls: vec![wall(1, &[(1.0, 2.0), (5.0, 2.0)], false)],
            portals: vec![door(1, 0, 0.5, 0.5, true)],
            ..Default::default()
        };
        let f = file(&level, Options::default());
        let lines: Vec<_> = f.line_of_sight.iter().map(points).collect();
        assert_eq!(
            lines,
            [vec![(1.0, 2.0), (2.5, 2.0)], vec![(3.5, 2.0), (5.0, 2.0)]]
        );
        assert_eq!(f.portals.len(), 1);
        let p = &f.portals[0];
        assert_eq!(p.position, Point { x: 3.0, y: 2.0 });
        assert_eq!(p.bounds, [f.line_of_sight[0][1], f.line_of_sight[1][0]]);
        assert_eq!((p.rotation, p.closed, p.freestanding), (0.0, true, false));
    }

    /// The format can only say open or closed, which importers take for
    /// window or door, so that's how the kinds are told apart.
    #[test]
    fn doors_are_closed_windows_open_and_archways_only_gaps() {
        let window = "res://packs/x/textures/portals/Windows/Window_Frame_A_1x1.webp";
        let level = |texture: &str, kind, closed| {
            let mut p = door(1, 0, 0.5, 0.5, closed);
            p.texture = texture.into();
            p.kind = kind;
            Level {
                walls: vec![wall(1, &[(1.0, 2.0), (5.0, 2.0)], false)],
                portals: vec![p],
                ..Default::default()
            }
        };
        use PortalKind::{Archway, Door, Window};
        for (texture, kind, drawn_closed, written) in [
            ("door", None, true, Some(true)),
            ("door", None, false, Some(true)),
            // As its picture has it, unless someone has said.
            (window, None, false, Some(false)),
            (window, None, true, Some(true)),
            (window, Some(Door), false, Some(true)),
            ("door", Some(Window), false, Some(false)),
            ("door", Some(Archway), false, None),
            ("door", Some(Archway), true, Some(true)),
        ] {
            let f = file(&level(texture, kind, drawn_closed), Options::default());
            let found: Vec<bool> = f.portals.iter().map(|p| p.closed).collect();
            assert_eq!(
                found,
                Vec::from_iter(written),
                "{texture} {kind:?} {drawn_closed}"
            );
            assert_eq!(f.line_of_sight.len(), 2, "the wall stops there either way");
        }
    }

    #[test]
    fn a_wall_stopping_just_short_of_another_is_closed_and_bigger_gaps_reported() {
        let level = Level {
            walls: vec![
                wall(1, &[(1.0, 2.0), (8.0, 2.0)], false),
                // Stops 0.05 cells short of the first.
                wall(2, &[(4.0, 7.5), (4.0, 2.05)], false),
                // Stops 1.5 cells short of the second.
                wall(3, &[(8.0, 5.0), (5.5, 5.0)], false),
            ],
            ..Default::default()
        };
        let out = build(
            &level,
            &grid(),
            &Lighting::default(),
            &Options::default(),
            |_| None,
        );
        assert_eq!(out.sealed, 1);
        let end = *out.file.line_of_sight[1].last().unwrap();
        assert!(end.y < 2.0 && end.y > 1.99, "{end:?}");
        assert_eq!(out.gaps.len(), 1, "{:?}", out.gaps);
        assert!((out.gaps[0].width(CELL) - 1.5).abs() < 1e-3);
    }

    #[test]
    fn a_looped_wall_starts_after_its_last_opening_as_dungeondraft_does() {
        // Like the Hideout's room: drawn round from the bottom right, with
        // a window in its first side.
        let square = [(4.0, 4.0), (1.0, 4.0), (1.0, 1.0), (4.0, 1.0)];
        let level = Level {
            walls: vec![wall(1, &square, true)],
            portals: vec![door(1, 0, 0.5, 0.25, false)],
            ..Default::default()
        };
        let f = file(&level, Options::default());
        let lines: Vec<_> = f.line_of_sight.iter().map(points).collect();
        assert_eq!(
            lines,
            [vec![
                (2.25, 4.0),
                (1.0, 4.0),
                (1.0, 1.0),
                (4.0, 1.0),
                (4.0, 4.0),
                (2.75, 4.0)
            ]]
        );
        // The bounds go the way the wall was drawn.
        let p = &f.portals[0];
        assert_eq!(
            p.bounds,
            [Point { x: 2.75, y: 4.0 }, Point { x: 2.25, y: 4.0 }]
        );
        assert_eq!(p.rotation, vtt::round(std::f64::consts::PI));
    }

    #[test]
    fn a_looped_wall_without_openings_ends_where_it_starts() {
        let level = Level {
            walls: vec![wall(1, &[(1.0, 1.0), (3.0, 1.0), (3.0, 3.0)], true)],
            ..Default::default()
        };
        let f = file(&level, Options::default());
        assert_eq!(
            points(&f.line_of_sight[0]),
            [(1.0, 1.0), (3.0, 1.0), (3.0, 3.0), (1.0, 1.0)]
        );
    }

    #[test]
    fn walls_that_block_nothing_and_their_doors_are_left_out() {
        let mut w = wall(1, &[(1.0, 2.0), (5.0, 2.0)], false);
        w.blocks = Blocks::None;
        let level = Level {
            walls: vec![w],
            portals: vec![door(1, 0, 0.5, 0.5, true)],
            ..Default::default()
        };
        let f = file(&level, Options::default());
        assert!(f.line_of_sight.is_empty());
        assert!(f.portals.is_empty());
    }

    #[test]
    fn vision_only_is_a_wall_like_any_other_or_left_out() {
        let mut hedge = wall(1, &[(1.0, 5.0), (5.0, 5.0)], false);
        hedge.blocks = Blocks::Vision;
        let level = Level {
            walls: vec![hedge],
            portals: vec![door(1, 0, 0.5, 0.5, true)],
            paths: vec![path(
                &[(1.0, 1.0), (2.0, 1.0), (2.0, 2.0)],
                true,
                Blocks::Vision,
            )],
            objects: vec![object(Blocks::Vision)],
            ..Default::default()
        };
        let f = file(&level, Options::default());
        assert_eq!(f.line_of_sight.len(), 4);
        assert_eq!(f.portals.len(), 1);
        // A loop ends on its first point.
        let line = &f.line_of_sight[2];
        assert_eq!(line.first(), line.last());
        assert_eq!(line.len(), 4);

        let f = file(
            &level,
            Options {
                vision_only: false,
                ..Default::default()
            },
        );
        assert!(f.line_of_sight.is_empty());
        assert!(f.portals.is_empty(), "nor doors in walls that aren't there");
    }

    /// The format has only walls that block everything, so that's what
    /// one-way and low ones are.
    #[test]
    fn one_way_and_low_blockers_are_plain_walls() {
        let drawn = [(1.0, 1.0), (3.0, 1.0)];
        for side in [BlockedSide::Both, BlockedSide::Left, BlockedSide::Right] {
            for height in [Height::Full, Height::Cells(0.5), Height::Cells(5.0)] {
                let mut p = path(&drawn, false, Blocks::LightAndVision);
                p.blocked_side = side;
                p.height = height;
                let level = Level {
                    paths: vec![p],
                    ..Default::default()
                };
                let f = file(&level, Options::default());
                assert_eq!(f.line_of_sight.len(), 1);
                assert_eq!(
                    points(&f.line_of_sight[0]),
                    [(1.0, 1.0), (3.0, 1.0)],
                    "{side:?} {height:?}"
                );
            }
        }
    }

    #[test]
    fn one_way_lines_are_found_for_the_editor() {
        let mut w = wall(1, &[(1.0, 1.0), (3.0, 1.0)], false);
        w.blocked_side = BlockedSide::Left;
        let mut p = path(&[(1.0, 2.0), (2.0, 2.0)], false, Blocks::None);
        p.blocked_side = BlockedSide::Right;
        let level = Level {
            walls: vec![w, wall(2, &[(5.0, 5.0), (6.0, 5.0)], false)],
            paths: vec![p],
            ..Default::default()
        };
        let all = one_way_lines(&level, |_| true);
        assert_eq!(
            all.len(),
            1,
            "both-ways walls and paths blocking nothing aren't"
        );
        assert_eq!(
            all[0],
            [Vec2::new(3.0, 1.0) * CELL, Vec2::new(1.0, 1.0) * CELL]
        );
        assert!(one_way_lines(&level, |r| r.kind == Kind::Path).is_empty());
    }

    #[test]
    fn paths_that_block_light_are_walls() {
        let level = Level {
            paths: vec![path(
                &[(1.0, 1.0), (3.0, 1.0)],
                false,
                Blocks::LightAndVision,
            )],
            ..Default::default()
        };
        let f = file(&level, Options::default());
        assert_eq!(points(&f.line_of_sight[0]), [(1.0, 1.0), (3.0, 1.0)]);
        assert!(f.objects_line_of_sight.is_empty());
    }

    #[test]
    fn objects_are_outlined_from_their_picture() {
        // A 1×2 cell sprite whose left half is opaque.
        let mut data = vec![0; 16 * 32];
        for y in 0..32 {
            for x in 0..8 {
                data[y * 16 + x] = 255;
            }
        }
        let mask = AlphaMask {
            size: UVec2::new(16, 32),
            data,
        };
        let level = Level {
            objects: vec![object(Blocks::LightAndVision)],
            ..Default::default()
        };
        let sprite = Sprite {
            size: UVec2::new(256, 512),
            alpha: Some(&mask),
        };
        let f = build(
            &level,
            &grid(),
            &Lighting::default(),
            &Options::default(),
            |_| Some(sprite),
        )
        .file;
        assert_eq!(f.line_of_sight.len(), 1);
        let ring = &f.line_of_sight[0];
        assert_eq!(ring.first(), ring.last(), "closed");
        assert!(ring.len() <= MAX_OUTLINE_POINTS + 1);
        // The sprite spans 3.5..4.5 across and 3..5 down; its opaque half
        // is the left, to within a texel.
        let texel = 1.0 / 16.0;
        for p in ring {
            assert!(p.x >= 3.5 - texel && p.x <= 4.0 + texel, "{p:?}");
            assert!(p.y >= 3.0 - texel && p.y <= 5.0 + texel, "{p:?}");
        }
        let width = ring.iter().map(|p| p.x).fold(f64::MIN, f64::max)
            - ring.iter().map(|p| p.x).fold(f64::MAX, f64::min);
        assert!((width - 0.5).abs() < 2.0 * texel, "{width}");

        // Mirrored, it's the right half.
        let mut level = level;
        level.objects[0].mirror = true;
        let f = build(
            &level,
            &grid(),
            &Lighting::default(),
            &Options::default(),
            |_| Some(sprite),
        )
        .file;
        assert!(f.line_of_sight[0].iter().all(|p| p.x >= 4.0 - texel));
    }

    #[test]
    fn objects_go_with_the_walls_or_in_their_own_list() {
        let level = Level {
            objects: vec![object(Blocks::LightAndVision)],
            ..Default::default()
        };
        // Without its picture, an object is its rectangle.
        let rectangle = [(3.5, 3.5), (4.5, 3.5), (4.5, 4.5), (3.5, 4.5), (3.5, 3.5)];
        let f = file(&level, Options::default());
        assert_eq!(points(&f.line_of_sight[0]), rectangle);
        assert!(f.objects_line_of_sight.is_empty());

        let f = file(
            &level,
            Options {
                objects_as_walls: false,
                ..Default::default()
            },
        );
        assert!(f.line_of_sight.is_empty());
        assert_eq!(points(&f.objects_line_of_sight[0]), rectangle);
    }

    #[test]
    fn the_sun_is_in_the_picture_and_the_ambient_light() {
        let mut level = Level {
            ambient_light: Color::rgba(0x40, 0x50, 0x60, 0xff),
            ..Default::default()
        };
        level.sun = mappie_doc::Sun {
            enabled: true,
            direction: 270.0,
            angle: 45.0,
            intensity: 0.5,
            color: Color::rgba(0xff, 0xee, 0xcc, 0xff),
            softness: 1.5,
            ..Default::default()
        };
        let mut doc = Document::new(10, 8);
        doc.levels[0] = level.clone();
        let lighting = Lighting::default();
        let make = |level: &Level, options: &Options| {
            build(level, &grid(), &lighting, options, |_| None).file
        };

        // Not baked: the picture is lit by the sun alone, scaled so sunlit
        // ground is white (its own colours), and the file's ambient light is
        // how bright that ground is: ambient plus half the sun.
        let options = Options::default();
        let f = make(&level, &options);
        assert!(!f.environment.baked_lighting);
        assert_eq!(f.environment.ambient_light, "ffc0c7c6");
        let Some(Cow::Owned(lit)) = picture_lighting(&doc, 0, &options) else {
            panic!("the sun is baked in");
        };
        let l = &lit.levels[0];
        assert!(l.lights.is_empty());
        let [ar, ag, ab, _] = l.ambient_light.to_array();
        let [sr, sg, sb, _] = l.sun.color.to_array();
        assert_eq!(l.sun.intensity, 1.0);
        for sum in [
            ar as u32 + sr as u32,
            ag as u32 + sg as u32,
            ab as u32 + sb as u32,
        ] {
            assert!(
                (254..=256).contains(&sum),
                "{:?}",
                (l.ambient_light, l.sun.color)
            );
        }

        // Baked, everything is, as on the map.
        let baked = Options {
            baked_lighting: true,
            ..Default::default()
        };
        assert_eq!(make(&level, &baked).environment.ambient_light, "ff405060");
        assert!(matches!(
            picture_lighting(&doc, 0, &baked),
            Some(Cow::Borrowed(_))
        ));
        // Without the sun nothing's in an unbaked picture.
        doc.levels[0].sun.enabled = false;
        assert!(picture_lighting(&doc, 0, &options).is_none());
        level.sun.enabled = false;
        let f = make(&level, &options);
        assert_eq!(f.environment.ambient_light, "ff405060");
    }

    #[test]
    fn lights_and_ambient_are_in_cells_and_hex() {
        let level = Level {
            ambient_light: Color::rgba(0x43, 0x43, 0x43, 0xff),
            lights: vec![Light {
                id: 1,
                position: Vec2::new(3325.67, 3147.66),
                rotation: 0.0,
                range: 8.5,
                intensity: 0.7,
                color: Color::rgba(0xff, 0xad, 0x58, 0xff),
                texture: "res://textures/lights/point.png".into(),
                shadows: false,
                height: Default::default(),
            }],
            ..Default::default()
        };
        let lighting = Lighting {
            brightness: 2.0,
            ..Default::default()
        };
        let options = Options {
            baked_lighting: true,
            ..Default::default()
        };
        let f = build(&level, &grid(), &lighting, &options, |_| None).file;
        assert_eq!(f.environment.ambient_light, "ff434343");
        assert!(f.environment.baked_lighting);
        let l = &f.lights[0];
        assert_eq!(
            l.position,
            Point {
                x: 12.990898,
                y: 12.295547
            }
        );
        assert_eq!((l.range, l.intensity), (8.5, 1.4));
        assert_eq!((l.color.as_str(), l.shadows), ("ffffad58", false));
        assert_eq!(f.resolution.map_size, Point { x: 10.0, y: 8.0 });
        assert_eq!(f.resolution.pixels_per_grid, 140);

        // With lighting off the map is seen fully lit, so the file says so.
        let off = Lighting {
            enabled: false,
            ..lighting
        };
        let f = build(&level, &grid(), &off, &options, |_| None).file;
        assert_eq!(f.environment.ambient_light, "ffffffff");
        assert!(!f.environment.baked_lighting);
        assert!(f.lights.is_empty());
    }

    #[test]
    fn what_to_include_can_be_chosen() {
        let level = Level {
            walls: vec![wall(1, &[(1.0, 2.0), (5.0, 2.0)], false)],
            portals: vec![door(1, 0, 0.5, 0.5, true)],
            paths: vec![path(
                &[(1.0, 1.0), (3.0, 1.0)],
                false,
                Blocks::LightAndVision,
            )],
            ..Default::default()
        };
        let f = file(
            &level,
            Options {
                walls: false,
                portals: false,
                ..Default::default()
            },
        );
        assert_eq!(f.line_of_sight.len(), 1, "just the path");
        assert!(f.portals.is_empty());
        let f = file(
            &level,
            Options {
                paths_and_objects: false,
                ..Default::default()
            },
        );
        assert_eq!(f.line_of_sight.len(), 2, "just the wall");
    }

    #[test]
    fn vision_only_lines_are_found_for_the_editor() {
        let mut w = wall(1, &[(1.0, 1.0), (3.0, 1.0), (3.0, 3.0)], true);
        w.blocks = Blocks::Vision;
        let level = Level {
            walls: vec![w, wall(2, &[(5.0, 5.0), (6.0, 5.0)], false)],
            paths: vec![path(&[(1.0, 1.0), (2.0, 1.0)], false, Blocks::Vision)],
            ..Default::default()
        };
        let all = vision_only_lines(&level, CELL, |_| true, |_| None);
        assert_eq!(all.len(), 2, "the wall that blocks light too isn't one");
        assert_eq!(all[0].first(), all[0].last(), "the looped wall is closed");
        let walls = |r: Option<ElementRef>| r.is_some_and(|r| r.kind == Kind::Wall);
        assert_eq!(vision_only_lines(&level, CELL, walls, |_| None).len(), 1);
    }

    #[test]
    fn caves_that_block_are_closed_loops() {
        let g = grid();
        let mut cave = Cave {
            area: area::Mask::new(&g),
            ..Default::default()
        };
        let square = [
            Vec2::new(2.0, 2.0) * CELL,
            Vec2::new(6.0, 2.0) * CELL,
            Vec2::new(6.0, 6.0) * CELL,
            Vec2::new(2.0, 6.0) * CELL,
        ];
        cave.area.fill(&[square.to_vec()], true, CELL);
        let mut level = Level {
            cave: Some(cave),
            ..Default::default()
        };
        let f = file(&level, Options::default());
        assert_eq!(f.line_of_sight.len(), 1);
        let ring = &f.line_of_sight[0];
        assert_eq!(ring.first(), ring.last());
        // Thinned to little more than its corners.
        assert!(ring.len() < 20, "{}", ring.len());
        level.cave.as_mut().unwrap().blocks = Blocks::Vision;
        let f = file(&level, Options::default());
        assert_eq!(f.line_of_sight.len(), 1);
    }

    #[test]
    fn pictures_are_png_or_webp_and_lose_nothing() {
        let picture = RgbaImage::from_fn(5, 3, |x, y| image::Rgba([x as u8, y as u8, 200, 255]));
        for (format, expect) in [
            (PictureFormat::Png, image::ImageFormat::Png),
            (PictureFormat::WebP, image::ImageFormat::WebP),
        ] {
            let bytes = encode_picture(&picture, format).unwrap();
            assert_eq!(image::guess_format(&bytes).unwrap(), expect);
            let back = image::load_from_memory(&bytes).unwrap().to_rgba8();
            assert_eq!(back, picture);
        }
    }
}
