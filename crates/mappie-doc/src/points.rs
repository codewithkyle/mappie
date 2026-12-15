//! Editing the points of tiled areas, patterns, walls and paths.
//!
//! A room's floor and the wall built around it share corners, so moving,
//! adding or removing a point on one does the same to the other wherever
//! they meet. Doors and windows set in an edited wall stay seated in it.

use glam::Vec2;

use crate::edit::{Element, ElementRef, Kind};
use crate::{Level, Portal, Transform, Wall};

/// Points closer than this are the same corner.
const SAME: f32 = 0.01;

/// One point of an element: `ring` 0 is a tiled area's outline or a wall's
/// or path's line, rings after it are the area's holes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Vertex {
    pub element: ElementRef,
    pub ring: usize,
    pub index: usize,
}

/// Whether `kind` has points to edit.
pub fn editable(kind: Kind) -> bool {
    // Spelt out kind by kind, here and below, so a new kind has to say.
    match kind {
        Kind::Tiles | Kind::Pattern | Kind::Wall | Kind::Path | Kind::Roof => true,
        Kind::Object | Kind::Portal | Kind::Light => false,
    }
}

/// An element's point rings in world space, and whether each closes back
/// on itself.
pub fn rings(e: &Element) -> Vec<(Vec<Vec2>, bool)> {
    match e {
        Element::Tiles(t) => std::iter::once(&t.outline)
            .chain(&t.holes)
            .map(|r| (r.clone(), true))
            .collect(),
        Element::Roof(r) => std::iter::once(&r.outline)
            .chain(&r.holes)
            .map(|r| (r.clone(), true))
            .collect(),
        Element::Pattern(p) => vec![(p.outline(), true)],
        Element::Wall(w) => vec![(w.points.clone(), w.closed)],
        Element::Path(p) => vec![(p.transform.apply_all(&p.points), p.closed)],
        Element::Object(_) | Element::Portal(_) | Element::Light(_) => Vec::new(),
    }
}

fn rings_mut(e: &mut Element) -> Vec<&mut Vec<Vec2>> {
    match e {
        Element::Tiles(t) => std::iter::once(&mut t.outline)
            .chain(t.holes.iter_mut())
            .collect(),
        Element::Roof(r) => std::iter::once(&mut r.outline)
            .chain(r.holes.iter_mut())
            .collect(),
        Element::Pattern(p) => vec![&mut p.points],
        Element::Wall(w) => vec![&mut w.points],
        Element::Path(p) => vec![&mut p.points],
        Element::Object(_) | Element::Portal(_) | Element::Light(_) => Vec::new(),
    }
}

/// World point `p` as `e` stores its points: paths and patterns keep
/// theirs relative to their transform.
fn stored(e: &Element, p: Vec2) -> Vec2 {
    match e {
        Element::Path(path) => local(&path.transform, p),
        Element::Pattern(pattern) => local(&pattern.shape(), p),
        _ => p,
    }
}

fn local(t: &Transform, p: Vec2) -> Vec2 {
    Vec2::from_angle(-t.rotation).rotate(p - t.position) / t.scale
}

/// The fewest points a ring can keep.
fn min_points(e: &Element) -> usize {
    match e {
        Element::Wall(w) if !w.closed => 2,
        Element::Path(p) if !p.closed => 2,
        _ => 3,
    }
}

/// The elements that go with `r` when its points change: a room's wall
/// and the floor it was built around, then the portals set in any of
/// those walls. `r`'s own element comes first.
pub fn affected(level: &Level, r: ElementRef) -> Vec<Element> {
    let Some(e) = level.element(r) else {
        return Vec::new();
    };
    let partners: Vec<Element> = match &e {
        Element::Tiles(t) => level
            .walls
            .iter()
            .filter(|w| Some(w.id) == t.wall)
            .map(|w| Element::Wall(w.clone()))
            .collect(),
        Element::Wall(w) => level
            .tiles
            .iter()
            .filter(|t| t.wall == Some(w.id))
            .map(|t| Element::Tiles(t.clone()))
            .collect(),
        _ => Vec::new(),
    };
    let mut out = vec![e];
    out.extend(partners);
    let walls: Vec<_> = out
        .iter()
        .filter_map(|e| match e {
            Element::Wall(w) => Some(w.id),
            _ => None,
        })
        .collect();
    let portals = level
        .portals
        .iter()
        .filter(|p| p.wall.is_some_and(|at| walls.contains(&at.wall)));
    out.extend(portals.map(|p| Element::Portal(p.clone())));
    out
}

/// Moves point `v` to `to`, along with the corners its room's wall or
/// floor shares with it. Returns every element that changed.
pub fn move_point(level: &Level, v: Vertex, to: Vec2) -> Vec<Element> {
    let mut out = affected(level, v.element);
    let Some(from) = point(out.first(), v) else {
        return Vec::new();
    };
    let own = stored(&out[0], to);
    for (i, e) in out.iter_mut().enumerate() {
        for (k, r) in rings_mut(e).into_iter().enumerate() {
            if i == 0 {
                if k == v.ring {
                    r[v.index] = own;
                }
                continue;
            }
            for p in r.iter_mut().filter(|p| p.distance(from) <= SAME) {
                *p = to;
            }
        }
    }
    seat_portals(level, out)
}

/// Adds a point at `at` on edge `edge` of `ring` (from point `edge` to the
/// next), and on the matching edge of its room's wall or floor.
pub fn insert_point(
    level: &Level,
    element: ElementRef,
    ring: usize,
    edge: usize,
    at: Vec2,
) -> Vec<Element> {
    let Some(e) = level.element(element) else {
        return Vec::new();
    };
    let Some((points, closed)) = rings(&e).into_iter().nth(ring) else {
        return Vec::new();
    };
    let n = points.len();
    if edge >= n || (!closed && edge + 1 >= n) {
        return Vec::new();
    }
    let (a, b) = (points[edge], points[(edge + 1) % n]);
    let own = stored(&e, at);
    let mut out = affected(level, element);
    for (i, e) in out.iter_mut().enumerate() {
        let closed: Vec<bool> = rings(e).iter().map(|r| r.1).collect();
        for (k, r) in rings_mut(e).into_iter().enumerate() {
            if i == 0 {
                if k == ring {
                    r.insert(edge + 1, own);
                }
                continue;
            }
            let m = r.len();
            let segments = if closed[k] { m } else { m.saturating_sub(1) };
            let hit = (0..segments).find(|&j| {
                let (p, q) = (r[j], r[(j + 1) % m]);
                (p.distance(a) <= SAME && q.distance(b) <= SAME)
                    || (p.distance(b) <= SAME && q.distance(a) <= SAME)
            });
            if let Some(j) = hit {
                r.insert(j + 1, at);
            }
        }
    }
    seat_portals(level, out)
}

/// Removes point `v`, and the matching corner of its room's wall or floor.
/// Returns nothing if `v`'s ring would get too few points.
pub fn remove_point(level: &Level, v: Vertex) -> Vec<Element> {
    let mut out = affected(level, v.element);
    let Some(from) = point(out.first(), v) else {
        return Vec::new();
    };
    if rings(&out[0])[v.ring].0.len() <= min_points(&out[0]) {
        return Vec::new();
    }
    for (i, e) in out.iter_mut().enumerate() {
        let min = min_points(e);
        for (k, r) in rings_mut(e).into_iter().enumerate() {
            if i == 0 {
                if k == v.ring {
                    r.remove(v.index);
                }
            } else if r.len() > min
                && let Some(j) = r.iter().position(|p| p.distance(from) <= SAME)
            {
                r.remove(j);
            }
        }
    }
    seat_portals(level, out)
}

/// Where `v` is on `e`, if it exists.
fn point(e: Option<&Element>, v: Vertex) -> Option<Vec2> {
    rings(e?).get(v.ring)?.0.get(v.index).copied()
}

/// Puts the portals in `out` back in their (edited) walls, also in `out`,
/// and keeps only the elements that changed.
fn seat_portals(level: &Level, mut out: Vec<Element>) -> Vec<Element> {
    let walls: Vec<(Wall, Wall)> = out
        .iter()
        .filter_map(|e| match e {
            Element::Wall(new) => level
                .walls
                .iter()
                .find(|w| w.id == new.id)
                .map(|old| (old.clone(), new.clone())),
            _ => None,
        })
        .collect();
    for e in &mut out {
        if let Element::Portal(p) = e
            && let Some((old, new)) = p
                .wall
                .and_then(|at| walls.iter().find(|(w, _)| w.id == at.wall))
        {
            reseat(p, old, new);
        }
    }
    out.retain(|e| level.element(e.reference()).as_ref() != Some(e));
    out
}

/// The ends of segment `i` of `w`.
pub(crate) fn segment(w: &Wall, i: usize) -> Option<(Vec2, Vec2)> {
    (i < w.segments()).then(|| (w.points[i], w.points[(i + 1) % w.points.len()]))
}

/// Moves `p` with its wall going from `old` to `new`. If the wall kept
/// its points, the portal keeps its place along its segment; otherwise it
/// moves to the nearest spot on the new wall.
fn reseat(p: &mut Portal, old: &Wall, new: &Wall) {
    let Some(at) = &mut p.wall else { return };
    let Some((a, b)) = segment(old, at.segment as usize) else {
        return;
    };
    if new.points.len() != old.points.len() {
        let pos = a.lerp(b, at.t);
        let nearest = (0..new.points.len())
            .filter_map(|i| segment(new, i).map(|s| (i, s)))
            .map(|(i, (c, d))| {
                let cd = d - c;
                let t = ((pos - c).dot(cd) / cd.length_squared().max(1e-6)).clamp(0.0, 1.0);
                (i, t, pos.distance(c + cd * t))
            })
            .min_by(|x, y| x.2.total_cmp(&y.2));
        let Some((i, t, _)) = nearest else { return };
        at.segment = i as u32;
        at.t = t;
    }
    let Some((c, d)) = segment(new, at.segment as usize) else {
        return;
    };
    let turn = angle(d - c) - angle(b - a);
    p.transform.position = c.lerp(d, at.t);
    p.transform.rotation += turn;
    if let Some(dir) = &mut p.direction {
        *dir = Vec2::from_angle(turn).rotate(*dir);
    }
}

pub(crate) fn angle(v: Vec2) -> f32 {
    v.y.atan2(v.x)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Blocks, Color, PathElement, Pattern, Tiles, WallAttachment};

    const FLOOR: ElementRef = ElementRef {
        kind: Kind::Tiles,
        id: 1,
    };
    const WALL: ElementRef = ElementRef {
        kind: Kind::Wall,
        id: 2,
    };

    /// A square room, 0..512, walled all round with a door halfway along
    /// the top.
    fn level() -> Level {
        let square = vec![
            Vec2::ZERO,
            Vec2::new(512.0, 0.0),
            Vec2::splat(512.0),
            Vec2::new(0.0, 512.0),
        ];
        Level {
            tiles: vec![Tiles {
                id: 1,
                outline: square.clone(),
                holes: Vec::new(),
                tileset: "stone".into(),
                color: Color::WHITE,
                origin: Vec2::ZERO,
                rotation: 0.0,
                wall: Some(2),
            }],
            walls: vec![Wall {
                id: 2,
                points: square,
                closed: true,
                texture: "wall".into(),
                color: Color::WHITE,
                kind: 0,
                joint: 0,
                normalize_uv: false,
                shadow: false,
                blocks: Blocks::LightAndVision,
                blocked_side: Default::default(),
            }],
            portals: vec![Portal {
                id: 3,
                transform: Transform {
                    position: Vec2::new(256.0, 0.0),
                    ..Default::default()
                },
                direction: None,
                texture: "door".into(),
                radius: 64.0,
                closed: true,
                kind: None,
                wall: Some(WallAttachment {
                    wall: 2,
                    segment: 0,
                    t: 0.5,
                }),
            }],
            ..Default::default()
        }
    }

    fn apply(level: &mut Level, edit: impl FnOnce(&Level) -> Vec<Element>) {
        for e in edit(level) {
            let i = level.index_of(e.reference()).unwrap();
            level.replace(i, e);
        }
    }

    #[test]
    fn moving_a_floor_corner_moves_the_wall_and_its_door() {
        let mut level = level();
        let v = Vertex {
            element: FLOOR,
            ring: 0,
            index: 1,
        };
        let changed = move_point(&level, v, Vec2::new(768.0, 0.0));
        assert_eq!(changed.len(), 3, "floor, wall and door");
        apply(&mut level, |_| changed);
        assert_eq!(level.tiles[0].outline[1], Vec2::new(768.0, 0.0));
        assert_eq!(level.walls[0].points[1], Vec2::new(768.0, 0.0));
        // Still halfway along the longer top wall.
        assert_eq!(level.portals[0].transform.position, Vec2::new(384.0, 0.0));
    }

    #[test]
    fn moving_a_wall_corner_moves_the_floor() {
        let mut level = level();
        let v = Vertex {
            element: WALL,
            ring: 0,
            index: 2,
        };
        apply(&mut level, |l| move_point(l, v, Vec2::splat(640.0)));
        assert_eq!(level.tiles[0].outline[2], Vec2::splat(640.0));
        assert_eq!(level.tiles[0].origin, Vec2::ZERO, "tiles stay put");
        assert_eq!(
            level.portals[0].transform.position,
            Vec2::new(256.0, 0.0),
            "the door's wall didn't move"
        );
    }

    #[test]
    fn points_added_and_removed_on_both() {
        let mut level = level();
        let at = Vec2::new(128.0, 0.0);
        apply(&mut level, |l| insert_point(l, FLOOR, 0, 0, at));
        assert_eq!(level.tiles[0].outline[1], at);
        assert_eq!(level.walls[0].points[1], at);
        // The door, past the new point, is now on the wall's second segment.
        let door = &level.portals[0];
        assert_eq!(door.wall.unwrap().segment, 1);
        assert_eq!(door.transform.position, Vec2::new(256.0, 0.0));

        let v = Vertex {
            element: WALL,
            ring: 0,
            index: 1,
        };
        apply(&mut level, |l| remove_point(l, v));
        assert_eq!(level.tiles[0].outline.len(), 4);
        assert_eq!(level.walls[0].points.len(), 4);
        let door = &level.portals[0];
        assert_eq!(door.wall.unwrap().segment, 0);
        assert_eq!(door.transform.position, Vec2::new(256.0, 0.0));
    }

    const PATH: ElementRef = ElementRef {
        kind: Kind::Path,
        id: 4,
    };

    /// A three-point path, turned a quarter and doubled in size, so its
    /// points are at (100, 50), (100, 250) and (100, 450) on the map.
    fn path_level() -> Level {
        Level {
            paths: vec![PathElement {
                shadow: None,
                glow: Default::default(),
                id: 4,
                transform: Transform {
                    position: Vec2::new(100.0, 50.0),
                    rotation: std::f32::consts::FRAC_PI_2,
                    scale: Vec2::splat(2.0),
                },
                points: vec![Vec2::ZERO, Vec2::new(100.0, 0.0), Vec2::new(200.0, 0.0)],
                closed: false,
                smoothness: 1.0,
                texture: "cliff".into(),
                width: 256.0,
                layer: 100,
                fade_in: false,
                fade_out: false,
                grow: false,
                shrink: false,
                blocks: Blocks::None,
                blocked_side: Default::default(),
                height: Default::default(),
            }],
            ..Default::default()
        }
    }

    fn world_points(level: &Level) -> Vec<Vec2> {
        let path = level.element(PATH).unwrap();
        rings(&path).swap_remove(0).0
    }

    fn assert_near(got: &[Vec2], want: &[Vec2]) {
        assert_eq!(got.len(), want.len(), "{got:?}");
        for (g, w) in got.iter().zip(want) {
            assert!(g.abs_diff_eq(*w, 0.01), "{got:?} {want:?}");
        }
    }

    #[test]
    fn a_turned_paths_points_are_where_they_show() {
        let want = [
            Vec2::new(100.0, 50.0),
            Vec2::new(100.0, 250.0),
            Vec2::new(100.0, 450.0),
        ];
        assert_near(&world_points(&path_level()), &want);
    }

    #[test]
    fn a_turned_paths_point_lands_under_the_cursor() {
        let mut level = path_level();
        let v = Vertex {
            element: PATH,
            ring: 0,
            index: 1,
        };
        let to = Vec2::new(300.0, 260.0);
        apply(&mut level, |l| move_point(l, v, to));
        let want = [Vec2::new(100.0, 50.0), to, Vec2::new(100.0, 450.0)];
        assert_near(&world_points(&level), &want);
        assert_eq!(level.paths[0].transform.position, Vec2::new(100.0, 50.0));
    }

    #[test]
    fn a_paths_points_can_be_added_and_removed() {
        let mut level = path_level();
        let at = Vec2::new(90.0, 150.0);
        apply(&mut level, |l| insert_point(l, PATH, 0, 0, at));
        assert_near(&world_points(&level)[..2], &[Vec2::new(100.0, 50.0), at]);
        assert_eq!(level.paths[0].points.len(), 4);

        let v = |index| Vertex {
            element: PATH,
            ring: 0,
            index,
        };
        apply(&mut level, |l| remove_point(l, v(1)));
        apply(&mut level, |l| remove_point(l, v(1)));
        assert_eq!(level.paths[0].points.len(), 2, "an open line can be two");
        assert!(remove_point(&level, v(0)).is_empty());
    }

    /// A triangle pattern whose shape is turned a quarter and doubled in
    /// size, while its texture is turned another way.
    fn pattern_level() -> Level {
        Level {
            patterns: vec![Pattern {
                glow: Default::default(),
                id: 5,
                transform: Transform {
                    position: Vec2::new(100.0, 50.0),
                    rotation: 1.0,
                    scale: Vec2::splat(2.0),
                },
                shape_rotation: std::f32::consts::FRAC_PI_2,
                points: vec![Vec2::ZERO, Vec2::new(100.0, 0.0), Vec2::new(0.0, 100.0)],
                layer: 100,
                color: Color::WHITE,
                outline: false,
                texture: "stone".into(),
            }],
            ..Default::default()
        }
    }

    #[test]
    fn a_patterns_points_are_edited_where_they_show() {
        const PATTERN: ElementRef = ElementRef {
            kind: Kind::Pattern,
            id: 5,
        };
        assert!(editable(Kind::Pattern));
        let mut level = pattern_level();
        let shown = |l: &Level| rings(&l.element(PATTERN).unwrap()).swap_remove(0);
        let (points, closed) = shown(&level);
        assert!(closed);
        let start = [
            Vec2::new(100.0, 50.0),
            Vec2::new(100.0, 250.0),
            Vec2::new(-100.0, 50.0),
        ];
        assert_near(&points, &start);

        let to = Vec2::new(300.0, 260.0);
        let v = |index| Vertex {
            element: PATTERN,
            ring: 0,
            index,
        };
        apply(&mut level, |l| move_point(l, v(1), to));
        assert_near(&shown(&level).0, &[start[0], to, start[2]]);

        let at = Vec2::new(0.0, 0.0);
        apply(&mut level, |l| insert_point(l, PATTERN, 0, 2, at));
        assert_near(&shown(&level).0, &[start[0], to, start[2], at]);
        apply(&mut level, |l| remove_point(l, v(3)));
        assert!(
            remove_point(&level, v(0)).is_empty(),
            "a pattern keeps three"
        );
        assert_eq!(
            level.patterns[0].transform,
            pattern_level().patterns[0].transform
        );
    }

    #[test]
    fn rings_keep_enough_points() {
        let mut level = level();
        let v = Vertex {
            element: FLOOR,
            ring: 0,
            index: 0,
        };
        apply(&mut level, |l| remove_point(l, v));
        assert_eq!(level.tiles[0].outline.len(), 3);
        assert!(remove_point(&level, v).is_empty());
    }
}
