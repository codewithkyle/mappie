//! Hit testing and bounds for selectable elements, in world space.
//!
//! Sprites are picked by their alpha, so clicking a transparent corner of a
//! big object selects whatever is visible beneath it instead.

use glam::Vec2;
use mappie_doc::edit::{Element, ElementRef, Kind};
use mappie_doc::{Level, Roof, Transform, geom};
use mappie_render::AlphaMask;
use mappie_render::mesh::{WALL_LAYER, path_centerline};

/// What picking needs to know about a loaded texture.
#[derive(Clone, Copy)]
pub struct Sprite<'a> {
    pub size: Vec2,
    pub alpha: Option<&'a AlphaMask>,
}

pub type Sprites<'a> = dyn Fn(&str) -> Option<Sprite<'a>> + 'a;

/// Matches the renderer's placeholder for missing textures.
const MISSING_SIZE: Vec2 = Vec2::splat(256.0);

/// Sprite texels at least this opaque count as a hit.
const ALPHA_THRESHOLD: u8 = 64;

/// Which kinds of element can be picked.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Filter([bool; Kind::ALL.len()]);

impl Default for Filter {
    /// Everything can be picked. Dragging unselected ground (floors and
    /// patterns) box-selects, so it doesn't get in the way.
    fn default() -> Self {
        Self([true; Kind::ALL.len()])
    }
}

impl Filter {
    pub fn allows(&self, kind: Kind) -> bool {
        self.0[kind as usize]
    }

    pub fn set(&mut self, kind: Kind, on: bool) {
        self.0[kind as usize] = on;
    }
}

/// A sprite's rectangle: `center + rotate(corner * half)` for corners in -1..1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Quad {
    pub center: Vec2,
    pub half: Vec2,
    pub rotation: f32,
}

impl Quad {
    pub fn corners(&self) -> [Vec2; 4] {
        let r = Vec2::from_angle(self.rotation);
        [
            Vec2::new(-1.0, -1.0),
            Vec2::new(1.0, -1.0),
            Vec2::new(1.0, 1.0),
            Vec2::new(-1.0, 1.0),
        ]
        .map(|c| self.center + r.rotate(c * self.half))
    }

    /// `p` in -1..1 quad coordinates.
    pub fn local(&self, p: Vec2) -> Vec2 {
        Vec2::from_angle(-self.rotation).rotate(p - self.center) / self.half
    }

    pub fn aabb(corners: impl IntoIterator<Item = Vec2>) -> Option<Quad> {
        let mut it = corners.into_iter();
        let first = it.next()?;
        let (min, max) = it.fold((first, first), |(lo, hi), p| (lo.min(p), hi.max(p)));
        Some(Quad {
            center: (min + max) * 0.5,
            half: (max - min) * 0.5,
            rotation: 0.0,
        })
    }
}

/// An element's footprint.
#[derive(Debug, Clone)]
pub enum Shape<'a> {
    Sprite {
        quad: Quad,
        mirror: bool,
        alpha: Option<&'a AlphaMask>,
    },
    /// An outline and the holes in it.
    Polygon(Vec<Vec<Vec2>>),
    Line {
        points: Vec<Vec2>,
        closed: bool,
        half_width: f32,
    },
    /// A light: picked by its icon, bounded by its reach.
    Light { center: Vec2, radius: f32 },
}

impl Shape<'_> {
    pub fn of<'a>(e: &Element, cell_size: f32, sprites: &Sprites<'a>) -> Shape<'a> {
        let sprite = |path: &str, t: &Transform, mirror: bool| {
            let s = sprites(path);
            Shape::Sprite {
                quad: Quad {
                    center: t.position,
                    half: s.map_or(MISSING_SIZE, |s| s.size) * 0.5 * t.scale,
                    rotation: t.rotation,
                },
                mirror,
                alpha: s.and_then(|s| s.alpha),
            }
        };
        match e {
            Element::Object(o) => sprite(&o.texture, &o.transform, o.mirror),
            Element::Portal(p) => {
                let mut t = p.transform;
                if let Some(d) = p.direction {
                    t.rotation = d.y.atan2(d.x);
                }
                sprite(&p.texture, &t, false)
            }
            Element::Tiles(t) => Shape::Polygon(
                std::iter::once(&t.outline)
                    .chain(&t.holes)
                    .cloned()
                    .collect(),
            ),
            Element::Roof(r) => Shape::Polygon(
                std::iter::once(&r.outline)
                    .chain(&r.holes)
                    .cloned()
                    .collect(),
            ),
            Element::Pattern(p) => Shape::Polygon(vec![p.outline()]),
            Element::Path(p) => Shape::Line {
                points: path_centerline(p),
                closed: p.closed,
                half_width: p.width * 0.5,
            },
            // Walls draw at their texture's thickness.
            Element::Wall(w) => Shape::Line {
                points: w.points.clone(),
                closed: w.closed && w.points.len() > 2,
                half_width: sprites(&w.texture).map_or(MISSING_SIZE, |s| s.size).y * 0.5,
            },
            Element::Light(l) => Shape::Light {
                center: l.position,
                radius: l.range * cell_size,
            },
        }
    }

    /// `slop` is the pick tolerance in world units (a few screen pixels).
    pub fn hit(&self, p: Vec2, slop: f32) -> bool {
        match self {
            Shape::Sprite {
                quad,
                mirror,
                alpha,
            } => {
                if quad.half.abs().min_element() < 1e-6 {
                    return false;
                }
                let local = quad.local(p);
                if local.abs().max_element() > 1.0 {
                    return false;
                }
                let mut uv = (local + 1.0) * 0.5;
                if *mirror {
                    uv.x = 1.0 - uv.x;
                }
                alpha.is_none_or(|a| a.sample(uv) >= ALPHA_THRESHOLD)
            }
            // Even-odd: inside the outline and no hole.
            Shape::Polygon(rings) => geom::in_rings(rings, p),
            Shape::Line {
                points,
                closed,
                half_width,
            } => {
                let n = points.len();
                let segments = n.saturating_sub(1) + usize::from(*closed && n > 2);
                (0..segments).any(|i| {
                    geom::distance_to_segment(p, points[i], points[(i + 1) % n])
                        <= half_width + slop
                })
            }
            Shape::Light { center, .. } => p.distance(*center) <= slop,
        }
    }

    /// Points whose bounding box is the element's extent.
    pub fn extent(&self) -> Vec<Vec2> {
        match self {
            Shape::Sprite { quad, .. } => quad.corners().to_vec(),
            Shape::Polygon(rings) => rings.first().cloned().unwrap_or_default(),
            Shape::Line {
                points, half_width, ..
            } => points
                .iter()
                .flat_map(|&p| [p - *half_width, p + *half_width])
                .collect(),
            // Ranges are huge; a group box sized by them would cover the map.
            Shape::Light { center, .. } => vec![*center],
        }
    }

    /// Whether a marquee from `min` to `max` selects this element: the
    /// whole element must be inside, except lights, which only need their
    /// icon inside.
    pub fn inside(&self, min: Vec2, max: Vec2) -> bool {
        let within = |p: Vec2| p.cmpge(min).all() && p.cmple(max).all();
        self.extent().into_iter().all(within)
    }
}

/// Element draw order, bottom to top: matches the renderer, with light icons on top.
fn order(level: &Level, kind: Kind, index: usize) -> (i32, u8, usize) {
    let layer = match kind {
        // Tiles are painted on the ground, under every layer.
        Kind::Tiles => i32::MIN,
        // They aren't seen, so whatever is under one is picked first, but
        // for at their outlines ([`hits`]).
        Kind::Roof => i32::MIN,
        Kind::Pattern => level.patterns[index].layer,
        Kind::Path => level.paths[index].layer,
        Kind::Object => level.objects[index].layer,
        Kind::Wall | Kind::Portal => WALL_LAYER,
        Kind::Light => i32::MAX,
    };
    let kind_order = match kind {
        Kind::Pattern | Kind::Roof => 0,
        Kind::Path | Kind::Tiles => 1,
        Kind::Object => 3,
        Kind::Wall => 4,
        Kind::Portal => 5,
        Kind::Light => 6,
    };
    (layer, kind_order, index)
}

/// Every selectable element of the allowed kinds, with its draw order.
fn candidates(level: &Level, filter: Filter) -> impl Iterator<Item = ((i32, u8, usize), Element)> {
    Kind::ALL
        .into_iter()
        .filter(move |&k| filter.allows(k))
        .flat_map(move |k| {
            (0..level.len_of(k)).filter_map(move |i| {
                let e = level.element_at(k, i)?;
                Some((order(level, k, i), e))
            })
        })
}

/// Elements under `p`, topmost first.
pub fn hits(
    level: &Level,
    filter: Filter,
    cell_size: f32,
    sprites: &Sprites,
    p: Vec2,
    slop: f32,
) -> Vec<ElementRef> {
    let mut found: Vec<_> = candidates(level, filter)
        .filter_map(|(order, e)| {
            // A roof's outline is all that's drawn of it, so it's over
            // everything but lights.
            if let Element::Roof(r) = &e
                && near_outline(r, p, slop)
            {
                return Some(((i32::MAX, 0, order.2), e.reference()));
            }
            let hit = Shape::of(&e, cell_size, sprites).hit(p, slop);
            hit.then(|| (order, e.reference()))
        })
        .collect();
    found.sort_by_key(|&(order, _)| std::cmp::Reverse(order));
    found.into_iter().map(|(_, r)| r).collect()
}

/// Whether `p` is within `slop` of the outline of `r` or of a hole in it.
fn near_outline(r: &Roof, p: Vec2, slop: f32) -> bool {
    std::iter::once(&r.outline).chain(&r.holes).any(|ring| {
        let ends = ring.iter().zip(ring.iter().cycle().skip(1));
        ends.into_iter()
            .any(|(&a, &b)| geom::distance_to_segment(p, a, b) <= slop)
    })
}

/// Elements fully inside the box from `a` to `b`.
pub fn in_box(
    level: &Level,
    filter: Filter,
    cell_size: f32,
    sprites: &Sprites,
    a: Vec2,
    b: Vec2,
) -> Vec<ElementRef> {
    let (min, max) = (a.min(b), a.max(b));
    candidates(level, filter)
        .filter(|(_, e)| Shape::of(e, cell_size, sprites).inside(min, max))
        .map(|(_, e)| e.reference())
        .collect()
}

/// Every selectable element of the allowed kinds.
pub fn all(level: &Level, filter: Filter) -> Vec<ElementRef> {
    candidates(level, filter)
        .map(|(_, e)| e.reference())
        .collect()
}

/// The box transform handles are drawn on. One sprite gets a box turned
/// with it, one light a box around its reach; anything else gets an
/// axis-aligned box around everything.
pub fn selection_box(shapes: &[Shape]) -> Option<Quad> {
    match shapes {
        [Shape::Sprite { quad, .. }] => {
            return Some(Quad {
                half: quad.half.abs(),
                ..*quad
            });
        }
        // A lone light's box is its reach, so the handles scale its range.
        [Shape::Light { center, radius }] => {
            return Some(Quad {
                center: *center,
                half: Vec2::splat(*radius),
                rotation: 0.0,
            });
        }
        _ => {}
    }
    Quad::aabb(shapes.iter().flat_map(Shape::extent))
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::UVec2;
    use mappie_doc::{Light, Object};

    fn object(id: u64, x: f32, layer: i32) -> Object {
        Object {
            in_water: false,
            wiggle: 0.0,
            glow: Default::default(),
            id,
            transform: Transform {
                position: Vec2::new(x, 0.0),
                ..Default::default()
            },
            mirror: false,
            texture: "ring".into(),
            layer,
            shadow: false,
            blocks: mappie_doc::Blocks::None,
            custom_color: None,
            height: Default::default(),
        }
    }

    /// A 4x4 texture that's opaque only in its left half.
    fn left_half() -> AlphaMask {
        AlphaMask {
            size: UVec2::new(4, 4),
            data: (0..16).map(|i| if i % 4 < 2 { 255 } else { 0 }).collect(),
        }
    }

    #[test]
    fn transparent_texels_fall_through() {
        let mask = left_half();
        let sprites = |_: &str| {
            Some(Sprite {
                size: Vec2::splat(100.0),
                alpha: Some(&mask),
            })
        };
        let level = Level {
            objects: vec![object(1, 0.0, 100), object(2, 60.0, 200)],
            ..Default::default()
        };
        let f = Filter::default();
        let ids = |p: Vec2| -> Vec<u64> {
            hits(&level, f, 256.0, &sprites, p, 1.0)
                .iter()
                .map(|r| r.id)
                .collect()
        };
        // Object 2 (on top) spans x 10..110 but is only opaque on 10..60.
        assert_eq!(ids(Vec2::new(30.0, 0.0)), [2]);
        assert_eq!(ids(Vec2::new(-30.0, 0.0)), [1]);
        assert_eq!(ids(Vec2::new(70.0, 0.0)), Vec::<u64>::new());
        // Object 1's transparent right half lets clicks through to nothing.
        assert_eq!(ids(Vec2::new(5.0, 0.0)), Vec::<u64>::new());

        // Mirrored, object 2 is opaque on its right half instead.
        let mut level = level;
        level.objects[1].mirror = true;
        let ids: Vec<u64> = hits(&level, f, 256.0, &sprites, Vec2::new(70.0, 0.0), 1.0)
            .iter()
            .map(|r| r.id)
            .collect();
        assert_eq!(ids, [2]);
    }

    #[test]
    fn layers_order_hits_and_lights_win() {
        let sprites = |_: &str| None;
        let level = Level {
            objects: vec![object(1, 0.0, 300), object(2, 0.0, 100)],
            lights: vec![Light {
                id: 3,
                position: Vec2::ZERO,
                rotation: 0.0,
                range: 2.0,
                intensity: 1.0,
                color: mappie_doc::Color::WHITE,
                texture: String::new(),
                shadows: true,
                height: Default::default(),
            }],
            ..Default::default()
        };
        let all: Vec<u64> = hits(&level, Filter::default(), 256.0, &sprites, Vec2::ZERO, 5.0)
            .iter()
            .map(|r| r.id)
            .collect();
        assert_eq!(all, [3, 1, 2]);

        let mut no_lights = Filter::default();
        no_lights.set(Kind::Light, false);
        let marquee = in_box(
            &level,
            no_lights,
            256.0,
            &sprites,
            Vec2::splat(-100.0),
            Vec2::splat(100.0),
        );
        assert!(marquee.is_empty(), "256-unit placeholders don't fit");
        let marquee = in_box(
            &level,
            Filter::default(),
            256.0,
            &sprites,
            Vec2::splat(-100.0),
            Vec2::splat(100.0),
        );
        assert_eq!(marquee.len(), 1, "only the light's icon is inside");
    }

    #[test]
    fn single_sprite_box_turns_with_it() {
        let shape = Shape::Sprite {
            quad: Quad {
                center: Vec2::ONE,
                half: Vec2::new(-2.0, 1.0),
                rotation: 0.5,
            },
            mirror: false,
            alpha: None,
        };
        let b = selection_box(std::slice::from_ref(&shape)).unwrap();
        assert_eq!(b.rotation, 0.5);
        assert_eq!(b.half, Vec2::new(2.0, 1.0));
        let two = selection_box(&[shape.clone(), shape]).unwrap();
        assert_eq!(two.rotation, 0.0);
    }
}
