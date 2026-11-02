//! Turns a level into textured triangles, batched by texture, in draw order.

use std::ops::Range;

use glam::{UVec2, Vec2};
#[cfg(test)]
use mappie_doc::WallAttachment;
use mappie_doc::{
    Color, DropShadow, Grid, Level, Object, PathElement, Pattern, Portal, Tiles, Transform, Wall,
};

use crate::textures::{TextureKind, Wrap};

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Vertex {
    pub pos: [f32; 2],
    pub uv: [f32; 2],
    /// Premultiplied tint.
    pub color: [f32; 4],
}

#[derive(Debug, Clone, PartialEq)]
pub struct Batch {
    pub kind: TextureKind,
    pub texture: String,
    pub wrap: Wrap,
    pub indices: Range<u32>,
}

#[derive(Debug, Default)]
pub struct SceneMesh {
    pub vertices: Vec<Vertex>,
    pub indices: Vec<u32>,
    pub batches: Vec<Batch>,
}

/// Size used for textures that couldn't be loaded, so they still show up.
const MISSING_SIZE: UVec2 = UVec2::new(256, 256);

/// Draw-order layer for walls and portals. Dungeondraft's "Above Walls"
/// layer is 700 and user layers top out at 400, so walls sit in between.
const WALL_LAYER: i32 = 600;

/// Pieces of wall shorter than this (world units) around a gap are dropped.
const GAP_EPSILON: f32 = 0.01;

/// Samples per segment when smoothing paths.
const PATH_SUBDIVISIONS: usize = 8;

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

/// Objects that cast `shadow`.
pub fn shadow_casters<'a>(
    level: &'a Level,
    shadow: &DropShadow,
) -> impl Iterator<Item = &'a Object> + use<'a> {
    let enabled = shadow.enabled && shadow.color.to_f32()[3] > 0.0;
    level.objects.iter().filter(move |o| enabled && o.shadow)
}

/// Builds the level's geometry. `texture_size` gives the pixel size of a
/// loaded texture, or `None` if it's missing.
pub fn build_level(
    level: &Level,
    grid: &Grid,
    shadow: &DropShadow,
    texture_size: impl Fn(&str) -> Option<UVec2>,
) -> SceneMesh {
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
    let mut mesh = SceneMesh::default();
    // Tiles are painted straight onto the ground, under every layer.
    if let Some(t) = &level.tiles {
        tiles(&mut mesh, t, grid, &size);
    }
    for item in items {
        match item {
            Item::Pattern(p) => pattern(&mut mesh, p, size(&p.texture)),
            Item::Path(p) => path(&mut mesh, p, size(&p.texture)),
            Item::Shadow(o) => {
                let kind = shadow_kind(shadow);
                let TextureKind::Shadow(pad) = kind else {
                    unreachable!()
                };
                let t = Transform {
                    position: o.transform.position + shadow.offset,
                    ..o.transform
                };
                let half = size(&o.texture) * 0.5 + pad as f32;
                mesh.quad(kind, &o.texture, &t, half, o.mirror, shadow.color);
            }
            Item::Object(o) => {
                let half = size(&o.texture) * 0.5;
                let kind = TextureKind::Color;
                mesh.quad(kind, &o.texture, &o.transform, half, o.mirror, Color::WHITE);
            }
            Item::Wall(w) => wall(&mut mesh, w, &level.portals, size(&w.texture)),
            Item::Portal(p) => {
                let mut t = p.transform;
                if let Some(dir) = p.direction {
                    t.rotation = dir.y.atan2(dir.x);
                }
                let half = size(&p.texture) * 0.5;
                mesh.quad(
                    TextureKind::Color,
                    &p.texture,
                    &t,
                    half,
                    false,
                    Color::WHITE,
                );
            }
        }
    }
    mesh
}

/// Everything that blocks light: walls (open where their open portals
/// are), closed freestanding portals, and paths and objects with
/// `block_light`. Only the textures' alpha matters.
pub fn build_occluders(level: &Level, texture_size: impl Fn(&str) -> Option<UVec2>) -> SceneMesh {
    let size = |path: &str| texture_size(path).unwrap_or(MISSING_SIZE).as_vec2();
    let mut mesh = SceneMesh::default();
    let (closed, open): (Vec<Portal>, Vec<Portal>) =
        level.portals.iter().cloned().partition(|p| p.closed);
    for w in &level.walls {
        wall(&mut mesh, w, &open, size(&w.texture));
    }
    for p in closed.iter().filter(|p| p.wall.is_none()) {
        let half = size(&p.texture) * 0.5;
        let kind = TextureKind::Color;
        mesh.quad(kind, &p.texture, &p.transform, half, false, Color::WHITE);
    }
    for p in level.paths.iter().filter(|p| p.block_light) {
        path(&mut mesh, p, size(&p.texture));
    }
    for o in level.objects.iter().filter(|o| o.block_light) {
        let half = size(&o.texture) * 0.5;
        let kind = TextureKind::Color;
        mesh.quad(kind, &o.texture, &o.transform, half, o.mirror, Color::WHITE);
    }
    mesh
}

fn premultiplied(c: Color) -> [f32; 4] {
    let [r, g, b, a] = c.to_f32();
    // Tints are authored in sRGB; shaders work in linear.
    [
        srgb_to_linear(r) * a,
        srgb_to_linear(g) * a,
        srgb_to_linear(b) * a,
        a,
    ]
}

fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn rotate(v: Vec2, angle: f32) -> Vec2 {
    Vec2::from_angle(angle).rotate(v)
}

fn apply(t: &Transform, local: Vec2) -> Vec2 {
    t.position + rotate(local * t.scale, t.rotation)
}

impl SceneMesh {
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
    fn quad(
        &mut self,
        kind: TextureKind,
        texture: &str,
        t: &Transform,
        half: Vec2,
        mirror: bool,
        tint: Color,
    ) {
        self.begin(kind, texture, Wrap::Clamp);
        let base = self.vertices.len() as u32;
        let color = premultiplied(tint);
        for (corner, uv) in [
            (Vec2::new(-1.0, -1.0), Vec2::new(0.0, 0.0)),
            (Vec2::new(1.0, -1.0), Vec2::new(1.0, 0.0)),
            (Vec2::new(1.0, 1.0), Vec2::new(1.0, 1.0)),
            (Vec2::new(-1.0, 1.0), Vec2::new(0.0, 1.0)),
        ] {
            let u = if mirror { 1.0 - uv.x } else { uv.x };
            self.vertices.push(Vertex {
                pos: apply(t, corner * half).into(),
                uv: [u, uv.y],
                color,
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
        texture: &str,
        points: &[Vec2],
        closed: bool,
        width: f32,
        repeat_len: f32,
        tint: Color,
        gaps: &[(f32, f32)],
    ) {
        let mut pts: Vec<Vec2> = points.to_vec();
        pts.dedup_by(|a, b| a.distance_squared(*b) < 1e-6);
        if closed && pts.len() > 2 && pts[0].distance_squared(pts[pts.len() - 1]) > 1e-6 {
            pts.push(pts[0]);
        }
        if pts.len() < 2 {
            return;
        }
        self.begin(TextureKind::Color, texture, Wrap::RepeatU);
        let color = premultiplied(tint);
        let half = width * 0.5;
        let n = pts.len();
        let looped = closed && n > 3;

        // Offset of each joint's edge vertices from the centerline (mitered).
        let offsets: Vec<Vec2> = (0..n)
            .map(|i| {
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
                match (d_in, d_out) {
                    (Some(a), Some(b)) => {
                        let normal = (a + b).normalize_or(b).perp();
                        // Lengthen the offset at corners so edges stay parallel,
                        // capped so sharp angles don't spike.
                        normal * half / normal.dot(b.perp()).max(0.25)
                    }
                    (Some(d), None) | (None, Some(d)) => d.perp() * half,
                    (None, None) => Vec2::Y * half,
                }
            })
            .collect();

        // Each segment gets its own four vertices. `u` is distance along the
        // segment's direction, so mitered (trapezoid) ends cut the texture
        // cleanly instead of shearing it across the quad's diagonal.
        let mut length = 0.0;
        for i in 0..n - 1 {
            let (a, b) = (pts[i], pts[i + 1]);
            let seg_len = a.distance(b);
            let dir = (b - a) / seg_len.max(1e-6);
            let square = dir.perp() * half;
            for (d0, d1) in subtract_gaps(length, length + seg_len, gaps) {
                let (d0, d1) = (d0 - length, d1 - length);
                // Joints keep their miter; cuts at a gap are square.
                let start = if d0 <= GAP_EPSILON {
                    offsets[i]
                } else {
                    square
                };
                let end = if d1 >= seg_len - GAP_EPSILON {
                    offsets[i + 1]
                } else {
                    square
                };
                let (p0, p1) = (a + dir * d0, a + dir * d1);
                let base = self.vertices.len() as u32;
                for (p, v) in [
                    (p0 - start, 0.0),
                    (p0 + start, 1.0),
                    (p1 - end, 0.0),
                    (p1 + end, 1.0),
                ] {
                    let u = (length + (p - a).dot(dir)) / repeat_len;
                    self.vertices.push(Vertex {
                        pos: p.into(),
                        uv: [u, v],
                        color,
                    });
                }
                self.indices.extend([0, 1, 3, 0, 3, 2].map(|k| base + k));
            }
            length += seg_len;
        }
        self.end();
    }
}

/// One quad per painted cell, grouped by tileset. Simple tilesets repeat
/// across the world at one texel per unit, so neighboring cells line up.
fn tiles(mesh: &mut SceneMesh, t: &Tiles, grid: &Grid, size: &impl Fn(&str) -> Vec2) {
    let width = grid.width as usize;
    for (&index, path) in &t.tilesets {
        if Tiles::is_smart(path) {
            continue;
        }
        let tex_size = size(path);
        let mut begun = false;
        for (cell, _) in t.cells.iter().enumerate().filter(|&(_, &c)| c == index) {
            if !begun {
                mesh.begin(TextureKind::Color, path, Wrap::Repeat);
                begun = true;
            }
            let origin = Vec2::new((cell % width) as f32, (cell / width) as f32) * grid.cell_size;
            let color = premultiplied(t.colors.get(cell).copied().unwrap_or(Color::WHITE));
            let base = mesh.vertices.len() as u32;
            for corner in [Vec2::ZERO, Vec2::X, Vec2::ONE, Vec2::Y] {
                let pos = origin + corner * grid.cell_size;
                mesh.vertices.push(Vertex {
                    pos: pos.into(),
                    uv: (pos / tex_size).into(),
                    color,
                });
            }
            mesh.indices.extend([0, 1, 2, 0, 2, 3].map(|i| base + i));
        }
        if begun {
            mesh.end();
        }
    }
}

fn pattern(mesh: &mut SceneMesh, p: &Pattern, tex_size: Vec2) {
    let world = pattern_outline(p);
    if world.len() < 3 {
        return;
    }
    let mut tris: Vec<u32> = Vec::new();
    earcut::Earcut::new().earcut(world.iter().map(|v| [v.x, v.y]), &[], &mut tris);
    if tris.is_empty() {
        return;
    }
    mesh.begin(TextureKind::Color, &p.texture, Wrap::Repeat);
    let base = mesh.vertices.len() as u32;
    let color = premultiplied(p.color);
    for &v in &world {
        // Texture tiles in world space at one texel per unit, rotated with the pattern.
        let uv = rotate(v, -p.transform.rotation) / tex_size;
        mesh.vertices.push(Vertex {
            pos: v.into(),
            uv: uv.into(),
            color,
        });
    }
    mesh.indices.extend(tris.iter().map(|&i| base + i));
    mesh.end();
}

/// A path's centerline in world space, smoothed if it's curved.
pub fn path_centerline(p: &PathElement) -> Vec<Vec2> {
    let world: Vec<Vec2> = p.points.iter().map(|&pt| apply(&p.transform, pt)).collect();
    if p.smoothness > 0.0 {
        catmull_rom(&world, p.closed)
    } else {
        world
    }
}

/// A pattern's polygon in world space.
pub fn pattern_outline(p: &Pattern) -> Vec<Vec2> {
    let shape = Transform {
        rotation: p.shape_rotation,
        ..p.transform
    };
    p.points.iter().map(|&pt| apply(&shape, pt)).collect()
}

fn path(mesh: &mut SceneMesh, p: &PathElement, tex_size: Vec2) {
    let pts = path_centerline(p);
    // The texture's height spans the path width; keep its aspect along the length.
    let repeat_len = tex_size.x * (p.width / tex_size.y);
    mesh.strip(
        &p.texture,
        &pts,
        p.closed,
        p.width,
        repeat_len,
        Color::WHITE,
        &[],
    );
}

fn wall(mesh: &mut SceneMesh, w: &Wall, portals: &[Portal], tex_size: Vec2) {
    if w.points.len() < 2 {
        return;
    }
    // Distance along the wall at the start of each segment, in the original
    // point order that portal attachments refer to.
    let mut seg_start = vec![0.0];
    let segments = w.points.len() - 1 + usize::from(w.closed && w.points.len() > 2);
    for i in 0..segments {
        let (a, b) = (w.points[i], w.points[(i + 1) % w.points.len()]);
        seg_start.push(seg_start[i] + a.distance(b));
    }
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
    // Walls draw at the texture's native thickness, repeating along their length.
    mesh.strip(
        &w.texture, &w.points, w.closed, tex_size.y, tex_size.x, w.color, &merged,
    );
}

/// Parts of `start..end` not covered by `gaps` (sorted, non-overlapping).
fn subtract_gaps(start: f32, end: f32, gaps: &[(f32, f32)]) -> Vec<(f32, f32)> {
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

/// Uniform Catmull-Rom through every point.
fn catmull_rom(points: &[Vec2], closed: bool) -> Vec<Vec2> {
    let n = points.len();
    if n < 3 {
        return points.to_vec();
    }
    let at = |i: isize| -> Vec2 {
        if closed {
            points[i.rem_euclid(n as isize) as usize]
        } else {
            points[i.clamp(0, n as isize - 1) as usize]
        }
    };
    let segments = if closed { n } else { n - 1 };
    let mut out = Vec::with_capacity(segments * PATH_SUBDIVISIONS + 1);
    for s in 0..segments as isize {
        let (p0, p1, p2, p3) = (at(s - 1), at(s), at(s + 1), at(s + 2));
        for k in 0..PATH_SUBDIVISIONS {
            let t = k as f32 / PATH_SUBDIVISIONS as f32;
            let (t2, t3) = (t * t, t * t * t);
            out.push(
                0.5 * ((2.0 * p1)
                    + (p2 - p0) * t
                    + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * t2
                    + (3.0 * p1 - p0 - 3.0 * p2 + p3) * t3),
            );
        }
    }
    out.push(if closed { points[0] } else { points[n - 1] });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const GRID: Grid = Grid {
        cell_size: 256.0,
        width: 3,
        height: 2,
        color: Color::BLACK,
        texture: None,
    };

    const NO_SHADOW: DropShadow = DropShadow {
        enabled: false,
        color: Color::BLACK,
        offset: Vec2::ZERO,
        blur: 0.0,
    };

    fn object(texture: &str, layer: i32, x: f32) -> Object {
        Object {
            id: 0,
            transform: Transform {
                position: Vec2::new(x, 0.0),
                ..Default::default()
            },
            mirror: false,
            texture: texture.into(),
            layer,
            shadow: false,
            block_light: false,
            custom_color: None,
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
        let mesh = build_level(&level, &GRID, &NO_SHADOW, |_| Some(UVec2::new(100, 50)));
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
        let mesh = build_level(&level, &GRID, &NO_SHADOW, |_| Some(UVec2::new(100, 50)));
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
        let mesh = build_level(&level, &GRID, &shadow, |_| Some(UVec2::new(100, 50)));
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
        assert_eq!(build_level(&level, &GRID, &off, |_| None).batches.len(), 3);
    }

    #[test]
    fn simple_tiles_draw_per_cell() {
        let level = Level {
            tiles: Some(Tiles {
                cells: vec![-1, 0, 0, 1, -1, 2],
                colors: vec![Color::WHITE; 6],
                tilesets: [
                    (0, "simple".into()),
                    (1, "res://textures/tilesets/smart/wood.png".into()),
                    (2, "other".into()),
                ]
                .into(),
            }),
            ..Default::default()
        };
        let mesh = build_level(&level, &GRID, &NO_SHADOW, |_| Some(UVec2::new(512, 512)));
        let batches: Vec<_> = mesh
            .batches
            .iter()
            .map(|b| (b.texture.as_str(), b.indices.len(), b.wrap))
            .collect();
        // Smart tileset skipped; cells of one tileset share a batch.
        assert_eq!(
            batches,
            [("simple", 12, Wrap::Repeat), ("other", 6, Wrap::Repeat)]
        );
        // Cell 1 is (1, 0); uv follows world position.
        assert_eq!(mesh.vertices[0].pos, [256.0, 0.0]);
        assert_eq!(mesh.vertices[0].uv, [0.5, 0.0]);
        // Cell 5 is (2, 1).
        assert_eq!(mesh.vertices[8].pos, [512.0, 256.0]);
    }

    #[test]
    fn occluders_are_walls_and_light_blockers() {
        let mut blocker = object("pillar", 0, 0.0);
        blocker.block_light = true;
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
            build_occluders(level, |_| Some(UVec2::new(64, 20)))
                .batches
                .iter()
                .map(|b| (b.texture.clone(), b.indices.len()))
                .collect()
        };
        // A closed door leaves its wall whole; a closed freestanding portal blocks too.
        let expected = [("wall", 6), ("gate", 6), ("pillar", 6)];
        assert_eq!(batches(&level), expected.map(|(t, n)| (t.to_owned(), n)));
        // An open door lets light through.
        level.portals[0].closed = false;
        assert_eq!(batches(&level)[0], ("wall".to_owned(), 12));
    }

    #[test]
    fn missing_textures_still_draw() {
        let level = Level {
            objects: vec![object("gone", 0, 0.0)],
            ..Default::default()
        };
        let mesh = build_level(&level, &GRID, &NO_SHADOW, |_| None);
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
        };
        let level = Level {
            walls: vec![wall],
            ..Default::default()
        };
        let mesh = build_level(&level, &GRID, &NO_SHADOW, |_| Some(UVec2::new(100, 20)));
        let pos: Vec<[f32; 2]> = mesh.vertices.iter().map(|v| v.pos).collect();
        assert_eq!(
            pos,
            [[0.0, -10.0], [0.0, 10.0], [200.0, -10.0], [200.0, 10.0]]
        );
        assert_eq!(mesh.vertices[2].uv, [2.0, 0.0]);
        assert_eq!(mesh.indices.len(), 6);
        assert_eq!(mesh.batches[0].wrap, Wrap::RepeatU);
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
        };
        let door = |wall| Portal {
            id: 8,
            transform: Transform::default(),
            direction: None,
            texture: "door".into(),
            radius: 50.0,
            closed: false,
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
        let mesh = build_level(&level, &GRID, &NO_SHADOW, |_| Some(UVec2::new(100, 20)));
        let wall_verts: Vec<Vec2> = mesh.vertices[..12].iter().map(|v| v.pos.into()).collect();
        // First segment untouched, second split at 150 and 250.
        assert_eq!(wall_verts[2], Vec2::new(210.0, -10.0)); // mitered corner
        assert_eq!(wall_verts[3], Vec2::new(190.0, 10.0));
        assert_eq!(wall_verts[6], Vec2::new(210.0, 150.0));
        assert_eq!(wall_verts[7], Vec2::new(190.0, 150.0));
        assert_eq!(wall_verts[8], Vec2::new(210.0, 250.0));
        // `u` keeps running across the gap: 200 + 150 = 350 world units.
        assert!((mesh.vertices[8].uv[0] - 4.5).abs() < 1e-4);
        // Two portal quads follow the three wall pieces.
        assert_eq!(mesh.vertices.len(), 12 + 8);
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
        let mesh = build_level(&level, &GRID, &NO_SHADOW, |_| Some(UVec2::new(256, 256)));
        assert_eq!(mesh.indices.len(), 6);
        assert_eq!(mesh.vertices[2].uv, [2.0, 2.0]);
    }

    #[test]
    fn catmull_rom_passes_through_points() {
        let pts = [Vec2::ZERO, Vec2::new(100.0, 0.0), Vec2::new(100.0, 100.0)];
        let out = catmull_rom(&pts, false);
        assert_eq!(out.len(), 2 * PATH_SUBDIVISIONS + 1);
        assert_eq!(out[0], pts[0]);
        assert!(out[PATH_SUBDIVISIONS].distance(pts[1]) < 1e-4);
        assert_eq!(*out.last().unwrap(), pts[2]);
    }
}
