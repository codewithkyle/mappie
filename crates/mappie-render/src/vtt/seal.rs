//! Closing the small slits between sight lines that sight would leak
//! through in a tabletop app, and finding the bigger ones to warn about.
//!
//! A line's loose end that stops just short of another line (or of itself
//! further round, as a cliff drawn round an island and not quite closed) is
//! moved onto it. One that stops further off, but still close, is reported,
//! since it may be a hole nobody meant. Ends at doors are left alone: the
//! gap there is the door.

use glam::Vec2;
use mappie_doc::Blocks;

/// Loose ends this close to another line, in cells, are moved onto it.
pub const SNAP: f32 = 0.1;
/// Loose ends this close to another line without touching it, in cells,
/// are reported.
pub const NEAR: f32 = 2.0;
/// Closer than this, in cells, counts as touching.
const TOUCH: f32 = 1e-4;
/// A snapped end goes this far past the line it meets, in cells, so the
/// two cross rather than only touch.
const OVERSHOOT: f32 = 0.002;
/// A line's own points are only something its end can meet once they're
/// this far along it, in cells, and three times further along than away.
const OWN_REACH: f32 = 1.0;
/// Ends this close to a door's end, in cells, are the door's.
const AT_DOOR: f32 = 1e-3;
/// A snapped end goes onto a line's point, rather than the nearest spot on
/// it, when that's at most this much further, in cells.
const POINT_PREFERENCE: f32 = 0.02;

/// One line of the export, in world space.
#[derive(Debug, Clone)]
pub(super) struct Piece {
    pub points: Vec<Vec2>,
    pub blocks: Blocks,
    /// An object's outline, which has its own list.
    pub object: bool,
    /// It stops only what's on its right.
    pub one_way: bool,
    /// How tall it is in cells, when it blocks light at less than full
    /// height.
    pub low: Option<f32>,
}

/// A loose end that comes close to a line without touching it, in world
/// space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Gap {
    /// The loose end.
    pub end: Vec2,
    /// The nearest point of the line it nearly meets.
    pub near: Vec2,
}

impl Gap {
    /// How wide it is, in cells.
    pub fn width(&self, cell: f32) -> f32 {
        self.end.distance(self.near) / cell
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Side {
    Start,
    End,
}

/// Where the end at `side` of piece `piece` is nearest another line.
#[derive(Debug, Clone, Copy)]
struct Hit {
    at: Vec2,
    distance: f32,
}

/// Moves loose ends near another line onto it, then finds the loose ends
/// still close to one. `doors` are the ends of doors, whose lines stop
/// there on purpose; `map` is the map's far corner (its near one is the
/// origin), as ends at or past its edge open onto nothing. Returns how many
/// ends were moved, and the gaps.
pub(super) fn seal(
    pieces: &mut [Piece],
    doors: &[Vec2],
    map: Vec2,
    cell: f32,
) -> (usize, Vec<Gap>) {
    let loose = |pieces: &[Piece]| -> Vec<(usize, Side)> {
        let mut out = Vec::new();
        for (i, p) in pieces.iter().enumerate() {
            if p.object || p.points.len() < 2 || p.points.first() == p.points.last() {
                continue;
            }
            for side in [Side::Start, Side::End] {
                let e = end(p, side);
                if !doors.iter().any(|d| d.distance(e) < AT_DOOR * cell) {
                    out.push((i, side));
                }
            }
        }
        out
    };

    let mut sealed = 0;
    for (i, side) in loose(pieces) {
        // Already across a line, it's sealed.
        if junction_within(pieces, i, side, 0.0, cell) {
            continue;
        }
        let e = end(&pieces[i], side);
        let Some(hit) = nearest(pieces, i, side, cell, false) else {
            continue;
        };
        if hit.distance < TOUCH * cell || hit.distance > SNAP * cell {
            continue;
        }
        // Onto a point exactly when there's one about as near, so the two
        // lines share it; otherwise just across the line.
        let to = match nearest(pieces, i, side, cell, true) {
            Some(v) if v.distance <= hit.distance + POINT_PREFERENCE * cell => v.at,
            _ => hit.at + (hit.at - e).normalize_or_zero() * OVERSHOOT * cell,
        };
        *end_mut(&mut pieces[i], side) = to;
        sealed += 1;
    }

    let inside = |p: Vec2| {
        let margin = 0.01 * cell;
        p.x > margin && p.y > margin && p.x < map.x - margin && p.y < map.y - margin
    };
    let mut gaps: Vec<Gap> = Vec::new();
    for (i, side) in loose(pieces) {
        let e = end(&pieces[i], side);
        if !inside(e) {
            continue;
        }
        let Some(hit) = nearest(pieces, i, side, cell, false) else {
            continue;
        };
        if hit.distance < TOUCH * cell || hit.distance > NEAR * cell {
            continue;
        }
        // A short stub past where its line meets another closes nothing.
        if junction_within(pieces, i, side, NEAR * cell, cell) {
            continue;
        }
        let same =
            |g: &Gap| g.end.distance(hit.at) <= SNAP * cell && g.near.distance(e) <= SNAP * cell;
        if !gaps.iter().any(same) {
            gaps.push(Gap {
                end: e,
                near: hit.at,
            });
        }
    }
    (sealed, gaps)
}

fn end(p: &Piece, side: Side) -> Vec2 {
    match side {
        Side::Start => p.points[0],
        Side::End => p.points[p.points.len() - 1],
    }
}

fn end_mut(p: &mut Piece, side: Side) -> &mut Vec2 {
    let last = p.points.len() - 1;
    match side {
        Side::Start => &mut p.points[0],
        Side::End => &mut p.points[last],
    }
}

/// Distance along `points` at each point.
fn distances(points: &[Vec2]) -> Vec<f32> {
    let mut along = Vec::with_capacity(points.len());
    let mut d = 0.0;
    along.push(0.0);
    for s in points.windows(2) {
        d += s[0].distance(s[1]);
        along.push(d);
    }
    along
}

/// The nearest point to the end at `side` of piece `i` on any line, its own
/// included once far enough along it. `vertices` looks only at lines'
/// points rather than anywhere along them.
fn nearest(pieces: &[Piece], i: usize, side: Side, cell: f32, vertices: bool) -> Option<Hit> {
    let e = end(&pieces[i], side);
    let own = distances(&pieces[i].points);
    let total = own[own.len() - 1];
    // Whether a point of its own line, `s` along it and `distance` from the
    // end, is far enough round to be met.
    let reachable = |s: f32, distance: f32| {
        let from_end = match side {
            Side::Start => s,
            Side::End => total - s,
        };
        from_end >= (OWN_REACH * cell).max(3.0 * distance)
    };
    let mut best: Option<Hit> = None;
    let mut consider = |at: Vec2, distance: f32| {
        if best.is_none_or(|b| distance < b.distance) {
            best = Some(Hit { at, distance });
        }
    };
    for (j, p) in pieces.iter().enumerate() {
        if vertices {
            for (k, &v) in p.points.iter().enumerate() {
                let distance = v.distance(e);
                if j != i || reachable(own[k], distance) {
                    consider(v, distance);
                }
            }
            continue;
        }
        for (k, s) in p.points.windows(2).enumerate() {
            let (at, t) = closest_on_segment(e, s[0], s[1]);
            let distance = at.distance(e);
            if j != i || reachable(own[k] + t * (own[k + 1] - own[k]), distance) {
                consider(at, distance);
            }
        }
    }
    best
}

/// Whether the line `i`, within `reach` of its end at `side`, touches
/// another line or itself.
fn junction_within(pieces: &[Piece], i: usize, side: Side, reach: f32, cell: f32) -> bool {
    let points = &pieces[i].points;
    let n = points.len() - 1;
    let along = distances(points);
    let total = along[n];
    let segments: Vec<usize> = match side {
        Side::Start => (0..n).take_while(|&k| along[k] <= reach).collect(),
        Side::End => (0..n)
            .rev()
            .take_while(|&k| total - along[k + 1] <= reach)
            .collect(),
    };
    segments.into_iter().any(|k| {
        let (a, b) = (points[k], points[k + 1]);
        pieces.iter().enumerate().any(|(j, p)| {
            p.points.windows(2).enumerate().any(|(m, s)| {
                (j != i || k.abs_diff(m) > 1) && segment_distance(a, b, s[0], s[1]) < TOUCH * cell
            })
        })
    })
}

/// The point of segment `a`–`b` nearest `p`, and how far along it that is
/// (0 to 1).
fn closest_on_segment(p: Vec2, a: Vec2, b: Vec2) -> (Vec2, f32) {
    let ab = b - a;
    let length = ab.length_squared();
    let t = if length > 0.0 {
        ((p - a).dot(ab) / length).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (a + ab * t, t)
}

/// The shortest distance between segments `a`–`b` and `c`–`d`.
fn segment_distance(a: Vec2, b: Vec2, c: Vec2, d: Vec2) -> f32 {
    let cross = |o: Vec2, p: Vec2, q: Vec2| (p - o).perp_dot(q - o);
    let (d1, d2) = (cross(a, b, c), cross(a, b, d));
    let (d3, d4) = (cross(c, d, a), cross(c, d, b));
    if d1 * d2 < 0.0 && d3 * d4 < 0.0 {
        return 0.0;
    }
    let to = |p: Vec2, s: Vec2, t: Vec2| closest_on_segment(p, s, t).0.distance(p);
    to(a, c, d)
        .min(to(b, c, d))
        .min(to(c, a, b))
        .min(to(d, a, b))
}

#[cfg(test)]
mod tests {
    use super::*;

    const CELL: f32 = 100.0;

    fn piece(points: &[(f32, f32)]) -> Piece {
        Piece {
            points: points
                .iter()
                .map(|&(x, y)| Vec2::new(x, y) * CELL)
                .collect(),
            blocks: Blocks::LightAndVision,
            object: false,
            one_way: false,
            low: None,
        }
    }

    fn run(pieces: &mut [Piece], doors: &[(f32, f32)]) -> (usize, Vec<Gap>) {
        let doors: Vec<Vec2> = doors.iter().map(|&(x, y)| Vec2::new(x, y) * CELL).collect();
        seal(pieces, &doors, Vec2::splat(20.0 * CELL), CELL)
    }

    #[test]
    fn an_end_just_short_of_a_wall_is_moved_across_it() {
        // A T whose stem stops 0.05 cells short.
        let mut pieces = [
            piece(&[(1.0, 5.0), (9.0, 5.0)]),
            piece(&[(5.0, 9.0), (5.0, 5.05)]),
        ];
        let (sealed, gaps) = run(&mut pieces, &[]);
        assert_eq!((sealed, gaps.len()), (1, 0));
        let moved = pieces[1].points[1] / CELL;
        assert!(
            (moved.x - 5.0).abs() < 1e-5 && moved.y < 5.0 && moved.y > 4.99,
            "{moved}"
        );
        assert_eq!(pieces[0].points, piece(&[(1.0, 5.0), (9.0, 5.0)]).points);
    }

    #[test]
    fn an_end_near_a_corner_lands_on_it() {
        let mut pieces = [
            piece(&[(1.0, 5.0), (5.0, 5.0), (5.0, 1.0)]),
            piece(&[(5.0, 9.0), (5.03, 5.06)]),
        ];
        assert_eq!(run(&mut pieces, &[]).0, 1);
        assert_eq!(pieces[1].points[1], Vec2::new(5.0, 5.0) * CELL);
    }

    #[test]
    fn a_loop_drawn_nearly_closed_is_closed() {
        // Round an island, the end stopping just short of the first side,
        // as the Hideout's rock-island cliff does.
        let mut pieces = [piece(&[
            (5.0, 5.5),
            (5.0, 9.0),
            (9.0, 9.0),
            (9.0, 4.0),
            (6.0, 4.0),
            (6.0, 7.0),
            (5.05, 7.0),
        ])];
        let (sealed, gaps) = run(&mut pieces, &[]);
        assert_eq!(sealed, 1);
        let moved = *pieces[0].points.last().unwrap() / CELL;
        assert!(
            moved.x < 5.0 && moved.x > 4.99 && (moved.y - 7.0).abs() < 1e-5,
            "{moved}"
        );
        assert!(
            gaps.is_empty(),
            "the bit left over at the start is a stub: {gaps:?}"
        );
    }

    #[test]
    fn a_line_never_meets_its_own_next_points() {
        let mut pieces = [piece(&[
            (1.0, 1.0),
            (1.05, 1.0),
            (1.1, 1.0),
            (1.15, 1.02),
            (6.0, 1.0),
        ])];
        assert_eq!(run(&mut pieces, &[]), (0, Vec::new()));
    }

    #[test]
    fn an_end_already_across_a_line_stays_put() {
        let mut pieces = [
            piece(&[(1.0, 5.0), (9.0, 5.0)]),
            piece(&[(5.0, 9.0), (5.0, 4.95)]),
        ];
        let before = pieces[1].points.clone();
        assert_eq!(run(&mut pieces, &[]), (0, Vec::new()));
        assert_eq!(pieces[1].points, before);
    }

    #[test]
    fn ends_at_doors_stay_put() {
        let mut pieces = [
            piece(&[(1.0, 5.0), (9.0, 5.0)]),
            piece(&[(5.0, 9.0), (5.0, 5.05)]),
        ];
        assert_eq!(run(&mut pieces, &[(5.0, 5.05)]), (0, Vec::new()));
    }

    #[test]
    fn bigger_gaps_are_reported_once() {
        let mut pieces = [
            piece(&[(1.0, 5.0), (5.0, 5.0)]),
            piece(&[(6.5, 5.0), (12.0, 5.0)]),
        ];
        let (sealed, gaps) = run(&mut pieces, &[]);
        assert_eq!((sealed, gaps.len()), (0, 1), "{gaps:?}");
        assert!((gaps[0].width(CELL) - 1.5).abs() < 1e-4);
        // Too far apart to matter, or opening off the map.
        let mut far = [
            piece(&[(1.0, 5.0), (5.0, 5.0)]),
            piece(&[(7.5, 5.0), (12.0, 5.0)]),
        ];
        assert!(run(&mut far, &[]).1.is_empty());
        let mut edge = [
            piece(&[(0.0, 5.0), (5.0, 5.0)]),
            piece(&[(0.0, 6.0), (5.0, 6.0)]),
        ];
        let gaps = run(&mut edge, &[]).1;
        assert!(gaps.iter().all(|g| g.end.x > 0.0), "{gaps:?}");
    }

    #[test]
    fn closed_lines_and_outlines_have_no_loose_ends() {
        let mut pieces = [
            piece(&[(1.0, 1.0), (3.0, 1.0), (3.0, 3.0), (1.0, 1.0)]),
            Piece {
                object: true,
                ..piece(&[(3.05, 2.0), (6.0, 2.0)])
            },
        ];
        assert_eq!(run(&mut pieces, &[]), (0, Vec::new()));
    }
}
