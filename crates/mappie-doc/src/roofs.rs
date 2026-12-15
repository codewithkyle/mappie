//! What keeps the sky off a level: rooms closed in by walls, roofs drawn by
//! hand, openings through both, and the levels standing over it.
//!
//! On its own level something is covered if it's closed in by walls, on a
//! cave's floor or under a drawn roof, and not under a drawn opening. What's
//! on the levels above covers it too, holes in their floors aside, whatever
//! openings its own level has.

use std::borrow::Cow;

use glam::Vec2;
use i_overlay::core::fill_rule::FillRule;

use crate::rooms::{Shapes, difference, holed, simplify, union};
use crate::tiles::{contour, point};
use crate::{Document, Grid, Height, Level, Roof, RoofKind, levels, sun};

/// Closed outlines of some areas, in world space: outer edges all go one
/// way round and the edges of holes the other.
pub type Loops = Vec<Vec<Vec2>>;

/// Areas roofed at one height over their level's floor.
#[derive(Debug, Clone, PartialEq)]
pub struct Cover {
    pub loops: Loops,
    pub height: Height,
}

/// What covers `level` itself.
pub fn of(level: &Level, grid: &Grid) -> Vec<Cover> {
    let openings = openings(level);
    let mut out = Vec::new();
    let closed_in = closed_in(level, grid, &openings);
    if !closed_in.is_empty() {
        out.push(Cover {
            loops: closed_in,
            height: Height::Full,
        });
    }
    out.extend(drawn(level, &openings));
    out
}

/// Everything flat or solid a level is made of, as it stands over the
/// levels beneath it. Its walls, and whatever else blocks light, stand on
/// top of its floors besides.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Standing {
    /// What's walked on: room floors, patterns and the cave's floor.
    pub floors: Loops,
    /// Rooms: filled from their floor to their roof.
    pub rooms: Loops,
    /// Its drawn roofs.
    pub roofs: Vec<Cover>,
}

/// What of `level` stands over the levels beneath it. Terrain isn't in it:
/// that covers everything ([`is_buried`]).
pub fn standing(level: &Level, grid: &Grid) -> Standing {
    let openings = openings(level);
    let tiles = level.tiles.iter().map(|t| holed(&t.outline, &t.holes));
    let patterns = level.patterns.iter().map(|p| holed(&p.outline(), &[]));
    let floors: Vec<_> = tiles.chain(patterns).flatten().flatten().collect();
    Standing {
        // As one area, as they often overlap.
        floors: loops(simplify(floors, FillRule::NonZero)),
        rooms: closed_in(level, grid, &openings),
        roofs: drawn(level, &openings),
    }
}

/// Whether a level above `doc`'s level `index` has ground, which covers the
/// whole map: a cellar, where no sun or sky gets in.
pub fn is_buried(doc: &Document, index: usize) -> bool {
    levels::above(doc, index).into_iter().any(|i| {
        let terrain = &doc.levels[i].terrain;
        terrain.as_ref().is_some_and(|t| t.enabled)
    })
}

/// `doc`'s level `index` with the light it really gets: buried, it has no
/// sun or sky, whatever they're set to.
pub fn as_lit(doc: &Document, index: usize) -> Option<Cow<'_, Level>> {
    let level = doc.levels.get(index)?;
    if !sun::needs_covered(level) || !is_buried(doc, index) {
        return Some(Cow::Borrowed(level));
    }
    let mut level = level.clone();
    level.sun.enabled = false;
    level.sky.intensity = 0.0;
    Some(Cow::Owned(level))
}

/// All of `doc`'s level `index` that's covered, whatever by, for showing
/// where the sky can't reach: each area's outline with the holes in it.
pub fn covered_areas(doc: &Document, index: usize) -> Vec<(Vec<Vec2>, Loops)> {
    let Some(level) = doc.levels.get(index) else {
        return Vec::new();
    };
    let grid = &doc.grid;
    if is_buried(doc, index) {
        let size = grid.world_size();
        let corners = [Vec2::ZERO, Vec2::X, Vec2::ONE, Vec2::Y].map(|c| c * size);
        return vec![(corners.to_vec(), Vec::new())];
    }
    let mut all: Shapes = Vec::new();
    let mut add = |l: &Loops| {
        if !l.is_empty() {
            let shape = simplify(l.iter().map(|r| contour(r)).collect(), FillRule::NonZero);
            all = union(&all, &shape);
        }
    };
    of(level, grid).iter().for_each(|c| add(&c.loops));
    for i in levels::above(doc, index) {
        let s = standing(&doc.levels[i], grid);
        add(&s.floors);
        add(&s.rooms);
        s.roofs.iter().for_each(|c| add(&c.loops));
    }
    all.into_iter()
        .filter_map(|shape| {
            let mut rings = shape
                .into_iter()
                .map(|c| c.into_iter().map(point).collect());
            Some((rings.next()?, rings.collect()))
        })
        .collect()
}

fn loops(shapes: Shapes) -> Loops {
    shapes
        .into_iter()
        .flatten()
        .map(|c| c.into_iter().map(point).collect())
        .collect()
}

fn area_of(r: &Roof) -> Shapes {
    holed(&r.outline, &r.holes)
}

/// Where `level`'s openings are, as one area.
fn openings(level: &Level) -> Shapes {
    let openings = level.roofs.iter().filter(|r| r.kind == RoofKind::Opening);
    openings.fold(Vec::new(), |all, r| union(&all, &area_of(r)))
}

/// What's covered without a drawn roof, but for `openings`.
fn closed_in(level: &Level, grid: &Grid, openings: &Shapes) -> Loops {
    let found = sun::closed_in(level, grid).outlines(grid.cell_size);
    if openings.is_empty() || found.is_empty() {
        return found;
    }
    let found = simplify(
        found.iter().map(|r| contour(r)).collect(),
        FillRule::EvenOdd,
    );
    loops(difference(&found, openings))
}

/// Each drawn roof, but for `openings`.
fn drawn(level: &Level, openings: &Shapes) -> Vec<Cover> {
    let roofs = level.roofs.iter().filter(|r| r.kind == RoofKind::Roof);
    roofs
        .map(|r| {
            let shape = area_of(r);
            let left = if openings.is_empty() {
                shape
            } else {
                difference(&shape, openings)
            };
            Cover {
                loops: loops(left),
                height: r.height,
            }
        })
        .filter(|c| !c.loops.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Blocks, Color, Terrain, Tiles, Wall, geom};

    const CELL: f32 = 256.0;

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Vec<Vec2> {
        [(0.0, 0.0), (w, 0.0), (w, h), (0.0, h)]
            .map(|(a, b)| Vec2::new(x + a, y + b) * CELL)
            .to_vec()
    }

    fn roof(outline: Vec<Vec2>, kind: RoofKind, height: Height) -> Roof {
        Roof {
            id: 1,
            outline,
            holes: Vec::new(),
            kind,
            height,
        }
    }

    fn room(outline: Vec<Vec2>) -> Wall {
        Wall {
            id: 2,
            points: outline,
            closed: true,
            texture: "wall".into(),
            color: Color::WHITE,
            kind: 0,
            joint: 0,
            normalize_uv: false,
            shadow: false,
            blocks: Blocks::LightAndVision,
            blocked_side: Default::default(),
        }
    }

    fn floor(outline: Vec<Vec2>) -> Tiles {
        Tiles {
            id: 3,
            outline,
            holes: Vec::new(),
            tileset: "stone".into(),
            color: Color::WHITE,
            origin: Vec2::ZERO,
            rotation: 0.0,
            wall: None,
        }
    }

    fn is_in(loops: &Loops, x: f32, y: f32) -> bool {
        geom::in_rings(loops, Vec2::new(x, y) * CELL)
    }

    #[test]
    fn roofs_cover_and_openings_win_over_rooms_and_roofs() {
        let mut doc = Document::new(20, 12);
        let l = &mut doc.levels[0];
        l.walls.push(room(rect(2.0, 2.0, 6.0, 6.0)));
        let low = Height::cells_tall(1.5);
        l.roofs
            .push(roof(rect(8.0, 3.0, 4.0, 4.0), RoofKind::Roof, low));
        let before = of(&doc.levels[0], &doc.grid);
        assert_eq!(before.len(), 2);
        assert_eq!((before[0].height, before[1].height), (Height::Full, low));
        assert!(is_in(&before[0].loops, 5.0, 5.0) && is_in(&before[1].loops, 10.0, 5.0));

        // Two overlapping openings, drawn opposite ways round, over the
        // room's edge and the porch's.
        let mut back = rect(6.0, 4.0, 3.0, 2.0);
        back.reverse();
        for o in [rect(4.0, 4.0, 3.0, 2.0), back] {
            let opening = roof(o, RoofKind::Opening, Height::Full);
            doc.levels[0].roofs.push(opening);
        }
        let after = of(&doc.levels[0], &doc.grid);
        for x in [4.5, 6.5, 7.5] {
            assert!(!is_in(&after[0].loops, x, 5.0), "{x} is open");
        }
        assert!(is_in(&after[0].loops, 3.0, 5.0), "the rest of the room");
        assert!(is_in(&after[0].loops, 6.5, 3.0));
        assert!(!is_in(&after[1].loops, 8.5, 5.0) && is_in(&after[1].loops, 10.0, 5.0));
        // Where nothing's covered an opening changes nothing.
        doc.levels[0].walls.clear();
        doc.levels[0].roofs.retain(|r| r.kind == RoofKind::Opening);
        assert!(of(&doc.levels[0], &doc.grid).is_empty());
    }

    #[test]
    fn only_higher_levels_cover_and_ground_above_buries() {
        let mut doc = Document::new(20, 12);
        levels::add(&mut doc, 0, levels::Side::Above);
        let (up, ground) = (0, 1);
        doc.levels[up].tiles.push(floor(rect(2.0, 2.0, 6.0, 6.0)));
        // An opening on the lower level leaves the upper one's floor.
        let hole = roof(rect(3.0, 3.0, 2.0, 2.0), RoofKind::Opening, Height::Full);
        doc.levels[ground].roofs.push(hole);
        let at = |doc: &Document, level: usize, x: f32, y: f32| {
            covered_areas(doc, level).iter().any(|(outline, holes)| {
                let p = Vec2::new(x, y) * CELL;
                geom::in_ring(outline, p) && !holes.iter().any(|h| geom::in_ring(h, p))
            })
        };
        assert!(at(&doc, ground, 4.0, 4.0) && !at(&doc, ground, 10.0, 4.0));
        assert!(covered_areas(&doc, up).is_empty());
        // At the same height they're alternates.
        levels::set_elevation(&mut doc, up, 0.0);
        assert!(covered_areas(&doc, ground).is_empty());
        assert!(!is_buried(&doc, ground));

        // A cellar under ground is dark wherever the sun is.
        doc.levels[ground].sun.enabled = true;
        doc.levels[ground].sky.intensity = 1.0;
        levels::set_elevation(&mut doc, ground, -2.5);
        let mut terrain = Terrain::new(&doc.grid, Vec::new());
        terrain.enabled = true;
        doc.levels[up].terrain = Some(terrain);
        assert!(is_buried(&doc, ground) && at(&doc, ground, 19.0, 11.0));
        let lit = as_lit(&doc, ground).unwrap();
        assert!(!lit.sun.enabled && !lit.sky.is_on());
        doc.levels[up].terrain.as_mut().unwrap().enabled = false;
        assert!(!is_buried(&doc, ground));
        assert!(as_lit(&doc, ground).unwrap().sun.enabled);
    }
}
