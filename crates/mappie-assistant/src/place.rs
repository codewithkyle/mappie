//! Placing things by how they relate to the room and each other. The model
//! says "chairs, around the table"; where that is gets worked out here.

use std::collections::{HashMap, VecDeque};
use std::f32::consts::{FRAC_PI_2, TAU};
use std::fmt;

use glam::Vec2;
use mappie_doc::edit::{Edit, EditBuilder, Element, ElementRef, Kind};
use mappie_doc::{AssetPath, Blocks, Color, Document, ElementId, Light, Object, Transform};
use serde::Deserialize;

use crate::drawn::Drawn;
use crate::names;
use crate::room::{COMPASS, COMPASS_WORDS, Item, Lamp, Place, Room, compass, usual_scale};
use crate::shape::Block;

mod change;

use change::Moving;
pub use change::{Change, change};

// All in cells.

/// Space left between things side by side, and off walls' art.
const GAP: f32 = 0.08;
const OFF_WALL: f32 = 0.03;
/// How far seats go under their table.
const TUCKED: f32 = 0.12;
/// How far seats stay from what isn't a table, such as a fire.
const SEAT_ROOM: f32 = 0.6;
/// How deep the floor in front of doors and gaps is kept clear.
const DOORWAY: f32 = 1.0;
/// Overlaps this small are let be.
const SLACK: f32 = 0.04;
/// Things this far from where they were asked to go are said to be.
const MOVED: f32 = 0.75;
/// How finely places are tried: on the floor, along walls and on tables.
const FLOOR_STEP: f32 = 0.25;
const WALL_STEP: f32 = 1.0 / 16.0;
const TOP_STEP: f32 = 0.05;

/// What new things' scale is when nothing on the map says.
const DEFAULT_SCALE: f32 = 0.8;
const DEFAULT_LAYER: i32 = 100;
/// The most of one thing a placement makes.
const MOST: usize = 24;

/// One kind of thing to place, as the model asks for it. It says where with
/// one of `on`, `around`, `beside`, `in_front_of`, `against` and `corner`, or
/// just `at` for a part of the floor. What they refer to is an earlier
/// placement's name, or "#12" for something in the room's description.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Placement {
    /// What later placements call it.
    pub name: String,
    /// Its id, from a search.
    pub asset: Option<String>,
    /// A light, on the asset if there is one.
    pub light: Option<LightKind>,
    pub on: Option<String>,
    pub around: Option<String>,
    pub beside: Option<String>,
    pub in_front_of: Option<String>,
    /// A wall by its name or the way it lies, or "any".
    pub against: Option<String>,
    /// The way it lies: "NW".
    pub corner: Option<String>,
    /// "middle" or a way, such as "NE": which part of the floor, or which
    /// end of the wall or thing it goes by or on.
    pub at: Option<String>,
    pub count: Option<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LightKind {
    Candle,
    Torch,
    Hearth,
}

impl LightKind {
    fn at(self, position: Vec2) -> Light {
        let (range, intensity, shape) = match self {
            // As the Outpost's table candle is lit.
            Self::Candle => (2.5, 0.5, "soft"),
            Self::Torch => (4.0, 0.7, "point"),
            Self::Hearth => (6.0, 1.0, "point"),
        };
        Light {
            id: 0,
            position,
            rotation: 0.0,
            range,
            intensity,
            color: Color::rgba(0xff, 0xad, 0x58, 0xff),
            texture: format!("res://textures/lights/{shape}.png"),
            // Without them it would shine through the wall it's by.
            shadows: true,
            height: None,
        }
    }
}

/// How a placement went, worded for the model.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Report {
    pub name: String,
    /// What was asked for: "placed", "moved", "swapped" or "removed".
    pub done: &'static str,
    /// What it was done to.
    pub placed: Vec<ElementId>,
    /// The lights it put on those.
    pub lit: Vec<ElementId>,
    pub asked: usize,
    /// Something worth knowing about where it went.
    pub note: Option<String>,
    /// Why the rest didn't fit.
    pub problem: Option<String>,
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let ids: Vec<String> = self.placed.iter().map(|i| format!("#{i}")).collect();
        write!(f, "{}: ", self.name)?;
        match (self.placed.len(), self.asked) {
            (0, _) => write!(f, "not {}", self.done)?,
            (n, asked) if n < asked => {
                write!(f, "only {n} of {asked} {} ({})", self.done, ids.join(", "))?;
            }
            _ => write!(f, "{} ({})", self.done, ids.join(", "))?,
        }
        if !self.lit.is_empty() {
            let ids: Vec<String> = self.lit.iter().map(|i| format!("#{i}")).collect();
            write!(f, "; lit ({})", ids.join(", "))?;
        }
        for more in self.note.iter().chain(&self.problem) {
            write!(f, "; {more}")?;
        }
        Ok(())
    }
}

/// What earlier placements were called, with none for what didn't fit.
pub type Names = HashMap<String, Vec<ElementId>>;

/// Places what fits of `batch` in `room`, on `doc`'s level `level`, keeping
/// `room` and `named` up to date. Undoing the edit takes back all of it.
/// `asset` gives the asset an id means, or says what's wrong with it.
pub fn place(
    doc: &mut Document,
    level: usize,
    room: &mut Room,
    named: &mut Names,
    batch: &[Placement],
    asset: &dyn Fn(&str) -> Result<AssetPath, String>,
    drawn: &dyn Fn(&str) -> Option<Drawn>,
) -> (Edit, Vec<Report>) {
    let mut placer = Placer::new(doc, level, room, named, asset, drawn);
    let reports = batch.iter().map(|p| placer.place(p)).collect();
    (placer.edit.finish(), reports)
}

/// An asset to place, at the scale it'll have.
struct Thing {
    asset: AssetPath,
    drawn: Drawn,
    scale: f32,
    half: Vec2,
    /// The way it faces in its image.
    front: Vec2,
    flat: bool,
    seat: bool,
}

impl Thing {
    fn at(&self, center: Vec2, rotation: f32) -> Block {
        Block {
            center,
            half: self.half,
            rotation,
        }
    }

    /// How it's turned to face `way`.
    fn facing(&self, way: Vec2) -> f32 {
        let turn = way.to_angle() - self.front.to_angle();
        turn.rem_euclid(TAU)
    }

    /// Half its size from side to side, and from front to back.
    fn across(&self) -> f32 {
        self.half.dot(self.front.perp().abs())
    }

    fn deep(&self) -> f32 {
        self.half.dot(self.front.abs())
    }

    /// What puts its art at `shape`.
    fn transform(&self, shape: &Block, mirror: bool) -> Transform {
        let mut offset = self.drawn.offset * self.scale;
        if mirror {
            offset.x = -offset.x;
        }
        Transform {
            position: shape.center - shape.world(offset),
            rotation: shape.rotation,
            scale: Vec2::splat(self.scale),
        }
    }

    /// Turned so that its long way is `other`'s.
    fn along(&self, other: &Block) -> f32 {
        let long = |h: Vec2| h.x > h.y * 1.2;
        let tall = |h: Vec2| h.y > h.x * 1.2;
        let crossed = long(self.half) && tall(other.half) || tall(self.half) && long(other.half);
        other.rotation + if crossed { FRAC_PI_2 } else { 0.0 }
    }
}

/// Somewhere to try a thing: the cheapest that fits is used.
#[derive(Debug, Clone, Copy)]
struct Spot {
    center: Vec2,
    rotation: f32,
    cost: f32,
}

/// How a thing goes by another.
#[derive(Clone, Copy)]
enum By {
    On,
    Beside,
    InFront,
}

/// What a thing stands on, and so what can be in its way.
enum Ground {
    /// The floor; these don't count.
    Floor(Vec<ElementId>),
    /// On top of this, only what else is on it counts.
    Top(ElementId),
}

/// Where the next of a thing can go.
struct Choice {
    spots: Vec<Spot>,
    ground: Ground,
    /// What it's drawn beneath.
    below: Option<ElementId>,
    /// Where it was asked to be, if it's worth saying when it isn't.
    asked: Option<Vec2>,
}

struct Placer<'a> {
    room: &'a mut Room,
    edit: EditBuilder<'a>,
    named: &'a mut Names,
    asset: &'a dyn Fn(&str) -> Result<AssetPath, String>,
    drawn: &'a dyn Fn(&str) -> Option<Drawn>,
    scale: f32,
    /// What's being moved, taken out of the room meanwhile. It's used up
    /// before anything new is added.
    moving: VecDeque<Moving>,
}

impl<'a> Placer<'a> {
    fn new(
        doc: &'a mut Document,
        level: usize,
        room: &'a mut Room,
        named: &'a mut Names,
        asset: &'a dyn Fn(&str) -> Result<AssetPath, String>,
        drawn: &'a dyn Fn(&str) -> Option<Drawn>,
    ) -> Self {
        let others = doc.levels.iter().find_map(usual_scale);
        let scale = usual_scale(&doc.levels[level]).or(others);
        Self {
            room,
            edit: EditBuilder::new(doc, level, "Assistant"),
            named,
            asset,
            drawn,
            scale: scale.unwrap_or(DEFAULT_SCALE),
            moving: VecDeque::new(),
        }
    }
}

impl Placer<'_> {
    fn place(&mut self, p: &Placement) -> Report {
        let mut report = Report {
            name: p.name.clone(),
            done: "placed",
            asked: p.count.unwrap_or(1).clamp(1, MOST),
            ..Default::default()
        };
        // Some models send all of a batch again when part of it didn't fit.
        if let Some(there) = self.there(&p.name) {
            report.problem = Some(there);
            return report;
        }
        if let Err(problem) = self.try_place(p, &mut report) {
            report.problem = Some(problem);
        }
        if !p.name.is_empty() && (!report.placed.is_empty() || !self.named.contains_key(&p.name)) {
            self.named.insert(p.name.clone(), report.placed.clone());
        }
        report
    }

    /// `p` without a second place that only says more about the first: the rug
    /// something by the wall is on, or the wall that what it goes by is at.
    fn one_place(&self, p: &Placement, report: &mut Report) -> Placement {
        let mut p = p.clone();
        let others = [&p.around, &p.beside, &p.in_front_of, &p.against, &p.corner];
        let is_rug = |name: &String| {
            let ids = self.find(name).unwrap_or_default();
            let mut items = ids.iter().filter_map(|&i| self.room.item(i)).peekable();
            items.peek().is_some() && items.all(|i| names::is_flat(&i.texture))
        };
        if others.iter().any(|o| o.is_some()) && p.on.as_ref().is_some_and(is_rug) {
            p.on = None;
            report.note = Some("placed by the other place given, not by the rug".into());
        }
        let by = p.beside.is_some() || p.in_front_of.is_some();
        if by && p.against.take().is_some() {
            report.note = Some("placed by the thing it goes with, not by the wall".into());
        }
        p
    }

    /// What to say if something called `name` is in the room already.
    fn there(&self, name: &str) -> Option<String> {
        let room = &self.room;
        let ids = self.named.get(name)?;
        let is_there =
            |i: &&ElementId| room.item(**i).is_some() || room.lights.iter().any(|l| l.id == **i);
        let there: Vec<String> = ids
            .iter()
            .filter(is_there)
            .map(|i| format!("#{i}"))
            .collect();
        (!there.is_empty()).then(|| {
            format!(
                "\"{name}\" is in the room already ({}). Use change to alter it, or \
                 another name for one more",
                there.join(", ")
            )
        })
    }

    /// Adds what it places to `report`, and says why if that's not all.
    fn try_place(&mut self, p: &Placement, report: &mut Report) -> Result<(), String> {
        let p = &self.one_place(p, report);
        let ways = [
            &p.on,
            &p.around,
            &p.beside,
            &p.in_front_of,
            &p.against,
            &p.corner,
        ];
        if ways.iter().filter(|w| w.is_some()).count() > 1 {
            return Err(
                "say where with only one of on, around, beside, in_front_of, against and corner"
                    .into(),
            );
        }
        let at = p.at.as_deref().map(part).transpose()?;
        let asset = match (&p.asset, p.light) {
            (Some(asset), _) => asset,
            (None, Some(light)) => return self.light(p, light, at, report),
            _ => return Err("give an asset, a light or both".into()),
        };
        let thing = self.thing(asset, self.scale)?;
        let result = self.arrange(&thing, p, at, report);
        if let Some(kind) = p.light {
            self.light_up(kind, false, report);
        }
        result
    }

    /// Puts as many of `thing` as `report` asks for where `p` says.
    fn arrange(
        &mut self,
        thing: &Thing,
        p: &Placement,
        at: Option<Option<usize>>,
        report: &mut Report,
    ) -> Result<(), String> {
        let count = report.asked;

        if let Some(name) = &p.around {
            let targets = self.find(name)?;
            report.asked *= targets.len();
            return targets
                .into_iter()
                .try_for_each(|t| self.around(thing, t, count, report));
        }
        // "Against SE" in a room without such a wall means the corner.
        let walls = &self.room.sides;
        let cornered = p.against.as_ref().filter(|a| {
            let way = part(a).ok().flatten().filter(|w| w % 2 == 1);
            way.is_some_and(|w| !walls.iter().any(|s| s.name.starts_with(COMPASS[w])))
        });
        if let Some(wall) = p.against.as_ref().filter(|_| cornered.is_none()) {
            let aims = self.aims(wall, at)?;
            return self
                .several(thing, count, report, |me| Ok(me.by_wall(thing, &aims)))
                .map_err(|why| format!("{why}. {}", self.walls_with_room(thing)));
        }
        if let Some(corner) = p.corner.as_ref().or(cornered) {
            let way = match part(corner)? {
                Some(way) if way % 2 == 1 => way,
                _ => return Err("a corner is NE, SE, SW or NW".into()),
            };
            return self.several(thing, count, report, |me| Ok(me.in_corner(thing, way)));
        }
        let by = match (&p.on, &p.beside, &p.in_front_of) {
            (Some(name), ..) => Some((name, By::On)),
            (_, Some(name), _) => Some((name, By::Beside)),
            (.., Some(name)) => Some((name, By::InFront)),
            _ => None,
        };
        if let Some((name, by)) = by {
            // With several to go by, each gets its own.
            let targets = self.find(name)?;
            report.asked *= targets.len();
            return targets.into_iter().try_for_each(|t| {
                self.several(thing, count, report, |me| {
                    let target = me.room.item(t).ok_or("it's gone")?;
                    match by {
                        By::On => me.on(thing, target, at),
                        By::Beside => Ok(me.beside(thing, target, at)),
                        By::InFront => me.in_front(thing, target),
                    }
                })
            });
        }
        let way = at.flatten();
        self.several(thing, count, report, |me| Ok(me.on_floor(thing, way)))
            .map_err(|why| format!("{why}. {}", self.parts_with_room(thing)))
    }

    /// Places `count` of `thing`, each at the best of `choice`'s spots by then.
    fn several(
        &mut self,
        thing: &Thing,
        count: usize,
        report: &mut Report,
        choice: impl Fn(&Self) -> Result<Choice, String>,
    ) -> Result<(), String> {
        for _ in 0..count {
            let c = choice(self)?;
            let wanted = c.spots.iter().min_by(|a, b| a.cost.total_cmp(&b.cost));
            let wanted = wanted.map(|s| thing.at(s.center, s.rotation));
            let spot = self.best(thing, c.spots, &c.ground)?;
            let off = c.asked.map_or(Vec2::ZERO, |a| spot.center - a);
            if count == 1 && off.length() > MOVED * self.cell() {
                let why = wanted.and_then(|w| self.trouble(thing, &w, &c.ground));
                report.note = Some(format!(
                    "{:.1} cells {} of where it was asked to go, since {}",
                    off.length() / self.cell(),
                    COMPASS_WORDS[compass(off)],
                    why.unwrap_or_default()
                ));
            }
            let id = self.put(
                thing,
                thing.at(spot.center, spot.rotation),
                &c.ground,
                c.below,
            );
            report.placed.push(id);
        }
        Ok(())
    }

    fn cell(&self) -> f32 {
        self.room.cell
    }

    fn thing(&self, id: &str, scale: f32) -> Result<Thing, String> {
        self.known(&(self.asset)(id)?, scale)
    }

    fn known(&self, asset: &str, scale: f32) -> Result<Thing, String> {
        let drawn = (self.drawn)(asset).ok_or("its picture can't be read")?;
        Ok(Thing {
            drawn,
            scale,
            half: drawn.size * scale * 0.5,
            front: names::front(asset, drawn.size),
            flat: names::is_flat(asset),
            seat: names::is_seat(asset),
            asset: asset.to_owned(),
        })
    }

    /// What `name` refers to.
    fn find(&self, name: &str) -> Result<Vec<ElementId>, String> {
        let numbered = || Some(vec![name.strip_prefix('#')?.parse().ok()?]);
        let ids = self.named.get(name).cloned().or_else(numbered);
        let mut ids = ids.ok_or_else(|| format!("nothing is called \"{name}\""))?;
        if ids.is_empty() {
            return Err(format!("\"{name}\" wasn't placed"));
        }
        ids.retain(|&i| self.room.item(i).is_some());
        if ids.is_empty() {
            return Err(format!("\"{name}\" isn't an object in the room"));
        }
        Ok(ids)
    }

    // What fits.

    /// What keeps `thing` from being at `shape`, if anything does.
    fn trouble(&self, thing: &Thing, shape: &Block, ground: &Ground) -> Option<String> {
        let own = self.in_way(thing.flat, shape, ground);
        own.or_else(|| self.seats_trouble(thing, shape, ground))
    }

    /// What keeps a thing of any sort from being at `shape`.
    fn in_way(&self, flat: bool, shape: &Block, ground: &Ground) -> Option<String> {
        let cell = self.cell();
        let in_way =
            |i: &&Item| !names::is_flat(&i.texture) && i.shape.overlaps(shape, SLACK * cell);
        let blame = |i: &Item| format!("the {} (#{}) is in the way", i.name, i.id);
        let items = self.room.items.iter();
        let skip = match ground {
            Ground::Top(t) => {
                let on = Place::On(*t);
                return items.filter(|i| i.place == on).find(in_way).map(blame);
            }
            Ground::Floor(skip) => skip,
        };
        let walled = shape.edge(0.2 * cell).any(|p| {
            let off_floor = !self.room.mask.contains(p, cell);
            off_floor || !flat && self.in_wall(p)
        });
        if walled {
            return Some("a wall is in the way".into());
        }
        if flat {
            return None;
        }
        if let Some(what) = self.doorway(shape) {
            return Some(format!("it would block the {what}"));
        }
        items
            .filter(|i| !skip.contains(&i.id))
            .find(in_way)
            .map(blame)
    }

    /// Whether `p` is on a wall's art.
    fn in_wall(&self, p: Vec2) -> bool {
        let cell = self.cell();
        self.room.sides.iter().any(|s| {
            let off = p - s.from;
            let (along, deep) = (off.dot(s.along()) / cell, off.dot(s.inward) / cell);
            (0.0..s.length(cell)).contains(&along) && (-0.5..s.depth - 0.01).contains(&deep)
        })
    }

    /// The way through whose floor `shape` is on.
    fn doorway(&self, shape: &Block) -> Option<&'static str> {
        let cell = self.cell();
        self.room.sides.iter().find_map(|s| {
            let ways = s.openings.iter().filter(|o| o.what != "window");
            ways.into_iter().find_map(|o| {
                // A gap is measured a little short, between its walls' ends.
                let wider = if o.what == "open doorway" { 0.25 } else { 0.0 };
                let middle = s.from + s.along() * ((o.at.0 + o.at.1) * 0.5 * cell);
                let clear = Block {
                    center: middle + s.inward * (DOORWAY * 0.5 * cell),
                    half: Vec2::new(o.at.1 - o.at.0 + wider, DOORWAY) * 0.5 * cell,
                    rotation: s.along().to_angle(),
                };
                clear.overlaps(shape, SLACK * cell).then_some(o.what)
            })
        })
    }

    /// The cheapest spot that `thing` fits, or what's wrong with the first.
    fn best(&self, thing: &Thing, mut spots: Vec<Spot>, ground: &Ground) -> Result<Spot, String> {
        spots.sort_by(|a, b| a.cost.total_cmp(&b.cost));
        let trouble = |s: &Spot| self.trouble(thing, &thing.at(s.center, s.rotation), ground);
        if let Some(s) = spots.iter().find(|s| trouble(s).is_none()) {
            return Ok(*s);
        }
        let why = spots.first().and_then(trouble);
        Err(why.unwrap_or_else(|| "there's no such place in the room".into()))
    }

    // Where things could go.

    fn on(
        &self,
        thing: &Thing,
        target: &Item,
        at: Option<Option<usize>>,
    ) -> Result<Choice, String> {
        let t = &target.shape;
        let towards = at.flatten().map_or(Vec2::ZERO, way);
        let wanted = t.center + towards * t.reach(towards) * 0.6;
        self.on_top(thing, target, wanted, thing.along(t))
    }

    /// Spots on `target`, the closest to `wanted` first.
    fn on_top(
        &self,
        thing: &Thing,
        target: &Item,
        wanted: Vec2,
        rotation: f32,
    ) -> Result<Choice, String> {
        let cell = self.cell();
        let t = &target.shape;
        let flat = names::is_flat(&target.texture);
        let own = thing.at(t.center, rotation);
        let reach = Vec2::new(own.reach(t.world(Vec2::X)), own.reach(t.world(Vec2::Y)));
        if !flat && own.area() > t.area() * 1.05 {
            let size = |b: &Block| {
                let s = b.half * 2.0 / cell;
                format!("{:.1} x {:.1}", s.x, s.y)
            };
            return Err(format!(
                "it's too big to go on the {}: {} on {}",
                target.name,
                size(&own),
                size(t)
            ));
        }
        let step = cell * if flat { FLOOR_STEP } else { TOP_STEP };
        let spare = (t.half - reach).max(Vec2::ZERO);
        let n = (spare / step).floor();
        let round = names::is_round(&target.texture);
        let spot = |local: Vec2| {
            let center = t.center + t.world(local);
            Spot {
                center,
                rotation,
                cost: center.distance(wanted) / cell,
            }
        };
        let mut spots = vec![spot(t.local(wanted - t.center).clamp(-spare, spare))];
        for y in -n.y as i32..=n.y as i32 {
            for x in -n.x as i32..=n.x as i32 {
                spots.push(spot(Vec2::new(x as f32, y as f32) * step));
            }
        }
        if round {
            // Its corners are off it, unless it's as big as the thing itself.
            let inside = |s: &Spot| {
                let own = thing.at(s.center, rotation);
                let mut edge = own.edge(cell);
                edge.all(|p| (t.local(p - t.center) / t.half).length() <= 1.0)
            };
            let middle = spot(Vec2::ZERO);
            spots.retain(inside);
            spots.push(middle);
        }
        Ok(Choice {
            spots,
            ground: if flat {
                Ground::Floor(vec![target.id])
            } else {
                Ground::Top(target.id)
            },
            below: None,
            asked: None,
        })
    }

    /// The way `target` faces.
    fn front_of(&self, target: &Item) -> Vec2 {
        let shape = &target.shape;
        shape.world(names::front(&target.texture, shape.half))
    }

    fn beside(&self, thing: &Thing, target: &Item, at: Option<Option<usize>>) -> Choice {
        let cell = self.cell();
        let t = &target.shape;
        let front = self.front_of(target);
        let rotation = thing.facing(front);
        let side = front.perp();
        // By a wall, their backs line up.
        let back = match target.place {
            Place::Against(_) => thing.deep() - t.reach(front),
            _ => 0.0,
        };
        let out = t.reach(side) + thing.across() + GAP * cell;
        let wanted = at.flatten().map(way);
        let mut spots = Vec::new();
        for side in [side, -side] {
            // The way asked for first, or either.
            let wrong = wanted.is_some_and(|w| w.dot(side) < 0.1);
            for i in 0..=8 {
                let slide = i as f32 / 8.0 * (t.reach(front) * 2.0);
                for slide in [slide, -slide] {
                    let along = back + slide;
                    if along.abs() > t.reach(front) {
                        continue;
                    }
                    spots.push(Spot {
                        center: t.center + side * out + front * along,
                        rotation,
                        cost: slide.abs() / cell + if wrong { 100.0 } else { 0.0 },
                    });
                }
            }
        }
        Choice {
            spots,
            ground: Ground::Floor(Vec::new()),
            below: None,
            asked: None,
        }
    }

    fn in_front(&self, thing: &Thing, target: &Item) -> Result<Choice, String> {
        let cell = self.cell();
        let t = &target.shape;
        let front = self.front_of(target);
        // In front of someone at a table is their place on it.
        if let Place::At(table) = target.place
            && let Some(table) = self.room.item(table)
            && thing.half.x * thing.half.y < table.shape.area() * 0.5
        {
            let wanted = t.center + front * (t.reach(front) + thing.deep());
            return self.on_top(thing, table, wanted, thing.facing(-front));
        }
        let at_table = thing.seat && names::is_table(&target.texture);
        let gap = match () {
            () if at_table => -TUCKED,
            () if thing.seat => SEAT_ROOM,
            () => GAP,
        };
        // Seats and tables face what they're at; a chest at the foot of a bed
        // faces away from it.
        let turned = thing.seat || names::is_table(&thing.asset);
        let rotation = thing.facing(if turned { -front } else { front });
        let out = t.reach(front) + thing.deep() + gap * cell;
        let spots = (0..=8).flat_map(|i| {
            let slide = t.reach(front.perp()) * i as f32 / 8.0;
            [slide, -slide].map(|slide| Spot {
                center: t.center + front * out + front.perp() * slide,
                rotation,
                cost: slide.abs() / cell,
            })
        });
        Ok(Choice {
            spots: spots.collect(),
            ground: Ground::Floor(if at_table {
                self.stack(target)
            } else {
                Vec::new()
            }),
            below: at_table.then_some(target.id),
            asked: None,
        })
    }

    /// `item`, what it's on and what's on it.
    fn stack(&self, item: &Item) -> Vec<ElementId> {
        let mut out = vec![item.id];
        let mut under = item;
        while let Place::On(u) = under.place
            && let Some(next) = self.room.item(u)
            && !out.contains(&u)
        {
            out.push(u);
            under = next;
        }
        let on = |i: &&Item| i.place == Place::On(item.id);
        out.extend(self.room.items.iter().filter(on).map(|i| i.id));
        out
    }

    /// The walls `wall` names, each with where along it to aim for, and how
    /// much worse than the best it is.
    fn aims(
        &self,
        wall: &str,
        at: Option<Option<usize>>,
    ) -> Result<Vec<(usize, f32, f32)>, String> {
        let cell = self.cell();
        let sides = &self.room.sides;
        let named = |s: &str| s.eq_ignore_ascii_case(wall);
        let matching = |by: &dyn Fn(&str) -> bool| -> Vec<usize> {
            (0..sides.len()).filter(|&i| by(&sides[i].name)).collect()
        };
        let mut chosen = match wall {
            "any" | "" => matching(&|_| true),
            _ => matching(&named),
        };
        if chosen.is_empty()
            && let Ok(Some(w)) = part(wall)
        {
            let lies = |n: &str| n.trim_end_matches(|c: char| c.is_ascii_digit()) == COMPASS[w];
            chosen = matching(&lies);
        }
        if chosen.is_empty() {
            let names: Vec<&str> = sides.iter().map(|s| &*s.name).collect();
            return Err(format!(
                "there's no wall \"{wall}\"; there are {}",
                names.join(", ")
            ));
        }
        let length = |r: &(f32, f32)| r.1 - r.0;
        let roomiest = |i: usize| {
            let free = sides[i].free.iter().copied();
            free.max_by(|a, b| length(a).total_cmp(&length(b)))
        };
        let most = chosen.iter().filter_map(|&i| roomiest(i));
        let most = most.map(|r| length(&r)).fold(0.0, f32::max);
        let aim = |i: usize| {
            let s = &sides[i];
            let middle = s.length(cell) * 0.5;
            let lean = at.flatten().map_or(0.0, |w| way(w).dot(s.along()));
            match at {
                Some(_) if lean > 0.3 => (i, s.length(cell), 0.0),
                Some(_) if lean < -0.3 => (i, 0.0, 0.0),
                Some(_) => (i, middle, 0.0),
                None => match roomiest(i) {
                    Some(r) => (i, (r.0 + r.1) * 0.5, most - length(&r)),
                    None => (i, middle, most),
                },
            }
        };
        Ok(chosen.into_iter().map(aim).collect())
    }

    /// Spots with `thing`'s back to a side: its middle this far along, and
    /// how far off the wall.
    fn back_to(
        &self,
        thing: &Thing,
        side: usize,
    ) -> impl Iterator<Item = (f32, f32, Spot)> + use<> {
        let cell = self.cell();
        let s = &self.room.sides[side];
        let (from, along, inward, depth) = (s.from, s.along(), s.inward, s.depth);
        let rotation = thing.facing(inward);
        let deep = thing.deep();
        let (half, length) = (thing.across() / cell, s.length(cell));
        let steps = ((length - half * 2.0) / WALL_STEP).floor().max(0.0) as usize;
        let first = if steps == 0 {
            length * 0.5
        } else {
            (length - steps as f32 * WALL_STEP) * 0.5
        };
        (0..=steps).flat_map(move |i| {
            let t = first + i as f32 * WALL_STEP;
            // Uneven walls can need it further out.
            [0.0, 0.1, 0.2, 0.3].into_iter().map(move |off| {
                let out = deep + (depth + OFF_WALL + off) * cell;
                let center = from + along * (t * cell) + inward * out;
                let spot = Spot {
                    center,
                    rotation,
                    cost: off * 2.0,
                };
                (t, off, spot)
            })
        })
    }

    fn by_wall(&self, thing: &Thing, aims: &[(usize, f32, f32)]) -> Choice {
        let spots = aims.iter().flat_map(|&(side, wanted, worse)| {
            self.back_to(thing, side).map(move |(t, _, mut s)| {
                s.cost += (t - wanted).abs() + worse;
                s
            })
        });
        Choice {
            spots: spots.collect(),
            ground: Ground::Floor(Vec::new()),
            below: None,
            asked: None,
        }
    }

    fn in_corner(&self, thing: &Thing, corner: usize) -> Choice {
        let towards = way(corner).signum();
        let room = &self.room;
        let point = (room.low + room.high) * 0.5 + towards * (room.high - room.low) * 0.5;
        let sides = 0..room.sides.len();
        let spots = sides
            .flat_map(|i| self.back_to(thing, i))
            .filter(|(_, _, s)| (room.part(s.center) * towards).min_element() > 0.05)
            .map(|(_, _, mut s)| {
                s.cost += s.center.distance(point) / self.cell();
                s
            });
        Choice {
            spots: spots.collect(),
            ground: Ground::Floor(Vec::new()),
            below: None,
            asked: None,
        }
    }

    /// Spots in a part of the floor: the middle, or out towards a way.
    fn on_floor(&self, thing: &Thing, towards: Option<usize>) -> Choice {
        let room = &self.room;
        let cell = self.cell();
        let size = room.high - room.low;
        let part = towards.map_or(Vec2::ZERO, |w| way(w).map(|v| v.signum() * step(v)) / 3.0);
        let anchor = (room.low + room.high) * 0.5 + part * size;
        // Long things go the long way, if they fit.
        let floor = Block {
            center: anchor,
            half: size * 0.5,
            rotation: 0.0,
        };
        let long = thing.along(&floor);
        let n = (size / (FLOOR_STEP * cell)).ceil();
        let mut spots = Vec::new();
        for y in -n.y as i32..=n.y as i32 {
            for x in -n.x as i32..=n.x as i32 {
                let off = Vec2::new(x as f32, y as f32) * FLOOR_STEP * cell;
                if (off / size).abs().max_element() > if towards.is_some() { 0.17 } else { 0.25 } {
                    continue;
                }
                for (rotation, cost) in [(long, 0.0), (long + FRAC_PI_2, 0.5)] {
                    spots.push(Spot {
                        center: anchor + off,
                        rotation,
                        cost: cost + off.length() / cell,
                    });
                }
            }
        }
        Choice {
            spots,
            ground: Ground::Floor(Vec::new()),
            below: None,
            asked: Some(anchor),
        }
    }

    /// Places `count` of `thing` around `target`, facing it.
    fn around(
        &mut self,
        thing: &Thing,
        target: ElementId,
        count: usize,
        report: &mut Report,
    ) -> Result<(), String> {
        let cell = self.cell();
        let target = self.room.item(target).ok_or("it's gone")?;
        let table = names::is_table(&target.texture);
        let gap = cell
            * match (thing.seat, table) {
                (true, true) => -TUCKED,
                (true, false) => SEAT_ROOM,
                _ => GAP,
            };
        let ground = Ground::Floor(self.stack(target));
        let below = (thing.seat && table).then_some(target.id);
        let t = target.shape;
        let mut why = None;
        let spots = if names::is_round(&target.texture) {
            self.ring(thing, &t, gap, count, &ground, &mut why)
        } else {
            self.along_edges(thing, &t, gap, count, &ground, &mut why)
        };
        for s in &spots {
            let id = self.put(thing, thing.at(s.center, s.rotation), &ground, below);
            report.placed.push(id);
        }
        if spots.len() < count {
            return Err(why.unwrap_or_else(|| "there's no more room around it".into()));
        }
        Ok(())
    }

    /// Spots in a ring, turned to where the most of them fit.
    fn ring(
        &self,
        thing: &Thing,
        t: &Block,
        gap: f32,
        count: usize,
        ground: &Ground,
        why: &mut Option<String>,
    ) -> Vec<Spot> {
        let out = (t.half.x + t.half.y) * 0.5 + gap + thing.deep();
        let width = thing.across() * 2.0;
        let most = (TAU * out / (width * 1.08)).floor() as usize;
        let n = count.min(most.max(1));
        let mut turned = |n: usize, turn: usize| -> Vec<Spot> {
            let spots = (0..n).map(|i| {
                let angle = (i as f32 + turn as f32 / 12.0) / n as f32 * TAU;
                let away = Vec2::from_angle(angle - FRAC_PI_2);
                Spot {
                    center: t.center + away * out,
                    rotation: thing.facing(-away),
                    cost: 0.0,
                }
            });
            spots
                .filter(|s| {
                    let trouble = self.trouble(thing, &thing.at(s.center, s.rotation), ground);
                    let fits = trouble.is_none();
                    *why = why.take().or(trouble);
                    fits
                })
                .collect()
        };
        let mut most = |n: usize| {
            let all = (0..12).map(|turn| turned(n, turn));
            all.reduce(|a, b| if b.len() > a.len() { b } else { a })
                .unwrap_or_default()
        };
        let best = most(n);
        // Spread out evenly again, if that doesn't lose any.
        let even = most(best.len());
        if even.len() == best.len() { even } else { best }
    }

    /// Spots along a box's edges, spread out with the most along its longest.
    fn along_edges(
        &self,
        thing: &Thing,
        t: &Block,
        gap: f32,
        count: usize,
        ground: &Ground,
        why: &mut Option<String>,
    ) -> Vec<Spot> {
        let cell = self.cell();
        let (x, y) = (t.world(Vec2::X), t.world(Vec2::Y));
        let long = t.half.x >= t.half.y;
        let edges = if long { [-y, y, -x, x] } else { [-x, x, -y, y] };
        let width = thing.across() * 2.0;
        let row = |away: Vec2, n: usize| -> Vec<Spot> {
            let length = t.reach(away.perp()) * 2.0;
            let out = t.center + away * (t.reach(away) + gap + thing.deep());
            (0..n)
                .map(|i| Spot {
                    center: out + away.perp() * ((i as f32 + 0.5) / n as f32 - 0.5) * length,
                    rotation: thing.facing(-away),
                    cost: 0.0,
                })
                .collect()
        };
        let mut rows: [Vec<Spot>; 4] = Default::default();
        let mut full = [false; 4];
        while rows.iter().map(Vec::len).sum::<usize>() < count {
            // The edge that gives the next one the most space.
            let space = |i: usize| t.reach(edges[i].perp()) * 2.0 / (rows[i].len() + 1) as f32;
            // Emptier ones first, when it's the same.
            let rank = |i: &usize| ((space(*i) / cell * 100.0).round() as i32, rows[*i].len());
            let open = (0..4).filter(|&i| !full[i]).rev();
            let Some(i) = open.max_by_key(|i| (rank(i).0, std::cmp::Reverse(rank(i).1))) else {
                break;
            };
            let n = rows[i].len() + 1;
            let tight = n > 1 && space(i) < width * 1.08;
            let next = row(edges[i], n);
            let trouble = next
                .iter()
                .find_map(|s| self.trouble(thing, &thing.at(s.center, s.rotation), ground));
            if tight || trouble.is_some() {
                full[i] = true;
                *why = why.take().or(trouble);
            } else {
                rows[i] = next;
            }
        }
        rows.concat()
    }

    // Putting them there.

    fn put(
        &mut self,
        thing: &Thing,
        shape: Block,
        ground: &Ground,
        below: Option<ElementId>,
    ) -> ElementId {
        let items = &self.room.items;
        let on = match ground {
            Ground::Top(t) => self.room.item(*t),
            Ground::Floor(skip) => skip.first().and_then(|&i| self.room.item(i)),
        };
        // Rugs go beneath all that stands on them.
        let covered = || items.iter().find(|i| i.shape.overlaps(&shape, 0.0));
        let below = match below {
            Some(id) => self.room.item(id),
            None if thing.flat => covered(),
            None => None,
        };
        let layer = below.or(on).map_or_else(|| self.layer(), |i| i.layer);
        let below = below.map(|i| object(i.id));
        if let Some(moving) = self.moving.pop_front() {
            return self.settle(moving, thing, shape, layer, below);
        }
        let placed = self.edit.add(Element::Object(Object {
            id: 0,
            transform: thing.transform(&shape, false),
            mirror: false,
            texture: thing.asset.clone(),
            layer,
            shadow: true,
            blocks: Blocks::None,
            custom_color: None,
            height: Default::default(),
            glow: None,
            in_water: false,
            wiggle: 0.0,
        }));
        if let Some(b) = below {
            self.draw_below(placed, b);
        }
        self.enter(placed.id, thing.drawn, true);
        self.refresh();
        placed.id
    }

    /// Moves `e` right beneath `other` in drawing order.
    fn draw_below(&mut self, e: ElementRef, other: ElementRef) {
        let level = self.edit.level();
        if let (Some(from), Some(to)) = (level.index_of(e), level.index_of(other)) {
            self.edit.move_to(e, if from < to { to - 1 } else { to });
        }
    }

    /// Lists an object of the level as being in the room.
    fn enter(&mut self, id: ElementId, drawn: Drawn, added: bool) {
        if let Some(Element::Object(o)) = self.edit.level().element(object(id)) {
            self.room.items.push(Item::new(&o, drawn, added));
        }
    }

    /// Works out how everything stands, after items came or went.
    fn refresh(&mut self) {
        let level = self.edit.level();
        let order = |i: &Item| (i.layer, level.index_of(object(i.id)));
        self.room.items.sort_by_cached_key(order);
        self.room.arrange();
    }

    /// The layer most of the room's things are on.
    fn layer(&self) -> i32 {
        let mut counts: HashMap<i32, usize> = HashMap::new();
        for i in &self.room.items {
            *counts.entry(i.layer).or_default() += 1;
        }
        let most = counts.into_iter().max_by_key(|&(layer, n)| (n, layer));
        most.map_or(DEFAULT_LAYER, |(layer, _)| layer)
    }

    fn light(
        &mut self,
        p: &Placement,
        kind: LightKind,
        at: Option<Option<usize>>,
        report: &mut Report,
    ) -> Result<(), String> {
        let positions = self.light_positions(p, at)?;
        report.asked = positions.len();
        for position in positions {
            report.placed.push(self.add_light(kind, position));
        }
        Ok(())
    }

    fn add_light(&mut self, kind: LightKind, position: Vec2) -> ElementId {
        let id = self.edit.add(Element::Light(kind.at(position))).id;
        self.room.lights.push(Lamp {
            id,
            position,
            added: true,
        });
        id
    }

    /// Lights what `report` has placed, or changes the light it has: the
    /// user's own only if `users`.
    fn light_up(&mut self, kind: LightKind, users: bool, report: &mut Report) {
        for &id in &report.placed {
            let Some(item) = self.room.item(id).cloned() else {
                continue;
            };
            let lamps = self.lights_on(std::iter::once(&item));
            for l in &lamps {
                if !l.added && !users {
                    report.note = Some(format!("the user's light #{} is on it already", l.id));
                    continue;
                }
                self.move_light(l.id, l.position, Some(kind));
                report.lit.push(l.id);
            }
            if lamps.is_empty() {
                report.lit.push(self.add_light(kind, item.shape.center));
            }
        }
    }

    /// Where lights go: on each thing named, or at a part of the room.
    fn light_positions(
        &self,
        p: &Placement,
        at: Option<Option<usize>>,
    ) -> Result<Vec<Vec2>, String> {
        let others = [&p.around, &p.beside, &p.in_front_of, &p.against, &p.corner];
        if others.iter().any(|o| o.is_some()) {
            return Err("lights go on something, or at a part of the room".into());
        }
        if let Some(name) = &p.on {
            let items = self.find(name)?;
            let items = items.iter().filter_map(|&i| self.room.item(i));
            return Ok(items.map(|i| i.shape.center).collect());
        }
        let room = &self.room;
        let part = at.flatten().map_or(Vec2::ZERO, way) / 3.0;
        let position = (room.low + room.high) * 0.5 + part * (room.high - room.low);
        if !room.mask.contains(position, room.cell) {
            return Err("that's outside the room's walls".into());
        }
        Ok(vec![position])
    }

    // What would work instead.

    fn walls_with_room(&self, thing: &Thing) -> String {
        let sides = &self.room.sides;
        let fits = |i: &usize| {
            let c = self.by_wall(thing, &[(*i, 0.0, 0.0)]);
            self.best(thing, c.spots, &c.ground).is_ok()
        };
        let fitting: Vec<&str> = (0..sides.len())
            .filter(fits)
            .map(|i| &*sides[i].name)
            .collect();
        if fitting.is_empty() {
            "It doesn't fit against any wall".into()
        } else {
            format!("It fits against: {}", fitting.join(", "))
        }
    }

    fn parts_with_room(&self, thing: &Thing) -> String {
        let fits = |way: Option<usize>| {
            let c = self.on_floor(thing, way);
            self.best(thing, c.spots, &c.ground).is_ok()
        };
        let mut parts: Vec<&str> = (0..8)
            .filter(|&w| fits(Some(w)))
            .map(|w| COMPASS_WORDS[w])
            .collect();
        if fits(None) {
            parts.insert(0, "middle");
        }
        if parts.is_empty() {
            "There's no room for it anywhere on the floor".into()
        } else {
            format!("There's room for it at: {}", parts.join(", "))
        }
    }
}

fn object(id: ElementId) -> ElementRef {
    ElementRef {
        kind: Kind::Object,
        id,
    }
}

/// The way of a compass point, by its index.
fn way(compass: usize) -> Vec2 {
    Vec2::from_angle(compass as f32 * std::f32::consts::FRAC_PI_4)
}

/// 1 for more than a sliver of a direction, otherwise 0.
fn step(v: f32) -> f32 {
    if v.abs() > 0.1 { 1.0 } else { 0.0 }
}

/// A part of something: `None` for its middle, otherwise which way from it.
fn part(name: &str) -> Result<Option<usize>, String> {
    let plain: String = name
        .to_lowercase()
        .chars()
        .filter(char::is_ascii_alphabetic)
        .collect();
    if ["middle", "center", "centre"].contains(&&*plain) {
        return Ok(None);
    }
    (0..8)
        .find(|&i| plain == COMPASS[i].to_lowercase() || plain == COMPASS_WORDS[i].replace('-', ""))
        .map(Some)
        .ok_or_else(|| format!("\"{name}\" isn't a part: use middle, N, NE, E, SE, S, SW, W or NW"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::room::tests::{
        BED, CELL, CHAIR, RUG, TABLE, drawn as sizes, house, object, room_with,
    };

    const CANDLE: &str = "res://packs/a/textures/objects/Lightsources/Candle_White_A_1x1.webp";
    const ROUND: &str = "res://packs/a/textures/objects/Furniture/Tables/Table_Round_A_2x2.webp";

    fn drawn(path: &str) -> Option<Drawn> {
        let cells = match path {
            CANDLE => Vec2::splat(0.2),
            ROUND => Vec2::splat(1.5),
            _ => return sizes(path),
        };
        Some(Drawn::whole(cells * CELL))
    }

    fn asset(id: &str) -> Result<AssetPath, String> {
        let known = drawn(id).is_some();
        known
            .then(|| id.into())
            .ok_or_else(|| "no such asset".into())
    }

    /// Places `batch` at full size in the left room of [`house`].
    fn run(doc: &mut Document, batch: &str) -> (Room, Vec<Report>, Edit) {
        let mut r = room_with(doc, &[], drawn);
        let batch: Vec<Placement> = serde_json::from_str(batch).unwrap();
        let (edit, reports) = place(doc, 0, &mut r, &mut Names::new(), &batch, &asset, &drawn);
        (r, reports, edit)
    }

    /// `house` with a thing in its other room, to set the usual scale.
    fn full_size(mut objects: Vec<Object>) -> Document {
        objects.push(object(99, BED, 14.0, 6.0));
        house(objects)
    }

    fn at(r: &Room, report: &Report, n: usize) -> Block {
        let mut b = r.item(report.placed[n]).unwrap().shape;
        b.center /= CELL;
        b.half /= CELL;
        b
    }

    fn near(a: Vec2, x: f32, y: f32) -> bool {
        a.distance(Vec2::new(x, y)) < 0.15
    }

    #[test]
    fn a_table_is_set_by_how_things_relate() {
        let mut doc = full_size(Vec::new());
        let before = doc.levels[0].clone();
        let batch = format!(
            r#"[{{"name": "rug", "asset": "{RUG}", "at": "middle"}},
                {{"name": "table", "asset": "{TABLE}", "on": "rug"}},
                {{"name": "chairs", "asset": "{CHAIR}", "around": "table", "count": 3}},
                {{"name": "candle", "asset": "{CANDLE}", "on": "table"}},
                {{"name": "glow", "light": "candle", "on": "candle"}}]"#
        );
        let (r, reports, mut edit) = run(&mut doc, &batch);
        assert!(reports.iter().all(|r| r.problem.is_none()), "{reports:?}");
        for i in [0, 1, 3] {
            assert!(near(at(&r, &reports[i], 0).center, 6.0, 6.0), "{i}");
        }
        // One to each of three sides, facing the table and a little under it.
        let chairs: Vec<Block> = (0..3).map(|i| at(&r, &reports[2], i)).collect();
        assert!(near(chairs[0].center, 6.0, 5.32), "{}", chairs[0].center);
        assert!(near(chairs[1].center, 6.0, 6.68), "{}", chairs[1].center);
        for c in &chairs {
            let towards = (Vec2::splat(6.0) - c.center).normalize();
            assert!(c.world(Vec2::Y).dot(towards) > 0.99);
        }
        // Drawn from the floor up, with the chairs beneath the table.
        let drawn: Vec<&str> = r.items.iter().map(|i| &*i.texture).collect();
        assert_eq!(drawn, [RUG, CHAIR, CHAIR, CHAIR, TABLE, CANDLE]);
        let light = &doc.levels[0].lights[0];
        assert!(near(light.position / CELL, 6.0, 6.0));
        edit.undo(&mut doc);
        assert_eq!(doc.levels[0].objects, before.objects);
        assert!(doc.levels[0].lights.is_empty());
    }

    #[test]
    fn backs_go_to_the_wall_and_doorways_stay_clear() {
        let mut doc = full_size(Vec::new());
        let batch = format!(
            r#"[{{"name": "bed", "asset": "{BED}", "corner": "NW"}},
                {{"name": "stand", "asset": "{CHAIR}", "beside": "bed"}},
                {{"name": "south", "asset": "{BED}", "against": "S"}},
                {{"name": "east", "asset": "{BED}", "against": "E", "at": "middle"}}]"#
        );
        let (r, reports, _) = run(&mut doc, &batch);
        assert!(reports.iter().all(|r| r.problem.is_none()), "{reports:?}");
        let bed = at(&r, &reports[0], 0);
        assert!(near(bed.center, 2.75, 3.3), "{}", bed.center);
        assert!(near(bed.world(Vec2::Y), 0.0, 1.0));
        // Level with the head of the bed, on the side with space.
        let stand = at(&r, &reports[1], 0);
        assert!(near(stand.center, 3.65, 2.6), "{}", stand.center);
        // The middle of the south wall is a door.
        let south = at(&r, &reports[2], 0);
        assert!(near(south.world(Vec2::Y), 0.0, -1.0));
        assert!((south.center.x - 6.0).abs() > 0.95, "{}", south.center);
        let east = at(&r, &reports[3], 0);
        assert!(near(east.world(Vec2::Y), -1.0, 0.0));
        assert!((east.center.y - 6.0).abs() > 0.9, "{}", east.center);
    }

    #[test]
    fn chairs_fit_where_they_can_around_the_users_table() {
        // Its long north side is against the wall.
        let mut doc = full_size(vec![object(10, TABLE, 6.0, 2.7)]);
        let batch =
            format!(r##"[{{"name": "chairs", "asset": "{CHAIR}", "around": "#10", "count": 9}}]"##);
        let (r, reports, _) = run(&mut doc, &batch);
        let report = &reports[0];
        assert!(report.placed.len() >= 4, "{report}");
        assert!(report.to_string().contains("of 9 placed"), "{report}");
        for i in 0..report.placed.len() {
            let c = at(&r, report, i).center;
            assert!(c.y > 2.5, "{c}");
        }
    }

    #[test]
    fn a_round_tables_chairs_are_spread_evenly() {
        let mut doc = full_size(Vec::new());
        let batch = format!(
            r#"[{{"name": "t", "asset": "{ROUND}"}},
                {{"name": "chairs", "asset": "{CHAIR}", "around": "t", "count": 5}},
                {{"name": "candles", "asset": "{CANDLE}", "in_front_of": "chairs"}}]"#
        );
        let (r, reports, _) = run(&mut doc, &batch);
        assert_eq!(reports[1].placed.len(), 5);
        // Each has its own, on the table.
        assert_eq!(reports[2].placed.len(), 5, "{}", reports[2]);
        let mut turns = Vec::new();
        for i in 0..5 {
            let (chair, candle) = (at(&r, &reports[1], i), at(&r, &reports[2], i));
            let off = chair.center - at(&r, &reports[0], 0).center;
            assert!((off.length() - 0.93).abs() < 0.05, "{off}");
            turns.push(off.to_angle());
            assert!(candle.center.distance(Vec2::splat(6.0)) < 0.75);
            assert!(candle.center.distance(chair.center) < 0.65);
        }
        turns.sort_by(f32::total_cmp);
        assert!(
            turns
                .windows(2)
                .all(|w| (w[1] - w[0] - TAU / 5.0).abs() < 0.01)
        );
    }

    #[test]
    fn a_ring_is_spread_out_again_when_not_all_fit() {
        // A bed stands by the table, where one of four would go.
        let mut doc = full_size(vec![object(10, ROUND, 5.0, 6.0), object(11, BED, 6.4, 6.0)]);
        let batch = format!(
            r##"[{{"name": "chairs", "asset": "{CHAIR}", "around": "#10", "count": 4}},
                {{"name": "table", "asset": "{TABLE}", "at": "middle"}}]"##
        );
        let (r, reports, _) = run(&mut doc, &batch);
        let n = reports[0].placed.len();
        assert_eq!(n, 3, "{}", reports[0]);
        let turn = |i| (at(&r, &reports[0], i).center - Vec2::new(5.0, 6.0)).to_angle();
        for i in 1..n {
            let step = (turn(i) - turn(i - 1)).rem_euclid(TAU);
            assert!((step - TAU / n as f32).abs() < 0.01, "{step}");
        }
        // And the table says it isn't in the middle.
        let said = reports[1].to_string();
        assert!(
            said.contains("of where it was asked to go, since the"),
            "{said}"
        );
    }

    #[test]
    fn a_rug_goes_under_what_the_user_has_there() {
        let mut doc = full_size(vec![object(10, TABLE, 6.0, 6.0)]);
        let batch = format!(r#"[{{"name": "rug", "asset": "{RUG}"}}]"#);
        let (r, reports, _) = run(&mut doc, &batch);
        assert!(reports[0].problem.is_none(), "{}", reports[0]);
        assert!(near(at(&r, &reports[0], 0).center, 6.0, 6.0));
        assert_eq!(doc.levels[0].objects[0].texture, RUG);
        assert_eq!(r.item(10).unwrap().place, Place::On(reports[0].placed[0]));
    }

    #[test]
    fn what_cant_be_placed_says_why_and_the_rest_is() {
        let mut doc = full_size(Vec::new());
        let batch = format!(
            r#"[{{"name": "table", "asset": "{TABLE}", "at": "middle"}},
                {{"name": "a", "asset": "{RUG}", "on": "table"}},
                {{"name": "b", "asset": "{BED}", "on": "shelf"}},
                {{"name": "c", "asset": "gone.webp"}},
                {{"name": "d", "asset": "{BED}", "against": "door"}},
                {{"name": "e", "asset": "{BED}", "on": "table", "against": "N"}},
                {{"name": "f", "asset": "{BED}", "against": "N", "count": 12}},
                {{"name": "g", "asset": "{BED}", "beside": "a"}}]"#
        );
        let (_, reports, _) = run(&mut doc, &batch);
        let said: Vec<String> = reports.iter().map(Report::to_string).collect();
        assert!(
            said[1].starts_with("a: not placed; it's too big to go on the table"),
            "{}",
            said[1]
        );
        assert!(
            said[2].contains("nothing is called \"shelf\""),
            "{}",
            said[2]
        );
        assert!(said[3].contains("no such asset"), "{}", said[3]);
        assert!(said[4].contains("there are N, E, S, W"), "{}", said[4]);
        assert!(said[5].contains("only one of"), "{}", said[5]);
        // As many as fit, and where there's space for more.
        assert!(said[6].contains("of 12 placed"), "{}", said[6]);
        assert!(said[6].contains("It fits against: E, S, W"), "{}", said[6]);
        assert!(said[7].contains("\"a\" wasn't placed"), "{}", said[7]);
        assert!(!said.iter().any(|s| s.contains("res://")));
    }

    /// `batch` placed, then `changes` made, and what those said.
    fn rerun(doc: &mut Document, batch: &str, changes: &str) -> (Room, Names, Vec<String>, Edit) {
        let mut r = room_with(doc, &[], drawn);
        let mut named = Names::new();
        let batch: Vec<Placement> = serde_json::from_str(batch).unwrap();
        let (_, reports) = place(doc, 0, &mut r, &mut named, &batch, &asset, &drawn);
        assert!(reports.iter().all(|r| r.problem.is_none()), "{reports:?}");
        let changes: Vec<Change> = serde_json::from_str(changes).unwrap();
        let (edit, said) = change(doc, 0, &mut r, &mut named, &changes, &asset, &drawn);
        (r, named, said.iter().map(Report::to_string).collect(), edit)
    }

    fn dinner() -> String {
        format!(
            r#"[{{"name": "rug", "asset": "{RUG}"}},
                {{"name": "table", "asset": "{TABLE}", "on": "rug"}},
                {{"name": "chairs", "asset": "{CHAIR}", "around": "table", "count": 4}},
                {{"name": "candle", "asset": "{CANDLE}", "on": "table", "at": "W"}},
                {{"name": "glow", "light": "candle", "on": "candle"}}]"#
        )
    }

    #[test]
    fn loose_wording_still_finds_the_place() {
        let mut doc = full_size(Vec::new());
        let batch = format!(
            r#"[{{"name": "rug", "asset": "{RUG}", "at": "middle"}},
                {{"name": "bed", "asset": "{BED}", "on": "rug", "against": "N"}},
                {{"name": "chair", "asset": "{CHAIR}", "beside": "bed", "against": "N"}},
                {{"name": "table", "asset": "{TABLE}", "against": "SE"}}]"#
        );
        let (r, reports, _) = run(&mut doc, &batch);
        assert!(reports.iter().all(|r| r.problem.is_none()), "{reports:?}");
        assert!(at(&r, &reports[1], 0).center.y < 4.0);
        assert!(reports[1].note.is_some() && reports[2].note.is_some());
        let table = at(&r, &reports[3], 0).center;
        assert!(table.x > 8.0 && table.y > 8.0, "{table}");
    }

    #[test]
    fn a_batch_sent_again_adds_only_whats_missing() {
        let mut doc = full_size(Vec::new());
        let mut r = room_with(&doc, &[], drawn);
        let mut named = Names::new();
        let mut send = |batch: &str, r: &mut Room| {
            let batch: Vec<Placement> = serde_json::from_str(batch).unwrap();
            place(&mut doc, 0, r, &mut named, &batch, &asset, &drawn).1
        };
        let bad = r#"{"name": "chair", "asset": "gone.webp"}"#;
        let good = format!(r#"{{"name": "chair", "asset": "{CHAIR}"}}"#);
        let batch = |chair: &str| {
            format!(
                r#"[{{"name": "table", "asset": "{TABLE}"}}, {chair},
                    {{"name": "glow", "light": "candle", "on": "table"}}]"#
            )
        };
        send(&batch(bad), &mut r);
        let said = send(&batch(&good), &mut r);
        let why = said[0].problem.as_deref().unwrap();
        assert!(why.contains("in the room already (#"), "{why}");
        assert_eq!(said[1].placed.len(), 1);
        assert!(said[2].placed.is_empty());
        assert_eq!((r.items.len(), r.lights.len()), (2, 1));
    }

    #[test]
    fn candles_come_lit_and_can_be_lit_later() {
        let mut doc = full_size(vec![object(10, TABLE, 6.0, 6.0)]);
        let mut lamp = LightKind::Torch.at(Vec2::splat(6.0 * CELL));
        lamp.id = 11;
        doc.levels[0].lights.push(lamp.clone());
        let batch = format!(
            r##"[{{"name": "lit", "asset": "{CANDLE}", "corner": "NW", "light": "candle"}},
                {{"name": "dark", "asset": "{CANDLE}", "corner": "SE"}},
                {{"name": "theirs", "asset": "{CANDLE}", "on": "#10", "light": "candle"}}]"##
        );
        let changes = r#"[{"what": "dark", "light": "candle"}, {"what": "lit", "light": "torch"},
            {"what": "lit", "corner": "NE", "light": "hearth"}]"#;
        let (r, named, said, mut edit) = rerun(&mut doc, &batch, changes);
        assert!(said[0].starts_with("dark: changed (#"), "{}", said[0]);
        assert!(said[0].contains("; lit (#"), "{}", said[0]);
        // One light each, whatever was done to it, and the user's as it was.
        let lights = &doc.levels[0].lights;
        assert_eq!(lights.len(), 3);
        assert!(lights.contains(&lamp));
        let lit = shape(&r, named["lit"][0]).center;
        let on = lights.iter().find(|l| l.position.distance(lit) < 1.0);
        assert_eq!(on.unwrap().range, 6.0);
        edit.undo(&mut doc);
        assert_eq!(doc.levels[0].lights.len(), 2);
    }

    fn shape(r: &Room, id: ElementId) -> Block {
        r.item(id).unwrap().shape
    }

    #[test]
    fn a_moved_table_brings_its_chairs_and_candle() {
        let mut doc = full_size(Vec::new());
        let (r, named, said, mut edit) =
            rerun(&mut doc, &dinner(), r#"[{"what": "table", "at": "NE"}]"#);
        assert!(said[0].starts_with("table: moved (#"), "{}", said[0]);
        let table = r.item(named["table"][0]).unwrap();
        assert!(table.shape.center.x > 7.0 * CELL && table.shape.center.y < 5.0 * CELL);
        for &c in &named["chairs"] {
            let c = r.item(c).unwrap();
            assert_eq!(c.place, Place::At(table.id));
            let towards = (table.shape.center - c.shape.center).normalize();
            assert!(c.shape.world(Vec2::Y).dot(towards) > 0.8);
        }
        let candle = r.item(named["candle"][0]).unwrap();
        assert_eq!(candle.place, Place::On(table.id));
        let light = &doc.levels[0].lights[0];
        assert!(light.position.distance(candle.shape.center) < 1.0);
        // The rug stays, and everything's still drawn in the right order.
        let rug = shape(&r, named["rug"][0]).center / CELL;
        assert!(near(rug, 6.0, 6.0));
        let drawn: Vec<&str> = r.items.iter().map(|i| &*i.texture).collect();
        assert_eq!(drawn, [RUG, CHAIR, CHAIR, CHAIR, CHAIR, TABLE, CANDLE]);
        // What the room says is so is what's on the map.
        let again = room_with(&doc, &[], self::drawn);
        for i in &again.items {
            assert!(shape(&r, i.id).center.distance(i.shape.center) < 1.0);
        }
        edit.undo(&mut doc);
        assert!(near(doc.levels[0].lights[0].position / CELL, 5.4, 6.0));
    }

    #[test]
    fn swaps_keep_the_place_and_what_goes_by_it() {
        let mut doc = full_size(Vec::new());
        let bed = format!(r#"[{{"name": "bed", "asset": "{CHAIR}", "corner": "NW"}}]"#);
        let swap = format!(r#"[{{"what": "bed", "asset": "{BED}"}}]"#);
        let (r, named, said, _) = rerun(&mut doc, &bed, &swap);
        assert!(said[0].starts_with("bed: swapped"), "{}", said[0]);
        // Its back stays at the wall, though it's wider and longer.
        let bed = shape(&r, named["bed"][0]).center / CELL;
        assert!(near(bed, 2.75, 3.3), "{bed}");

        let mut doc = full_size(Vec::new());
        let swap = format!(r#"[{{"what": "table", "asset": "{ROUND}"}}]"#);
        let (r, named, said, _) = rerun(&mut doc, &dinner(), &swap);
        assert!(said[0].starts_with("table: swapped"), "{}", said[0]);
        let table = r.item(named["table"][0]).unwrap();
        assert_eq!(table.texture, ROUND);
        for &c in &named["chairs"] {
            let gap = table.shape.distance(shape(&r, c).center) / CELL;
            assert!((gap - 0.18).abs() < 0.02, "{gap}");
        }
        let candle = r.item(named["candle"][0]).unwrap();
        assert_eq!(candle.place, Place::On(table.id));
    }

    #[test]
    fn removing_takes_whats_on_it_but_not_the_chairs_or_whats_on_rugs() {
        let mut doc = full_size(Vec::new());
        let changes = r#"[{"what": "rug", "remove": true}, {"what": "table", "remove": true}]"#;
        let (r, named, said, mut edit) = rerun(&mut doc, &dinner(), changes);
        assert!(said[0].starts_with("rug: removed"));
        assert!(said[1].contains("with what was on it: #"), "{}", said[1]);
        let left: Vec<ElementId> = r.items.iter().map(|i| i.id).collect();
        assert_eq!(left, named["chairs"]);
        assert!(r.lights.is_empty() && doc.levels[0].lights.is_empty());
        edit.undo(&mut doc);
        assert_eq!(doc.levels[0].objects.len(), 8);
        assert_eq!(doc.levels[0].lights.len(), 1);
    }

    #[test]
    fn chairs_can_go_to_another_table() {
        let mut doc = full_size(vec![object(10, TABLE, 4.2, 3.2)]);
        let batch = format!(
            r#"[{{"name": "t", "asset": "{TABLE}", "at": "S"}},
                {{"name": "chairs", "asset": "{CHAIR}", "around": "t", "count": 2}}]"#
        );
        let changes = r##"[{"what": "chairs", "around": "#10"}, {"what": "t", "beside": "t"}]"##;
        let (r, named, said, _) = rerun(&mut doc, &batch, changes);
        assert!(said[0].starts_with("chairs: moved"), "{}", said[0]);
        for c in &named["chairs"] {
            assert_eq!(r.item(*c).unwrap().place, Place::At(10));
        }
        assert!(said[1].contains("would be moving with it"), "{}", said[1]);
    }

    #[test]
    fn the_users_things_change_only_if_asked_and_failures_change_nothing() {
        let mut doc = full_size(vec![
            object(10, TABLE, 6.0, 6.0),
            object(11, CANDLE, 6.0, 6.0),
        ]);
        let before = doc.levels[0].objects.clone();
        let changes = format!(
            r##"[{{"what": "#10", "remove": true}},
                {{"what": "#10", "at": "N"}},
                {{"what": "#10", "users": true}},
                {{"what": "#10", "users": true, "on": "#11"}},
                {{"what": "#11", "users": true, "asset": "{RUG}"}},
                {{"what": "#10", "users": true, "against": "door"}}]"##
        );
        let (r, _, said, _) = rerun(&mut doc, "[]", &changes);
        assert!(said[0].contains("(#10) is the user's"), "{}", said[0]);
        assert!(said[1].contains("is the user's"), "{}", said[1]);
        assert!(said[2].contains("say what to change"), "{}", said[2]);
        assert!(said[3].contains("moving with it"), "{}", said[3]);
        assert!(said[4].starts_with("#11: not swapped"), "{}", said[4]);
        assert!(said[5].starts_with("#10: not moved"), "{}", said[5]);
        assert_eq!(doc.levels[0].objects, before);
        assert_eq!(r.items.len(), 2);
        assert_eq!(r.items[1].place, Place::On(10));
    }
}
