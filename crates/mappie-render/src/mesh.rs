//! Turns a level into textured triangles, batched by texture, in draw order.

use std::ops::Range;

use glam::{UVec2, Vec2};
#[cfg(test)]
use mappie_doc::WallAttachment;
pub use mappie_doc::curve::{PATH_SUBDIVISIONS, path_centerline};
use mappie_doc::geom::{in_ring, signed_area};
use mappie_doc::{
    BlockedSide, Cave, Color, DropShadow, Glow, Height, Level, Object, PathElement, Pattern,
    Portal, Tiles, Transform, Wall,
};

use crate::path_shadows;
use crate::textures::{EDGE_SHADE, Eaves, TextureKind, WHITE, Wrap};

#[repr(C)]
#[derive(Debug, Default, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Vertex {
    pub pos: [f32; 2],
    pub uv: [f32; 2],
    /// Premultiplied tint.
    pub color: [f32; 4],
    /// For [`TextureKind::Recolored`], the custom color (sRGB, straight
    /// alpha).
    pub recolor: [f32; 4],
    /// For [`TextureKind::ShadedPath`], the shade on it
    /// ([`path_shadows::on_art`]); for a drop shadow, its smear
    /// (`SceneMesh::smeared_shadow`).
    pub rule: [f32; 4],
    /// How it glows ([`mappie_doc::Glow`]): its colour (sRGB) and
    /// strength; a strength of 0 doesn't glow.
    pub glow: [f32; 4],
    /// The glow's match.
    pub glow_match: f32,
    /// How an object's art sways ([`wiggle`]); none where `[2]` is 0.
    pub wiggle: [f32; 4],
}

#[derive(Debug, Clone, PartialEq)]
pub struct Batch {
    pub kind: TextureKind,
    pub texture: String,
    pub wrap: Wrap,
    pub indices: Range<u32>,
}

#[derive(Debug, Default, Clone)]
pub struct SceneMesh {
    pub vertices: Vec<Vertex>,
    pub indices: Vec<u32>,
    pub batches: Vec<Batch>,
}

/// Size used for textures that couldn't be loaded, so they still show up.
pub(crate) const MISSING_SIZE: UVec2 = UVec2::new(256, 256);

/// Draw-order layer for walls and portals. Dungeondraft's "Above Walls"
/// layer is 700 and user layers top out at 400, so walls sit in between.
pub const WALL_LAYER: i32 = 600;

/// Dungeondraft's "Below Water" layer: it and the layers under it draw
/// beneath water.
pub const BELOW_WATER: i32 = -100;

/// How far an object's art moves at most, in cells, when it wiggles as
/// much as it can ([`Object::MAX_WIGGLE`]).
pub const WIGGLE_REACH: f32 = 0.05;

/// How `o`'s art, drawn on a quad `half` its unscaled half-size, sways
/// (`wiggled` in sprite.wgsl): how many cells its texture spans each way,
/// how far it moves at most, in cells, and where in the breeze it is, which
/// changes across the map so neighbors don't sway as one. `cell` is the
/// map's cell size.
pub fn wiggle(o: &Object, half: Vec2, cell: f32) -> [f32; 4] {
    let reach = o.wiggle.clamp(0.0, Object::MAX_WIGGLE) * WIGGLE_REACH;
    if reach <= 0.0 || cell <= 0.0 {
        return [0.0; 4];
    }
    let span = 2.0 * half * o.transform.scale.abs() / cell;
    let at = o.transform.position / cell;
    [span.x, span.y, reach, at.dot(Vec2::new(0.9, 0.6))]
}

/// Pieces of wall shorter than this (world units) around a gap are dropped.
const GAP_EPSILON: f32 = 0.01;

/// `Wall::joint` value for beveled corners (the outside of each corner cut
/// off); other values draw mitered corners.
const WALL_JOINT_BEVEL: u32 = 1;

#[derive(Clone, Copy)]
enum Item<'a> {
    Pattern(&'a Pattern),
    Path(&'a PathElement),
    Shadow(&'a Object),
    Object(&'a Object),
    Wall(&'a Wall),
    Portal(&'a Portal),
}

impl Item<'_> {
    /// (layer, kind) — within a layer, floors draw under paths under
    /// shadows under objects. A layer's shadows all go down before its
    /// objects, so neighbors in the same layer don't shade each other.
    fn order(&self) -> (i32, u8) {
        match self {
            Item::Pattern(p) => (p.layer, 0),
            Item::Path(p) => (p.layer, 1),
            Item::Shadow(o) => (o.layer, 2),
            Item::Object(o) => (o.layer, 3),
            Item::Wall(_) => (WALL_LAYER, 4),
            Item::Portal(_) => (WALL_LAYER, 5),
        }
    }
}

/// The texture kind holding `shadow`'s blurred silhouettes.
pub fn shadow_kind(shadow: &DropShadow) -> TextureKind {
    TextureKind::Shadow(shadow.blur.max(0.0).round() as u32)
}

/// Where an object's drop shadow reaches under `sun`, from the object:
/// away from the sun, as far as `shadow`'s offset with the sun at 45°, and
/// further the lower it is.
pub fn sun_shadow_offset(shadow: &DropShadow, sun: &mappie_doc::Sun) -> Vec2 {
    -sun.toward() * sun.shadow_length(shadow.offset.length())
}

/// Whether `shadow` shows at all.
pub fn casts_shadows(shadow: &DropShadow) -> bool {
    shadow.enabled && shadow.color.to_f32()[3] > 0.0
}

/// Objects that cast `shadow`.
pub fn shadow_casters<'a>(
    level: &'a Level,
    shadow: &DropShadow,
) -> impl Iterator<Item = &'a Object> + use<'a> {
    let enabled = casts_shadows(shadow);
    level.objects.iter().filter(move |o| enabled && o.shadow)
}

/// Builds the level's geometry. `cell` is the map's cell size;
/// `texture_size` gives the pixel size of a loaded texture, or `None` if
/// it's missing.
pub fn build_level(
    level: &Level,
    cell: f32,
    shadow: &DropShadow,
    texture_size: impl Fn(&str) -> Option<UVec2>,
) -> SceneMesh {
    let (mut under, over) =
        build_level_parts(level, cell, shadow, texture_size, |_| None, |_| false);
    under.append(over);
    under
}

/// [`build_level`] in two parts, to draw water between them: the floors and
/// layers up to "Below Water", then the rest. `eaves` gives where a texture
/// ends, if it's a roof's slope, and `recolors` whether a floor's or
/// pattern's color goes where its art is red instead of tinting it
/// ([`mappie_assets::AssetLibrary::recolors`]).
pub fn build_level_parts(
    level: &Level,
    cell: f32,
    shadow: &DropShadow,
    texture_size: impl Fn(&str) -> Option<UVec2>,
    eaves: impl Fn(&str) -> Option<Eaves>,
    recolors: impl Fn(&str) -> bool,
) -> (SceneMesh, SceneMesh) {
    let mut items: Vec<Item> = Vec::new();
    items.extend(level.patterns.iter().map(Item::Pattern));
    items.extend(level.paths.iter().map(Item::Path));
    items.extend(shadow_casters(level, shadow).map(Item::Shadow));
    items.extend(level.objects.iter().map(Item::Object));
    items.extend(level.walls.iter().map(Item::Wall));
    items.extend(level.portals.iter().map(Item::Portal));
    // Stable sort keeps file order within the same layer and kind.
    items.sort_by_key(Item::order);

    let size = |path: &str| texture_size(path).unwrap_or(MISSING_SIZE).as_vec2();
    let mut under = SceneMesh::default();
    // Tiles are painted straight onto the ground, under every layer.
    for t in &level.tiles {
        let look = Surface::of(t.color, recolors(&t.tileset));
        tiles(&mut under, t, size(&t.tileset), eaves(&t.tileset), look);
    }
    let mut over = SceneMesh::default();
    let mut shades = path_shadows::stacks(level, cell).into_iter().peekable();
    for item in items {
        let mesh = if item.order().0 <= BELOW_WATER {
            &mut under
        } else {
            &mut over
        };
        if let Item::Path(p) = item
            && let Some(stack) = shades.next_if(|s| s.paths[0].id == p.id)
        {
            mesh.lay_shade(&stack);
        }
        let first = mesh.vertices.len();
        match item {
            Item::Pattern(p) => {
                let look = Surface::of(p.color, recolors(&p.texture));
                pattern(mesh, p, size(&p.texture), eaves(&p.texture), look);
            }
            Item::Path(p) => {
                let shade = path_shadows::on_art(p, cell);
                let kind = shade.map_or(TextureKind::Color, |_| TextureKind::ShadedPath);
                path(mesh, kind, p, size(&p.texture), Color::WHITE);
                for v in &mut mesh.vertices[first..] {
                    v.rule = shade.unwrap_or_default();
                }
            }
            Item::Shadow(o) => {
                let kind = shadow_kind(shadow);
                let TextureKind::Shadow(pad) = kind else {
                    unreachable!()
                };
                let half = size(&o.texture) * 0.5 + pad as f32;
                let swaying = wiggle(o, half, cell);
                if level.sun.enabled {
                    let cast = sun_shadow_offset(shadow, &level.sun);
                    mesh.smeared_shadow(
                        kind,
                        &o.texture,
                        &o.transform,
                        half,
                        o.mirror,
                        cast,
                        shadow.color,
                    );
                } else {
                    let t = Transform {
                        position: o.transform.position + shadow.offset,
                        ..o.transform
                    };
                    mesh.quad(kind, &o.texture, &t, half, o.mirror, shadow.color);
                }
                for v in &mut mesh.vertices[first..] {
                    v.wiggle = swaying;
                }
            }
            Item::Object(o) => {
                let half = size(&o.texture) * 0.5;
                let kind = match o.custom_color {
                    Some(_) => TextureKind::Recolored,
                    None => TextureKind::Color,
                };
                let swaying = wiggle(o, half, cell);
                // Room around the art for it to sway into, in its own units.
                let room = swaying[2] * cell / o.transform.scale.abs().max(Vec2::splat(1e-6));
                let t = &o.transform;
                mesh.padded_quad(kind, &o.texture, t, half, room, o.mirror, Color::WHITE);
                for v in &mut mesh.vertices[first..] {
                    v.wiggle = swaying;
                }
                if let Some(c) = o.custom_color {
                    for v in &mut mesh.vertices[first..] {
                        v.recolor = c.to_f32();
                    }
                }
            }
            Item::Wall(w) => wall(mesh, w, &level.portals, size(&w.texture), w.color),
            Item::Portal(p) => portal(mesh, p, size(&p.texture)),
        }
        let glow = match item {
            Item::Pattern(p) => p.glow,
            Item::Path(p) => p.glow,
            Item::Object(o) => o.glow,
            _ => None,
        };
        if let Some(g) = glow {
            let [r, gr, b, _] = g.color.to_f32();
            for v in &mut mesh.vertices[first..] {
                v.glow = [r, gr, b, g.strength.clamp(0.0, Glow::MAX_STRENGTH)];
                v.glow_match = g.matching.clamp(0.0, 1.0);
            }
        }
    }
    (under, over)
}

/// Everything that blocks light: closed portals, and walls (open where
/// their open portals are), paths and objects with
/// [`mappie_doc::Blocks::LightAndVision`]. Only the textures' alpha matters.
/// `solid_rows` gives the part of a portal's picture that's solid across
/// ([`crate::AlphaMask::solid_rows`]), and `texel` is the lighting's, in world
/// units.
pub fn build_occluders(
    level: &Level,
    texel: f32,
    texture_size: impl Fn(&str) -> Option<UVec2>,
    solid_rows: impl Fn(&str) -> Option<(f32, f32)>,
) -> SceneMesh {
    let size = |path: &str| texture_size(path).unwrap_or(MISSING_SIZE).as_vec2();
    let mut mesh = SceneMesh::default();
    let (closed, open): (Vec<Portal>, Vec<Portal>) =
        level.portals.iter().cloned().partition(|p| p.closed);
    // One-way walls and paths aren't in the mask, which stops light both
    // ways; the lighting checks them as lines ([`one_way_occluders`]).
    for w in level.walls.iter().filter(|w| w.blocks.light()) {
        if w.blocked_side.one_way() {
            continue;
        }
        let thickness = size(&w.texture).y;
        // Closed doors are as thick as they're drawn, not as their wall is:
        // the floor beside a thin one isn't the top of a wall.
        let mut gaps = open.clone();
        for p in closed.iter().filter(|p| p.wall.is_some()) {
            let Some(bar) = door_bar(w, p, size(&p.texture).y, &solid_rows) else {
                continue;
            };
            // Any thinner and light could slip between the texels.
            let least = (texel * DOOR_TEXELS).min(thickness);
            let half = Vec2::new(bar.half.x, bar.half.y.max(least * 0.5));
            let kind = TextureKind::Color;
            mesh.quad(kind, WHITE, &bar.transform, half, false, Color::WHITE);
            // Handles, hinges and posts stick out of the bar.
            portal(&mut mesh, p, size(&p.texture));
            gaps.push(p.clone());
        }
        // Full height whatever it's tinted.
        wall(&mut mesh, w, &gaps, size(&w.texture), Color::WHITE);
    }
    for p in closed.iter().filter(|p| p.wall.is_none()) {
        let half = size(&p.texture) * 0.5;
        let kind = TextureKind::Color;
        mesh.quad(kind, &p.texture, &p.transform, half, false, Color::WHITE);
    }
    for p in level.paths.iter().filter(|p| p.blocks.light()) {
        if !p.blocked_side.one_way() {
            path(
                &mut mesh,
                TextureKind::Color,
                p,
                size(&p.texture),
                occluder_color(p.height),
            );
        }
    }
    for o in level.objects.iter().filter(|o| o.blocks.light()) {
        let half = size(&o.texture) * 0.5;
        let kind = TextureKind::Color;
        let color = occluder_color(o.height);
        mesh.quad(kind, &o.texture, &o.transform, half, o.mirror, color);
    }
    mesh
}

/// The least a closed door's thickness can be, in lighting texels, unless
/// its wall is thinner.
const DOOR_TEXELS: f32 = 1.5;

/// A solid rectangle across an opening.
struct Bar {
    transform: Transform,
    half: Vec2,
}

/// What of `w`'s opening for `p` blocks light when it's closed: all the way
/// across, so none gets through seams or glass, and as thick as the solid
/// part of its picture (`height` tall). `None` if `p` isn't in `w`, and
/// where the wall is better left whole: the picture has no solid part (an
/// empty frame), or the opening goes round a corner.
fn door_bar(
    w: &Wall,
    p: &Portal,
    height: f32,
    solid_rows: impl Fn(&str) -> Option<(f32, f32)>,
) -> Option<Bar> {
    let at = p.wall.filter(|at| at.wall == w.id)?;
    let i = at.segment as usize;
    if i >= w.segments() {
        return None;
    }
    let (a, b) = (w.points[i], w.points[(i + 1) % w.points.len()]);
    let length = a.distance(b);
    let center = length * at.t;
    if center - p.radius < -GAP_EPSILON || center + p.radius > length + GAP_EPSILON {
        return None;
    }
    let (top, bottom) = solid_rows(&p.texture)?;
    let mut along = (b - a) / length;
    if p.direction.is_some_and(|d| d.dot(along) < 0.0) {
        along = -along;
    }
    let scale = p.transform.scale.y.abs();
    let off = ((top + bottom) * 0.5 - 0.5) * height * scale;
    Some(Bar {
        transform: Transform {
            position: a.lerp(b, at.t) + along.perp() * off,
            rotation: along.y.atan2(along.x),
            scale: Vec2::ONE,
        },
        // A little into the wall either side, so rounding leaves no crack.
        half: Vec2::new(p.radius + 1.0, (bottom - top) * 0.5 * height * scale),
    })
}

/// How many steps a cell's height is split into in the occluder mask.
pub const HEIGHT_STEPS: f32 = 16.0;

/// `cells` in steps of [`HEIGHT_STEPS`] a cell, as the occluder mask holds
/// heights (up to 15.9 cells).
pub fn height_step(cells: f32) -> u8 {
    (cells * HEIGHT_STEPS).round().clamp(1.0, 255.0) as u8
}

/// What an occluder of `height` writes to the occluder mask: red when it's
/// full, as walls, doors and caves are (as tall as the walls, whatever
/// they're set to); otherwise its height in blue ([`height_step`]). The
/// mask keeps the tallest of each where they overlap.
pub fn occluder_color(height: Height) -> Color {
    match height.cells() {
        None => Color::WHITE,
        Some(cells) => Color::rgba(0, 0, height_step(cells), 255),
    }
}

/// How many heights lower than the walls the lighting tells apart; more
/// are rounded down to the nearest of them.
pub const MAX_LOW_HEIGHTS: usize = 6;
/// How many heights taller than the walls the lighting tells apart.
pub const MAX_TALL_HEIGHTS: usize = 3;

/// The heights, in cells, that a level's paths and objects that block light
/// come in, apart from the walls' (each gets a distance field of its own in
/// the lighting): those lower than the walls tallest first, and those
/// taller lowest first. Heights are as the occluder mask holds them
/// ([`height_step`]); past [`MAX_LOW_HEIGHTS`] or [`MAX_TALL_HEIGHTS`] the
/// higher of the closest two are left out, so what's that tall counts as
/// the next height down.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HeightClasses {
    pub low: Vec<f32>,
    pub tall: Vec<f32>,
}

impl HeightClasses {
    pub fn of(level: &Level, wall_height: f32) -> Self {
        let heights = level
            .objects
            .iter()
            .filter(|o| o.blocks.light())
            .map(|o| o.height)
            .chain(
                level
                    .paths
                    .iter()
                    .filter(|p| p.blocks.light() && !p.blocked_side.one_way())
                    .map(|p| p.height),
            )
            .filter_map(Height::cells);
        Self::from_cells(heights, wall_height)
    }

    /// Those of `heights`, in cells, of whatever isn't as tall as the walls
    /// whatever they're set to.
    pub fn from_cells(heights: impl Iterator<Item = f32>, wall_height: f32) -> Self {
        let mut steps: Vec<u8> = heights.map(height_step).collect();
        steps.sort_unstable();
        steps.dedup();
        // Within half a step of the walls counts as the walls.
        let wall = wall_height * HEIGHT_STEPS;
        let near_wall = |s: &u8| (f32::from(*s) - wall).abs() < 0.5;
        let cells = |s: Vec<u8>, max| {
            let mut c: Vec<f32> = s.iter().map(|&s| f32::from(s) / HEIGHT_STEPS).collect();
            while c.len() > max {
                let closest = (1..c.len())
                    .min_by(|&a, &b| (c[a] - c[a - 1]).total_cmp(&(c[b] - c[b - 1])))
                    .unwrap_or(1);
                c.remove(closest);
            }
            c
        };
        let (low, tall): (Vec<u8>, Vec<u8>) = steps
            .into_iter()
            .filter(|s| !near_wall(s))
            .partition(|&s| f32::from(s) < wall);
        let mut low = cells(low, MAX_LOW_HEIGHTS);
        low.reverse();
        Self {
            low,
            tall: cells(tall, MAX_TALL_HEIGHTS),
        }
    }

    /// The tallest of them, or 0.
    pub fn tallest(&self) -> f32 {
        self.tall
            .last()
            .or(self.low.first())
            .copied()
            .unwrap_or(0.0)
    }
}

/// What a covered area writes to the occluder mask (green): it has a roof,
/// and sun and sky come in only through openings.
pub const COVERED: Color = Color::rgba(0, 255, 0, 255);

/// How thick a level's own roofs are, in lighting texels: enough that no
/// ray steps over them, and under what rays from the tops of walls start
/// above (`OVER_WALLS` in light_reach.wgsl).
const ROOF_TEXELS: f32 = 1.0;
/// How thick the floors and roofs of the levels above are, in cells, and at
/// least in lighting texels: enough to cover the tops of walls they lie on.
const FLOOR_CELLS: f32 = 0.25;
const FLOOR_TEXELS: f32 = 3.0;

/// What covers a level from the sky, for the lighting. Each part's
/// `Vertex::rule` holds how high its underside and its top are over the
/// level's floor, in cells (`fs_overhead` in sprite.wgsl); its colour is
/// the occluder mask's green ([`COVERED`]).
#[derive(Debug, Default, Clone)]
pub struct Overhead {
    pub mesh: SceneMesh,
    /// How high the highest of it is, in cells.
    pub top: f32,
}

impl Overhead {
    /// Adds what `draw` draws as reaching from `bottom` to `top`, in cells.
    fn add(&mut self, bottom: f32, top: f32, draw: impl FnOnce(&mut SceneMesh)) {
        let from = self.mesh.vertices.len();
        draw(&mut self.mesh);
        let added = &mut self.mesh.vertices[from..];
        if !added.is_empty() {
            self.top = self.top.max(top);
        }
        for v in added {
            v.rule = [bottom, top, 0.0, 0.0];
        }
    }

    fn fill(&mut self, bottom: f32, top: f32, loops: &[Vec<Vec2>]) {
        self.add(bottom, top, |mesh| {
            for (outer, holes) in nest(loops) {
                let (one, zero) = (Vec2::ONE, Vec2::ZERO);
                let look = Surface::of(COVERED, false);
                filled(mesh, WHITE, outer, &holes, one, zero, 0.0, look);
            }
        });
    }
}

/// What covers `level` itself ([`mappie_doc::roofs::of`]). `texel` is the
/// lighting's and `cell` the grid's, in world units; `wall_height` is in
/// cells.
pub fn build_roofs(
    level: &Level,
    grid: &mappie_doc::Grid,
    texel: f32,
    wall_height: f32,
) -> Overhead {
    let mut out = Overhead::default();
    let thick = ROOF_TEXELS * texel / grid.cell_size;
    for c in mappie_doc::roofs::of(level, grid) {
        let height = c.height.cells_with(wall_height);
        out.fill(height, height + thick, &c.loops);
    }
    out
}

/// What of `above`, a level whose floor is `base` cells higher than the one
/// being lit, stands over it: its floors and roofs, its rooms as solid
/// blocks, and its walls and whatever else there blocks light. Added to
/// `out`. `texture_size` as for [`build_occluders`].
pub fn build_level_above(
    out: &mut Overhead,
    above: &Level,
    base: f32,
    grid: &mappie_doc::Grid,
    texel: f32,
    wall_height: f32,
    texture_size: impl Fn(&str) -> Option<UVec2>,
) {
    let thick = FLOOR_CELLS.max(FLOOR_TEXELS * texel / grid.cell_size);
    let standing = mappie_doc::roofs::standing(above, grid);
    out.fill(base, base + thick, &standing.floors);
    out.fill(base, base + wall_height, &standing.rooms);
    for c in &standing.roofs {
        let height = base + c.height.cells_with(wall_height);
        out.fill(height, height + thick, &c.loops);
    }
    let size = |path: &str| texture_size(path).unwrap_or(MISSING_SIZE).as_vec2();
    for w in above.walls.iter().filter(|w| w.blocks.light()) {
        // Doors and windows are left out: what little light they'd let
        // through up there isn't worth the detail.
        out.add(base, base + wall_height, |mesh| {
            wall(mesh, w, &[], size(&w.texture), COVERED);
        });
    }
    for p in above.paths.iter().filter(|p| p.blocks.light()) {
        let top = base + p.height.cells_with(wall_height);
        out.add(base, top, |mesh| {
            path(mesh, TextureKind::Color, p, size(&p.texture), COVERED);
        });
    }
    for o in above.objects.iter().filter(|o| o.blocks.light()) {
        let top = base + o.height.cells_with(wall_height);
        let half = size(&o.texture) * 0.5;
        out.add(base, top, |mesh| {
            let kind = TextureKind::Color;
            mesh.quad(kind, &o.texture, &o.transform, half, o.mirror, COVERED);
        });
    }
}

/// The textures [`build_level_above`] needs loaded, for their sizes and
/// shapes.
pub fn blocking_textures(level: &Level) -> impl Iterator<Item = &str> {
    let walls = level.walls.iter().filter(|w| w.blocks.light());
    let paths = level.paths.iter().filter(|p| p.blocks.light());
    let objects = level.objects.iter().filter(|o| o.blocks.light());
    (walls.map(|w| w.texture.as_str()))
        .chain(paths.map(|p| p.texture.as_str()))
        .chain(objects.map(|o| o.texture.as_str()))
        .filter(|t| !t.is_empty())
}

/// Walls and paths that stop light one way, as lines in world space whose
/// points run so that the side they stop is on the right (y down). Walls
/// are cut where open doors are, as in [`build_occluders`].
pub fn one_way_occluders(level: &Level) -> Vec<Vec<Vec2>> {
    let open: Vec<Portal> = level
        .portals
        .iter()
        .filter(|p| !p.closed)
        .cloned()
        .collect();
    let mut out = Vec::new();
    for w in level.walls.iter().filter(|w| w.blocks.light()) {
        if w.blocked_side.one_way() {
            let gaps = wall_gaps(w, &open);
            for line in crate::vtt::wall_lines(w, &gaps) {
                out.push(blocked_on_right(line, w.blocked_side));
            }
        }
    }
    for p in level.paths.iter().filter(|p| p.blocks.light()) {
        if p.blocked_side.one_way() {
            let mut line = path_centerline(p);
            if p.closed && line.len() > 2 {
                line.push(line[0]);
            }
            out.push(blocked_on_right(line, p.blocked_side));
        }
    }
    out
}

/// How wide a cave's rock band is without a wall texture, in cells.
const PLAIN_CAVE_WALL: f32 = 0.35;
/// How far a cave's floor darkens in from its walls, in cells.
const CAVE_SHADE_REACH: f32 = 0.75;
/// How much of a cave's rock band blocks light, from its middle out.
const CAVE_OCCLUDER_SHARE: f32 = 0.5;
/// The most a cave's edge goes between checks for entrances, in cells.
const CAVE_EDGE_STEP: f32 = 0.125;

/// A level's cave, drawn on the ground under floors and everything else:
/// rock outside it if it's filled, its floor, the floor darkening towards
/// the walls, then the band of rock along its edge, which is left out at
/// entrances.
pub fn build_cave(
    cave: &Cave,
    cell_size: f32,
    texture_size: impl Fn(&str) -> Option<UVec2>,
) -> SceneMesh {
    let size = |path: &str| texture_size(path).unwrap_or(MISSING_SIZE).as_vec2();
    let mut mesh = SceneMesh::default();
    let loops = cave.area.outlines(cell_size);
    if loops.is_empty() {
        return mesh;
    }
    if cave.fill_outside {
        let spacing = cave.area.spacing(cell_size);
        let map = Vec2::new(cave.area.width as f32, cave.area.height as f32) * spacing;
        let t = Transform {
            position: map * 0.5,
            ..Default::default()
        };
        mesh.quad(
            TextureKind::Color,
            WHITE,
            &t,
            map * 0.5,
            false,
            cave.wall_color,
        );
    }
    let floor = cave.texture.as_deref().unwrap_or(WHITE);
    for (outer, holes) in nest(&loops) {
        filled(
            &mut mesh,
            floor,
            outer,
            &holes,
            size(floor),
            Vec2::ZERO,
            0.0,
            Surface::of(cave.ground_color, false),
        );
    }
    let edges = cave_edges(cave, &loops, cell_size);
    if cave.shading > 0.0 {
        let reach = CAVE_SHADE_REACH * cell_size;
        let tint = Color::rgba(
            0,
            0,
            0,
            (cave.shading.clamp(0.0, 1.0) * 255.0).round() as u8,
        );
        for (run, closed) in &edges {
            mesh.strip(
                TextureKind::Color,
                EDGE_SHADE,
                run,
                *closed,
                reach * 2.0,
                cell_size,
                tint,
                &[],
                false,
            );
        }
    }
    let (wall, width, repeat) = cave_wall(cave, cell_size, &size);
    for (run, closed) in &edges {
        mesh.strip(
            TextureKind::Color,
            wall,
            run,
            *closed,
            width,
            repeat,
            cave.wall_color,
            &[],
            false,
        );
    }
    mesh
}

/// What blocks light in a cave: the middle of its rock band, apart from
/// entrances.
pub fn build_cave_occluders(
    cave: &Cave,
    cell_size: f32,
    texture_size: impl Fn(&str) -> Option<UVec2>,
) -> SceneMesh {
    let size = |path: &str| texture_size(path).unwrap_or(MISSING_SIZE).as_vec2();
    let mut mesh = SceneMesh::default();
    if !cave.blocks.light() {
        return mesh;
    }
    let loops = cave.area.outlines(cell_size);
    let (_, width, _) = cave_wall(cave, cell_size, &size);
    let width = (width * CAVE_OCCLUDER_SHARE).max(cell_size * 0.25);
    for (run, closed) in cave_edges(cave, &loops, cell_size) {
        mesh.strip(
            TextureKind::Color,
            WHITE,
            &run,
            closed,
            width,
            cell_size,
            Color::WHITE,
            &[],
            false,
        );
    }
    mesh
}

/// The texture of a cave's rock band, how wide it is and how often it repeats.
fn cave_wall<'a>(
    cave: &'a Cave,
    cell_size: f32,
    size: &impl Fn(&str) -> Vec2,
) -> (&'a str, f32, f32) {
    match cave.wall_texture.as_deref() {
        Some(t) => {
            let s = size(t);
            (t, s.y, s.x)
        }
        None => (WHITE, PLAIN_CAVE_WALL * cell_size, cell_size),
    }
}

/// The parts of a cave's outline that are walls, not entrances, each with
/// whether it goes all the way round.
pub(crate) fn cave_edges(
    cave: &Cave,
    loops: &[Vec<Vec2>],
    cell_size: f32,
) -> Vec<(Vec<Vec2>, bool)> {
    let step = CAVE_EDGE_STEP * cell_size;
    let mut out = Vec::new();
    for ring in loops {
        // Points close enough together that entrances start and end near
        // where they're painted.
        let mut points = Vec::new();
        for (i, &a) in ring.iter().enumerate() {
            let b = ring[(i + 1) % ring.len()];
            let pieces = (a.distance(b) / step).ceil().max(1.0) as usize;
            points.extend((0..pieces).map(|k| a.lerp(b, k as f32 / pieces as f32)));
        }
        let open: Vec<bool> = points
            .iter()
            .map(|&p| cave.is_entrance(p, cell_size))
            .collect();
        let Some(first_open) = open.iter().position(|&o| o) else {
            out.push((points, true));
            continue;
        };
        // Go round from an entrance, so every wall run is in one piece.
        let n = points.len();
        let mut run = Vec::new();
        for k in 1..=n {
            let i = (first_open + k) % n;
            if open[i] {
                if run.len() >= 2 {
                    out.push((std::mem::take(&mut run), false));
                }
                run.clear();
            } else {
                run.push(points[i]);
            }
        }
    }
    out
}

/// Twice the area `ring` encloses, positive one way round, negative the other.
/// Sorts outlines into outer edges, each with the holes inside it. Outer
/// edges all go round the same way as the biggest one; holes the other.
fn nest(loops: &[Vec<Vec2>]) -> Vec<(&[Vec2], Vec<&[Vec2]>)> {
    let areas: Vec<f32> = loops.iter().map(|l| signed_area(l)).collect();
    let Some(biggest) = (0..loops.len()).max_by(|&a, &b| areas[a].abs().total_cmp(&areas[b].abs()))
    else {
        return Vec::new();
    };
    let outward = areas[biggest].signum();
    let mut outers: Vec<(&[Vec2], Vec<&[Vec2]>)> = Vec::new();
    let mut outer_areas = Vec::new();
    for (l, &a) in loops.iter().zip(&areas) {
        if a.signum() == outward {
            outers.push((l, Vec::new()));
            outer_areas.push(a.abs());
        }
    }
    for (l, &a) in loops.iter().zip(&areas) {
        if a.signum() == outward {
            continue;
        }
        // The smallest outer edge around it.
        let around = (0..outers.len())
            .filter(|&i| in_ring(outers[i].0, l[0]))
            .min_by(|&x, &y| outer_areas[x].total_cmp(&outer_areas[y]));
        if let Some(i) = around {
            outers[i].1.push(l);
        }
    }
    outers
}

/// Triangles that fill `outer` but for `holes`: their corners, and three
/// indices into those for each.
pub fn triangles(outer: &[Vec2], holes: &[&[Vec2]]) -> (Vec<Vec2>, Vec<u32>) {
    let points: Vec<Vec2> = outer
        .iter()
        .chain(holes.iter().copied().flatten())
        .copied()
        .collect();
    let mut starts = Vec::new();
    let mut at = outer.len() as u32;
    for h in holes {
        starts.push(at);
        at += h.len() as u32;
    }
    let mut tris: Vec<u32> = Vec::new();
    earcut::Earcut::new().earcut(points.iter().map(|v| [v.x, v.y]), &starts, &mut tris);
    (points, tris)
}

/// How a floor or pattern shows its colour.
#[derive(Clone, Copy)]
struct Surface {
    kind: TextureKind,
    /// [`Vertex::color`] and [`Vertex::recolor`].
    color: [f32; 4],
    recolor: [f32; 4],
}

impl Surface {
    /// `color` all over the art, or if it `recolors`, where it's red. Either
    /// way its alpha fades all of it.
    fn of(color: Color, recolors: bool) -> Self {
        if !recolors {
            return Self {
                kind: TextureKind::Color,
                color: premultiplied(color),
                recolor: [0.0; 4],
            };
        }
        Self {
            kind: TextureKind::Recolored,
            color: premultiplied(Color::rgba(255, 255, 255, color.a)),
            recolor: Color::rgba(color.r, color.g, color.b, 255).to_f32(),
        }
    }
}

/// A polygon with holes filled with `texture`, one texel per world unit,
/// laid from `origin` and turned by `rotation`: areas that share both line
/// up, and moving them moves what's drawn in an area with it.
#[allow(clippy::too_many_arguments)]
fn filled(
    mesh: &mut SceneMesh,
    texture: &str,
    outer: &[Vec2],
    holes: &[&[Vec2]],
    tex_size: Vec2,
    origin: Vec2,
    rotation: f32,
    look: Surface,
) {
    if outer.len() < 3 {
        return;
    }
    let (points, tris) = triangles(outer, holes);
    if tris.is_empty() {
        return;
    }
    mesh.begin(look.kind, texture, Wrap::Repeat);
    let base = mesh.vertices.len() as u32;
    mesh.vertices.extend(points.iter().map(|&pos| Vertex {
        pos: pos.into(),
        uv: (rotate(pos - origin, -rotation) / tex_size).into(),
        color: look.color,
        recolor: look.recolor,
        ..Default::default()
    }));
    mesh.indices.extend(tris.iter().map(|&i| base + i));
    mesh.end();
}

/// [`filled`] with art that's chosen for a floor or pattern, which may be a
/// roof's [`slope`].
#[allow(clippy::too_many_arguments)]
fn laid(
    mesh: &mut SceneMesh,
    texture: &str,
    outer: &[Vec2],
    holes: &[&[Vec2]],
    tex_size: Vec2,
    eaves: Option<Eaves>,
    origin: Vec2,
    rotation: f32,
    look: Surface,
) {
    match eaves {
        Some(eaves) => slope(
            mesh, texture, outer, holes, tex_size, eaves, origin, rotation, look,
        ),
        None => filled(
            mesh, texture, outer, holes, tex_size, origin, rotation, look,
        ),
    }
}

/// How far each copy of a slope's art goes under the one above it past where
/// that one is solid, in texels, so nothing shows between them.
const SLOPE_OVERLAP: f32 = 2.0;

/// A polygon with holes filled with a roof's slope, one texel per world
/// unit. `rotation` is which way the art is turned, so which way is down.
/// Its eaves are along the polygon's lowest edge, wherever that is, and
/// copies go up from there, each over the top of the last. Across, it's laid
/// from `origin`, so slopes side by side line up.
#[allow(clippy::too_many_arguments)]
fn slope(
    mesh: &mut SceneMesh,
    texture: &str,
    outer: &[Vec2],
    holes: &[&[Vec2]],
    tex_size: Vec2,
    eaves: Eaves,
    origin: Vec2,
    rotation: f32,
    look: Surface,
) {
    if outer.len() < 3 {
        return;
    }
    let (points, tris) = triangles(outer, holes);
    if tris.is_empty() {
        return;
    }
    // As the art sees it: x across the slope, y down it.
    let points: Vec<Vec2> = (points.iter())
        .map(|&p| rotate(p - origin, -rotation))
        .collect();
    let (ridge, low) =
        (points.iter()).fold((f32::MAX, f32::MIN), |(a, b), p| (a.min(p.y), b.max(p.y)));
    let step = (eaves.solid - SLOPE_OVERLAP).max(1.0);
    mesh.begin(look.kind, texture, Wrap::RepeatU);
    let lowest = low - eaves.end;
    // As many as it takes to pass the top; far more than any map needs is
    // a shape with something wrong with it.
    let copies = ((lowest - ridge) / step).ceil().clamp(0.0, 10_000.0) as u32 + 1;
    for copy in 0..copies {
        let top = lowest - step * copy as f32;
        for t in tris.chunks_exact(3) {
            let corners = [0, 1, 2].map(|i| points[t[i] as usize]);
            let part = between(&corners, top, top + eaves.end);
            if part.len() < 3 {
                continue;
            }
            let base = mesh.vertices.len() as u32;
            mesh.vertices.extend(part.iter().map(|&p| Vertex {
                pos: (origin + rotate(p, rotation)).into(),
                uv: (Vec2::new(p.x, p.y - top) / tex_size).into(),
                color: look.color,
                recolor: look.recolor,
                ..Default::default()
            }));
            for i in 1..part.len() as u32 - 1 {
                mesh.indices.extend([base, base + i, base + i + 1]);
            }
        }
    }
    mesh.end();
}

/// The part of a convex polygon with `top` <= y <= `bottom`.
fn between(polygon: &[Vec2], top: f32, bottom: f32) -> Vec<Vec2> {
    let cut = |polygon: &[Vec2], at: f32, inside: &dyn Fn(f32) -> bool| {
        let mut out = Vec::with_capacity(polygon.len() + 1);
        for (i, &a) in polygon.iter().enumerate() {
            let b = polygon[(i + 1) % polygon.len()];
            if inside(a.y) {
                out.push(a);
            }
            if inside(a.y) != inside(b.y) {
                // From the same end whichever triangle the edge is cut for,
                // so neighbours meet exactly.
                let (a, b) = if a.y < b.y { (a, b) } else { (b, a) };
                let x = a.x + (b.x - a.x) * ((at - a.y) / (b.y - a.y));
                out.push(Vec2::new(x, at));
            }
        }
        out
    };
    let below_top = cut(polygon, top, &|y| y >= top);
    cut(&below_top, bottom, &|y| y <= bottom)
}

/// Tints are authored in sRGB and the scene is blended in sRGB terms, so
/// they're used as-is.
fn premultiplied(c: Color) -> [f32; 4] {
    let [r, g, b, a] = c.to_f32();
    [r * a, g * a, b * a, a]
}

fn rotate(v: Vec2, angle: f32) -> Vec2 {
    Vec2::from_angle(angle).rotate(v)
}

pub(crate) fn apply(t: &Transform, local: Vec2) -> Vec2 {
    t.position + rotate(local * t.scale, t.rotation)
}

impl SceneMesh {
    /// Adds `other`'s geometry after this mesh's, to draw on top of it.
    pub fn append(&mut self, other: SceneMesh) {
        let (vertices, indices) = (self.vertices.len() as u32, self.indices.len() as u32);
        self.vertices.extend(other.vertices);
        self.indices
            .extend(other.indices.iter().map(|i| i + vertices));
        self.batches
            .extend(other.batches.into_iter().map(|b| Batch {
                indices: b.indices.start + indices..b.indices.end + indices,
                ..b
            }));
    }

    /// Starts geometry for `texture`, merging with the previous batch if possible.
    fn begin(&mut self, kind: TextureKind, texture: &str, wrap: Wrap) {
        let at = self.indices.len() as u32;
        match self.batches.last_mut() {
            Some(b)
                if b.kind == kind
                    && b.texture == texture
                    && b.wrap == wrap
                    && b.indices.end == at => {}
            _ => self.batches.push(Batch {
                kind,
                texture: texture.to_owned(),
                wrap,
                indices: at..at,
            }),
        }
    }

    fn end(&mut self) {
        let end = self.indices.len() as u32;
        if let Some(b) = self.batches.last_mut() {
            b.indices.end = end;
        }
    }

    /// A sprite centered on the transform, `half` its unscaled half-size.
    pub(crate) fn quad(
        &mut self,
        kind: TextureKind,
        texture: &str,
        t: &Transform,
        half: Vec2,
        mirror: bool,
        tint: Color,
    ) {
        self.padded_quad(kind, texture, t, half, Vec2::ZERO, mirror, tint);
    }

    /// [`Self::quad`] with `pad` (unscaled) more all round, past the
    /// texture's edges.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn padded_quad(
        &mut self,
        kind: TextureKind,
        texture: &str,
        t: &Transform,
        half: Vec2,
        pad: Vec2,
        mirror: bool,
        tint: Color,
    ) {
        self.begin(kind, texture, Wrap::Clamp);
        let base = self.vertices.len() as u32;
        let color = premultiplied(tint);
        let out = (half + pad) / half.max(Vec2::splat(1e-6));
        for corner in [
            Vec2::new(-1.0, -1.0),
            Vec2::new(1.0, -1.0),
            Vec2::new(1.0, 1.0),
            Vec2::new(-1.0, 1.0),
        ] {
            let uv = (corner * out + 1.0) * 0.5;
            let u = if mirror { 1.0 - uv.x } else { uv.x };
            self.vertices.push(Vertex {
                pos: apply(t, corner * (half + pad)).into(),
                uv: [u, uv.y],
                color,
                ..Default::default()
            });
        }
        self.indices.extend([0, 1, 2, 0, 2, 3].map(|i| base + i));
        self.end();
    }

    /// The shade of a stack of paths, which is drawn beforehand
    /// ([`path_shadows::PathShadows`]), over all it can reach.
    fn lay_shade(&mut self, stack: &path_shadows::Stack) {
        self.begin(TextureKind::PathShade(stack.mask()), "", Wrap::Clamp);
        let base = self.vertices.len() as u32;
        let (lo, hi) = (stack.lo, stack.hi);
        for pos in [lo, Vec2::new(hi.x, lo.y), hi, Vec2::new(lo.x, hi.y)] {
            self.vertices.push(Vertex {
                pos: pos.into(),
                color: stack.channel(),
                ..Default::default()
            });
        }
        self.indices.extend([0, 1, 2, 0, 2, 3].map(|i| base + i));
        self.end();
    }

    /// A drop shadow cast along `cast` (world units) from an object with
    /// transform `t`: its blurred silhouette (`half` the padded size)
    /// smeared from under the object to `cast` away. The quad covers the
    /// whole smear; the shader takes the most of the silhouette along it
    /// (`Vertex::rule`, see `fs_main`).
    #[allow(clippy::too_many_arguments)]
    fn smeared_shadow(
        &mut self,
        kind: TextureKind,
        texture: &str,
        t: &Transform,
        half: Vec2,
        mirror: bool,
        cast: Vec2,
        tint: Color,
    ) {
        let scale = Vec2::new(
            if t.scale.x.abs() > 1e-6 {
                t.scale.x
            } else {
                1e-6
            },
            if t.scale.y.abs() > 1e-6 {
                t.scale.y
            } else {
                1e-6
            },
        );
        // The smear in the object's own units, and as texture coordinates.
        let local = rotate(cast, -t.rotation) / scale;
        let mut smear = local / (2.0 * half);
        if mirror {
            smear.x = -smear.x;
        }
        let lo = -half + local.min(Vec2::ZERO);
        let hi = half + local.max(Vec2::ZERO);
        self.begin(kind, texture, Wrap::Clamp);
        let base = self.vertices.len() as u32;
        let color = premultiplied(tint);
        for corner in [
            Vec2::new(lo.x, lo.y),
            Vec2::new(hi.x, lo.y),
            Vec2::new(hi.x, hi.y),
            Vec2::new(lo.x, hi.y),
        ] {
            let mut uv = (corner / half + 1.0) * 0.5;
            if mirror {
                uv.x = 1.0 - uv.x;
            }
            self.vertices.push(Vertex {
                pos: apply(t, corner).into(),
                uv: uv.into(),
                color,
                rule: [smear.x, smear.y, 0.0, 1.0],
                ..Default::default()
            });
        }
        self.indices.extend([0, 1, 2, 0, 2, 3].map(|i| base + i));
        self.end();
    }

    /// A ribbon along `points`: `u` runs along the length (one repeat every
    /// `repeat_len` world units), `v` goes 0..1 across `width`. `gaps` are
    /// sorted, non-overlapping `(start, end)` distances along the ribbon that
    /// are left open (e.g. for doors); they get square ends, not miters.
    #[allow(clippy::too_many_arguments)]
    fn strip(
        &mut self,
        kind: TextureKind,
        texture: &str,
        points: &[Vec2],
        closed: bool,
        width: f32,
        repeat_len: f32,
        tint: Color,
        gaps: &[(f32, f32)],
        bevel: bool,
    ) {
        let mut pts: Vec<Vec2> = points.to_vec();
        pts.dedup_by(|a, b| a.distance_squared(*b) < 1e-6);
        if closed && pts.len() > 2 && pts[0].distance_squared(pts[pts.len() - 1]) > 1e-6 {
            pts.push(pts[0]);
        }
        if pts.len() < 2 {
            return;
        }
        self.begin(kind, texture, Wrap::RepeatU);
        let color = premultiplied(tint);
        let half = width * 0.5;
        let n = pts.len();
        let looped = closed && n > 3;

        // Each joint's edge-vertex offsets from the centerline, for the
        // segment ending there and the one starting there, as (v = 0 side,
        // v = 1 side). Mitered joints share one offset; beveled ones keep the
        // miter on the inside of the turn but end each segment square on the
        // outside, and fill the outer corner with a triangle.
        let mut ends = vec![[Vec2::ZERO; 2]; n];
        let mut starts = vec![[Vec2::ZERO; 2]; n];
        let mut bevels: Vec<Option<(usize, usize)>> = vec![None; n];
        for i in 0..n {
            // Incoming/outgoing directions; at loop seams use the wrap-around neighbor.
            let prev = if i > 0 {
                Some(pts[i - 1])
            } else if looped {
                Some(pts[n - 2])
            } else {
                None
            };
            let next = if i + 1 < n {
                Some(pts[i + 1])
            } else if looped {
                Some(pts[1])
            } else {
                None
            };
            let d_in = prev.map(|p| (pts[i] - p).normalize_or_zero());
            let d_out = next.map(|q| (q - pts[i]).normalize_or_zero());
            let miter = match (d_in, d_out) {
                (Some(a), Some(b)) => {
                    let normal = (a + b).normalize_or(b).perp();
                    // Lengthen the offset at corners so edges stay parallel,
                    // capped so sharp angles don't spike.
                    normal * half / normal.dot(b.perp()).max(0.25)
                }
                (Some(d), None) | (None, Some(d)) => d.perp() * half,
                (None, None) => Vec2::Y * half,
            };
            ends[i] = [-miter, miter];
            starts[i] = [-miter, miter];
            let (Some(a), Some(b)) = (d_in, d_out) else {
                continue;
            };
            let turn = a.perp_dot(b);
            if !bevel || turn.abs() < 1e-3 {
                continue;
            }
            // Turning toward the v = 1 side puts the outside on the v = 0 side.
            let (outer, inner) = if turn > 0.0 { (0, 1) } else { (1, 0) };
            let sign = if outer == 0 { -1.0 } else { 1.0 };
            ends[i][outer] = a.perp() * half * sign;
            starts[i][outer] = b.perp() * half * sign;
            bevels[i] = Some((outer, inner));
        }
        // Where a bend is tighter than the strip is wide, the inside edge
        // doubles back on itself; trim each such loop to the point where the
        // edge crosses itself, so the inside of the bend doesn't pile up.
        for side in 0..2 {
            trim_edge_loops(&pts, &mut starts, &mut ends, side);
        }
        let corners: Vec<Option<[(Vec2, f32); 3]>> = (0..n)
            .map(|i| {
                let (outer, inner) = bevels[i]?;
                Some([
                    (pts[i] + ends[i][inner], inner as f32),
                    (pts[i] + ends[i][outer], outer as f32),
                    (pts[i] + starts[i][outer], outer as f32),
                ])
            })
            .collect();

        // Each segment gets its own vertices: both edges plus the centerline,
        // so the two halves of the strip stay independent when one side is
        // trimmed. `u` is distance along the segment's direction, so mitered
        // (trapezoid) ends cut the texture cleanly instead of shearing it
        // across the quad's diagonal.
        let mut length = 0.0;
        for i in 0..n - 1 {
            let (a, b) = (pts[i], pts[i + 1]);
            let seg_len = a.distance(b);
            let dir = (b - a) / seg_len.max(1e-6);
            let square = dir.perp() * half;
            let vertex = |p: Vec2, v: f32| Vertex {
                pos: p.into(),
                uv: [(length + (p - a).dot(dir)) / repeat_len, v],
                color,
                ..Default::default()
            };
            for (d0, d1) in subtract_gaps(length, length + seg_len, gaps) {
                let (d0, d1) = (d0 - length, d1 - length);
                // Joints keep their shape; cuts at a gap are square.
                let at_start = d0 <= GAP_EPSILON;
                let start = if at_start {
                    starts[i]
                } else {
                    [-square, square]
                };
                let end = if d1 >= seg_len - GAP_EPSILON {
                    ends[i + 1]
                } else {
                    [-square, square]
                };
                let (p0, p1) = (a + dir * d0, a + dir * d1);
                let base = self.vertices.len() as u32;
                for (p, v) in [
                    (p0 + start[0], 0.0),
                    (p0, 0.5),
                    (p0 + start[1], 1.0),
                    (p1 + end[0], 0.0),
                    (p1, 0.5),
                    (p1 + end[1], 1.0),
                ] {
                    self.vertices.push(vertex(p, v));
                }
                self.indices
                    .extend([0, 1, 4, 0, 4, 3, 1, 2, 5, 1, 5, 4].map(|k| base + k));
                // A bevel's corner continues the texture of the segment leaving it.
                if let (true, Some(corner)) = (at_start, corners[i]) {
                    let base = self.vertices.len() as u32;
                    self.vertices.extend(corner.map(|(p, v)| vertex(p, v)));
                    self.indices.extend([base, base + 1, base + 2]);
                }
            }
            length += seg_len;
        }
        self.end();
    }
}

/// How many segments ahead to look for an edge crossing back over itself.
/// Covers the tightest smoothed bends (several subdivided path segments).
const EDGE_LOOP_WINDOW: usize = 4 * PATH_SUBDIVISIONS;

/// Collapses loops in one edge (`side`) of a strip. Segment `i`'s edge runs
/// from `pts[i] + starts[i][side]` to `pts[i + 1] + ends[i + 1][side]`. When
/// two edges cross, everything between them folded back on itself, so it
/// all moves to the crossing point, unless the line itself loops round and
/// crosses there ([`goes_round`]).
fn trim_edge_loops(pts: &[Vec2], starts: &mut [[Vec2; 2]], ends: &mut [[Vec2; 2]], side: usize) {
    let segments = pts.len() - 1;
    let edge = |starts: &[[Vec2; 2]], ends: &[[Vec2; 2]], i: usize| {
        (pts[i] + starts[i][side], pts[i + 1] + ends[i + 1][side])
    };
    let mut i = 0;
    while i < segments {
        let (a0, a1) = edge(starts, ends, i);
        // The farthest crossing wins, so nested folds collapse in one go.
        let crossing = (i + 2..segments.min(i + 2 + EDGE_LOOP_WINDOW))
            .rev()
            .find_map(|j| {
                let (b0, b1) = edge(starts, ends, j);
                let x = segment_intersection(a0, a1, b0, b1)?;
                let between = (i + 1..j).flat_map(|k| <[Vec2; 2]>::from(edge(starts, ends, k)));
                let round: Vec<Vec2> = std::iter::once(x).chain(between).collect();
                (!goes_round(&pts[i..=j + 1], &round)).then_some((j, x))
            });
        let Some((j, x)) = crossing else {
            i += 1;
            continue;
        };
        ends[i + 1][side] = x - pts[i + 1];
        for k in i + 1..j {
            starts[k][side] = x - pts[k];
            ends[k + 1][side] = x - pts[k + 1];
        }
        starts[j][side] = x - pts[j];
        i = j;
    }
    // A bend so tight that nothing straight surrounds it flips its edge over
    // without crossing it; collapse each backwards run to a point instead.
    let backwards = |starts: &[[Vec2; 2]], ends: &[[Vec2; 2]], i: usize| {
        let (e0, e1) = edge(starts, ends, i);
        (e1 - e0).dot(pts[i + 1] - pts[i]) < 0.0
    };
    let mut i = 0;
    while i < segments {
        if !backwards(starts, ends, i) {
            i += 1;
            continue;
        }
        let mut j = i;
        while j + 1 < segments && backwards(starts, ends, j + 1) {
            j += 1;
        }
        let x = (edge(starts, ends, i).0 + edge(starts, ends, j).1) * 0.5;
        for k in i..=j {
            starts[k][side] = x - pts[k];
            ends[k + 1][side] = x - pts[k + 1];
        }
        if i > 0 {
            ends[i][side] = x - pts[i];
        }
        if j + 1 < segments {
            starts[j + 1][side] = x - pts[j + 1];
        }
        i = j + 1;
    }
}

/// Whether `edge`, a closed loop in one edge of the strip along `line`, is
/// there because the line loops round too, rather than because it bends
/// tighter than the strip is wide. A loop takes more than half a turn to
/// come back across itself, and its edges go round the way it does; a fold's
/// go round backwards.
fn goes_round(line: &[Vec2], edge: &[Vec2]) -> bool {
    let turn: f32 = line
        .windows(3)
        .map(|p| (p[1] - p[0]).angle_to(p[2] - p[1]))
        .sum();
    turn.abs() > std::f32::consts::PI && signed_area(edge) * turn > 0.0
}

/// Where segments `a0..a1` and `b0..b1` cross strictly inside both, if they
/// do. Touching at an end (e.g. a closed strip's seam) doesn't count.
fn segment_intersection(a0: Vec2, a1: Vec2, b0: Vec2, b1: Vec2) -> Option<Vec2> {
    const EPS: f32 = 1e-4;
    let (da, db) = (a1 - a0, b1 - b0);
    let denom = da.perp_dot(db);
    if denom.abs() < 1e-9 {
        return None;
    }
    let t = (b0 - a0).perp_dot(db) / denom;
    let u = (b0 - a0).perp_dot(da) / denom;
    let inside = |x: f32| (EPS..=1.0 - EPS).contains(&x);
    (inside(t) && inside(u)).then(|| a0 + da * t)
}

/// A tiled area. Simple tilesets repeat at one texel per unit from the
/// area's origin, so areas that share an origin line up.
fn tiles(mesh: &mut SceneMesh, t: &Tiles, tex_size: Vec2, eaves: Option<Eaves>, look: Surface) {
    if Tiles::is_smart(&t.tileset) {
        return;
    }
    let holes: Vec<&[Vec2]> = t.holes.iter().map(Vec::as_slice).collect();
    laid(
        mesh, &t.tileset, &t.outline, &holes, tex_size, eaves, t.origin, t.rotation, look,
    );
}

/// A pattern's tiles are laid from its position and turned with it, so
/// they move with the pattern.
fn pattern(mesh: &mut SceneMesh, p: &Pattern, tex_size: Vec2, eaves: Option<Eaves>, look: Surface) {
    let t = &p.transform;
    laid(
        mesh,
        &p.texture,
        &p.outline(),
        &[],
        tex_size,
        eaves,
        t.position,
        t.rotation,
        look,
    );
}

/// `points`, a wall's or path's line in the order its points were drawn,
/// running so that the side `side` stops is on the right (y down). Lines
/// that block both ways keep their order.
pub fn blocked_on_right(mut points: Vec<Vec2>, side: BlockedSide) -> Vec<Vec2> {
    if side == BlockedSide::Left {
        points.reverse();
    }
    points
}

fn path(mesh: &mut SceneMesh, kind: TextureKind, p: &PathElement, tex_size: Vec2, color: Color) {
    let pts = path_centerline(p);
    // The texture's height spans the path width; keep its aspect along the length.
    let repeat_len = tex_size.x * (p.width / tex_size.y);
    mesh.strip(
        kind,
        &p.texture,
        &pts,
        p.closed,
        p.width,
        repeat_len,
        color,
        &[],
        false,
    );
}

/// Distance along `w` at the start of each of its segments, and at the end
/// of the last, in the point order that portal attachments refer to.
pub(crate) fn wall_distances(w: &Wall) -> Vec<f32> {
    let mut seg_start = vec![0.0];
    if w.points.len() < 2 {
        return seg_start;
    }
    let segments = w.points.len() - 1 + usize::from(w.closed && w.points.len() > 2);
    for i in 0..segments {
        let (a, b) = (w.points[i], w.points[(i + 1) % w.points.len()]);
        seg_start.push(seg_start[i] + a.distance(b));
    }
    seg_start
}

/// Where `portals` in `w` open it, as distances along it: sorted, with
/// overlapping ones merged.
pub(crate) fn wall_gaps(w: &Wall, portals: &[Portal]) -> Vec<(f32, f32)> {
    let seg_start = wall_distances(w);
    let segments = seg_start.len() - 1;
    let mut gaps: Vec<(f32, f32)> = portals
        .iter()
        .filter_map(|p| {
            let at = p.wall.filter(|at| at.wall == w.id)?;
            let i = at.segment as usize;
            if i >= segments {
                return None;
            }
            let center = seg_start[i] + (seg_start[i + 1] - seg_start[i]) * at.t;
            Some((center - p.radius, center + p.radius))
        })
        .collect();
    gaps.sort_by(|a, b| a.0.total_cmp(&b.0));
    // Merge overlapping openings.
    let mut merged: Vec<(f32, f32)> = Vec::with_capacity(gaps.len());
    for g in gaps {
        match merged.last_mut() {
            Some(last) if g.0 <= last.1 => last.1 = last.1.max(g.1),
            _ => merged.push(g),
        }
    }
    merged
}

/// `p`'s picture where it stands, turned the way it faces.
pub(crate) fn portal(mesh: &mut SceneMesh, p: &Portal, tex_size: Vec2) {
    let mut t = p.transform;
    if let Some(dir) = p.direction {
        t.rotation = dir.y.atan2(dir.x);
    }
    let kind = TextureKind::Color;
    mesh.quad(kind, &p.texture, &t, tex_size * 0.5, false, Color::WHITE);
}

fn wall(mesh: &mut SceneMesh, w: &Wall, portals: &[Portal], tex_size: Vec2, color: Color) {
    if w.points.len() < 2 {
        return;
    }
    let merged = wall_gaps(w, portals);
    // Walls draw at the texture's native thickness, repeating along their length.
    mesh.strip(
        TextureKind::Color,
        &w.texture,
        &w.points,
        w.closed,
        tex_size.y,
        tex_size.x,
        color,
        &merged,
        w.joint == WALL_JOINT_BEVEL,
    );
}

/// Parts of `start..end` not covered by `gaps` (sorted, non-overlapping).
pub(crate) fn subtract_gaps(start: f32, end: f32, gaps: &[(f32, f32)]) -> Vec<(f32, f32)> {
    let mut out = Vec::new();
    let mut cursor = start;
    for &(g0, g1) in gaps {
        if g1 <= cursor || g0 >= end {
            continue;
        }
        if g0 > cursor + GAP_EPSILON {
            out.push((cursor, g0));
        }
        cursor = cursor.max(g1);
    }
    if end > cursor + GAP_EPSILON {
        out.push((cursor, end));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use mappie_doc::Blocks;
    use mappie_doc::curve::smooth_curve;

    const NO_SHADOW: DropShadow = DropShadow {
        enabled: false,
        color: Color::BLACK,
        offset: Vec2::ZERO,
        blur: 0.0,
    };

    fn object(texture: &str, layer: i32, x: f32) -> Object {
        Object {
            in_water: false,
            wiggle: 0.0,
            glow: Default::default(),
            id: 0,
            transform: Transform {
                position: Vec2::new(x, 0.0),
                ..Default::default()
            },
            mirror: false,
            texture: texture.into(),
            layer,
            shadow: false,
            blocks: Blocks::None,
            custom_color: None,
            height: Default::default(),
        }
    }

    #[test]
    fn objects_sort_by_layer_and_batch_by_texture() {
        let level = Level {
            objects: vec![
                object("b", 200, 0.0),
                object("a", 100, 0.0),
                object("a", 100, 10.0),
            ],
            ..Default::default()
        };
        let mesh = build_level(&level, 256.0, &NO_SHADOW, |_| Some(UVec2::new(100, 50)));
        assert_eq!(mesh.vertices.len(), 12);
        let batches: Vec<_> = mesh
            .batches
            .iter()
            .map(|b| (b.texture.as_str(), b.indices.clone()))
            .collect();
        assert_eq!(batches, [("a", 0..12), ("b", 12..18)]);
        // Quad is texture-sized and centered.
        assert_eq!(mesh.vertices[0].pos, [-50.0, -25.0]);
        assert_eq!(mesh.vertices[2].pos, [50.0, 25.0]);
    }

    #[test]
    fn mirror_and_rotation() {
        let mut o = object("a", 0, 0.0);
        o.mirror = true;
        o.transform.rotation = std::f32::consts::FRAC_PI_2;
        let level = Level {
            objects: vec![o],
            ..Default::default()
        };
        let mesh = build_level(&level, 256.0, &NO_SHADOW, |_| Some(UVec2::new(100, 50)));
        assert_eq!(mesh.vertices[0].uv, [1.0, 0.0]);
        // (-50, -25) rotated 90° clockwise (y down) -> (25, -50).
        let p = Vec2::from(mesh.vertices[0].pos);
        assert!(p.distance(Vec2::new(25.0, -50.0)) < 1e-4, "{p}");
    }

    #[test]
    fn shadows_go_under_their_layer() {
        let mut a = object("a", 100, 0.0);
        a.shadow = true;
        let b = object("b", 100, 300.0); // no shadow
        let mut c = object("c", 200, 0.0);
        c.shadow = true;
        let level = Level {
            objects: vec![a, b, c],
            ..Default::default()
        };
        let shadow = DropShadow {
            enabled: true,
            color: Color::rgba(0, 0, 0, 128),
            offset: Vec2::new(5.0, 10.0),
            blur: 20.0,
        };
        let mesh = build_level(&level, 256.0, &shadow, |_| Some(UVec2::new(100, 50)));
        let order: Vec<_> = mesh
            .batches
            .iter()
            .map(|b| (b.kind, b.texture.as_str()))
            .collect();
        let s = TextureKind::Shadow(20);
        let c_ = TextureKind::Color;
        assert_eq!(order, [(s, "a"), (c_, "a"), (c_, "b"), (s, "c"), (c_, "c")]);
        // Padded by the blur radius and offset.
        assert_eq!(
            mesh.vertices[0].pos,
            [-50.0 - 20.0 + 5.0, -25.0 - 20.0 + 10.0]
        );
        assert_eq!(mesh.vertices[0].color[3], 128.0 / 255.0);

        let off = DropShadow {
            enabled: false,
            ..shadow
        };
        assert_eq!(build_level(&level, 256.0, &off, |_| None).batches.len(), 3);
    }

    #[test]
    fn shadows_smear_away_from_the_sun() {
        let mut a = object("a", 100, 0.0);
        a.shadow = true;
        // Turned a quarter: its own x runs down the map.
        a.transform.rotation = std::f32::consts::FRAC_PI_2;
        let mut level = Level {
            objects: vec![a],
            ..Default::default()
        };
        level.sun.enabled = true;
        level.sun.direction = 270.0;
        level.sun.angle = 45.0;
        let shadow = DropShadow {
            enabled: true,
            color: Color::rgba(0, 0, 0, 128),
            offset: Vec2::new(0.0, 30.0),
            blur: 20.0,
        };
        let mesh = build_level(&level, 256.0, &shadow, |_| Some(UVec2::new(100, 50)));
        assert_eq!(mesh.batches[0].kind, TextureKind::Shadow(20));
        let quad = &mesh.vertices[..4];
        // The sun's in the west, so the shadow runs 30 east (as far as the
        // offset at 45°): the quad covers the silhouette (padded 20) from
        // under the object to there. Turned, its 50 high is across the map.
        let xs: Vec<f32> = quad.iter().map(|v| v.pos[0]).collect();
        let (lo, hi) = (
            xs.iter().copied().fold(f32::MAX, f32::min),
            xs.iter().copied().fold(f32::MIN, f32::max),
        );
        assert!(
            (lo + 45.0).abs() < 1e-3 && (hi - 75.0).abs() < 1e-3,
            "{xs:?}"
        );
        // The smear, in the texture's coordinates: the object's own -y,
        // over the padded 90 high.
        for v in quad {
            assert!(v.rule[3] == 1.0, "marked as smeared");
            assert!(
                v.rule[0].abs() < 1e-5 && (v.rule[1] + 30.0 / 90.0).abs() < 1e-5,
                "{:?}",
                v.rule
            );
        }
        // Sunk to the horizon, it's longer.
        level.sun.angle = 10.0;
        let mesh = build_level(&level, 256.0, &shadow, |_| Some(UVec2::new(100, 50)));
        let far = mesh.vertices[..4]
            .iter()
            .map(|v| v.pos[0])
            .fold(f32::MIN, f32::max);
        assert!(
            (far - 45.0 - 30.0 / 10f32.to_radians().tan()).abs() < 1e-2,
            "{far}"
        );
    }

    #[test]
    fn tiles_fill_their_outline_around_holes() {
        let square = |min: f32, max: f32| {
            vec![
                Vec2::splat(min),
                Vec2::new(max, min),
                Vec2::splat(max),
                Vec2::new(min, max),
            ]
        };
        let area = |tileset: &str, origin: Vec2| Tiles {
            id: 1,
            outline: square(0.0, 512.0),
            holes: vec![square(128.0, 256.0)],
            tileset: tileset.into(),
            color: Color::WHITE,
            origin,
            rotation: 0.0,
            wall: None,
        };
        let level = Level {
            tiles: vec![
                area("res://textures/tilesets/smart/wood.png", Vec2::ZERO),
                area("simple", Vec2::new(64.0, 0.0)),
            ],
            ..Default::default()
        };
        let mesh = build_level(&level, 256.0, &NO_SHADOW, |_| Some(UVec2::new(512, 512)));
        let area = |b: &Batch| -> f32 {
            mesh.indices[b.indices.start as usize..b.indices.end as usize]
                .chunks_exact(3)
                .map(|t| {
                    let [a, b, c] = [0, 1, 2].map(|k| Vec2::from(mesh.vertices[t[k] as usize].pos));
                    (b - a).perp_dot(c - a).abs() / 2.0
                })
                .sum()
        };
        let batches: Vec<_> = mesh
            .batches
            .iter()
            .map(|b| (b.texture.as_str(), area(b), b.wrap))
            .collect();
        // The smart tileset is skipped.
        assert_eq!(
            batches,
            [("simple", 512.0 * 512.0 - 128.0 * 128.0, Wrap::Repeat)]
        );
        // The pattern starts at the origin.
        for v in &mesh.vertices {
            assert_eq!(
                Vec2::from(v.uv) * 512.0,
                Vec2::from(v.pos) - Vec2::new(64.0, 0.0)
            );
        }
    }

    #[test]
    fn occluders_are_walls_and_light_blockers() {
        let mut blocker = object("pillar", 0, 0.0);
        blocker.blocks = Blocks::LightAndVision;
        let level = Level {
            objects: vec![object("crate", 0, 0.0), blocker],
            walls: vec![Wall {
                id: 1,
                points: vec![Vec2::ZERO, Vec2::new(200.0, 0.0)],
                closed: false,
                texture: "wall".into(),
                color: Color::WHITE,
                kind: 0,
                joint: 0,
                normalize_uv: false,
                shadow: false,
                blocks: Blocks::LightAndVision,
                blocked_side: Default::default(),
            }],
            ..Default::default()
        };
        let portal = |texture: &str, closed, wall: bool| Portal {
            id: 9,
            transform: Transform::default(),
            direction: None,
            texture: texture.into(),
            radius: 20.0,
            closed,
            kind: None,
            wall: wall.then_some(WallAttachment {
                wall: 1,
                segment: 0,
                t: 0.5,
            }),
        };
        let mut level = Level {
            portals: vec![portal("door", true, true), portal("gate", true, false)],
            ..level
        };
        let batches = |level: &Level| -> Vec<(String, usize)> {
            build_occluders(level, 8.0, |_| Some(UVec2::new(64, 20)), |_| None)
                .batches
                .iter()
                .map(|b| (b.texture.clone(), b.indices.len()))
                .collect()
        };
        // A closed door whose picture has nothing solid leaves its wall whole; a
        // closed freestanding portal blocks too.
        let expected = [("wall", 12), ("gate", 6), ("pillar", 6)];
        assert_eq!(batches(&level), expected.map(|(t, n)| (t.to_owned(), n)));
        // An open door lets light through.
        level.portals[0].closed = false;
        assert_eq!(batches(&level)[0], ("wall".to_owned(), 24));
        // A wall can be made to let light through.
        level.walls[0].blocks = Blocks::None;
        assert_eq!(batches(&level)[0].0, "gate");
    }

    #[test]
    fn closed_doors_block_light_as_thick_as_they_are_drawn() {
        // A door 128 wide and 64 tall, solid from row 16 to 32: 8 above its
        // middle. Its wall, 100 thick, runs right and then down.
        let door = |segment, t, direction| Portal {
            id: 9,
            transform: Transform::default(),
            direction: Some(direction),
            texture: "door".into(),
            radius: 64.0,
            closed: true,
            kind: None,
            wall: Some(WallAttachment {
                wall: 1,
                segment,
                t,
            }),
        };
        let mut level = Level {
            walls: vec![Wall {
                id: 1,
                points: vec![Vec2::ZERO, Vec2::new(400.0, 0.0), Vec2::new(400.0, 400.0)],
                closed: false,
                texture: "wall".into(),
                color: Color::WHITE,
                kind: 0,
                joint: 0,
                normalize_uv: false,
                shadow: false,
                blocks: Blocks::LightAndVision,
                blocked_side: Default::default(),
            }],
            ..Default::default()
        };
        // The corners of the bar across the opening, if there is one.
        let bar = |level: &Level, texel: f32| -> Option<(Vec2, Vec2)> {
            let size = |t: &str| Some(UVec2::new(128, if t == "wall" { 100 } else { 64 }));
            let mesh = build_occluders(level, texel, size, |_| Some((0.25, 0.5)));
            let batch = mesh.batches.iter().find(|b| b.texture == WHITE)?;
            // The door's own picture blocks too.
            assert!(mesh.batches.iter().any(|b| b.texture == "door"));
            let at = |i: &u32| Vec2::from(mesh.vertices[*i as usize].pos);
            let corners = || mesh.indices[batch.indices.start as usize..][..6].iter();
            Some((
                corners().map(at).reduce(Vec2::min)?.round(),
                corners().map(at).reduce(Vec2::max)?.round(),
            ))
        };
        let v = Vec2::new;
        level.portals = vec![door(0, 0.5, v(1.0, 0.0))];
        assert_eq!(bar(&level, 8.0), Some((v(135.0, -16.0), v(265.0, 0.0))));
        // Turned around, its solid part is on the other side.
        level.portals = vec![door(0, 0.5, v(-1.0, 0.0))];
        assert_eq!(bar(&level, 8.0), Some((v(135.0, 0.0), v(265.0, 16.0))));
        // Down the second side.
        level.portals = vec![door(1, 0.5, v(0.0, 1.0))];
        assert_eq!(bar(&level, 8.0), Some((v(400.0, 135.0), v(416.0, 265.0))));
        // Where the lighting is coarse it's thick enough to show up there,
        // but no thicker than its wall.
        level.portals = vec![door(0, 0.5, v(1.0, 0.0))];
        assert_eq!(bar(&level, 20.0), Some((v(135.0, -23.0), v(265.0, 7.0))));
        assert_eq!(bar(&level, 400.0), Some((v(135.0, -58.0), v(265.0, 42.0))));
        // An opening round the corner leaves the wall whole.
        level.portals = vec![door(0, 0.95, v(1.0, 0.0))];
        assert_eq!(bar(&level, 8.0), None);
    }

    #[test]
    fn heights_are_told_apart_up_to_a_few_each_side_of_the_walls() {
        let blocker = |i: usize, height: Height| {
            let mut o = object("crate", 0, i as f32);
            o.id = i as u64;
            o.blocks = Blocks::LightAndVision;
            o.height = height;
            o
        };
        let cells = [
            0.2, 0.4, 0.5, 1.0, 1.3, 1.4, 2.0, 2.0, 2.5, 3.0, 6.0, 8.0, 10.0,
        ];
        let mut level = Level {
            objects: cells
                .iter()
                .enumerate()
                .map(|(i, &c)| blocker(i, Height::Cells(c)))
                .collect(),
            ..Default::default()
        };
        level.objects.push(blocker(20, Height::Full));
        // Not counted: what doesn't block light.
        let mut see_through = blocker(21, Height::Cells(0.7));
        see_through.blocks = Blocks::Vision;
        level.objects.push(see_through);
        let classes = HeightClasses::of(&level, 2.5);
        // In sixteenths of a cell; seven lower than the walls are one too
        // many, so the higher of the closest two (1.3125 and 1.375) goes.
        // As tall as the walls counts as them.
        assert_eq!(classes.low, [2.0, 1.3125, 1.0, 0.5, 0.375, 0.1875]);
        // Four taller: the higher of 6 and 8 and of 8 and 10 are as close,
        // and the first goes.
        assert_eq!(classes.tall, [3.0, 6.0, 10.0]);
        assert_eq!(classes.tallest(), 10.0);
        // Walls higher, and what was taller is lower.
        let classes = HeightClasses::of(&level, 12.0);
        assert_eq!(classes.low.len(), MAX_LOW_HEIGHTS);
        assert!(classes.tall.is_empty());
        assert_eq!(classes.tallest(), 10.0);
        assert_eq!(HeightClasses::of(&Level::default(), 2.5).tallest(), 0.0);

        assert_eq!(occluder_color(Height::Full), Color::WHITE);
        assert_eq!(
            occluder_color(Height::Cells(0.75)),
            Color::rgba(0, 0, 12, 255)
        );
        assert_eq!(occluder_color(Height::Cells(100.0)).b, 255);
    }

    #[test]
    fn paths_block_light_when_asked() {
        let fence = PathElement {
            shadow: None,
            glow: Default::default(),
            id: 1,
            transform: Transform::default(),
            points: vec![Vec2::ZERO, Vec2::new(200.0, 0.0)],
            closed: false,
            smoothness: 0.0,
            texture: "fence".into(),
            width: 40.0,
            layer: 0,
            fade_in: false,
            fade_out: false,
            grow: false,
            shrink: false,
            blocks: Blocks::None,
            blocked_side: Default::default(),
            height: Default::default(),
        };
        let mut level = Level {
            paths: vec![fence],
            ..Default::default()
        };
        let occluders =
            |level: &Level| build_occluders(level, 8.0, |_| Some(UVec2::new(64, 20)), |_| None);
        assert!(occluders(&level).batches.is_empty());
        // Blocking only vision lets light through.
        level.paths[0].blocks = Blocks::Vision;
        assert!(occluders(&level).batches.is_empty());
        level.paths[0].blocks = Blocks::LightAndVision;
        assert_eq!(occluders(&level).batches[0].texture, "fence");
    }

    #[test]
    fn missing_textures_still_draw() {
        let level = Level {
            objects: vec![object("gone", 0, 0.0)],
            ..Default::default()
        };
        let mesh = build_level(&level, 256.0, &NO_SHADOW, |_| None);
        assert_eq!(mesh.vertices[2].pos, [128.0, 128.0]);
    }

    #[test]
    fn straight_wall_strip() {
        let wall = Wall {
            id: 1,
            points: vec![Vec2::ZERO, Vec2::new(200.0, 0.0)],
            closed: false,
            texture: "w".into(),
            color: Color::WHITE,
            kind: 0,
            joint: 0,
            normalize_uv: false,
            shadow: false,
            blocks: Blocks::LightAndVision,
            blocked_side: Default::default(),
        };
        let level = Level {
            walls: vec![wall],
            ..Default::default()
        };
        let mesh = build_level(&level, 256.0, &NO_SHADOW, |_| Some(UVec2::new(100, 20)));
        let pos: Vec<[f32; 2]> = mesh.vertices.iter().map(|v| v.pos).collect();
        assert_eq!(
            pos,
            [
                [0.0, -10.0],
                [0.0, 0.0],
                [0.0, 10.0],
                [200.0, -10.0],
                [200.0, 0.0],
                [200.0, 10.0]
            ]
        );
        assert_eq!(mesh.vertices[3].uv, [2.0, 0.0]);
        assert_eq!(mesh.vertices[4].uv, [2.0, 0.5]);
        assert_eq!(mesh.indices.len(), 12);
        assert_eq!(mesh.batches[0].wrap, Wrap::RepeatU);
    }

    #[test]
    fn beveled_wall_corner() {
        let wall = |joint| Wall {
            id: 1,
            points: vec![Vec2::ZERO, Vec2::new(200.0, 0.0), Vec2::new(200.0, 200.0)],
            closed: false,
            texture: "w".into(),
            color: Color::WHITE,
            kind: 0,
            joint,
            normalize_uv: false,
            shadow: false,
            blocks: Blocks::LightAndVision,
            blocked_side: Default::default(),
        };
        let corner_points = |joint| {
            let level = Level {
                walls: vec![wall(joint)],
                ..Default::default()
            };
            let mesh = build_level(&level, 256.0, &NO_SHADOW, |_| Some(UVec2::new(100, 20)));
            let pos: Vec<Vec2> = mesh.vertices.iter().map(|v| v.pos.into()).collect();
            (pos, mesh.indices.len())
        };
        // Turning right (toward +y): the outside of the corner is up and right.
        let tip = Vec2::new(210.0, -10.0);
        let (mitered, n) = corner_points(0);
        assert!(mitered.contains(&tip));
        assert_eq!(n, 24);
        let (beveled, n) = corner_points(WALL_JOINT_BEVEL);
        assert!(!beveled.contains(&tip));
        // Each segment ends square on the outside, joined by a corner triangle.
        assert!(beveled.contains(&Vec2::new(200.0, -10.0)));
        assert!(beveled.contains(&Vec2::new(210.0, 0.0)));
        assert!(beveled.contains(&Vec2::new(190.0, 10.0)));
        assert_eq!(n, 27);
    }

    #[test]
    fn portals_cut_their_wall() {
        // An L-shaped wall with a door in the middle of its second segment.
        let wall = Wall {
            id: 7,
            points: vec![Vec2::ZERO, Vec2::new(200.0, 0.0), Vec2::new(200.0, 400.0)],
            closed: false,
            texture: "w".into(),
            color: Color::WHITE,
            kind: 0,
            joint: 0,
            normalize_uv: false,
            shadow: false,
            blocks: Blocks::LightAndVision,
            blocked_side: Default::default(),
        };
        let door = |wall| Portal {
            id: 8,
            transform: Transform::default(),
            direction: None,
            texture: "door".into(),
            radius: 50.0,
            closed: false,
            kind: None,
            wall: Some(WallAttachment {
                wall,
                segment: 1,
                t: 0.5,
            }),
        };
        let level = Level {
            walls: vec![wall],
            // The second door belongs to another wall and must not cut this one.
            portals: vec![door(7), door(99)],
            ..Default::default()
        };
        let mesh = build_level(&level, 256.0, &NO_SHADOW, |_| Some(UVec2::new(100, 20)));
        // Each wall piece is six vertices: (edge, centerline, edge) at each end.
        let wall_verts: Vec<Vec2> = mesh.vertices[..18].iter().map(|v| v.pos.into()).collect();
        // First segment untouched, second split at 150 and 250.
        assert_eq!(wall_verts[3], Vec2::new(210.0, -10.0)); // mitered corner
        assert_eq!(wall_verts[5], Vec2::new(190.0, 10.0));
        assert_eq!(wall_verts[9], Vec2::new(210.0, 150.0));
        assert_eq!(wall_verts[11], Vec2::new(190.0, 150.0));
        assert_eq!(wall_verts[12], Vec2::new(210.0, 250.0));
        // `u` keeps running across the gap: 200 + 150 = 350 world units.
        assert!((mesh.vertices[12].uv[0] - 4.5).abs() < 1e-4);
        // Two portal quads follow the three wall pieces.
        assert_eq!(mesh.vertices.len(), 18 + 8);
    }

    /// A strip wider than its bend: the inside edge must not double back.
    #[test]
    fn tight_bend_inner_edge_is_trimmed() {
        // A U-turn of radius 20 drawn 100 wide.
        let pts: Vec<Vec2> = (0..=8)
            .map(|k| {
                let a = std::f32::consts::PI * k as f32 / 8.0;
                Vec2::new(20.0 * a.sin(), -20.0 * a.cos())
            })
            .collect();
        let mut mesh = SceneMesh::default();
        mesh.strip(
            TextureKind::Color,
            "p",
            &pts,
            false,
            100.0,
            100.0,
            Color::WHITE,
            &[],
            false,
        );
        // The inside (v = 1, toward the bend's center) collapses to one point.
        let inner: Vec<Vec2> = mesh
            .vertices
            .iter()
            .filter(|v| v.uv[1] == 1.0)
            .map(|v| v.pos.into())
            .collect();
        let middle = &inner[2..inner.len() - 2];
        assert!(
            middle.iter().all(|p| p.distance(middle[0]) < 1e-3),
            "{inner:?}"
        );
    }

    /// A fence drawn straight across itself keeps its width all the way
    /// round, either way round, while one with a loop smoothed into it
    /// does too.
    #[test]
    fn a_path_that_crosses_itself_isnt_trimmed() {
        let cross = [
            Vec2::new(0.0, 0.0),
            Vec2::new(300.0, 300.0),
            Vec2::new(0.0, 300.0),
            Vec2::new(300.0, 0.0),
        ];
        let back: Vec<Vec2> = cross.iter().rev().copied().collect();
        for line in [cross.to_vec(), back, smooth_curve(&cross, false, 1.0)] {
            let mut mesh = SceneMesh::default();
            mesh.strip(
                TextureKind::Color,
                "a",
                &line,
                false,
                60.0,
                60.0,
                Color::WHITE,
                &[],
                false,
            );
            assert_eq!(mesh.vertices.len(), (line.len() - 1) * 6);
            for v in mesh.vertices.chunks_exact(6) {
                let at = |i: usize| Vec2::from(v[i].pos);
                let along = (at(4) - at(1)).normalize();
                for (edge, middle) in [(0, 1), (2, 1), (3, 4), (5, 4)] {
                    let across = along.perp_dot(at(edge) - at(middle)).abs();
                    assert!((across - 30.0).abs() < 0.5, "{across}");
                }
            }
        }
    }

    #[test]
    fn subtract_gaps_splits_and_clips() {
        assert_eq!(subtract_gaps(0.0, 10.0, &[]), [(0.0, 10.0)]);
        assert_eq!(
            subtract_gaps(0.0, 10.0, &[(-5.0, 2.0), (4.0, 6.0)]),
            [(2.0, 4.0), (6.0, 10.0)]
        );
        assert!(subtract_gaps(0.0, 10.0, &[(-1.0, 11.0)]).is_empty());
    }

    #[test]
    fn square_pattern_triangulates() {
        let p = Pattern {
            glow: Default::default(),
            id: 1,
            transform: Transform::default(),
            shape_rotation: 0.0,
            points: vec![
                Vec2::ZERO,
                Vec2::new(512.0, 0.0),
                Vec2::new(512.0, 512.0),
                Vec2::new(0.0, 512.0),
            ],
            layer: 100,
            color: Color::WHITE,
            outline: false,
            texture: "p".into(),
        };
        let level = Level {
            patterns: vec![p],
            ..Default::default()
        };
        let mesh = build_level(&level, 256.0, &NO_SHADOW, |_| Some(UVec2::new(256, 256)));
        assert_eq!(mesh.indices.len(), 6);
        assert_eq!(mesh.vertices[2].uv, [2.0, 2.0]);
    }

    #[test]
    fn a_patterns_tiles_move_with_it() {
        let p = Pattern {
            glow: Default::default(),
            id: 1,
            transform: Transform {
                position: Vec2::new(128.0, 0.0),
                ..Transform::default()
            },
            shape_rotation: 0.0,
            points: vec![Vec2::ZERO, Vec2::new(256.0, 0.0), Vec2::new(0.0, 256.0)],
            layer: 100,
            color: Color::WHITE,
            outline: false,
            texture: "p".into(),
        };
        let level = Level {
            patterns: vec![p],
            ..Default::default()
        };
        let mesh = build_level(&level, 256.0, &NO_SHADOW, |_| Some(UVec2::new(256, 256)));
        assert_eq!(mesh.vertices[0].pos, [128.0, 0.0]);
        assert_eq!(mesh.vertices[0].uv, [0.0, 0.0]);
        assert_eq!(mesh.vertices[1].uv, [1.0, 0.0]);
    }

    #[test]
    fn a_patterns_colour_goes_where_red_art_is_red() {
        let pattern = |texture: &str| Pattern {
            glow: Default::default(),
            id: 1,
            transform: Transform::default(),
            shape_rotation: 0.0,
            points: vec![Vec2::ZERO, Vec2::new(99.0, 0.0), Vec2::new(0.0, 99.0)],
            layer: 100,
            color: Color::rgba(0, 0, 255, 51),
            outline: false,
            texture: texture.into(),
        };
        let level = Level {
            patterns: vec![pattern("plain"), pattern("red")],
            ..Default::default()
        };
        let (_, mesh) = build_level_parts(
            &level,
            256.0,
            &NO_SHADOW,
            |_| Some(UVec2::new(100, 100)),
            |_| None,
            |p| p == "red",
        );
        let [plain, red] = [0, 3].map(|i| mesh.vertices[i]);
        assert_eq!(
            (plain.color, plain.recolor),
            ([0.0, 0.0, 0.2, 0.2], [0.0; 4])
        );
        // Not tinted too, but see-through all the same.
        assert_eq!((red.color, red.recolor), ([0.2; 4], [0.0, 0.0, 1.0, 1.0]));
        let kinds: Vec<_> = mesh.batches.iter().map(|b| b.kind).collect();
        assert_eq!(kinds, [TextureKind::Color, TextureKind::Recolored]);
    }

    /// A roof 10 wide whose art is 100 high: solid to 80, its eaves ending
    /// at 90.
    fn roof(points: Vec<Vec2>, turn: f32) -> SceneMesh {
        let p = Pattern {
            glow: Default::default(),
            id: 1,
            transform: Transform {
                rotation: turn,
                ..Transform::default()
            },
            shape_rotation: 0.0,
            points,
            layer: 100,
            color: Color::WHITE,
            outline: false,
            texture: "p".into(),
        };
        let level = Level {
            patterns: vec![p],
            ..Default::default()
        };
        let (_, mesh) = build_level_parts(
            &level,
            256.0,
            &NO_SHADOW,
            |_| Some(UVec2::new(100, 100)),
            |_| {
                Some(Eaves {
                    solid: 80.0,
                    end: 90.0,
                })
            },
            |_| false,
        );
        mesh
    }

    /// The art's rows at `at`, from the bottom copy to the top one.
    fn rows_at(mesh: &SceneMesh, at: Vec2) -> Vec<f32> {
        let mut rows = Vec::new();
        for t in mesh.indices.chunks_exact(3) {
            let [a, b, c] = [0, 1, 2].map(|i| &mesh.vertices[t[i] as usize]);
            let [pa, pb, pc] = [a, b, c].map(|v| Vec2::from(v.pos));
            let area = (pb - pa).perp_dot(pc - pa);
            let (u, v) = (
                (at - pa).perp_dot(pc - pa) / area,
                (pb - pa).perp_dot(at - pa) / area,
            );
            if u >= 0.0 && v >= 0.0 && u + v <= 1.0 {
                let row = a.uv[1] + (b.uv[1] - a.uv[1]) * u + (c.uv[1] - a.uv[1]) * v;
                rows.push(row * 100.0);
            }
        }
        rows
    }

    #[test]
    fn a_roofs_eaves_are_at_its_low_edge_without_gaps() {
        let rect = |w: f32, h: f32| {
            let corners = [(0.0, 0.0), (w, 0.0), (w, h), (0.0, h)];
            corners.map(|(x, y)| Vec2::new(x, y + 33.0)).to_vec()
        };
        // Down the screen: the eaves end at the bottom, off any tile grid.
        let mesh = roof(rect(10.0, 300.0), 0.0);
        assert_eq!(mesh.batches.len(), 1);
        assert_eq!(mesh.batches[0].wrap, Wrap::RepeatU);
        let bottom = rows_at(&mesh, Vec2::new(3.0, 33.0 + 299.0));
        assert!((bottom.last().unwrap() - 89.0).abs() < 0.01, "{bottom:?}");
        // Everywhere above them, the copy on top is solid.
        for y in 0..289 {
            let rows = rows_at(&mesh, Vec2::new(3.3, 33.5 + y as f32));
            assert!(rows.iter().any(|&r| r < 80.0), "row {y}: {rows:?}");
        }

        // Turned clockwise, the slope runs down to the left.
        let mesh = roof(rect(300.0, 10.0), std::f32::consts::FRAC_PI_2);
        let left = rows_at(&mesh, Vec2::new(1.0, 33.0 + 3.0));
        assert!((left.last().unwrap() - 89.0).abs() < 0.01, "{left:?}");
        let right = rows_at(&mesh, Vec2::new(299.0, 33.0 + 3.0));
        assert!(right.iter().any(|&r| r < 80.0), "{right:?}");
        // All of the shape, and only that.
        let xs = || mesh.vertices.iter().map(|v| v.pos[0]);
        assert!(xs().fold(f32::MAX, f32::min).abs() < 0.01);
        assert!((xs().fold(f32::MIN, f32::max) - 300.0).abs() < 0.01);
    }
}
