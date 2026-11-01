//! Turns a level into textured triangles, batched by texture, in draw order.

use std::ops::Range;

use glam::{UVec2, Vec2};
use mappie_doc::{Color, Level, Object, PathElement, Pattern, Portal, Transform, Wall};

use crate::textures::Wrap;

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

/// Samples per segment when smoothing paths.
const PATH_SUBDIVISIONS: usize = 8;

#[derive(Clone, Copy)]
enum Item<'a> {
    Pattern(&'a Pattern),
    Path(&'a PathElement),
    Object(&'a Object),
    Wall(&'a Wall),
    Portal(&'a Portal),
}

impl Item<'_> {
    /// (layer, kind) — within a layer, floors draw under paths under objects.
    fn order(&self) -> (i32, u8) {
        match self {
            Item::Pattern(p) => (p.layer, 0),
            Item::Path(p) => (p.layer, 1),
            Item::Object(o) => (o.layer, 2),
            Item::Wall(_) => (WALL_LAYER, 3),
            Item::Portal(_) => (WALL_LAYER, 4),
        }
    }
}

/// Builds the level's geometry. `texture_size` gives the pixel size of a
/// loaded texture, or `None` if it's missing.
pub fn build_level(level: &Level, texture_size: impl Fn(&str) -> Option<UVec2>) -> SceneMesh {
    let mut items: Vec<Item> = Vec::new();
    items.extend(level.patterns.iter().map(Item::Pattern));
    items.extend(level.paths.iter().map(Item::Path));
    items.extend(level.objects.iter().map(Item::Object));
    items.extend(level.walls.iter().map(Item::Wall));
    items.extend(level.portals.iter().map(Item::Portal));
    // Stable sort keeps file order within the same layer and kind.
    items.sort_by_key(Item::order);

    let size = |path: &str| texture_size(path).unwrap_or(MISSING_SIZE).as_vec2();
    let mut mesh = SceneMesh::default();
    for item in items {
        match item {
            Item::Pattern(p) => pattern(&mut mesh, p, size(&p.texture)),
            Item::Path(p) => path(&mut mesh, p, size(&p.texture)),
            Item::Object(o) => {
                let tex = size(&o.texture);
                mesh.quad(&o.texture, &o.transform, tex, o.mirror, Color::WHITE);
            }
            Item::Wall(w) => wall(&mut mesh, w, size(&w.texture)),
            Item::Portal(p) => {
                let mut t = p.transform;
                if let Some(dir) = p.direction {
                    t.rotation = dir.y.atan2(dir.x);
                }
                mesh.quad(&p.texture, &t, size(&p.texture), false, Color::WHITE);
            }
        }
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
    fn begin(&mut self, texture: &str, wrap: Wrap) {
        let at = self.indices.len() as u32;
        match self.batches.last_mut() {
            Some(b) if b.texture == texture && b.wrap == wrap && b.indices.end == at => {}
            _ => self.batches.push(Batch {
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

    /// A texture-sized sprite centered on the transform.
    fn quad(&mut self, texture: &str, t: &Transform, tex_size: Vec2, mirror: bool, tint: Color) {
        self.begin(texture, Wrap::Clamp);
        let half = tex_size * 0.5;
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
    /// `repeat_len` world units), `v` goes 0..1 across `width`.
    fn strip(
        &mut self,
        texture: &str,
        points: &[Vec2],
        closed: bool,
        width: f32,
        repeat_len: f32,
        tint: Color,
    ) {
        let mut pts: Vec<Vec2> = points.to_vec();
        pts.dedup_by(|a, b| a.distance_squared(*b) < 1e-6);
        if closed && pts.len() > 2 && pts[0].distance_squared(pts[pts.len() - 1]) > 1e-6 {
            pts.push(pts[0]);
        }
        if pts.len() < 2 {
            return;
        }
        self.begin(texture, Wrap::RepeatU);
        let color = premultiplied(tint);
        let half = width * 0.5;
        let n = pts.len();
        let looped = closed && n > 3;
        let base = self.vertices.len() as u32;
        let mut length = 0.0;
        for i in 0..n {
            if i > 0 {
                length += pts[i].distance(pts[i - 1]);
            }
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
            let (normal, miter) = match (d_in, d_out) {
                (Some(a), Some(b)) => {
                    let tangent = (a + b).normalize_or(b);
                    let normal = tangent.perp();
                    // Lengthen the offset at corners so edges stay parallel,
                    // capped so sharp angles don't spike.
                    let scale = 1.0 / normal.dot(b.perp()).max(0.25);
                    (normal, scale)
                }
                (Some(d), None) | (None, Some(d)) => (d.perp(), 1.0),
                (None, None) => (Vec2::Y, 1.0),
            };
            let u = length / repeat_len;
            let offset = normal * half * miter;
            self.vertices.push(Vertex {
                pos: (pts[i] - offset).into(),
                uv: [u, 0.0],
                color,
            });
            self.vertices.push(Vertex {
                pos: (pts[i] + offset).into(),
                uv: [u, 1.0],
                color,
            });
        }
        for i in 0..(n as u32 - 1) {
            let a = base + i * 2;
            self.indices.extend([a, a + 1, a + 3, a, a + 3, a + 2]);
        }
        self.end();
    }
}

fn pattern(mesh: &mut SceneMesh, p: &Pattern, tex_size: Vec2) {
    let shape = Transform {
        rotation: p.shape_rotation,
        ..p.transform
    };
    let world: Vec<Vec2> = p.points.iter().map(|&pt| apply(&shape, pt)).collect();
    if world.len() < 3 {
        return;
    }
    let mut tris: Vec<u32> = Vec::new();
    earcut::Earcut::new().earcut(world.iter().map(|v| [v.x, v.y]), &[], &mut tris);
    if tris.is_empty() {
        return;
    }
    mesh.begin(&p.texture, Wrap::Repeat);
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

fn path(mesh: &mut SceneMesh, p: &PathElement, tex_size: Vec2) {
    let world: Vec<Vec2> = p.points.iter().map(|&pt| apply(&p.transform, pt)).collect();
    let pts = if p.smoothness > 0.0 {
        catmull_rom(&world, p.closed)
    } else {
        world
    };
    // The texture's height spans the path width; keep its aspect along the length.
    let repeat_len = tex_size.x * (p.width / tex_size.y);
    mesh.strip(
        &p.texture,
        &pts,
        p.closed,
        p.width,
        repeat_len,
        Color::WHITE,
    );
}

fn wall(mesh: &mut SceneMesh, w: &Wall, tex_size: Vec2) {
    // Walls draw at the texture's native thickness, repeating along their length.
    mesh.strip(
        &w.texture, &w.points, w.closed, tex_size.y, tex_size.x, w.color,
    );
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
        let mesh = build_level(&level, |_| Some(UVec2::new(100, 50)));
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
        let mesh = build_level(&level, |_| Some(UVec2::new(100, 50)));
        assert_eq!(mesh.vertices[0].uv, [1.0, 0.0]);
        // (-50, -25) rotated 90° clockwise (y down) -> (25, -50).
        let p = Vec2::from(mesh.vertices[0].pos);
        assert!(p.distance(Vec2::new(25.0, -50.0)) < 1e-4, "{p}");
    }

    #[test]
    fn missing_textures_still_draw() {
        let level = Level {
            objects: vec![object("gone", 0, 0.0)],
            ..Default::default()
        };
        let mesh = build_level(&level, |_| None);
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
        let mesh = build_level(&level, |_| Some(UVec2::new(100, 20)));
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
        let mesh = build_level(&level, |_| Some(UVec2::new(256, 256)));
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
