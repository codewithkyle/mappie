//! A picked room: its walls, doors and what's in it, and how that's told to
//! a model.

use std::collections::{BTreeMap, HashSet};
use std::f32::consts::FRAC_PI_4;
use std::fmt::Write;

use glam::Vec2;
use mappie_doc::area::{Mask, simplify_ring};
use mappie_doc::curve::path_centerline;
use mappie_doc::geom::{distance_to_segment, in_rings, signed_area};
use mappie_doc::spaces::{Spaces, acts_as_wall};
use mappie_doc::{AssetPath, Document, ElementId, Level, Object};

use crate::drawn::Drawn;
use crate::names;
use crate::shape::Block;

/// Walls are straightened by up to this much, in cells, so a cave has sides
/// to put things against.
const STRAIGHTEN: f32 = 0.35;
/// Shorter sides than this, in cells, aren't worth mentioning.
const SHORTEST: f32 = 1.0;
/// Things this close to a wall's art, in cells, are against it.
const AGAINST: f32 = 0.35;
/// How far a wall's art reaches into the room at most, in cells.
const DEEPEST: f32 = 0.5;
/// The same for paths. Cliffs' rock ends about at their middle line, and the
/// rest, up to a cell, is shade that things stand on.
const DEEPEST_PATH: f32 = 0.2;
/// How far it reaches when there's no telling, as along a cave's edge.
const USUAL_DEPTH: f32 = 0.2;
/// How close seats are to the table they're at, in cells.
const AT_TABLE: f32 = 0.5;
/// Doors this close to a side, in cells, are in it.
const IN_WALL: f32 = 0.5;
/// Stretches of wall shorter than this, in cells, are no use for anything.
const USEFUL: f32 = 0.75;

pub(crate) const COMPASS: [&str; 8] = ["E", "SE", "S", "SW", "W", "NW", "N", "NE"];
pub(crate) const COMPASS_WORDS: [&str; 8] = [
    "east",
    "south-east",
    "south",
    "south-west",
    "west",
    "north-west",
    "north",
    "north-east",
];

/// Which of the eight compass points `d` heads for, up being north.
pub(crate) fn compass(d: Vec2) -> usize {
    (d.to_angle() / FRAC_PI_4).round().rem_euclid(8.0) as usize
}

/// A part of a [`Side`], in cells from its start.
pub type Run = (f32, f32);

/// A door, window or gap in a side.
#[derive(Debug, Clone, PartialEq)]
pub struct Opening {
    pub what: &'static str,
    pub at: Run,
}

/// A straight stretch of a room's edge.
#[derive(Debug, Clone, PartialEq)]
pub struct Side {
    /// What the model calls it: the way out of the room, numbered if there
    /// are several, e.g. "N" or "NE2".
    pub name: String,
    pub from: Vec2,
    pub to: Vec2,
    /// Into the room.
    pub inward: Vec2,
    /// How far the wall's art reaches into the room, in cells.
    pub depth: f32,
    pub openings: Vec<Opening>,
    /// What isn't taken up by openings or things against it.
    pub free: Vec<Run>,
}

/// What something in the room stands on or by.
#[derive(Debug, Clone, PartialEq)]
pub enum Place {
    /// On another item.
    On(ElementId),
    /// A seat at a table.
    At(ElementId),
    /// Against sides, by their indices: two in a corner.
    Against(Vec<usize>),
    Middle,
    /// Out in the room, this way from its middle.
    Towards(usize),
}

/// Something in the room.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub id: ElementId,
    pub name: String,
    pub texture: AssetPath,
    pub layer: i32,
    /// Where its art is.
    pub shape: Block,
    pub place: Place,
    /// The assistant put it there.
    pub added: bool,
}

/// A light in the room.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Lamp {
    pub id: ElementId,
    pub position: Vec2,
    /// The assistant put it there.
    pub added: bool,
}

#[derive(Debug, Clone)]
pub struct Room {
    pub cell: f32,
    /// Where its floor is.
    pub mask: Mask,
    /// In square cells.
    pub area: f32,
    pub low: Vec2,
    pub high: Vec2,
    pub sides: Vec<Side>,
    /// Pillars and other walled-off parts inside it.
    pub islands: usize,
    /// Its edge is too uneven for its sides to say all of it.
    pub uneven: bool,
    pub floor: Option<String>,
    pub items: Vec<Item>,
    /// Rubble and the like, and how much of it.
    pub strewn: BTreeMap<String, usize>,
    pub lights: Vec<Lamp>,
}

impl Room {
    /// The room made of `picked` spaces of `doc`'s level `level`. `added`
    /// are the assistant's own elements, and `drawn` gives the size of
    /// assets' art. `None` if there's no such room.
    pub fn new(
        doc: &Document,
        level: usize,
        spaces: &Spaces,
        picked: &[usize],
        added: &HashSet<ElementId>,
        drawn: impl Fn(&str) -> Option<Drawn>,
    ) -> Option<Self> {
        let level = doc.levels.get(level)?;
        let cell = doc.grid.cell_size;
        let mask = spaces.mask(picked);
        let rings = mask.outlines(cell);
        let points = rings.iter().flatten();
        let low = points.clone().copied().reduce(Vec2::min)?;
        let high = points.copied().reduce(Vec2::max)?;
        let (outer, inner): (Vec<_>, Vec<_>) = rings.iter().partition(|r| signed_area(r) > 0.0);
        let (mut sides, uneven) = sides(&outer, mask.spacing(cell), cell);
        for s in &mut sides {
            s.openings = doors(s, level, spaces, cell);
        }
        for gap in spaces.ways_out(picked) {
            add_gap(&mut sides, gap, &mask, cell);
        }
        name(&mut sides);
        let walls = barriers(level, &drawn, cell);
        for s in &mut sides {
            s.depth = depth(s, &walls, cell);
        }
        let mut out = Self {
            cell,
            area: picked
                .iter()
                .filter_map(|&s| spaces.all().get(s))
                .map(|s| s.area)
                .sum(),
            low,
            high,
            sides,
            islands: inner.len(),
            uneven,
            floor: floor(level, &mask, cell),
            items: Vec::new(),
            strewn: BTreeMap::new(),
            lights: level
                .lights
                .iter()
                .filter(|l| mask.contains(l.position, cell))
                .map(|l| Lamp {
                    id: l.id,
                    position: l.position,
                    added: added.contains(&l.id),
                })
                .collect(),
            mask,
        };
        out.fill(level, added, drawn);
        Some(out)
    }

    /// Lists what's in the room, in the order it's drawn.
    fn fill(
        &mut self,
        level: &Level,
        added: &HashSet<ElementId>,
        drawn: impl Fn(&str) -> Option<Drawn>,
    ) {
        let mut objects: Vec<&Object> = level
            .objects
            .iter()
            .filter(|o| self.mask.contains(o.transform.position, self.cell))
            .filter(|o| !names::is_effect(&o.texture))
            .collect();
        objects.sort_by_key(|o| o.layer);
        for o in objects {
            if names::is_strewn(&o.texture) {
                *self.strewn.entry(names::plain(&o.texture)).or_default() += 1;
                continue;
            }
            let d = drawn(&o.texture).unwrap_or(Drawn::whole(Vec2::splat(self.cell)));
            self.items.push(Item::new(o, d, added.contains(&o.id)));
        }
        self.arrange();
    }

    /// Works out how everything in it stands, after a change.
    pub(crate) fn arrange(&mut self) {
        for i in 0..self.items.len() {
            self.items[i].place = self.place(i);
        }
        self.find_free();
    }

    pub fn item(&self, id: ElementId) -> Option<&Item> {
        self.items.iter().find(|i| i.id == id)
    }

    fn place(&self, i: usize) -> Place {
        let item = &self.items[i];
        if names::is_seat(&item.texture) {
            // Tucked in, it's partly on its table, or on the rug under both.
            let table = self
                .items
                .iter()
                .filter(|t| t.id != item.id && names::is_table(&t.texture))
                .map(|t| (t.id, t.shape.gap(&item.shape)))
                .filter(|&(_, gap)| gap <= AT_TABLE * self.cell)
                .min_by(|a, b| a.1.total_cmp(&b.1));
            if let Some((t, _)) = table {
                return Place::At(t);
            }
        }
        // On the topmost thing under its middle that's clearly bigger.
        let under = self.items[..i].iter().rfind(|u| {
            u.shape.area() > item.shape.area() * 1.2 && u.shape.distance(item.shape.center) <= 0.0
        });
        if let Some(u) = under {
            return Place::On(u.id);
        }
        let against: Vec<usize> = self
            .sides
            .iter()
            .enumerate()
            .filter(|(_, s)| s.taken_by(&item.shape, self.cell).is_some())
            .map(|(i, _)| i)
            .collect();
        if !against.is_empty() {
            return Place::Against(against);
        }
        let out = self.part(item.shape.center);
        if out.length() < 0.17 {
            Place::Middle
        } else {
            Place::Towards(compass(out))
        }
    }

    /// How far `p` is from the room's middle, as a part of its size.
    pub(crate) fn part(&self, p: Vec2) -> Vec2 {
        (p - (self.low + self.high) * 0.5) / (self.high - self.low)
    }

    /// Works out what's left of each side.
    fn find_free(&mut self) {
        for s in &mut self.sides {
            let mut taken: Vec<Run> = s.openings.iter().map(|o| o.at).collect();
            let standing = self.items.iter().filter(|i| !names::is_flat(&i.texture));
            taken.extend(standing.filter_map(|i| s.taken_by(&i.shape, self.cell)));
            s.free.clear();
            taken.sort_by(|a, b| a.0.total_cmp(&b.0));
            let length = s.length(self.cell);
            let mut from = 0.0;
            for (a, b) in taken.into_iter().chain([(length, length)]) {
                if a - from >= USEFUL {
                    s.free.push((from, a));
                }
                from = b.max(from);
            }
        }
    }

    /// What the model is told: the room, then the level's style.
    pub fn describe(&self, level: &Level) -> String {
        let mut out = String::new();
        let size = (self.high - self.low) / self.cell;
        let _ = write!(
            out,
            "Room: {:.0} x {:.0} cells, about {:.0} square cells",
            size.x, size.y, self.area
        );
        if self.uneven {
            out.push_str(", with uneven walls");
        }
        match self.islands {
            0 => {}
            1 => out.push_str(", around a pillar or walled-off part"),
            n => {
                let _ = write!(out, ", around {n} pillars or walled-off parts");
            }
        }
        let floor = self.floor.as_deref().unwrap_or("bare ground");
        let _ = writeln!(out, ". Floor: {floor}.");

        out.push_str("Walls, by the way they lie from the middle:\n");
        for s in &self.sides {
            let _ = write!(out, "- {}: {:.1} cells", s.name, s.length(self.cell));
            for o in &s.openings {
                let _ = write!(out, "; {} {}", o.what, s.whereabouts(o.at, self.cell));
            }
            let length = s.length(self.cell);
            match s.free[..] {
                [] => out.push_str("; nothing free"),
                [(a, b)] if b - a >= length - 0.01 => out.push_str("; all free"),
                _ => {
                    for &run in &s.free {
                        let at = s.whereabouts(run, self.cell);
                        let _ = write!(out, "; {:.1} free {at}", run.1 - run.0);
                    }
                }
            }
            out.push('\n');
        }

        if self.items.is_empty() {
            out.push_str("Nothing is in it yet.\n");
        } else {
            out.push_str("In it (the user's, unless marked as yours):\n");
        }
        for item in &self.items {
            let size = item.shape.half * 2.0 / self.cell;
            let _ = write!(
                out,
                "- #{} {}, {:.1} x {:.1}, ",
                item.id, item.name, size.x, size.y
            );
            let _ = match &item.place {
                Place::On(u) => write!(out, "on #{u}"),
                Place::At(t) => write!(out, "at #{t}"),
                Place::Against(sides) => {
                    let names: Vec<&str> = sides.iter().map(|&s| &*self.sides[s].name).collect();
                    write!(out, "against {}", names.join(" and "))
                }
                Place::Middle => write!(out, "in the middle"),
                Place::Towards(d) => write!(out, "{} of the middle", COMPASS_WORDS[*d]),
            };
            out.push_str(if item.added { " (yours)\n" } else { "\n" });
        }
        if !self.strewn.is_empty() {
            let strewn: Vec<String> = self
                .strewn
                .iter()
                .map(|(name, n)| format!("{name} ({n})"))
                .collect();
            let _ = writeln!(out, "Strewn about: {}.", strewn.join(", "));
        }
        let _ = writeln!(out, "Lights in it: {}.", self.lights.len());
        out.push_str(&style(level));
        out
    }
}

impl Item {
    pub(crate) fn new(o: &Object, d: Drawn, added: bool) -> Self {
        let t = &o.transform;
        let mut offset = d.offset;
        if o.mirror {
            offset.x = -offset.x;
        }
        Self {
            id: o.id,
            name: names::plain(&o.texture),
            texture: o.texture.clone(),
            layer: o.layer,
            shape: Block {
                center: t.position + Vec2::from_angle(t.rotation).rotate(offset * t.scale),
                half: d.size * t.scale.abs() * 0.5,
                rotation: t.rotation,
            },
            place: Place::Middle,
            added,
        }
    }
}

impl Side {
    pub fn length(&self, cell: f32) -> f32 {
        self.from.distance(self.to) / cell
    }

    pub(crate) fn along(&self) -> Vec2 {
        (self.to - self.from).normalize_or_zero()
    }

    /// The part of it `item` takes up, if it's against it.
    fn taken_by(&self, item: &Block, cell: f32) -> Option<Run> {
        let off = item.center - self.from;
        let depth = off.dot(self.inward);
        if depth < 0.0 || depth - item.reach(self.inward) > (self.depth + AGAINST) * cell {
            return None;
        }
        let (at, reach) = (off.dot(self.along()), item.reach(self.along()));
        let run = ((at - reach) / cell, (at + reach) / cell);
        self.within(run, cell)
    }

    /// `run` cut to the side's length; `None` if little of it is left.
    fn within(&self, (a, b): Run, cell: f32) -> Option<Run> {
        let cut = (a.max(0.0), b.min(self.length(cell)));
        (cut.1 - cut.0 > 0.1).then_some(cut)
    }

    /// Where along it `run` is, in words.
    pub(crate) fn whereabouts(&self, run: Run, cell: f32) -> String {
        let middle = (run.0 + run.1) * 0.5 / self.length(cell);
        let along = self.along();
        let end = match middle {
            m if m < 0.37 => -along,
            m if m > 0.63 => along,
            _ => return "in the middle".into(),
        };
        format!("at the {} end", COMPASS_WORDS[compass(end)])
    }
}

/// `ring` with its corners put back: a mask's outline cuts across the sample
/// at each, which would leave every wall a little crooked.
fn sharpen(ring: &[Vec2], spacing: f32) -> Vec<Vec2> {
    let n = ring.len();
    let long = 4.0 * spacing;
    let mut out = Vec::with_capacity(n);
    let mut i = 0;
    while i < n {
        let [a, b, c, d] = [n - 1, 0, 1, 2].map(|k| ring[(i + k) % n]);
        let cut = b.distance(c) < 1.5 * spacing && a.distance(b) > long && c.distance(d) > long;
        let (along, next) = (b - a, d - c);
        let turn = along.perp_dot(next);
        if cut && turn.abs() > 0.1 * along.length() * next.length() {
            out.push(b + along * ((c - b).perp_dot(next) / turn));
            i += 2;
        } else {
            out.push(b);
            i += 1;
        }
    }
    // The last corner may have taken in the first point.
    if i > n {
        out.remove(0);
    }
    out
}

/// The straight stretches of a room's outer edges, and whether what's left
/// over is most of them. Inside is on the right of each edge (y down).
fn sides(outer: &[&Vec<Vec2>], spacing: f32, cell: f32) -> (Vec<Side>, bool) {
    let mut sides = Vec::new();
    let mut around = 0.0;
    for ring in outer {
        let ring = simplify_ring(&sharpen(ring, spacing), STRAIGHTEN * cell);
        for (i, &from) in ring.iter().enumerate() {
            let to = ring[(i + 1) % ring.len()];
            around += from.distance(to);
            if from.distance(to) >= SHORTEST * cell {
                sides.push(Side {
                    name: String::new(),
                    from,
                    to,
                    inward: (to - from).normalize().perp(),
                    depth: 0.0,
                    openings: Vec::new(),
                    free: Vec::new(),
                });
            }
        }
    }
    let listed: f32 = sides.iter().map(|s| s.from.distance(s.to)).sum();
    let slanted = sides
        .iter()
        .filter(|s| s.inward.abs().min_element() > 0.1)
        .count();
    let uneven = listed < around * 0.7 || slanted > 4;
    (sides, uneven)
}

/// The doors and windows in `side`.
fn doors(side: &Side, level: &Level, spaces: &Spaces, cell: f32) -> Vec<Opening> {
    let along = side.along();
    // An empty window frame between two rooms is there to walk through.
    let indoors = |p: Vec2| {
        let past = spaces.at(p - side.inward * 0.5 * cell);
        past.is_some_and(|s| !spaces.all()[s].outside)
    };
    let mut out: Vec<Opening> = level
        .portals
        .iter()
        .filter_map(|p| {
            let off = p.transform.position - side.from;
            let across = Vec2::from_angle(p.transform.rotation).dot(along).abs();
            if off.dot(side.inward).abs() > IN_WALL * cell || across < 0.8 {
                return None;
            }
            let at = off.dot(along);
            let run = ((at - p.radius) / cell, (at + p.radius) / cell);
            Some(Opening {
                what: match p.kind() {
                    mappie_doc::PortalKind::Door => "door",
                    mappie_doc::PortalKind::Window if indoors(p.transform.position) => "opening",
                    mappie_doc::PortalKind::Window => "window",
                    mappie_doc::PortalKind::Archway => "archway",
                },
                at: side.within(run, cell)?,
            })
        })
        .collect();
    out.sort_by(|a, b| a.at.0.total_cmp(&b.at.0));
    out
}

/// Adds a gap onto another space to the side it's in, or as a side of its
/// own if it's in none: a cave's ways out are often narrower than any side
/// worth listing.
fn add_gap(sides: &mut Vec<Side>, [a, b]: [Vec2; 2], mask: &Mask, cell: f32) {
    let what = "open doorway";
    let margin = 0.25;
    for side in sides.iter_mut() {
        if (b - a).normalize_or_zero().dot(side.along()).abs() < 0.8 {
            continue;
        }
        let ends = [a, b].map(|p| p - side.from);
        if ends
            .iter()
            .any(|e| e.dot(side.inward).abs() > IN_WALL * cell)
        {
            continue;
        }
        let at = ends.map(|e| e.dot(side.along()) / cell);
        let run = (at[0].min(at[1]), at[0].max(at[1]));
        if run.0 < -margin || run.1 > side.length(cell) + margin {
            continue;
        }
        let Some(at) = side.within(run, cell) else {
            continue;
        };
        // A door standing in the gap has said it already.
        let overlaps = |o: &Opening| o.at.0 < at.1 && at.0 < o.at.1;
        if !side.openings.iter().any(overlaps) {
            side.openings.push(Opening { what, at });
            side.openings.sort_by(|a, b| a.at.0.total_cmp(&b.at.0));
        }
        return;
    }
    let Some(along) = (b - a).try_normalize() else {
        return;
    };
    // The room is on the side that has more of it.
    let floor = |way: Vec2| {
        (1..=8)
            .filter(|&i| mask.contains((a + b) * 0.5 + way * cell * 0.125 * i as f32, cell))
            .count()
    };
    let flip = floor(along.perp()) < floor(-along.perp());
    let (from, to) = if flip { (b, a) } else { (a, b) };
    let length = a.distance(b) / cell;
    sides.push(Side {
        name: String::new(),
        from,
        to,
        inward: (to - from).normalize().perp(),
        depth: 0.0,
        openings: vec![Opening {
            what,
            at: (0.0, length),
        }],
        free: Vec::new(),
    });
}

/// Puts sides in order, clockwise from the north, and names them.
fn name(sides: &mut [Side]) {
    sides.sort_by_key(|s| (compass(-s.inward) + 2) % 8);
    let ways: Vec<usize> = sides.iter().map(|s| compass(-s.inward)).collect();
    for (i, s) in sides.iter_mut().enumerate() {
        let same = |ways: &[usize]| ways.iter().filter(|&&w| w == compass(-s.inward)).count();
        s.name = COMPASS[ways[i]].into();
        if same(&ways) > 1 {
            s.name += &same(&ways[..=i]).to_string();
        }
    }
}

/// A wall, or a path acting as one: its middle line, and how far its art
/// reaches from that.
type Barrier = (Vec<Vec2>, f32);

fn barriers(level: &Level, drawn: &impl Fn(&str) -> Option<Drawn>, cell: f32) -> Vec<Barrier> {
    let closed = |mut points: Vec<Vec2>, closed: bool| {
        if closed {
            points.extend(points.first().copied());
        }
        points
    };
    // Which side the room's on isn't known, so this is the thinner one:
    // cliffs, the lopsided ones, spread out over their tops.
    let thin = |d: Drawn| (d.size.y * 0.5 - d.offset.y.abs()).max(0.0);
    let walls = level.walls.iter().filter_map(|w| {
        let reach = thin(drawn(&w.texture)?);
        Some((closed(w.points.clone(), w.closed), reach))
    });
    let paths = level.paths.iter().filter(|p| acts_as_wall(p));
    let paths = paths.filter_map(|p| {
        let d = drawn(&p.texture)?;
        let reach = thin(d) * p.width / d.image.y.max(1.0);
        let reach = reach.min(DEEPEST_PATH * cell);
        Some((closed(path_centerline(p), p.closed), reach))
    });
    walls.chain(paths).collect()
}

/// How far the art of the wall along `side` reaches into the room, in cells.
fn depth(side: &Side, walls: &[Barrier], cell: f32) -> f32 {
    let reach = |p: Vec2| {
        walls
            .iter()
            .flat_map(|(points, reach)| points.windows(2).map(move |w| (w, reach)))
            .map(|(w, reach)| (distance_to_segment(p, w[0], w[1]), reach))
            .filter(|&(off, _)| off < 0.6 * cell)
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(off, reach)| (reach - off) / cell)
    };
    (1..8)
        .filter_map(|i| reach(side.from.lerp(side.to, i as f32 / 8.0)))
        .reduce(f32::max)
        .unwrap_or(USUAL_DEPTH)
        .clamp(0.0, DEEPEST)
}

/// What most of the room's floor is, by name.
fn floor(level: &Level, mask: &Mask, cell: f32) -> Option<String> {
    let spacing = mask.spacing(cell);
    let tiles: Vec<(Vec<&Vec<Vec2>>, &str)> = level
        .tiles
        .iter()
        .map(|t| {
            (
                std::iter::once(&t.outline).chain(&t.holes).collect(),
                &*t.tileset,
            )
        })
        .collect();
    let patterns: Vec<(Vec<Vec2>, &str)> = level
        .patterns
        .iter()
        .map(|p| (p.outline(), &*p.texture))
        .collect();
    let mut counts: BTreeMap<Option<&str>, usize> = BTreeMap::new();
    // One sample a cell is plenty.
    let every = mask.samples_per_cell.max(1) as usize;
    for y in (every / 2..mask.height as usize).step_by(every) {
        for x in (every / 2..mask.width as usize).step_by(every) {
            if mask.at(x as i32, y as i32) == 0 {
                continue;
            }
            let p = (Vec2::new(x as f32, y as f32) + 0.5) * spacing;
            // Patterns are drawn over tiles, and later ones over earlier.
            let pattern = patterns.iter().rev().find(|(r, _)| in_rings(&[r], p));
            let tile = || tiles.iter().rev().find(|(r, _)| in_rings(r, p));
            let painted = || {
                let cave = level.cave.as_ref()?;
                cave.area.contains(p, cell).then_some("cave floor")
            };
            let what = pattern
                .map(|(_, t)| *t)
                .or_else(|| tile().map(|(_, t)| *t))
                .or_else(painted);
            *counts.entry(what).or_default() += 1;
        }
    }
    let (most, _) = counts.into_iter().max_by_key(|&(_, n)| n)?;
    most.map(names::plain)
}

/// The level's objects that are things, rather than shading or rubble.
pub(crate) fn things(level: &Level) -> impl Iterator<Item = &Object> {
    let objects = level.objects.iter();
    objects.filter(|o| !names::is_effect(&o.texture) && !names::is_strewn(&o.texture))
}

/// The scale most of the level's things are at.
pub fn usual_scale(level: &Level) -> Option<f32> {
    let mut scales: Vec<f32> = things(level).map(|o| o.transform.scale.x.abs()).collect();
    scales.sort_by(f32::total_cmp);
    scales.get(scales.len() / 2).copied()
}

/// The woods the level's things are made of, the most used first.
pub fn woods(level: &Level) -> Vec<(String, usize)> {
    let mut woods: BTreeMap<String, usize> = BTreeMap::new();
    for wood in things(level).filter_map(|o| names::wood(&o.texture)) {
        *woods.entry(wood).or_default() += 1;
    }
    let mut woods: Vec<(String, usize)> = woods.into_iter().collect();
    woods.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    woods
}

/// What the level's things are mostly like, so that new ones match.
fn style(level: &Level) -> String {
    let things: Vec<&Object> = things(level).collect();
    if things.is_empty() {
        return "Style: nothing on this level to match yet.\n".into();
    }
    let woods = woods(level);
    let scale = usual_scale(level).unwrap_or(1.0);
    let mut out = String::from("Style on this level:");
    if !woods.is_empty() {
        let woods: Vec<String> = woods.iter().map(|(w, n)| format!("{w} ({n})")).collect();
        let _ = write!(out, " wood {};", woods.join(", "));
    }
    let _ = writeln!(out, " things are mostly at {scale:.1} of full size.");
    out
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use mappie_doc::{Blocks, Color, Portal, Transform, Wall, WallAttachment};

    pub const CELL: f32 = 256.0;
    pub const TABLE: &str =
        "res://packs/a/textures/objects/Furniture/Tables/Table_Wood_Walnut_C_3x2.webp";
    pub const CHAIR: &str =
        "res://packs/a/textures/objects/Furniture/Seating/Chair_Wood_Walnut_A_1x1.webp";
    pub const RUG: &str = "res://packs/a/textures/objects/Decor/Rugs/Rug_Red_A_4x3.webp";
    pub const BED: &str = "res://packs/a/textures/objects/Furniture/Bedding/Bed_A_2x2.webp";

    /// Sizes as if each were drawn this many cells big.
    pub fn drawn(path: &str) -> Option<Drawn> {
        let cells = match path {
            TABLE => Vec2::new(2.0, 1.0),
            CHAIR => Vec2::new(0.6, 0.6),
            RUG => Vec2::new(4.0, 3.0),
            BED => Vec2::new(1.0, 2.0),
            _ => return None,
        };
        Some(Drawn::whole(cells * CELL))
    }

    fn wall(id: ElementId, points: &[(f32, f32)], closed: bool) -> Wall {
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
            joint: 0,
            normalize_uv: false,
            shadow: false,
            blocks: Blocks::LightAndVision,
            blocked_side: Default::default(),
        }
    }

    pub fn object(id: ElementId, texture: &str, x: f32, y: f32) -> Object {
        Object {
            id,
            transform: Transform {
                position: Vec2::new(x, y) * CELL,
                ..Default::default()
            },
            mirror: false,
            texture: texture.into(),
            layer: 100,
            shadow: true,
            blocks: Blocks::None,
            custom_color: None,
            height: Default::default(),
            glow: None,
            in_water: false,
            wiggle: 0.0,
        }
    }

    /// Two rooms: the left 8 × 8 cells, with a door in the middle of its
    /// south wall and a doorway in the middle of the wall between them.
    pub fn house(objects: Vec<Object>) -> Document {
        let mut doc = Document::new(20, 14);
        let level = &mut doc.levels[0];
        level.walls = vec![
            wall(
                1,
                &[(2.0, 2.0), (16.0, 2.0), (16.0, 10.0), (2.0, 10.0)],
                true,
            ),
            wall(2, &[(10.0, 2.0), (10.0, 5.5)], false),
            wall(3, &[(10.0, 6.5), (10.0, 10.0)], false),
        ];
        level.portals = vec![Portal {
            id: 4,
            transform: Transform {
                position: Vec2::new(6.0, 10.0) * CELL,
                ..Default::default()
            },
            direction: None,
            texture: "door".into(),
            radius: 0.5 * CELL,
            closed: true,
            wall: Some(WallAttachment {
                wall: 1,
                segment: 2,
                t: 0.7,
            }),
            kind: None,
        }];
        level.objects = objects;
        doc
    }

    pub fn room(doc: &Document, added: &[ElementId]) -> Room {
        room_with(doc, added, drawn)
    }

    pub fn room_with(
        doc: &Document,
        added: &[ElementId],
        drawn: impl Fn(&str) -> Option<Drawn>,
    ) -> Room {
        let spaces = Spaces::find(&doc.levels[0], &doc.grid);
        let picked = spaces.at(Vec2::new(6.0, 6.0) * CELL).unwrap();
        let added = added.iter().copied().collect();
        Room::new(doc, 0, &spaces, &[picked], &added, drawn).unwrap()
    }

    fn side<'a>(room: &'a Room, name: &str) -> &'a Side {
        room.sides.iter().find(|s| s.name == name).unwrap()
    }

    #[test]
    fn a_rooms_sides_have_their_doors_and_gaps() {
        let r = room(&house(Vec::new()), &[]);
        let names: Vec<&str> = r.sides.iter().map(|s| &*s.name).collect();
        assert_eq!(names, ["N", "E", "S", "W"]);
        assert!(!r.uneven);
        assert!(side(&r, "N").inward.abs_diff_eq(Vec2::Y, 1e-3));
        assert!(side(&r, "N").openings.is_empty());
        let what = |n| -> Vec<&str> { side(&r, n).openings.iter().map(|o| o.what).collect() };
        assert_eq!(what("S"), ["door"]);
        assert_eq!(what("E"), ["open doorway"]);
        assert!(what("W").is_empty(), "{:?}", what("W"));
        // Either side of the door is free, and not in front of it.
        let s = side(&r, "S");
        assert_eq!(s.free.len(), 2);
        assert!(s.free.iter().all(|r| (r.1 - r.0 - 3.4).abs() < 0.2));
    }

    #[test]
    fn things_are_placed_by_what_they_stand_on_or_by() {
        let objects = vec![
            object(10, RUG, 6.0, 6.0),
            object(11, TABLE, 6.0, 6.0),
            object(12, CHAIR, 6.0, 5.3),
            object(13, BED, 2.8, 3.3),
            object(14, CHAIR, 8.5, 3.6),
        ];
        let r = room(&house(objects), &[12]);
        let places: Vec<&Place> = r.items.iter().map(|i| &i.place).collect();
        let index = |n| r.sides.iter().position(|s| s.name == n).unwrap();
        assert_eq!(places[0], &Place::Middle);
        assert_eq!(places[1], &Place::On(10));
        assert_eq!(places[2], &Place::At(11), "not on the rug");
        assert_eq!(places[3], &Place::Against(vec![index("N"), index("W")]));
        assert_eq!(places[4], &Place::Towards(compass(Vec2::new(1.0, -1.0))));
        assert_eq!(r.items.iter().filter(|i| i.added).count(), 1);
        // The bed takes up one end of the north wall.
        assert_eq!(side(&r, "N").free.len(), 1);
        assert!(side(&r, "N").free[0].0 > 1.0);
    }

    #[test]
    fn a_window_between_rooms_is_a_way_through() {
        let mut doc = house(Vec::new());
        let level = &mut doc.levels[0];
        // One onto the yard, and one in the wall between the rooms.
        for (id, x, y) in [(5, 2.0, 5.0), (6, 10.0, 8.0)] {
            let mut p = level.portals[0].clone();
            p.id = id;
            p.texture = "res://packs/a/textures/portals/Windows/Frame.webp".into();
            p.transform.position = Vec2::new(x, y) * CELL;
            p.transform.rotation = std::f32::consts::FRAC_PI_2;
            level.portals.push(p);
        }
        let r = room(&doc, &[]);
        let what = |n| -> Vec<&str> { side(&r, n).openings.iter().map(|o| o.what).collect() };
        assert_eq!(what("W"), ["window"]);
        assert_eq!(what("E"), ["open doorway", "opening"]);
    }

    #[test]
    fn a_way_out_narrower_than_any_side_is_still_told() {
        // A cave chamber whose neck, under a cell wide, is all of its east.
        let mut doc = Document::new(20, 14);
        doc.levels[0].walls = vec![wall(
            1,
            &[
                (2.0, 5.0),
                (5.0, 2.0),
                (9.0, 5.6),
                (10.0, 5.6),
                (14.0, 2.0),
                (17.0, 6.0),
                (14.0, 10.0),
                (10.0, 6.4),
                (9.0, 6.4),
                (5.0, 10.0),
            ],
            true,
        )];
        let spaces = Spaces::find(&doc.levels[0], &doc.grid);
        let picked = spaces.at(Vec2::new(5.0, 6.0) * CELL).unwrap();
        let r = Room::new(&doc, 0, &spaces, &[picked], &HashSet::new(), drawn).unwrap();
        let out = side(&r, "E");
        assert_eq!(out.openings.len(), 1);
        assert!(out.free.is_empty());
        assert!(out.length(CELL) < SHORTEST);
        assert!(out.inward.x < -0.9, "{}", out.inward);
    }

    #[test]
    fn the_next_rooms_things_arent_in_it() {
        let r = room(&house(vec![object(10, BED, 13.0, 6.0)]), &[]);
        assert!(r.items.is_empty());
    }

    #[test]
    fn the_description_says_it_all_without_coordinates() {
        let mut chair = object(12, CHAIR, 6.0, 5.3);
        chair.transform.scale = Vec2::splat(0.8);
        let mut table = object(11, TABLE, 6.0, 6.0);
        table.transform.scale = Vec2::splat(0.8);
        let rubble = "res://packs/a/textures/objects/Rubble/Brick_A_1x1.webp";
        let doc = house(vec![table, chair, object(15, rubble, 4.0, 4.0)]);
        let text = room(&doc, &[12]).describe(&doc.levels[0]);
        for line in [
            "Room: 8 x 8 cells, about 60 square cells. Floor: bare ground.",
            "- N: 7.8 cells; all free",
            "- W: 7.8 cells; all free",
            "- #11 table wood walnut, 1.6 x 0.8, in the middle",
            "- #12 chair wood walnut, 0.5 x 0.5, at #11 (yours)",
            "Strewn about: brick (1).",
            "Style on this level: wood walnut (2); things are mostly at 0.8 of full size.",
        ] {
            assert!(text.lines().any(|l| l == line), "{line}\n---\n{text}");
        }
        assert!(text.contains("- S: 7.8 cells; door in the middle; 3.4 free at the east end"));
        assert!(!text.contains("res://"), "{text}");
    }
}
