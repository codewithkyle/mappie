//! Finding the rooms on a level from what closes them off, whatever they
//! were built with.
//!
//! A floor doesn't say what a room is: houses are often several rooms
//! joined into one, with walls added inside later, and caves are drawn with
//! paths. So rooms are the spaces left between lines: walls, doors standing
//! on their own, the edge of the cave, and paths that act as walls
//! ([`acts_as_wall`]).
//!
//! Openings up to [`DOORWAY`] wide close a space off as a door would. Where
//! a line stops short of another, one is drawn across the gap. Where a space
//! narrows without any line ending, as between the chambers of a cave, it's
//! divided at the neck.

use std::collections::{BTreeSet, VecDeque};

use glam::Vec2;

use crate::area::{Mask, squared_distance};
use crate::curve::path_centerline;
use crate::sun::mark_segment;
use crate::{Grid, Level, PathElement, Portal};

/// The widest opening, in cells, that's a doorway between two spaces rather
/// than part of one.
pub const DOORWAY: f32 = 2.0;
/// Lines this close, in cells, meet.
const TOUCH: f32 = 0.15;
/// A narrow part reaching no further than this from the wide part it's on,
/// in cells, belongs to it: a corner, an alcove or half a doorway.
const NOOK: f32 = 2.0;
/// So does one smaller than this, in square cells. Anything else narrow is a
/// space of its own, such as a corridor.
const SMALLEST_PASSAGE: f32 = 2.5;
/// Spaces smaller than this, in square cells, aren't rooms but slivers
/// between walls.
const SMALLEST: f32 = 0.5;

/// About how many samples across the map are looked at, and the most and
/// fewest in a cell.
const SAMPLES: u32 = 1536;
const FINEST: u32 = 8;
const COARSEST: u32 = 2;

/// One space on a level.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Space {
    /// Its floor, in square cells.
    pub area: f32,
    /// It reaches the edge of the map, so it's probably outdoors.
    pub outside: bool,
}

/// Every space on a level, worked out at once so that finding the one under
/// the mouse is only looking it up.
#[derive(Debug, Clone)]
pub struct Spaces {
    samples_per_cell: u32,
    width: usize,
    height: usize,
    cell_size: f32,
    /// Which space each sample is in, counting from 1, or 0 for none.
    labels: Vec<u32>,
    spaces: Vec<Space>,
}

/// Whether `p` closes spaces off. Those that block light or sight do, and
/// so do the packs' walls, cliffs, palisades and fences, which go by their
/// folders: Dungeondraft's paths block nothing. Most paths are neither, but
/// carpets, shadows, pipes and the like.
pub fn acts_as_wall(p: &PathElement) -> bool {
    if p.blocks.light() || p.blocks.vision() {
        return true;
    }
    let lower = p.texture.to_lowercase();
    let path = lower
        .split_once("/paths/")
        .map_or(lower.as_str(), |(_, p)| p);
    // A path's own name says less ("Wall_Shadow"), but may be all there is.
    let named = path.rsplit_once('/').map_or(path, |(folders, _)| folders);
    named.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| {
        matches!(
            w.trim_end_matches('s'),
            "wall" | "cliff" | "palisade" | "fence"
        )
    })
}

impl Spaces {
    pub fn find(level: &Level, grid: &Grid) -> Self {
        let fits = SAMPLES / grid.width.max(grid.height).max(1);
        let spc = (COARSEST..=FINEST)
            .rev()
            .find(|s| s.is_power_of_two() && *s <= fits)
            .unwrap_or(COARSEST);
        let (w, h) = ((grid.width * spc) as usize, (grid.height * spc) as usize);
        let mut out = Self {
            samples_per_cell: spc,
            width: w,
            height: h,
            cell_size: grid.cell_size,
            labels: vec![0; w * h],
            spaces: Vec::new(),
        };
        if w == 0 || h == 0 {
            return out;
        }

        let lines = lines(level, grid);
        let to_samples = spc as f32 / grid.cell_size;
        let mut walls = vec![false; w * h];
        for [a, b] in lines.iter().flat_map(Line::segments) {
            mark_segment(&mut walls, w, h, a * to_samples, b * to_samples);
        }
        let mut closed = walls.clone();
        for [a, b] in doorways(&lines, grid) {
            mark_segment(&mut closed, w, h, a * to_samples, b * to_samples);
        }

        let found = out.divide(&closed);
        // The lines across doorways aren't there to see, so they go to the
        // spaces beside them.
        out.spread(|i| !walls[i]);
        out.measure(found);
        out
    }

    /// Labels what isn't `closed`, and returns how many spaces there are.
    fn divide(&mut self, closed: &[bool]) -> u32 {
        let (w, h) = (self.width, self.height);
        let spc = self.samples_per_cell as f32;
        // The middles of what's wider than a doorway. A quarter sample less
        // than half a doorway tells one exactly that wide from one a little
        // wider, lines being a sample thick each side.
        let half = DOORWAY * 0.5 * spc - 0.25;
        let wide: Vec<bool> = squared_distance(closed, w, h, true)
            .iter()
            .map(|&d| d > half * half)
            .collect();
        let mut found = 0;
        for i in 0..wide.len() {
            if wide[i] && self.labels[i] == 0 {
                found += 1;
                self.flood(i, found, |i| wide[i]);
            }
        }
        // Each wide part is all within half a doorway of its middle.
        let to_wide = squared_distance(&wide, w, h, true);
        self.spread(|i| !closed[i] && to_wide[i] <= half * half);

        // What's left is narrow.
        let known = self.labels.clone();
        let depth = self.spread(|i| !closed[i]);
        let near = std::mem::replace(&mut self.labels, known);
        let mut seen = vec![false; w * h];
        for i in 0..w * h {
            if closed[i] || self.labels[i] != 0 || seen[i] {
                continue;
            }
            let part = self.part(i, &mut seen, |i| !closed[i]);
            let deepest = part.iter().map(|&i| depth[i]).max().unwrap_or(0);
            let nook = deepest as f32 <= NOOK * spc
                || (part.len() as f32) < SMALLEST_PASSAGE * spc * spc && deepest != u32::MAX;
            if !nook {
                found += 1;
            }
            for i in part {
                self.labels[i] = if nook { near[i] } else { found };
            }
        }
        found
    }

    /// The samples next to sample `i`.
    fn beside(&self, i: usize) -> impl Iterator<Item = usize> + use<> {
        let (w, h) = (self.width, self.height);
        let (x, y) = (i % w, i / w);
        [
            (x > 0).then(|| i - 1),
            (x + 1 < w).then(|| i + 1),
            (y > 0).then(|| i - w),
            (y + 1 < h).then(|| i + w),
        ]
        .into_iter()
        .flatten()
    }

    /// Gives `label` to what's joined to sample `from` through `open` ones.
    fn flood(&mut self, from: usize, label: u32, open: impl Fn(usize) -> bool) {
        let mut stack = vec![from];
        self.labels[from] = label;
        while let Some(i) = stack.pop() {
            for j in self.beside(i) {
                if self.labels[j] == 0 && open(j) {
                    self.labels[j] = label;
                    stack.push(j);
                }
            }
        }
    }

    /// The unlabelled samples joined to `from` through `open` ones.
    fn part(&self, from: usize, seen: &mut [bool], open: impl Fn(usize) -> bool) -> Vec<usize> {
        let mut part = vec![from];
        seen[from] = true;
        let mut next = 0;
        while let Some(&i) = part.get(next) {
            next += 1;
            for j in self.beside(i) {
                if !seen[j] && self.labels[j] == 0 && open(j) {
                    seen[j] = true;
                    part.push(j);
                }
            }
        }
        part
    }

    /// Grows every space at once into the `open` samples around it, the
    /// nearest taking each. Returns how many steps away each sample was, or
    /// `u32::MAX` for those not reached.
    fn spread(&mut self, open: impl Fn(usize) -> bool) -> Vec<u32> {
        let mut steps: Vec<u32> = self
            .labels
            .iter()
            .map(|&l| if l == 0 { u32::MAX } else { 0 })
            .collect();
        let mut queue: VecDeque<usize> = (0..self.labels.len())
            .filter(|&i| self.labels[i] != 0)
            .collect();
        while let Some(i) = queue.pop_front() {
            for j in self.beside(i) {
                if self.labels[j] == 0 && open(j) {
                    self.labels[j] = self.labels[i];
                    steps[j] = steps[i] + 1;
                    queue.push_back(j);
                }
            }
        }
        steps
    }

    /// Fills in what the spaces are like, and drops the slivers.
    fn measure(&mut self, found: u32) {
        let mut sizes = vec![(0usize, false); found as usize];
        for (i, &l) in self.labels.iter().enumerate() {
            if l != 0 {
                let (x, y) = (i % self.width, i / self.width);
                let (count, outside) = &mut sizes[l as usize - 1];
                *count += 1;
                *outside |= x == 0 || y == 0 || x + 1 == self.width || y + 1 == self.height;
            }
        }
        let per_cell = (self.samples_per_cell * self.samples_per_cell) as f32;
        let mut renumbered = vec![0; found as usize + 1];
        for (l, &(count, outside)) in sizes.iter().enumerate() {
            let area = count as f32 / per_cell;
            if area >= SMALLEST {
                self.spaces.push(Space { area, outside });
                renumbered[l + 1] = self.spaces.len() as u32;
            }
        }
        for l in &mut self.labels {
            *l = renumbered[*l as usize];
        }
    }

    pub fn all(&self) -> &[Space] {
        &self.spaces
    }

    /// Which space world point `p` is in. `None` on a wall or off the map.
    pub fn at(&self, p: Vec2) -> Option<usize> {
        let q = (p * self.samples_per_cell as f32 / self.cell_size).floor();
        if !(q.x >= 0.0 && q.y >= 0.0 && q.x < self.width as f32 && q.y < self.height as f32) {
            return None;
        }
        let label = self.labels[q.y as usize * self.width + q.x as usize];
        (label as usize).checked_sub(1)
    }

    /// Where `spaces`, taken together, open straight onto other spaces: the
    /// ends of each gap, without doors, in world space.
    pub fn ways_out(&self, spaces: &[usize]) -> Vec<[Vec2; 2]> {
        let inside = |i: usize| {
            let label = self.labels[i] as usize;
            label.checked_sub(1).map(|s| spaces.contains(&s))
        };
        // The samples just inside each gap.
        let mut edge: BTreeSet<(i32, i32)> = (0..self.labels.len())
            .filter(|&i| inside(i) == Some(true))
            .filter(|&i| self.beside(i).any(|j| inside(j) == Some(false)))
            .map(|i| ((i % self.width) as i32, (i / self.width) as i32))
            .collect();
        let spacing = self.cell_size / self.samples_per_cell as f32;
        let mut out = Vec::new();
        while let Some(first) = edge.pop_first() {
            let mut gap = vec![first];
            let mut next = 0;
            while let Some(&(x, y)) = gap.get(next) {
                next += 1;
                for near in (-1..=1).flat_map(|dy| (-1..=1).map(move |dx| (x + dx, y + dy))) {
                    if edge.remove(&near) {
                        gap.push(near);
                    }
                }
            }
            let at = |(x, y)| (Vec2::new(x as f32, y as f32) + 0.5) * spacing;
            let furthest = |from: Vec2| {
                let far = |&p: &(i32, i32)| at(p).distance_squared(from);
                gap.iter()
                    .max_by(|a, b| far(a).total_cmp(&far(b)))
                    .map_or(from, |&p| at(p))
            };
            let one = furthest(at(first));
            let other = furthest(one);
            // To the samples' edges, not their middles.
            let half = (other - one).normalize_or_zero() * spacing * 0.5;
            out.push([one - half, other + half]);
        }
        out
    }

    /// Where `spaces` are, together.
    pub fn mask(&self, spaces: &[usize]) -> Mask {
        let data = self
            .labels
            .iter()
            .map(|&l| match (l as usize).checked_sub(1) {
                Some(s) if spaces.contains(&s) => u8::MAX,
                _ => 0,
            })
            .collect();
        Mask {
            samples_per_cell: self.samples_per_cell,
            width: self.width as u32,
            height: self.height as u32,
            data,
        }
    }
}

/// Something that closes spaces off, in world space.
struct Line {
    points: Vec<Vec2>,
    closed: bool,
}

impl Line {
    fn segments(&self) -> impl Iterator<Item = [Vec2; 2]> + '_ {
        let p = &self.points;
        let closing = (self.closed && p.len() > 2).then(|| [p[p.len() - 1], p[0]]);
        p.windows(2).map(|s| [s[0], s[1]]).chain(closing)
    }

    /// Its loose ends, each with the way the line is heading there.
    fn ends(&self) -> Vec<(Vec2, Vec2)> {
        if self.closed {
            return Vec::new();
        }
        // From the nearest point that isn't in the same place.
        fn end<'a>(mut points: impl Iterator<Item = &'a Vec2>) -> Option<(Vec2, Vec2)> {
            let end = *points.next()?;
            let from = points.find(|p| p.distance_squared(end) > 1e-6)?;
            Some((end, (end - *from).normalize()))
        }
        let first = end(self.points.iter());
        let last = end(self.points.iter().rev());
        first.into_iter().chain(last).collect()
    }
}

/// Everything on `level` that closes spaces off. Doors set in a wall are
/// part of it.
fn lines(level: &Level, grid: &Grid) -> Vec<Line> {
    let walls = level.walls.iter().map(|w| Line {
        points: w.points.clone(),
        closed: w.closed,
    });
    let doors = level.portals.iter().filter(|p| p.wall.is_none());
    let doors = doors.map(|p| Line {
        points: across(p).to_vec(),
        closed: false,
    });
    let paths = level.paths.iter().filter(|p| acts_as_wall(p));
    let paths = paths.map(|p| Line {
        points: path_centerline(p),
        closed: p.closed,
    });
    let cave = level.cave.iter().filter(|c| c.area.fits(grid));
    let cave = cave.flat_map(|c| c.area.outlines(grid.cell_size));
    let cave = cave.map(|points| Line {
        points,
        closed: true,
    });
    walls
        .chain(doors)
        .chain(paths)
        .chain(cave)
        .filter(|l| l.points.iter().all(|p| p.is_finite()))
        .collect()
}

/// From one side of a door to the other.
fn across(p: &Portal) -> [Vec2; 2] {
    let half = Vec2::from_angle(p.transform.rotation) * p.radius;
    [p.transform.position - half, p.transform.position + half]
}

/// Lines across the openings left where a line stops short of another, or of
/// itself further round.
fn doorways(lines: &[Line], grid: &Grid) -> Vec<[Vec2; 2]> {
    let (touch, widest) = (TOUCH * grid.cell_size, DOORWAY * grid.cell_size);
    // Doors drawn to the grid are often a hair over.
    let widest = widest * 1.001;
    let size = grid.world_size();
    let ends: Vec<(usize, Vec2, Vec2)> = lines
        .iter()
        .enumerate()
        .flat_map(|(i, l)| l.ends().into_iter().map(move |(e, d)| (i, e, d)))
        .collect();
    let segments: Vec<(usize, [Vec2; 2])> = lines
        .iter()
        .enumerate()
        .flat_map(|(i, l)| l.segments().map(move |s| (i, s)))
        .collect();
    let mut out = Vec::new();
    for &(line, end, heading) in &ends {
        if end.cmplt(Vec2::ZERO).any() || end.cmpgt(size).any() {
            continue;
        }
        let ahead = |to: Vec2| (to - end).normalize_or_zero().dot(heading);
        let mut nearest: Option<(f32, Vec2)> = None;
        let mut offer = |to: Vec2| {
            let d = end.distance(to);
            if d <= widest && nearest.is_none_or(|(n, _)| d < n) {
                nearest = Some((d, to));
            }
        };
        // Another loose end makes a doorway with it, unless it's behind.
        for &(_, other, _) in &ends {
            if other != end && ahead(other) > -0.1 {
                offer(other);
            }
        }
        // A line in the way makes one only if it's straight ahead, or every
        // short wall would be joined to whatever runs beside it.
        let mut meets = false;
        for &(other, [a, b]) in &segments {
            let ab = b - a;
            let t = (end - a).dot(ab) / ab.length_squared().max(1e-12);
            let to = a + ab * t.clamp(0.0, 1.0);
            if other != line && end.distance(to) <= touch {
                meets = true;
                break;
            }
            if end != a && end != b && ahead(to) > 0.7 {
                offer(to);
            }
        }
        if let (false, Some((_, to))) = (meets, nearest) {
            out.push([end, to]);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Blocks, Cave, Color, Document, Transform, Wall};

    const CELL: f32 = 256.0;

    fn points(points: &[(f32, f32)]) -> Vec<Vec2> {
        points
            .iter()
            .map(|&(x, y)| Vec2::new(x, y) * CELL)
            .collect()
    }

    fn wall(p: &[(f32, f32)], closed: bool) -> Wall {
        Wall {
            id: 1,
            points: points(p),
            closed,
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

    fn path(p: &[(f32, f32)], closed: bool, texture: &str) -> PathElement {
        PathElement {
            id: 2,
            transform: Transform::default(),
            points: points(p),
            closed,
            smoothness: 0.0,
            texture: texture.into(),
            width: CELL,
            layer: 100,
            fade_in: false,
            fade_out: false,
            grow: false,
            shrink: false,
            blocks: Blocks::None,
            blocked_side: Default::default(),
            height: Default::default(),
            glow: None,
            shadow: None,
        }
    }

    fn find(level: &Level) -> Spaces {
        Spaces::find(level, &Document::new(24, 16).grid)
    }

    fn at(s: &Spaces, x: f32, y: f32) -> Option<usize> {
        s.at(Vec2::new(x, y) * CELL)
    }

    /// The sizes of the rooms indoors, to the nearest cell, smallest first.
    fn rooms(s: &Spaces) -> Vec<i32> {
        let mut sizes: Vec<i32> = s
            .all()
            .iter()
            .filter(|s| !s.outside)
            .map(|s| s.area.round() as i32)
            .collect();
        sizes.sort_unstable();
        sizes
    }

    /// A house of three rooms joined into one outline, with `inside` walls
    /// added after.
    fn house(inside: &[&[(f32, f32)]]) -> Spaces {
        let outline = [
            (2.0, 2.0),
            (12.0, 2.0),
            (12.0, 5.0),
            (19.0, 5.0),
            (19.0, 13.0),
            (6.0, 13.0),
            (6.0, 9.0),
            (2.0, 9.0),
        ];
        let mut walls = vec![wall(&outline, true)];
        walls.extend(inside.iter().map(|p| wall(p, false)));
        find(&Level {
            walls,
            ..Default::default()
        })
    }

    #[test]
    fn a_house_of_joined_rooms_is_one_space_until_its_divided() {
        assert_eq!(rooms(&house(&[])).len(), 1);
        let divided = house(&[&[(12.0, 5.0), (12.0, 13.0)]]);
        assert_eq!(rooms(&divided).len(), 2);
        assert_ne!(at(&divided, 8.0, 7.0), at(&divided, 15.0, 9.0));
        // An L shape is all one room, around its corner too.
        assert_eq!(at(&divided, 3.0, 8.0), at(&divided, 11.0, 12.0));
        assert_eq!(at(&divided, 12.0, 8.0), None, "on the wall");
        assert_eq!(at(&divided, -1.0, 8.0), None, "off the map");
        let yard = at(&divided, 1.0, 1.0).unwrap();
        assert!(divided.all()[yard].outside);
    }

    #[test]
    fn doorways_without_a_door_divide_rooms() {
        let one = rooms(&house(&[])).len();
        for (what, inside, more) in [
            (
                "a doorway in the middle",
                vec![[(6.0, 2.0), (6.0, 4.5)], [(6.0, 5.5), (6.0, 9.0)]],
                1,
            ),
            (
                "one as wide as they come",
                vec![[(6.0, 2.0), (6.0, 4.5)], [(6.0, 6.5), (6.0, 9.0)]],
                1,
            ),
            (
                "an opening too wide for one",
                vec![[(6.0, 2.0), (6.0, 4.0)], [(6.0, 6.5), (6.0, 9.0)]],
                0,
            ),
            (
                "a wall that stops a cell short",
                vec![[(12.0, 5.0), (12.0, 12.0)]],
                1,
            ),
            ("a stub", vec![[(12.0, 13.0), (12.0, 11.0)]], 0),
        ] {
            let inside: Vec<&[(f32, f32)]> = inside.iter().map(|w| &w[..]).collect();
            assert_eq!(rooms(&house(&inside)).len(), one + more, "{what}");
        }
    }

    #[test]
    fn a_doorways_line_belongs_to_the_rooms_beside_it() {
        let s = house(&[&[(6.0, 2.0), (6.0, 4.5)], &[(6.0, 5.5), (6.0, 9.0)]]);
        assert!(at(&s, 6.0, 5.0).is_some());
        assert_eq!(at(&s, 6.0, 3.0), None);
    }

    #[test]
    fn a_door_standing_alone_closes_its_doorway() {
        // Wider than an opening can be without one.
        let mut level = Level {
            walls: vec![
                wall(&[(2.0, 2.0), (14.0, 2.0), (14.0, 10.0), (2.0, 10.0)], true),
                wall(&[(8.0, 2.0), (8.0, 4.5)], false),
                wall(&[(8.0, 7.5), (8.0, 10.0)], false),
            ],
            ..Default::default()
        };
        assert_eq!(rooms(&find(&level)).len(), 1);
        level.portals.push(Portal {
            id: 3,
            transform: Transform {
                position: Vec2::new(8.0, 6.0) * CELL,
                rotation: std::f32::consts::FRAC_PI_2,
                ..Default::default()
            },
            direction: None,
            texture: "door".into(),
            radius: 1.5 * CELL,
            closed: true,
            wall: None,
            kind: None,
        });
        assert_eq!(rooms(&find(&level)).len(), 2);
    }

    /// Two chambers and the passage between them, drawn as one line.
    fn cave(neck: f32, length: f32) -> Vec<(f32, f32)> {
        let (top, bottom) = (7.0 - neck * 0.5, 7.0 + neck * 0.5);
        let (a, b) = (8.0, 8.0 + length);
        vec![
            (2.0, 4.0),
            (4.0, 2.0),
            (a, 3.0),
            (a, top),
            (b, top),
            (b, 3.0),
            (b + 4.0, 2.0),
            (b + 6.0, 7.0),
            (b + 4.0, 12.0),
            (b, 11.0),
            (b, bottom),
            (a, bottom),
            (a, 11.0),
            (4.0, 12.0),
        ]
    }

    #[test]
    fn a_cave_drawn_with_paths_divides_at_its_necks() {
        let cliff = "res://packs/a/textures/paths/Cliff_Paths/Stone.webp";
        let with = |neck, length| {
            rooms(&find(&Level {
                paths: vec![path(&cave(neck, length), true, cliff)],
                ..Default::default()
            }))
        };
        assert_eq!(with(1.5, 1.0).len(), 2);
        assert_eq!(with(2.0, 1.0).len(), 2);
        assert_eq!(with(3.0, 1.0).len(), 1, "too wide to be a doorway");
        // A long one is a corridor of its own.
        let long = with(1.5, 7.0);
        assert_eq!((long.len(), long[0]), (3, 9));
    }

    #[test]
    fn narrow_rooms_and_corners_stay_whole() {
        for shape in [
            vec![(2.0, 2.0), (3.5, 2.0), (3.5, 10.0), (2.0, 10.0)],
            vec![(2.0, 2.0), (14.0, 2.0), (2.0, 12.0)],
            // An alcove, a cell wide and deep.
            vec![
                (2.0, 2.0),
                (8.0, 2.0),
                (8.0, 4.0),
                (9.0, 4.0),
                (9.0, 5.0),
                (8.0, 5.0),
                (8.0, 8.0),
                (2.0, 8.0),
            ],
        ] {
            let s = find(&Level {
                walls: vec![wall(&shape, true)],
                ..Default::default()
            });
            assert_eq!(rooms(&s).len(), 1, "{shape:?}");
        }
    }

    #[test]
    fn a_painted_cave_is_a_space() {
        let grid = Document::new(24, 16).grid;
        let mut cave = Cave::new(&grid);
        let floor = points(&[(4.0, 4.0), (10.0, 4.0), (10.0, 9.0), (4.0, 9.0)]);
        cave.area.fill(&[floor], true, CELL);
        let s = find(&Level {
            cave: Some(cave),
            ..Default::default()
        });
        assert_eq!(rooms(&s).len(), 1);
        assert_ne!(at(&s, 7.0, 6.0), at(&s, 12.0, 6.0));
    }

    #[test]
    fn only_paths_like_walls_close_spaces_off() {
        let acts = |folder: &str| {
            let texture = format!("res://packs/a/textures/paths/{folder}");
            acts_as_wall(&path(&[(0.0, 0.0), (1.0, 0.0)], false, &texture))
        };
        assert!(acts("Cliff_Paths/Cliff_Top_Paths/Stone_A.webp"));
        assert!(acts("Structure_Paths/Desert_Paths/Walls_And_Curbs/A.webp"));
        assert!(acts("Structure_Paths/Fence_and_Railing_Paths/A.webp"));
        assert!(acts("wall.png"));
        assert!(!acts("Shadow_Paths/Wall_Shadow.webp"));
        assert!(!acts("Decor_Paths/Carpet_Paths/Red.webp"));
        let mut carpet = path(&[(0.0, 0.0), (1.0, 0.0)], false, "carpet");
        carpet.blocks = Blocks::LightAndVision;
        assert!(acts_as_wall(&carpet));
    }

    #[test]
    fn a_mask_covers_the_spaces_asked_for() {
        let s = house(&[&[(12.0, 5.0), (12.0, 13.0)]]);
        let (left, right) = (at(&s, 8.0, 7.0).unwrap(), at(&s, 15.0, 9.0).unwrap());
        let one = s.mask(&[left]);
        assert!(one.fits(&Document::new(24, 16).grid));
        let inside = |m: &Mask, x, y| m.contains(Vec2::new(x, y) * CELL, CELL);
        assert!(inside(&one, 8.0, 7.0) && !inside(&one, 15.0, 9.0));
        let both = s.mask(&[left, right]);
        assert!(inside(&both, 8.0, 7.0) && inside(&both, 15.0, 9.0));
        assert!(!inside(&both, 1.0, 1.0));
    }

    #[test]
    fn ways_out_are_the_gaps_without_doors() {
        let s = house(&[&[(6.0, 2.0), (6.0, 4.5)], &[(6.0, 5.5), (6.0, 9.0)]]);
        let (left, right) = (at(&s, 4.0, 5.0).unwrap(), at(&s, 9.0, 7.0).unwrap());
        let gaps = s.ways_out(&[left]);
        assert_eq!(gaps.len(), 1);
        for end in gaps[0] {
            assert!((end / CELL).distance(Vec2::new(6.0, 5.0)) < 0.6, "{end}");
        }
        assert!(gaps[0][0].distance(gaps[0][1]) > 0.5 * CELL);
        assert!(s.ways_out(&[left, right]).is_empty());
    }

    #[test]
    fn an_empty_level_is_all_outside() {
        let s = find(&Level::default());
        assert_eq!(s.all().len(), 1);
        assert!(s.all()[0].outside);
    }
}
