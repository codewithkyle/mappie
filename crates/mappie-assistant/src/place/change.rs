//! Moving, swapping and removing what's in a room. What's on a thing, the
//! seats at it and the lights on it come along, so that "move the table to
//! the window" is one step.

use super::*;

/// A change to things in the room. It removes them, or puts another asset in
/// their place, moves them (by the same words as a [`Placement`]), or both.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Change {
    /// A placement's name, or "#12".
    pub what: String,
    pub remove: bool,
    /// Another asset for it.
    pub asset: Option<String>,
    /// Another kind of light for a light, or one to put on a thing.
    pub light: Option<LightKind>,
    pub on: Option<String>,
    pub around: Option<String>,
    pub beside: Option<String>,
    pub in_front_of: Option<String>,
    pub against: Option<String>,
    pub corner: Option<String>,
    pub at: Option<String>,
    /// The user asked for this thing of theirs to be changed.
    pub users: bool,
}

/// Makes the changes of `batch` that can be made, as [`place`] does.
pub fn change(
    doc: &mut Document,
    level: usize,
    room: &mut Room,
    named: &mut Names,
    batch: &[Change],
    asset: &dyn Fn(&str) -> Result<AssetPath, String>,
    drawn: &dyn Fn(&str) -> Option<Drawn>,
) -> (Edit, Vec<Report>) {
    let mut placer = Placer::new(doc, level, room, named, asset, drawn);
    let reports = batch.iter().map(|c| placer.change(c)).collect();
    (placer.edit.finish(), reports)
}

/// A thing on its way elsewhere, with what goes along.
pub(super) struct Moving {
    item: Item,
    frame: Frame,
    /// What's on it and the seats at it, in drawing order.
    with: Vec<Item>,
    lights: Vec<Lamp>,
    /// It only makes way for another asset, so it keeps its place in the
    /// drawing order.
    stays: bool,
}

/// Where a thing is and which way it faces, to carry others along with it.
#[derive(Clone, Copy)]
pub(super) struct Frame {
    center: Vec2,
    front: Vec2,
    /// Half its size from side to side, and from front to back.
    half: Vec2,
}

impl Frame {
    fn new(thing: &Thing, shape: &Block) -> Self {
        Self {
            center: shape.center,
            front: shape.world(thing.front),
            half: Vec2::new(thing.across(), thing.deep()),
        }
    }

    fn of(item: &Item) -> Self {
        let front = names::front(&item.texture, item.shape.half);
        let half = item.shape.half;
        Self {
            center: item.shape.center,
            front: item.shape.world(front),
            half: Vec2::new(half.dot(front.perp().abs()), half.dot(front.abs())),
        }
    }

    /// Where `p` ends up when what was here is at `to` instead. If that's
    /// another size, what's on it keeps its part of it, and what's beside it
    /// keeps its distance.
    fn carry(&self, p: Vec2, to: &Self) -> Vec2 {
        let off = p - self.center;
        let off = Vec2::new(off.dot(self.front.perp()), off.dot(self.front));
        let along = |o: f32, from: f32, to: f32| {
            if o.abs() > from {
                o + o.signum() * (to - from)
            } else {
                o * to / from.max(1.0)
            }
        };
        let x = along(off.x, self.half.x, to.half.x);
        let y = along(off.y, self.half.y, to.half.y);
        to.center + to.front.perp() * x + to.front * y
    }

    fn turn(&self, to: &Self) -> f32 {
        to.front.to_angle() - self.front.to_angle()
    }

    fn carry_block(&self, b: &Block, to: &Self) -> Block {
        Block {
            center: self.carry(b.center, to),
            rotation: b.rotation + self.turn(to),
            ..*b
        }
    }
}

impl Placer<'_> {
    fn change(&mut self, c: &Change) -> Report {
        let to = Placement {
            on: c.on.clone(),
            around: c.around.clone(),
            beside: c.beside.clone(),
            in_front_of: c.in_front_of.clone(),
            against: c.against.clone(),
            corner: c.corner.clone(),
            at: c.at.clone(),
            ..Default::default()
        };
        let moves = to != Placement::default();
        let mut report = Report {
            name: c.what.clone(),
            done: match c {
                _ if c.remove => "removed",
                _ if c.asset.is_some() && moves => "moved and swapped",
                _ if c.asset.is_some() => "swapped",
                _ if !moves && c.light.is_some() => "changed",
                _ => "moved",
            },
            asked: 1,
            ..Default::default()
        };
        if let Err(problem) = self.try_change(c, &to, moves, &mut report) {
            report.problem = Some(problem);
        }
        // What couldn't go anywhere goes back.
        while let Some(m) = self.moving.pop_front() {
            self.put_back(m);
        }
        self.refresh();
        report
    }

    fn try_change(
        &mut self,
        c: &Change,
        to: &Placement,
        moves: bool,
        report: &mut Report,
    ) -> Result<(), String> {
        if c.remove && (moves || c.asset.is_some() || c.light.is_some()) {
            return Err("it can't be removed and changed at once".into());
        }
        if let Some(lamps) = self.lamps(&c.what) {
            return self.change_lights(c, to, moves, &lamps, report);
        }
        let ids = self.find(&c.what)?;
        report.asked = ids.len();
        let mine = |i: &Item| i.added || c.users;
        let theirs = ids.iter().filter_map(|&i| self.room.item(i));
        if let Some(i) = theirs.into_iter().find(|i| !mine(i)) {
            return Err(format!(
                "the {} (#{}) is the user's. If they asked for this, say so with users",
                i.name, i.id
            ));
        }
        if c.remove {
            return self.remove(&ids, c.users, report);
        }
        if !moves && c.asset.is_none() {
            let Some(kind) = c.light else {
                return Err("say what to change: remove, asset, light, or where to move it".into());
            };
            report.placed = ids;
            self.light_up(kind, c.users, report);
            return Ok(());
        }
        self.goes_to_itself(to, &ids)?;
        let at = to.at.as_deref().map(part).transpose()?;
        let same = |a: &ElementId, b: &ElementId| {
            let texture = |i: &ElementId| self.room.item(*i).map(|i| i.texture.clone());
            texture(a) == texture(b)
        };
        // Alike ones go together, to be spread out around a table.
        let groups: Vec<Vec<ElementId>> = ids.chunk_by(same).map(<[_]>::to_vec).collect();
        for ids in groups {
            let thing = self.thing_for(ids[0], c.asset.as_deref())?;
            if !moves {
                for id in ids {
                    self.swap(&thing, id, report)?;
                }
                continue;
            }
            let moving: Vec<Moving> = ids
                .iter()
                .filter_map(|&id| self.take_out(id, false))
                .collect();
            let mut part = Report {
                asked: moving.len(),
                ..Default::default()
            };
            self.moving.extend(moving);
            self.room.arrange();
            // Going by several things, they're shared out between them.
            let by = [&to.on, &to.around, &to.beside, &to.in_front_of];
            if let Some(name) = by.into_iter().flatten().next() {
                part.asked = part.asked.div_ceil(self.find(name)?.len());
            }
            let result = self.arrange(&thing, to, at, &mut part);
            report.placed.extend(part.placed);
            report.note = report.note.take().or(part.note);
            result?;
        }
        if let Some(kind) = c.light {
            self.light_up(kind, c.users, report);
        }
        Ok(())
    }

    /// Whether `to` goes by what's moving, or what comes along with it.
    fn goes_to_itself(&self, to: &Placement, ids: &[ElementId]) -> Result<(), String> {
        let by = [&to.on, &to.around, &to.beside, &to.in_front_of];
        for name in by.into_iter().flatten() {
            let targets = self.find(name)?;
            let along = |id: &ElementId| self.company(*id, true);
            let moving: Vec<ElementId> = ids.iter().flat_map(along).chain(ids.to_vec()).collect();
            if targets.iter().any(|t| moving.contains(t)) {
                return Err(format!("\"{name}\" would be moving with it"));
            }
        }
        Ok(())
    }

    /// `id`'s asset, or the one it's to be swapped for, at its scale.
    fn thing_for(&self, id: ElementId, asset: Option<&str>) -> Result<Thing, String> {
        let Some(Element::Object(o)) = self.edit.level().element(object(id)) else {
            return Err("it's gone".into());
        };
        let scale = o.transform.scale.x.abs();
        match asset {
            Some(asset) => self.thing(asset, scale),
            None => self.known(&o.texture, scale),
        }
    }

    /// What goes along with `id`: what's on it, and the seats at it if
    /// `seats`. Rugs go alone.
    fn company(&self, id: ElementId, seats: bool) -> Vec<ElementId> {
        let flat = |i: &Item| names::is_flat(&i.texture);
        if self.room.item(id).is_none_or(flat) {
            return Vec::new();
        }
        let mut out = vec![id];
        let mut next = 0;
        while let Some(&by) = out.get(next) {
            next += 1;
            for i in &self.room.items {
                let comes = i.place == Place::On(by) || seats && i.place == Place::At(by);
                if comes && !out.contains(&i.id) {
                    out.push(i.id);
                }
            }
        }
        out.split_off(1)
    }

    /// Takes a thing out of the room, with its company, to go elsewhere.
    fn take_out(&mut self, id: ElementId, stays: bool) -> Option<Moving> {
        let along = self.company(id, true);
        let item = self.room.item(id)?.clone();
        let comes = |i: &&Item| along.contains(&i.id);
        let with: Vec<Item> = self.room.items.iter().filter(comes).cloned().collect();
        let lights = self.lights_on(std::iter::once(&item).chain(&with));
        self.room
            .items
            .retain(|i| i.id != id && !along.contains(&i.id));
        let gone = |l: &Lamp| lights.iter().any(|g| g.id == l.id);
        self.room.lights.retain(|l| !gone(l));
        Some(Moving {
            frame: Frame::of(&item),
            item,
            with,
            lights,
            stays,
        })
    }

    fn put_back(&mut self, m: Moving) {
        self.room.items.push(m.item);
        self.room.items.extend(m.with);
        self.room.lights.extend(m.lights);
    }

    /// The lights over any of `items`, rugs aside.
    pub(super) fn lights_on<'i>(&self, items: impl Iterator<Item = &'i Item> + Clone) -> Vec<Lamp> {
        let on = |l: &&Lamp| {
            let mut items = items.clone().filter(|i| !names::is_flat(&i.texture));
            items.any(|i| i.shape.distance(l.position) <= 0.0)
        };
        self.room.lights.iter().filter(on).copied().collect()
    }

    /// What's in the way of the seats that move along, if `thing` goes to
    /// `shape`.
    pub(super) fn seats_trouble(
        &self,
        thing: &Thing,
        shape: &Block,
        ground: &Ground,
    ) -> Option<String> {
        let m = self.moving.front()?;
        let to = Frame::new(thing, shape);
        let mut seats = m.with.iter().filter(|i| i.place == Place::At(m.item.id));
        let why = seats.find_map(|i| {
            let shape = m.frame.carry_block(&i.shape, &to);
            self.in_way(false, &shape, ground)
        })?;
        Some(format!("{why} of the seats that go with it"))
    }

    /// Puts a moving thing where it goes, and what's with it.
    pub(super) fn settle(
        &mut self,
        m: Moving,
        thing: &Thing,
        shape: Block,
        layer: i32,
        below: Option<ElementRef>,
    ) -> ElementId {
        let to = Frame::new(thing, &shape);
        let id = m.item.id;
        // In drawing order, so that it can be kept.
        let mut all: Vec<&Item> = m.with.iter().chain([&m.item]).collect();
        let level = self.edit.level();
        all.sort_by_cached_key(|i| (i.layer, level.index_of(object(i.id))));
        for i in all {
            let Some(Element::Object(mut o)) = self.edit.level().element(object(i.id)) else {
                continue;
            };
            let drawn = if i.id == id {
                if o.texture != thing.asset {
                    o.texture.clone_from(&thing.asset);
                    o.custom_color = None;
                    o.mirror = false;
                }
                o.transform = thing.transform(&shape, o.mirror);
                thing.drawn
            } else {
                let moved = m.frame.carry_block(&i.shape, &to);
                // Its art is as far from its position as it was, turned.
                let off = Vec2::from_angle(m.frame.turn(&to))
                    .rotate(o.transform.position - i.shape.center);
                o.transform.position = moved.center + off;
                o.transform.rotation = moved.rotation;
                let whole = Drawn::whole(Vec2::splat(self.cell()));
                (self.drawn)(&o.texture).unwrap_or(whole)
            };
            if !m.stays {
                o.layer = layer;
            }
            let moved = object(i.id);
            self.edit.modify(Element::Object(o));
            if !m.stays {
                match below {
                    Some(b) => self.draw_below(moved, b),
                    None => self.edit.move_to(moved, usize::MAX),
                }
            }
            self.enter(i.id, drawn, i.added);
        }
        for l in &m.lights {
            let position = m.frame.carry(l.position, &to);
            self.move_light(l.id, position, None);
            self.room.lights.push(Lamp { position, ..*l });
        }
        self.refresh();
        id
    }

    /// Puts another asset where `id` is, facing the same way. It can shift a
    /// little, as a wider bed needs to in a corner.
    fn swap(&mut self, thing: &Thing, id: ElementId, report: &mut Report) -> Result<(), String> {
        let cell = self.cell();
        let Some(m) = self.take_out(id, true) else {
            return Err("it's gone".into());
        };
        let (place, frame) = (m.item.place.clone(), m.frame);
        self.moving.push_back(m);
        self.room.arrange();
        // Against a wall, it's the back that stays where it is.
        let back = match place {
            Place::Against(_) => thing.deep() - frame.half.y,
            _ => 0.0,
        };
        let rotation = thing.facing(frame.front);
        let mut spots: Vec<Spot> = (0..=16)
            .flat_map(|i| {
                let aside = i as f32 * WALL_STEP;
                [aside, -aside].into_iter().flat_map(move |aside| {
                    [0.0, 0.1, 0.2, 0.3].map(|out| Spot {
                        center: frame.center
                            + frame.front.perp() * (aside * cell)
                            + frame.front * (back + out * cell),
                        rotation,
                        cost: aside.abs() + out * 2.0,
                    })
                })
            })
            .collect();
        let target = match place {
            Place::On(t) | Place::At(t) => self.room.item(t),
            _ => None,
        };
        let ground = match target {
            Some(t) if names::is_flat(&t.texture) => Ground::Floor(vec![t.id]),
            Some(t) if matches!(place, Place::On(_)) => {
                let on = self.on_top(thing, t, frame.center, rotation)?;
                spots = on.spots;
                on.ground
            }
            Some(t) => Ground::Floor(self.stack(t)),
            None => Ground::Floor(Vec::new()),
        };
        let spot = self.best(thing, spots, &ground)?;
        let shape = thing.at(spot.center, spot.rotation);
        report.placed.push(self.put(thing, shape, &ground, None));
        Ok(())
    }

    fn remove(
        &mut self,
        ids: &[ElementId],
        users: bool,
        report: &mut Report,
    ) -> Result<(), String> {
        for &id in ids {
            let mut along = self.company(id, false);
            along.retain(|i| !ids.contains(i));
            let all = || std::iter::once(id).chain(along.iter().copied());
            let items = self.room.items.iter();
            let items: Vec<&Item> = items.filter(|i| all().any(|a| a == i.id)).collect();
            let lights = self.lights_on(items.iter().copied());
            if !users {
                let theirs = items.iter().find(|i| !i.added).map(|i| i.id);
                let theirs = theirs.or(lights.iter().find(|l| !l.added).map(|l| l.id));
                if let Some(i) = theirs {
                    return Err(format!(
                        "#{i} on it is the user's. Move that first, or if they asked \
                         for this, say so with users"
                    ));
                }
            }
            let gone: Vec<ElementId> = all().collect();
            for &i in &gone {
                self.edit.remove(object(i));
            }
            for l in &lights {
                self.edit.remove(light(l.id));
            }
            self.room.items.retain(|i| !gone.contains(&i.id));
            let lit = |l: &Lamp| lights.iter().any(|g| g.id == l.id);
            self.room.lights.retain(|l| !lit(l));
            report.placed.push(id);
            if !along.is_empty() {
                let along: Vec<String> = along.iter().map(|i| format!("#{i}")).collect();
                report.note = Some(format!("with what was on it: {}", along.join(", ")));
            }
        }
        Ok(())
    }

    // Lights.

    /// The lights `name` means, if it means lights.
    fn lamps(&self, name: &str) -> Option<Vec<Lamp>> {
        let numbered = || Some(vec![name.strip_prefix('#')?.parse().ok()?]);
        let ids = self.named.get(name).cloned().or_else(numbered)?;
        let lamps = self.room.lights.iter().filter(|l| ids.contains(&l.id));
        let lamps: Vec<Lamp> = lamps.copied().collect();
        (!lamps.is_empty()).then_some(lamps)
    }

    fn change_lights(
        &mut self,
        c: &Change,
        to: &Placement,
        moves: bool,
        lamps: &[Lamp],
        report: &mut Report,
    ) -> Result<(), String> {
        report.asked = lamps.len();
        if let Some(l) = lamps.iter().find(|l| !l.added && !c.users) {
            return Err(format!(
                "the light #{} is the user's. If they asked for this, say so with users",
                l.id
            ));
        }
        if c.asset.is_some() {
            return Err("a light can only be swapped for another kind of light".into());
        }
        if !c.remove && !moves && c.light.is_none() {
            return Err("say what to change: remove, light, or where to move it".into());
        }
        let positions = if moves {
            let at = to.at.as_deref().map(part).transpose()?;
            self.light_positions(to, at)?
        } else {
            Vec::new()
        };
        for (i, l) in lamps.iter().enumerate() {
            if c.remove {
                self.edit.remove(light(l.id));
                self.room.lights.retain(|r| r.id != l.id);
            } else {
                let position = if moves {
                    positions[i % positions.len()]
                } else {
                    l.position
                };
                self.move_light(l.id, position, c.light);
                let mut lights = self.room.lights.iter_mut();
                if let Some(l) = lights.find(|r| r.id == l.id) {
                    l.position = position;
                }
            }
            report.placed.push(l.id);
        }
        Ok(())
    }

    pub(super) fn move_light(&mut self, id: ElementId, position: Vec2, kind: Option<LightKind>) {
        if let Some(Element::Light(mut l)) = self.edit.level().element(light(id)) {
            if let Some(kind) = kind {
                l = kind.at(position);
                l.id = id;
            }
            l.position = position;
            self.edit.modify(Element::Light(l));
        }
    }
}

fn light(id: ElementId) -> ElementRef {
    ElementRef {
        kind: Kind::Light,
        id,
    }
}
