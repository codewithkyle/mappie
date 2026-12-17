//! Building rooms: floor tiles with a wall around them.
//!
//! A room drawn over other rooms joins them. Their walls become one wall
//! around the whole, doors in the stretches of old wall still on the
//! outside stay where they are, and the ones left inside are removed.
//! Floor with the same tiles joins the new floor, and other floor under it
//! is replaced. Cutting a room out takes its shape out of floors and walls.
//!
//! Only closed walls take part: freestanding wall lines are left alone.

use std::f32::consts::PI;

use glam::Vec2;
use i_overlay::core::fill_rule::FillRule;
use i_overlay::core::overlay_rule::OverlayRule;
use i_overlay::float::simplify::SimplifyShape;
use i_overlay::float::single::SingleFloatOverlay;

use crate::edit::{EditBuilder, Element, ElementRef, Kind};
use crate::points::{angle, segment};
use crate::tiles::{Contour, area, contour, point};
use crate::{AssetPath, Blocks, Color, ElementId, Level, Portal, Tiles, Wall, WallAttachment};

pub(crate) type Shapes = Vec<Vec<Contour>>;

/// Overlaps smaller than this (in square world units) don't count.
const MIN_AREA: f64 = 1.0;
/// Doors this close to a new wall stay in it.
const ON_WALL: f32 = 1.0;

/// What a new room is made of.
#[derive(Debug, Clone, PartialEq)]
pub struct RoomStyle {
    pub tileset: AssetPath,
    pub color: Color,
    /// `None` lays floor only and leaves walls alone.
    pub wall: Option<WallStyle>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WallStyle {
    pub texture: AssetPath,
    pub color: Color,
}

/// Builds a room in the polygon `shape`, joining any rooms it overlaps.
/// Returns the room's floor.
pub fn add(b: &mut EditBuilder, shape: &[Vec2], style: &RoomStyle) -> Vec<ElementRef> {
    let new = simplify(vec![contour(shape)], FillRule::NonZero);
    if area(&new) <= MIN_AREA {
        return Vec::new();
    }

    // Walls first, so the floor can point at the new one.
    let mut wall = None;
    let mut joined: Vec<ElementId> = Vec::new();
    if let Some(ws) = &style.wall {
        let old: Vec<Wall> = b
            .level()
            .walls
            .iter()
            .filter(|w| overlaps(&wall_shape(w), &new))
            .cloned()
            .collect();
        let region = old
            .iter()
            .fold(new.clone(), |acc, w| union(&acc, &wall_shape(w)));
        let base = old.first().cloned().unwrap_or_else(|| Wall {
            id: 0,
            points: Vec::new(),
            closed: true,
            texture: String::new(),
            color: Color::WHITE,
            kind: 0,
            joint: 1,
            normalize_uv: true,
            shadow: false,
            blocks: Blocks::LightAndVision,
            blocked_side: Default::default(),
        });
        let walls: Vec<Wall> = rings(&region)
            .map(|points| {
                keep_side(
                    &base,
                    Wall {
                        points,
                        texture: ws.texture.clone(),
                        color: ws.color,
                        ..base.clone()
                    },
                )
            })
            .collect();
        joined = old.iter().map(|w| w.id).collect();
        let ids = rebuild_walls(b, &old, walls);
        wall = ids.first().copied();
    }

    // Floor with the same tiles joins; other floor makes way.
    let mut floor = new.clone();
    let mut kept: Option<Tiles> = None;
    let same = |t: &Tiles, kept: &Option<Tiles>| {
        t.tileset == style.tileset
            && t.color == style.color
            && kept
                .as_ref()
                .is_none_or(|k| k.origin == t.origin && k.rotation == t.rotation)
    };
    for t in b.level().tiles.clone() {
        let shape = tiles_shape(&t);
        if !overlaps(&shape, &new) {
            continue;
        }
        if same(&t, &kept) {
            floor = union(&floor, &shape);
            match &mut kept {
                None => kept = Some(t),
                Some(k) => {
                    k.wall = k.wall.or(t.wall);
                    b.remove(reference(&t));
                }
            }
        } else {
            replace_tiles(b, &t, difference(&shape, &new));
        }
    }
    let mut base = kept.unwrap_or_else(|| Tiles {
        id: 0,
        outline: Vec::new(),
        holes: Vec::new(),
        tileset: style.tileset.clone(),
        color: style.color,
        origin: Vec2::ZERO,
        rotation: 0.0,
        wall: None,
    });
    if wall.is_some() {
        base.wall = wall;
    }
    let made = replace_tiles(b, &base, floor);

    // Floor that belonged to a joined wall now belongs to the new one.
    if let Some(wall) = wall {
        for t in b.level().tiles.clone() {
            if t.wall.is_some_and(|w| joined.contains(&w)) {
                b.modify(Element::Tiles(Tiles {
                    wall: Some(wall),
                    ..t
                }));
            }
        }
    }
    made
}

/// Cuts the polygon `shape` out of floors, and out of closed walls too if
/// `walls`. A room cut in two becomes two rooms, each with its own wall.
/// Returns the floors that are left of what was cut.
pub fn cut(b: &mut EditBuilder, shape: &[Vec2], walls: bool) -> Vec<ElementRef> {
    let gone = simplify(vec![contour(shape)], FillRule::NonZero);
    if area(&gone) <= MIN_AREA {
        return Vec::new();
    }
    let mut left = Vec::new();
    for t in b.level().tiles.clone() {
        let shape = tiles_shape(&t);
        if overlaps(&shape, &gone) {
            left.extend(replace_tiles(b, &t, difference(&shape, &gone)));
        }
    }
    if !walls {
        return left;
    }
    for w in b.level().walls.clone() {
        let shape = wall_shape(&w);
        if !overlaps(&shape, &gone) {
            continue;
        }
        let rest = difference(&shape, &gone);
        let pieces: Vec<Wall> = rings(&rest)
            .map(|points| {
                keep_side(
                    &w,
                    Wall {
                        points,
                        ..w.clone()
                    },
                )
            })
            .collect();
        let ids = rebuild_walls(b, std::slice::from_ref(&w), pieces.clone());
        // Each floor goes with the piece of wall around it.
        for t in b.level().tiles.clone() {
            if t.wall != Some(w.id) {
                continue;
            }
            let floor = tiles_shape(&t);
            let around = pieces
                .iter()
                .zip(&ids)
                .map(|(p, &id)| (area(&intersect(&floor, &wall_shape(p))), id))
                .filter(|&(a, _)| a > MIN_AREA)
                .max_by(|a, b| a.0.total_cmp(&b.0))
                .map(|(_, id)| id);
            b.modify(Element::Tiles(Tiles { wall: around, ..t }));
        }
    }
    left
}

/// Replaces the walls `old` with `new`, giving the first new wall the
/// first old one's id. Doors in the old walls move to the nearest new wall
/// if they're on it, and are removed if not. Returns the new walls' ids.
/// `new`, made from `old`'s shape, blocking the same side of it as `old`
/// does: inside or outside, whichever way round its points now go.
fn keep_side(old: &Wall, mut new: Wall) -> Wall {
    let turn = |w: &Wall| crate::geom::signed_area(&w.points);
    if old.blocked_side.one_way() && turn(old) * turn(&new) < 0.0 {
        new.blocked_side = new.blocked_side.flipped();
    }
    new
}

fn rebuild_walls(b: &mut EditBuilder, old: &[Wall], new: Vec<Wall>) -> Vec<ElementId> {
    let portals: Vec<Portal> = b
        .level()
        .portals
        .iter()
        .filter(|p| p.wall.is_some_and(|at| old.iter().any(|w| w.id == at.wall)))
        .cloned()
        .collect();
    let mut ids = Vec::new();
    let mut placed = Vec::new();
    for (i, mut w) in new.into_iter().enumerate() {
        match old.first().filter(|_| i == 0) {
            Some(first) => {
                w.id = first.id;
                b.modify(Element::Wall(w.clone()));
            }
            None => w.id = b.add(Element::Wall(w.clone())).id,
        }
        ids.push(w.id);
        placed.push(w);
    }
    let keep = ids.first().copied();
    for w in old {
        if Some(w.id) != keep {
            b.remove(ElementRef {
                kind: Kind::Wall,
                id: w.id,
            });
        }
    }
    for p in portals {
        let old_wall = old
            .iter()
            .find(|w| p.wall.is_some_and(|at| at.wall == w.id));
        match old_wall.and_then(|w| reattach(&p, w, &placed)) {
            Some(moved) => b.modify(Element::Portal(moved)),
            None => b.remove(ElementRef {
                kind: Kind::Portal,
                id: p.id,
            }),
        }
    }
    ids
}

/// `p` set in the nearest of `walls`, or `None` if it isn't on any.
fn reattach(p: &Portal, old: &Wall, walls: &[Wall]) -> Option<Portal> {
    let at = p.wall?;
    let (a, b) = segment(old, at.segment as usize)?;
    let pos = a.lerp(b, at.t);
    let (wall, i, t, dist) = walls
        .iter()
        .flat_map(|w| (0..w.points.len()).filter_map(move |i| Some((w, i, segment(w, i)?))))
        .map(|(w, i, (c, d))| {
            let cd = d - c;
            let t = ((pos - c).dot(cd) / cd.length_squared().max(1e-6)).clamp(0.0, 1.0);
            (w, i, t, pos.distance(c + cd * t))
        })
        .min_by(|x, y| x.3.total_cmp(&y.3))?;
    if dist > ON_WALL {
        return None;
    }
    let (c, d) = segment(wall, i)?;
    // Turn with the wall's line, but not when it merely runs the other way.
    let turn = angle(d - c) - angle(b - a);
    let turn = turn - PI * (turn / PI).round();
    let mut p = p.clone();
    p.wall = Some(WallAttachment {
        wall: wall.id,
        segment: i as u32,
        t,
    });
    p.transform.position = c.lerp(d, t);
    p.transform.rotation += turn;
    if let Some(dir) = &mut p.direction {
        *dir = Vec2::from_angle(turn).rotate(*dir);
    }
    Some(p)
}

/// Sets `t`'s area to `shapes`, biggest piece first. Extra pieces become new
/// tiles like it, and no pieces removes it. Returns the tiles left.
fn replace_tiles(b: &mut EditBuilder, t: &Tiles, mut shapes: Shapes) -> Vec<ElementRef> {
    shapes.retain(|s| area(std::slice::from_ref(s)) > MIN_AREA);
    shapes.sort_by(|x, y| area(std::slice::from_ref(y)).total_cmp(&area(std::slice::from_ref(x))));
    let exists = b.level().index_of(reference(t)).is_some();
    if shapes.is_empty() && exists {
        b.remove(reference(t));
    }
    let mut out = Vec::new();
    for (i, shape) in shapes.into_iter().enumerate() {
        let mut rings = shape.iter().map(|c| c.iter().copied().map(point).collect());
        let piece = Tiles {
            outline: rings.next().unwrap_or_default(),
            holes: rings.collect(),
            ..t.clone()
        };
        if i == 0 && exists {
            out.push(reference(&piece));
            b.modify(Element::Tiles(piece));
        } else {
            out.push(b.add(Element::Tiles(piece)));
        }
    }
    out
}

fn reference(t: &Tiles) -> ElementRef {
    ElementRef {
        kind: Kind::Tiles,
        id: t.id,
    }
}

/// Every contour of `shapes` as a closed wall line.
fn rings(shapes: &Shapes) -> impl Iterator<Item = Vec<Vec2>> {
    shapes
        .iter()
        .flatten()
        .filter(|c| c.len() >= 3)
        .map(|c| c.iter().copied().map(point).collect())
}

fn tiles_shape(t: &Tiles) -> Shapes {
    holed(&t.outline, &t.holes)
}

/// The area inside `outline` but outside `holes`.
pub(crate) fn holed(outline: &[Vec2], holes: &[Vec<Vec2>]) -> Shapes {
    let rings = std::iter::once(outline).chain(holes.iter().map(Vec::as_slice));
    simplify(rings.map(contour).collect(), FillRule::EvenOdd)
}

/// The area a closed wall goes around; nothing for wall lines.
fn wall_shape(w: &Wall) -> Shapes {
    if !w.closed || w.points.len() < 3 {
        return Vec::new();
    }
    simplify(vec![contour(&w.points)], FillRule::NonZero)
}

/// Cleans up self-crossings and puts contours in the overlay's winding,
/// so later operations can combine shapes with the non-zero rule.
pub(crate) fn simplify(contours: Vec<Contour>, rule: FillRule) -> Shapes {
    contours.simplify_shape(rule)
}

pub(crate) fn union(a: &Shapes, b: &Shapes) -> Shapes {
    a.overlay(b, OverlayRule::Union, FillRule::NonZero)
}

pub(crate) fn difference(a: &Shapes, b: &Shapes) -> Shapes {
    a.overlay(b, OverlayRule::Difference, FillRule::NonZero)
}

fn intersect(a: &Shapes, b: &Shapes) -> Shapes {
    a.overlay(b, OverlayRule::Intersect, FillRule::NonZero)
}

fn overlaps(a: &Shapes, b: &Shapes) -> bool {
    !a.is_empty() && !b.is_empty() && area(&intersect(a, b)) > MIN_AREA
}

/// The look of the last walled room on `level`, so a tool can offer more
/// of the same.
pub fn last_style(level: &Level) -> Option<RoomStyle> {
    let t = level.tiles.iter().rev().find(|t| t.wall.is_some())?;
    let w = level.walls.iter().find(|w| Some(w.id) == t.wall)?;
    Some(RoomStyle {
        tileset: t.tileset.clone(),
        color: t.color,
        wall: Some(WallStyle {
            texture: w.texture.clone(),
            color: w.color,
        }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BlockedSide, Document, Grid, Transform};

    fn doc(level: Level) -> Document {
        Document {
            format: crate::FORMAT_NAME.into(),
            version: crate::FORMAT_VERSION,
            grid: Grid {
                cell_size: 256.0,
                width: 20,
                height: 20,
                color: Color::WHITE,
                texture: None,
            },
            packs: Vec::new(),
            uses_default_assets: true,
            next_id: 100,
            object_shadows: Default::default(),
            lighting: Default::default(),
            water_effects: Default::default(),
            luts: Vec::new(),
            levels: vec![level],
            imported_from: None,
        }
    }

    fn rect(x0: f32, y0: f32, x1: f32, y1: f32) -> Vec<Vec2> {
        vec![
            Vec2::new(x0, y0),
            Vec2::new(x1, y0),
            Vec2::new(x1, y1),
            Vec2::new(x0, y1),
        ]
    }

    fn style(tileset: &str) -> RoomStyle {
        RoomStyle {
            tileset: tileset.into(),
            color: Color::WHITE,
            wall: Some(WallStyle {
                texture: "wall".into(),
                color: Color::WHITE,
            }),
        }
    }

    fn door(id: ElementId, wall: ElementId, at: Vec2, segment: u32, t: f32) -> Portal {
        Portal {
            id,
            transform: Transform {
                position: at,
                ..Default::default()
            },
            direction: Some(Vec2::X),
            texture: "door".into(),
            radius: 64.0,
            closed: true,
            kind: None,
            wall: Some(WallAttachment { wall, segment, t }),
        }
    }

    /// A door in `wall` at `at`, on whichever segment runs through it.
    fn door_at(id: ElementId, wall: &Wall, at: Vec2) -> Portal {
        (0..wall.points.len())
            .find_map(|i| {
                let (c, e) = segment(wall, i)?;
                let t = (at - c).dot(e - c) / (e - c).length_squared();
                (c.lerp(e, t).distance(at) < 1e-3 && (0.0..=1.0).contains(&t))
                    .then(|| door(id, wall.id, at, i as u32, t))
            })
            .expect("on the wall")
    }

    fn build(d: &mut Document, shape: &[Vec2], s: &RoomStyle) -> Vec<ElementRef> {
        let mut b = EditBuilder::new(d, 0, "Room");
        add(&mut b, shape, s)
    }

    fn shape_area(points: &[Vec2]) -> f64 {
        area(&[vec![contour(points)]])
    }

    #[test]
    fn a_room_gets_floor_and_wall() {
        let mut d = doc(Level::default());
        let made = build(&mut d, &rect(0.0, 0.0, 512.0, 768.0), &style("stone"));
        let level = &d.levels[0];
        assert_eq!(made.len(), 1);
        let [floor] = level.tiles.as_slice() else {
            panic!()
        };
        let [wall] = level.walls.as_slice() else {
            panic!()
        };
        assert_eq!(made[0].id, floor.id);
        assert_eq!(floor.wall, Some(wall.id));
        assert!(wall.closed);
        assert_eq!(wall.points.len(), 4);
        assert_eq!(shape_area(&floor.outline), 512.0 * 768.0);
        assert_eq!(shape_area(&wall.points), 512.0 * 768.0);
        assert_eq!(floor.origin, Vec2::ZERO);
    }

    /// Two overlapping rooms make an L: one floor, one wall, the door on
    /// the outside kept, the one that ends up inside removed.
    #[test]
    fn overlapping_rooms_join() {
        let mut d = doc(Level::default());
        build(&mut d, &rect(0.0, 0.0, 512.0, 512.0), &style("stone"));
        let wall = d.levels[0].walls[0].clone();
        // Doors on the top (stays outside) and the right (ends up inside).
        d.levels[0].portals = vec![
            door_at(1, &wall, Vec2::new(256.0, 0.0)),
            door_at(2, &wall, Vec2::new(512.0, 384.0)),
        ];

        let made = build(&mut d, &rect(256.0, 256.0, 1024.0, 768.0), &style("stone"));
        let level = &d.levels[0];
        let [floor] = level.tiles.as_slice() else {
            panic!("{:?}", level.tiles)
        };
        let [wall2] = level.walls.as_slice() else {
            panic!("{:?}", level.walls)
        };
        assert_eq!(made, vec![reference(floor)]);
        assert_eq!(floor.wall, Some(wall2.id));
        assert_eq!(wall2.id, wall.id, "the joined wall keeps its id");
        assert_eq!(wall2.points.len(), 8);
        let total = 512.0 * 512.0 + 768.0 * 512.0 - 256.0 * 256.0;
        assert_eq!(shape_area(&floor.outline), total);
        assert_eq!(shape_area(&wall2.points), total);
        let [kept] = level.portals.as_slice() else {
            panic!("{:?}", level.portals)
        };
        assert_eq!(kept.id, 1);
        assert_eq!(kept.transform.rotation, 0.0, "a door doesn't flip");
        let at = kept.wall.unwrap();
        let (c, e) = segment(wall2, at.segment as usize).unwrap();
        assert!(c.lerp(e, at.t).distance(Vec2::new(256.0, 0.0)) < 1e-3);
    }

    /// A one-way wall that stops what's inside it still does once it's
    /// rebuilt, though its points may now go round the other way.
    #[test]
    fn a_joined_wall_blocks_the_same_side() {
        let turn = |p: &[Vec2]| {
            (0..p.len())
                .map(|i| p[i].perp_dot(p[(i + 1) % p.len()]))
                .sum::<f32>()
        };
        for reversed in [false, true] {
            let mut d = doc(Level::default());
            build(&mut d, &rect(0.0, 0.0, 512.0, 512.0), &style("stone"));
            let w = &mut d.levels[0].walls[0];
            if reversed {
                w.points.reverse();
            }
            // Which side the inside is on depends on the way round.
            let inside = if turn(&w.points) > 0.0 {
                BlockedSide::Right
            } else {
                BlockedSide::Left
            };
            w.blocked_side = inside;

            build(&mut d, &rect(256.0, 256.0, 1024.0, 768.0), &style("stone"));
            let [w] = d.levels[0].walls.as_slice() else {
                panic!()
            };
            let inside_now = if turn(&w.points) > 0.0 {
                BlockedSide::Right
            } else {
                BlockedSide::Left
            };
            assert_eq!(w.blocked_side, inside_now, "reversed: {reversed}");
        }
    }

    #[test]
    fn other_floor_makes_way_but_keeps_its_wall() {
        let mut d = doc(Level::default());
        build(&mut d, &rect(0.0, 0.0, 512.0, 512.0), &style("stone"));
        let made = build(&mut d, &rect(256.0, 0.0, 768.0, 512.0), &style("wood"));
        let level = &d.levels[0];
        let [stone, wood] = level.tiles.as_slice() else {
            panic!("{:?}", level.tiles)
        };
        let [wall] = level.walls.as_slice() else {
            panic!()
        };
        assert_eq!(made, vec![reference(wood)]);
        assert_eq!(
            (stone.tileset.as_str(), wood.tileset.as_str()),
            ("stone", "wood")
        );
        assert_eq!(shape_area(&stone.outline), 256.0 * 512.0);
        assert_eq!(shape_area(&wood.outline), 512.0 * 512.0);
        assert_eq!((stone.wall, wood.wall), (Some(wall.id), Some(wall.id)));
        assert_eq!(shape_area(&wall.points), 768.0 * 512.0);
    }

    #[test]
    fn floor_only_leaves_walls_alone() {
        let mut d = doc(Level::default());
        build(&mut d, &rect(0.0, 0.0, 512.0, 512.0), &style("stone"));
        let before = d.levels[0].walls.clone();
        let floor_only = RoomStyle {
            wall: None,
            ..style("stone")
        };
        build(&mut d, &rect(256.0, 0.0, 768.0, 512.0), &floor_only);
        let level = &d.levels[0];
        assert_eq!(level.walls, before);
        let [floor] = level.tiles.as_slice() else {
            panic!()
        };
        assert_eq!(shape_area(&floor.outline), 768.0 * 512.0);
        assert_eq!(floor.wall, Some(before[0].id));
    }

    #[test]
    fn cutting_a_room_in_two_makes_two_rooms() {
        let mut d = doc(Level::default());
        build(&mut d, &rect(0.0, 0.0, 768.0, 256.0), &style("stone"));
        let w = d.levels[0].walls[0].clone();
        d.levels[0].portals = vec![door_at(1, &w, Vec2::new(128.0, 0.0))];

        let mut b = EditBuilder::new(&mut d, 0, "Cut");
        let left = cut(&mut b, &rect(256.0, -64.0, 512.0, 320.0), true);
        drop(b);
        let level = &d.levels[0];
        assert_eq!(left.len(), 2);
        assert_eq!(level.tiles.len(), 2);
        assert_eq!(level.walls.len(), 2);
        for t in &level.tiles {
            assert_eq!(shape_area(&t.outline), 256.0 * 256.0);
            let w = level.walls.iter().find(|w| Some(w.id) == t.wall).unwrap();
            assert_eq!(w.points.iter().map(|p| p.x).sum::<f32>() / 4.0, {
                t.outline.iter().map(|p| p.x).sum::<f32>() / 4.0
            });
        }
        let [p] = level.portals.as_slice() else {
            panic!()
        };
        let w = level
            .walls
            .iter()
            .find(|w| w.id == p.wall.unwrap().wall)
            .unwrap();
        assert!(
            w.points.iter().all(|p| p.x <= 256.0),
            "the door stays in the left room"
        );
    }

    #[test]
    fn cutting_everything_removes_room_and_doors() {
        let mut d = doc(Level::default());
        build(&mut d, &rect(0.0, 0.0, 512.0, 512.0), &style("stone"));
        let w = d.levels[0].walls[0].clone();
        d.levels[0].portals = vec![door_at(1, &w, w.points[0].lerp(w.points[1], 0.5))];
        let mut b = EditBuilder::new(&mut d, 0, "Cut");
        assert!(cut(&mut b, &rect(-10.0, -10.0, 600.0, 600.0), true).is_empty());
        drop(b);
        let level = &d.levels[0];
        assert!(level.tiles.is_empty() && level.walls.is_empty() && level.portals.is_empty());
    }
}
