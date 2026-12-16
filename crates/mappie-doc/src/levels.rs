//! A map's levels as a list: making, copying, removing, naming and ordering
//! them, and how high each stands.
//!
//! [`Level::elevation`] is the only thing that decides how levels affect
//! each other. Their order is only how they're listed: floors of a building
//! and versions of one place (by day and by night, as Dungeondraft's maps
//! often have) look the same in a list, but versions share a height.

use std::collections::BTreeMap;

use crate::edit::Edit;
use crate::{Color, Document, ElementId, Level, Look, Sky, Sun};

/// Heights closer together than this, in cells, are the same height.
const SAME_HEIGHT: f32 = 0.01;
/// The highest and lowest a level can be, in cells.
pub const MAX_ELEVATION: f32 = 100.0;

/// Whether `elevation` is the ground's, which isn't worth saving.
pub(crate) fn on_ground(elevation: &f32) -> bool {
    *elevation == 0.0
}

/// `elevation` as it can be: a number, in range, and in whole hundredths of
/// a cell, so going up and down a floor comes back to where it started.
pub(crate) fn within_reach(elevation: f32) -> f32 {
    if !elevation.is_finite() {
        return 0.0;
    }
    let e = elevation.clamp(-MAX_ELEVATION, MAX_ELEVATION);
    // Adding 0 turns -0 into 0.
    (e * 100.0).round() / 100.0 + 0.0
}

/// Where a new level goes beside another.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Above,
    Below,
}

/// The levels higher than `doc`'s level `level`, lowest first, and in the
/// list's order where they share a height.
pub fn above(doc: &Document, level: usize) -> Vec<usize> {
    let Some(here) = doc.levels.get(level).map(|l| l.elevation) else {
        return Vec::new();
    };
    let at = |i: usize| doc.levels[i].elevation;
    let mut out: Vec<usize> = (0..doc.levels.len())
        .filter(|&i| at(i) > here + SAME_HEIGHT)
        .collect();
    out.sort_by(|&a, &b| at(a).total_cmp(&at(b)));
    out
}

/// The level right beneath `doc`'s level `level`: the highest of the lower
/// ones, and the first in the list of those that share its height.
pub fn below(doc: &Document, level: usize) -> Option<usize> {
    let here = doc.levels.get(level)?.elevation;
    let lower = |l: &Level| l.elevation < here - SAME_HEIGHT;
    let mut best: Option<usize> = None;
    for (i, l) in doc.levels.iter().enumerate().filter(|(_, l)| lower(l)) {
        if best.is_none_or(|b| l.elevation > doc.levels[b].elevation + SAME_HEIGHT) {
            best = Some(i);
        }
    }
    best
}

/// The levels seen under `doc`'s level `level` where it's empty, from the
/// lowest up: each right beneath the last, down to one whose ground hides
/// the rest. Ones with nothing on them are left out.
pub fn seen_below(doc: &Document, level: usize) -> Vec<usize> {
    let hides = |i: usize| {
        let terrain = doc.levels.get(i).and_then(|l| l.terrain.as_ref());
        terrain.is_some_and(|t| t.enabled)
    };
    let mut seen = Vec::new();
    let mut at = level;
    while !hides(at)
        && let Some(i) = below(doc, at)
    {
        seen.push(i);
        at = i;
    }
    seen.retain(|&i| !is_blank(&doc.levels[i]));
    seen.reverse();
    seen
}

/// The level to show when a map is opened: the first on the ground, or the
/// first there is.
pub fn first_shown(doc: &Document) -> usize {
    let on_ground = |l: &Level| l.elevation.abs() < SAME_HEIGHT;
    doc.levels.iter().position(on_ground).unwrap_or(0)
}

/// Whether there's nothing on `level` that would be missed.
pub fn is_blank(level: &Level) -> bool {
    use crate::edit::Kind;
    Kind::ALL.into_iter().all(|k| level.len_of(k) == 0)
        && !level.terrain.as_ref().is_some_and(|t| t.enabled)
        && level.cave.as_ref().is_none_or(|c| c.area.is_blank())
        && level.water.as_ref().is_none_or(|w| w.area.is_blank())
        && level.smoke.as_ref().is_none_or(|s| s.is_empty())
}

/// What a level shares with the others, unless it has
/// [its own](Level::own_settings): all that's set for a whole level at once.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Settings {
    ambient_light: Color,
    sun: Sun,
    sky: Sky,
    look: Look,
}

impl Settings {
    pub fn of(level: &Level) -> Self {
        Self {
            ambient_light: level.ambient_light,
            sun: level.sun,
            sky: level.sky,
            look: level.look,
        }
    }

    fn give(self, level: &mut Level) {
        let Self {
            ambient_light,
            sun,
            sky,
            look,
        } = self;
        level.ambient_light = ambient_light;
        level.sun = sun;
        level.sky = sky;
        level.look = look;
    }

    /// What the levels of `levels` that share their settings have.
    fn shared(levels: &[Level]) -> Option<Self> {
        levels.iter().find(|l| !l.own_settings).map(Self::of)
    }
}

/// Gives the settings of `doc`'s level `from`, which have just been changed,
/// to every level it shares them with.
pub fn share(doc: &mut Document, from: usize) {
    let Some(level) = doc.levels.get(from).filter(|l| !l.own_settings) else {
        return;
    };
    let settings = Settings::of(level);
    for l in doc.levels.iter_mut().filter(|l| !l.own_settings) {
        settings.give(l);
    }
}

/// The other levels that have the same settings as `doc`'s level `level`
/// because they share them.
pub fn sharing_with(doc: &Document, level: usize) -> Vec<usize> {
    if doc.levels.get(level).is_none_or(|l| l.own_settings) {
        return Vec::new();
    }
    let shares = |&i: &usize| i != level && !doc.levels[i].own_settings;
    (0..doc.levels.len()).filter(shares).collect()
}

/// Has `doc`'s level `index` share its settings with the others that do,
/// taking theirs if there are any, or gives it its own, which start as they
/// are.
pub fn set_synced(doc: &mut Document, index: usize, synced: bool) -> Option<Edit> {
    if doc.levels.get(index)?.own_settings != synced {
        return None;
    }
    let mut change = LevelsChange::Synced { index, held: None };
    change.apply(doc, false);
    let label = match synced {
        true => "Sync level settings",
        false => "Unsync level settings",
    };
    Some(Edit::levels(label, index, change))
}

/// Makes it so that levels that share their settings have the same ones,
/// without changing how any of them looks. Maps made elsewhere, or before
/// levels shared anything, have levels that differ: those most of them have
/// (or the level a map opens on, if it's a tie) are the shared ones, and
/// the rest are levels' own.
pub(crate) fn settle(doc: &mut Document) {
    let synced: Vec<usize> = (0..doc.levels.len())
        .filter(|&i| !doc.levels[i].own_settings)
        .collect();
    let of = |i: usize| Settings::of(&doc.levels[i]);
    let alike = |i: usize| synced.iter().filter(|&&j| of(j) == of(i)).count();
    let first = first_shown(doc);
    let Some(&most) = synced.iter().max_by_key(|&&i| (alike(i), i == first)) else {
        return;
    };
    let settings = of(most);
    for i in synced {
        doc.levels[i].own_settings = Settings::of(&doc.levels[i]) != settings;
    }
}

/// Makes an empty level beside `doc`'s level `beside`, a wall's height over
/// or under it and next to it in the list. It's lit as that one is, and
/// shares its settings if that one does, so the floors of a building have
/// the same daylight. The step's level is the new one's index.
pub fn add(doc: &mut Document, beside: usize, side: Side) -> Edit {
    let beside = beside.min(doc.levels.len().saturating_sub(1));
    let from = &doc.levels[beside];
    let wall = doc.lighting.wall_height;
    let (elevation, index) = match side {
        Side::Above => (from.elevation + wall, beside),
        Side::Below => (from.elevation - wall, beside + 1),
    };
    let elevation = within_reach(elevation);
    let name = unused_name(
        doc,
        if elevation > SAME_HEIGHT {
            "Upper floor"
        } else if elevation < -SAME_HEIGHT {
            "Cellar"
        } else {
            "Ground"
        },
    );
    let mut level = Level {
        id: fresh_id(doc),
        elevation,
        // An only level's settings are its own to nobody (`put_in`).
        own_settings: from.own_settings && doc.levels.len() > 1,
        ..Level::named(name)
    };
    Settings::of(from).give(&mut level);
    let label = match side {
        Side::Above => "Add level above",
        Side::Below => "Add level below",
    };
    put_in(doc, index, level, label)
}

/// Copies `doc`'s level `index` to just above it in the list, at the same
/// height: another version of it. What's on the copy gets ids of its own,
/// and its settings are its own too: lighting one version differently, as
/// by night, mustn't change the other.
pub fn duplicate(doc: &mut Document, index: usize) -> Option<Edit> {
    let mut copy = doc.levels.get(index)?.clone();
    copy.id = fresh_id(doc);
    copy.name = unused_name(doc, &format!("{} copy", copy.name));
    copy.own_settings = true;
    let mut next = doc.next_id;
    renumber(&mut copy, &mut next);
    doc.next_id = next;
    Some(put_in(doc, index, copy, "Duplicate level"))
}

/// Removes `doc`'s level `index`. The last one stays.
pub fn remove(doc: &mut Document, index: usize) -> Option<Edit> {
    if doc.levels.len() < 2 || index >= doc.levels.len() {
        return None;
    }
    let mut change = LevelsChange::Removed { index, held: None };
    change.apply(doc, false);
    let shown = index.min(doc.levels.len() - 1);
    Some(Edit::levels("Delete level", shown, change))
}

/// Names `doc`'s level `index`. A name that's blank or the same changes
/// nothing.
pub fn rename(doc: &mut Document, index: usize, name: &str) -> Option<Edit> {
    let name = name.trim();
    if name.is_empty() || doc.levels.get(index)?.name == name {
        return None;
    }
    let name = name.to_owned();
    let mut change = LevelsChange::Renamed { index, name };
    change.apply(doc, false);
    Some(Edit::levels("Rename level", index, change))
}

/// Moves `doc`'s level `from` to `to` in the list, which changes nothing
/// but the order.
pub fn move_to(doc: &mut Document, from: usize, to: usize) -> Option<Edit> {
    let n = doc.levels.len();
    if from == to || from >= n || to >= n {
        return None;
    }
    let mut change = LevelsChange::Moved { from, to };
    change.apply(doc, false);
    Some(Edit::levels("Move level", to, change))
}

/// Puts `doc`'s level `index` at `elevation` cells above the ground.
pub fn set_elevation(doc: &mut Document, index: usize, elevation: f32) -> Option<Edit> {
    let elevation = within_reach(elevation);
    if doc.levels.get(index)?.elevation == elevation {
        return None;
    }
    let mut change = LevelsChange::Raised { index, elevation };
    change.apply(doc, false);
    Some(Edit::levels("Change level height", index, change))
}

fn put_in(doc: &mut Document, index: usize, level: Level, label: &str) -> Edit {
    let mut change = LevelsChange::Added {
        index,
        held: Some(Box::new(level)),
        joined: matches!(doc.levels.as_slice(), [only] if only.own_settings),
    };
    change.apply(doc, false);
    Edit::levels(label, index, change)
}

fn fresh_id(doc: &Document) -> i32 {
    // Past every one in use, or the lowest free one if that's as far as
    // they go.
    let used = |id| doc.levels.iter().any(|l| l.id == id);
    let highest = doc.levels.iter().map(|l| l.id).max().unwrap_or(-1);
    highest
        .max(-1)
        .checked_add(1)
        .or_else(|| (0..).find(|&id| !used(id)))
        .unwrap_or(0)
}

/// `name`, with a number after it if a level has it already.
fn unused_name(doc: &Document, name: &str) -> String {
    let used = |n: &str| doc.levels.iter().any(|l| l.name == n);
    if !used(name) {
        return name.to_owned();
    }
    (2..)
        .map(|i| format!("{name} {i}"))
        .find(|n| !used(n))
        .unwrap_or_default()
}

/// Gives everything on `level` a new id from `next` up, and makes what
/// refers to a wall on it refer to that wall's new one.
fn renumber(level: &mut Level, next: &mut ElementId) {
    let mut take = |id: &mut ElementId| {
        let old = std::mem::replace(id, *next);
        *next += 1;
        (old, *id)
    };
    let Level {
        tiles,
        patterns,
        walls,
        portals,
        paths,
        objects,
        lights,
        roofs,
        ..
    } = level;
    let walls: BTreeMap<ElementId, ElementId> = walls.iter_mut().map(|w| take(&mut w.id)).collect();
    for t in tiles {
        take(&mut t.id);
        t.wall = t.wall.and_then(|w| walls.get(&w).copied());
    }
    for p in portals {
        take(&mut p.id);
        if let Some(at) = &mut p.wall
            && let Some(&w) = walls.get(&at.wall)
        {
            at.wall = w;
        }
    }
    patterns.iter_mut().for_each(|e| _ = take(&mut e.id));
    paths.iter_mut().for_each(|e| _ = take(&mut e.id));
    objects.iter_mut().for_each(|e| _ = take(&mut e.id));
    lights.iter_mut().for_each(|e| _ = take(&mut e.id));
    roofs.iter_mut().for_each(|e| _ = take(&mut e.id));
}

/// What a step did to the list of levels. Each keeps what isn't in the map
/// at the time: a level that's been taken out (with anything about it that
/// isn't a step of its own, like its sun, as it was then), or the name,
/// height or settings it doesn't have now.
#[derive(Debug, Clone)]
pub enum LevelsChange {
    Added {
        index: usize,
        held: Option<Box<Level>>,
        /// The only level there was had settings of its own, left from when
        /// there were others; it shares them with this one.
        joined: bool,
    },
    Removed {
        index: usize,
        held: Option<Box<Level>>,
    },
    Moved {
        from: usize,
        to: usize,
    },
    Renamed {
        index: usize,
        name: String,
    },
    Raised {
        index: usize,
        elevation: f32,
    },
    /// Whether it shares its settings went from one to the other. Holds its
    /// own ones while it's sharing, if it has had any.
    Synced {
        index: usize,
        held: Option<Box<Settings>>,
    },
}

impl LevelsChange {
    /// Makes the change, or takes it back.
    pub(crate) fn apply(&mut self, doc: &mut Document, undo: bool) {
        let levels = &mut doc.levels;
        // As in `Level::put`, losing track of the levels is a bug to find in
        // testing but not worth the user's unsaved map.
        let n = levels.len();
        if let Self::Added { joined: true, .. } = self
            && !undo
            && let [only] = levels.as_mut_slice()
        {
            only.own_settings = false;
        }
        match self {
            Self::Added { index, held, .. } | Self::Removed { index, held } if held.is_some() => {
                debug_assert!(*index <= n);
                if let Some(mut level) = held.take() {
                    // The shared settings may have changed while it was out.
                    if !level.own_settings
                        && let Some(settings) = Settings::shared(levels)
                    {
                        settings.give(&mut level);
                    }
                    levels.insert((*index).min(n), *level);
                }
            }
            Self::Added { index, held, .. } | Self::Removed { index, held } => {
                debug_assert!(*index < n && n > 1);
                if *index < n && n > 1 {
                    *held = Some(Box::new(levels.remove(*index)));
                }
            }
            Self::Moved { from, to } => {
                let (from, to) = if undo { (*to, *from) } else { (*from, *to) };
                debug_assert!(from < n && to < n);
                if from < n && to < n {
                    let level = levels.remove(from);
                    levels.insert(to, level);
                }
            }
            Self::Renamed { index, name } => {
                debug_assert!(*index < n);
                if let Some(l) = levels.get_mut(*index) {
                    std::mem::swap(&mut l.name, name);
                }
            }
            Self::Raised { index, elevation } => {
                debug_assert!(*index < n);
                if let Some(l) = levels.get_mut(*index) {
                    std::mem::swap(&mut l.elevation, elevation);
                }
            }
            Self::Synced { index, held } => {
                debug_assert!(*index < n);
                let shared = Settings::shared(levels);
                if let Some(l) = levels.get_mut(*index) {
                    let settings = if l.own_settings {
                        *held = Some(Box::new(Settings::of(l)));
                        shared
                    } else {
                        held.take().map(|s| *s)
                    };
                    l.own_settings ^= true;
                    if let Some(settings) = settings {
                        settings.give(l);
                    }
                }
            }
        }
        if let Self::Added { joined: true, .. } = self
            && undo
            && let [only] = levels.as_mut_slice()
        {
            only.own_settings = true;
        }
    }

    /// The index of the level it has just put into the map, if it has.
    pub(crate) fn brought(&self) -> Option<usize> {
        match self {
            Self::Added {
                index, held: None, ..
            }
            | Self::Removed { index, held: None } => Some(*index),
            _ => None,
        }
    }

    /// Whether `later`, which followed this, says no more than where the
    /// same thing ended up, as each frame of dragging a height does. This
    /// one already has what to go back to.
    pub(crate) fn folds(&self, later: &Self) -> bool {
        matches!(
            (self, later),
            (Self::Raised { index: a, .. }, Self::Raised { index: b, .. }) if a == b
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edit::{EditBuilder, Element, History, Kind};
    use crate::{Color, Light, Portal, Roof, Sun, Tiles, Transform, Wall, WallAttachment};
    use glam::Vec2;

    fn doc() -> Document {
        let mut doc = Document::new(8, 8);
        let l = &mut doc.levels[0];
        l.sun = Sun {
            enabled: true,
            angle: 20.0,
            ..Sun::default()
        };
        l.ambient_light = Color::rgba(1, 2, 3, 255);
        doc
    }

    fn names(doc: &Document) -> Vec<&str> {
        doc.levels.iter().map(|l| l.name.as_str()).collect()
    }

    fn heights(doc: &Document) -> Vec<f32> {
        doc.levels.iter().map(|l| l.elevation).collect()
    }

    fn json(doc: &Document) -> String {
        serde_json::to_string(&doc.levels).unwrap()
    }

    #[test]
    fn new_levels_stand_a_wall_above_or_below_and_share_the_daylight() {
        let mut d = doc();
        let up = add(&mut d, 0, Side::Above);
        assert_eq!(up.level, 0);
        let down = add(&mut d, 1, Side::Below);
        assert_eq!(down.level, 2);
        assert_eq!(names(&d), ["Upper floor", "Ground", "Cellar"]);
        assert_eq!(heights(&d), [2.5, 0.0, -2.5]);
        assert_eq!(d.levels[0].layers, d.levels[1].layers);
        for l in &d.levels {
            assert_eq!(l.sun, d.levels[1].sun);
            assert_eq!(l.ambient_light, Color::rgba(1, 2, 3, 255));
        }
        assert!(is_blank(&d.levels[0]) && d.levels[0].terrain.is_none());
        // Ids are never shared, and names say which is which.
        add(&mut d, 0, Side::Above);
        assert_eq!(d.levels[0].name, "Upper floor 2");
        assert_eq!(heights(&d), [5.0, 2.5, 0.0, -2.5]);
        let ids: std::collections::BTreeSet<i32> = d.levels.iter().map(|l| l.id).collect();
        assert_eq!(ids.len(), 4);
        // Walls of an odd height still come back to the ground.
        d.lighting.wall_height = 3.3;
        add(&mut d, 2, Side::Above);
        add(&mut d, 2, Side::Below);
        assert_eq!(d.levels[3].elevation, 0.0);
        assert_eq!(d.levels[3].name, "Ground 2");
    }

    #[test]
    fn only_levels_at_other_heights_are_above_or_below() {
        let mut d = doc();
        let mut put = |name: &str, elevation| {
            d.levels.push(Level {
                elevation,
                ..Level::named(name)
            });
        };
        put("attic", 5.0);
        put("night", 0.0);
        put("upstairs", 2.5);
        put("upstairs, burnt", 2.5);
        put("cellar", -2.5);
        assert_eq!(above(&d, 0), [3, 4, 1]);
        assert_eq!(above(&d, 2), [3, 4, 1]);
        assert_eq!(above(&d, 5), [0, 2, 3, 4, 1]);
        assert!(above(&d, 1).is_empty());
        assert_eq!(below(&d, 1), Some(3), "the first of those as high");
        assert_eq!(below(&d, 3), Some(0));
        assert_eq!(below(&d, 4), Some(0));
        assert_eq!(below(&d, 2), Some(5));
        assert_eq!(below(&d, 5), None);
        // What's seen from the attic down, past empty ones, to the ground
        // that hides the rest.
        assert!(seen_below(&d, 1).is_empty(), "nothing's on any of them");
        for i in [0, 3, 5] {
            let mut water = crate::Water::new(&d.grid);
            water.area.data.fill(255);
            d.levels[i].water = Some(water);
        }
        assert_eq!(seen_below(&d, 1), [5, 0, 3]);
        assert_eq!(seen_below(&d, 4), [5, 0]);
        assert!(seen_below(&d, 5).is_empty());
        let mut terrain = crate::Terrain::new(&d.grid, Vec::new());
        terrain.enabled = true;
        d.levels[0].terrain = Some(terrain);
        assert_eq!(seen_below(&d, 1), [0, 3]);
        assert!(seen_below(&d, 0).is_empty());
        // A map opens on the ground, wherever that is in the list.
        d.levels.swap(0, 1);
        assert_eq!(first_shown(&d), 1);
    }

    #[test]
    fn everything_done_to_levels_can_be_undone() {
        let mut d = doc();
        let mut h = History::default();
        let mut states = vec![json(&d)];
        let mut step = |d: &mut Document, edit: Edit| {
            assert!(edit.changes_levels() && !edit.is_empty());
            h.push(edit);
            states.push(json(d));
        };
        let e = add(&mut d, 0, Side::Above);
        step(&mut d, e);
        // A step on a level, between ones about levels.
        let mut b = EditBuilder::new(&mut d, 0, "Place light");
        b.add(Element::Light(light()));
        let placed = b.finish();
        assert!(!placed.changes_levels());
        h.push(placed);
        states.push(json(&d));
        let mut step = |d: &mut Document, edit: Edit| {
            h.push(edit);
            states.push(json(d));
        };
        let e = duplicate(&mut d, 0).unwrap();
        step(&mut d, e);
        let e = rename(&mut d, 1, " Attic ").unwrap();
        step(&mut d, e);
        let e = move_to(&mut d, 2, 0).unwrap();
        step(&mut d, e);
        let e = set_elevation(&mut d, 1, 7.126).unwrap();
        step(&mut d, e);
        assert_eq!(d.levels[1].elevation, 7.13);
        let e = remove(&mut d, 2).unwrap();
        assert_eq!(e.level, 1);
        step(&mut d, e);
        assert_eq!(names(&d), ["Ground", "Upper floor copy"]);

        for _ in 0..2 {
            for want in states.iter().rev().skip(1) {
                h.undo(&mut d).unwrap();
                assert_eq!(&json(&d), want);
            }
            assert!(h.undo(&mut d).is_none());
            for want in states.iter().skip(1) {
                h.redo(&mut d).unwrap();
                assert_eq!(&json(&d), want);
            }
        }
        // Putting a deleted level back says where it is.
        assert_eq!(h.undo(&mut d).unwrap().brought_level(), Some(2));
        assert_eq!(h.redo(&mut d).unwrap().brought_level(), None);
    }

    #[test]
    fn an_added_level_comes_back_with_the_light_it_was_given() {
        let mut d = doc();
        let mut h = History::default();
        let e = add(&mut d, 0, Side::Above);
        h.push(e);
        // Light settings aren't undo steps.
        d.levels[0].own_settings = true;
        d.levels[0].sun.angle = 77.0;
        h.undo(&mut d);
        assert_eq!(d.levels.len(), 1);
        h.redo(&mut d);
        assert_eq!(angles(&d), [77.0, 20.0]);
    }

    fn angles(doc: &Document) -> Vec<f32> {
        doc.levels.iter().map(|l| l.sun.angle).collect()
    }

    fn set_angle(doc: &mut Document, level: usize, angle: f32) {
        doc.levels[level].sun.angle = angle;
        share(doc, level);
    }

    #[test]
    fn levels_share_their_settings_until_one_has_its_own() {
        let mut d = doc();
        let mut h = History::default();
        h.push(add(&mut d, 0, Side::Above));
        h.push(add(&mut d, 1, Side::Below));
        assert_eq!(sharing_with(&d, 1), [0, 2]);
        // All of them, from whichever is changed.
        let l = &mut d.levels[2];
        l.sun.angle = 50.0;
        l.ambient_light = Color::rgba(9, 9, 9, 255);
        l.sky.intensity = 0.7;
        l.look.bloom = 0.4;
        let want = Settings::of(l);
        share(&mut d, 2);
        assert!(d.levels.iter().all(|l| Settings::of(l) == want));

        // One with its own starts with what it had, and changes alone.
        h.push(set_synced(&mut d, 0, false).unwrap());
        assert!(set_synced(&mut d, 0, false).is_none(), "it has already");
        assert_eq!(angles(&d), [50.0; 3]);
        set_angle(&mut d, 0, 10.0);
        set_angle(&mut d, 1, 60.0);
        assert_eq!(angles(&d), [10.0, 60.0, 60.0]);
        assert!(sharing_with(&d, 0).is_empty());
        assert_eq!(sharing_with(&d, 1), [2]);

        // Sharing again takes the others', and undoing that brings its own
        // back.
        h.push(set_synced(&mut d, 0, true).unwrap());
        assert_eq!(angles(&d), [60.0; 3]);
        set_angle(&mut d, 0, 65.0);
        h.undo(&mut d);
        assert_eq!(angles(&d), [10.0, 65.0, 65.0]);
        // As does doing again what gave it its own.
        h.undo(&mut d);
        assert_eq!(angles(&d), [65.0; 3]);
        set_angle(&mut d, 1, 70.0);
        h.redo(&mut d);
        assert_eq!(angles(&d), [10.0, 70.0, 70.0]);

        // One that comes back has what the rest have by then.
        h.push(remove(&mut d, 2).unwrap());
        set_angle(&mut d, 1, 80.0);
        h.undo(&mut d);
        assert_eq!(angles(&d), [10.0, 80.0, 80.0]);
    }

    #[test]
    fn a_copy_is_lit_on_its_own_but_new_floors_are_lit_alike() {
        let mut d = doc();
        let mut h = History::default();
        h.push(duplicate(&mut d, 0).unwrap());
        set_angle(&mut d, 0, 10.0);
        assert_eq!(angles(&d), [10.0, 20.0]);
        // A floor over the copy is the copy's.
        h.push(add(&mut d, 0, Side::Above));
        assert_eq!(angles(&d), [10.0, 10.0, 20.0]);
        assert!(d.levels[0].own_settings);
        h.undo(&mut d);
        // With the copy the only one left, there's nothing for its settings
        // to be apart from, so it shares them with the next.
        h.push(remove(&mut d, 1).unwrap());
        assert!(d.levels[0].own_settings);
        h.push(add(&mut d, 0, Side::Above));
        assert_eq!(sharing_with(&d, 0), [1]);
        // And all the way back, and there again.
        h.undo(&mut d);
        h.undo(&mut d);
        assert_eq!(angles(&d), [10.0, 20.0]);
        let own = |d: &Document| d.levels.iter().map(|l| l.own_settings).collect::<Vec<_>>();
        assert_eq!(own(&d), [true, false]);
        h.redo(&mut d);
        h.redo(&mut d);
        assert_eq!(own(&d), [false, false]);
        assert_eq!(angles(&d), [10.0, 10.0]);
    }

    #[test]
    fn maps_from_before_levels_shared_anything_look_as_they_did() {
        let mut d = doc();
        for _ in 0..3 {
            add(&mut d, 0, Side::Above);
        }
        let saved = String::from_utf8(d.to_json().unwrap()).unwrap();
        assert!(!saved.contains("own_settings"));
        let own = |d: &Document, angles: [f32; 4]| {
            let mut d = d.clone();
            for (l, a) in d.levels.iter_mut().zip(angles) {
                l.sun.angle = a;
            }
            let d = Document::from_json(&d.to_json().unwrap()).unwrap();
            assert_eq!(self::angles(&d), angles);
            d.levels.iter().map(|l| l.own_settings).collect::<Vec<_>>()
        };
        assert_eq!(own(&d, [5.0; 4]), [false; 4]);
        // Most of them, or else the ground, which is last.
        assert_eq!(own(&d, [5.0, 6.0, 5.0, 7.0]), [false, true, false, true]);
        assert_eq!(own(&d, [5.0, 6.0, 7.0, 8.0]), [true, true, true, false]);
        assert_eq!(own(&d, [5.0, 5.0, 8.0, 8.0]), [true, true, false, false]);
        // One that has its own keeps them, even when they're the same.
        d.levels[1].own_settings = true;
        assert_eq!(own(&d, [5.0; 4]), [false, true, false, false]);
    }

    #[test]
    fn dragging_a_height_is_one_step() {
        let mut d = doc();
        let mut h = History::default();
        for (e, merge) in [(1.0, false), (2.0, true), (3.0, true)] {
            let edit = set_elevation(&mut d, 0, e).unwrap();
            h.push_merging(edit, merge);
        }
        // Another sort of step about the same level stays apart.
        let edit = rename(&mut d, 0, "Hill").unwrap();
        h.push_merging(edit, true);
        h.undo(&mut d);
        assert_eq!((names(&d)[0], heights(&d)[0]), ("Ground", 3.0));
        h.undo(&mut d);
        assert_eq!(heights(&d), [0.0]);
        h.redo(&mut d);
        assert_eq!(heights(&d), [3.0]);
        assert!(set_elevation(&mut d, 0, 3.001).is_none(), "no change");
    }

    #[test]
    fn what_cant_be_done_isnt() {
        let mut d = doc();
        assert!(remove(&mut d, 0).is_none(), "the last level stays");
        assert!(rename(&mut d, 0, "  ").is_none());
        assert!(rename(&mut d, 0, "Ground").is_none());
        assert!(move_to(&mut d, 0, 1).is_none());
        assert!(duplicate(&mut d, 4).is_none());
        set_elevation(&mut d, 0, 1e9);
        assert_eq!(d.levels[0].elevation, MAX_ELEVATION);
        set_elevation(&mut d, 0, f32::NAN);
        assert_eq!(d.levels[0].elevation, 0.0);
    }

    fn light() -> Light {
        Light {
            id: 0,
            position: Vec2::ONE,
            rotation: 0.0,
            range: 2.0,
            intensity: 1.0,
            color: Color::WHITE,
            texture: "light".into(),
            shadows: true,
            height: None,
        }
    }

    #[test]
    fn a_copy_has_ids_of_its_own_and_its_rooms_stay_together() {
        let mut d = doc();
        let corners = vec![Vec2::ZERO, Vec2::X * 512.0, Vec2::ONE * 512.0];
        let l = &mut d.levels[0];
        l.walls.push(Wall {
            id: 1,
            points: corners.clone(),
            closed: true,
            texture: "wall".into(),
            color: Color::WHITE,
            kind: 0,
            joint: 0,
            normalize_uv: false,
            shadow: false,
            blocks: crate::Blocks::LightAndVision,
            blocked_side: Default::default(),
        });
        l.tiles.push(Tiles {
            id: 2,
            outline: corners.clone(),
            holes: Vec::new(),
            tileset: "stone".into(),
            color: Color::WHITE,
            origin: Vec2::ZERO,
            rotation: 0.0,
            wall: Some(1),
        });
        l.portals.push(Portal {
            id: 3,
            transform: Transform::default(),
            texture: "door".into(),
            radius: 128.0,
            closed: true,
            direction: None,
            kind: None,
            wall: Some(WallAttachment {
                wall: 1,
                segment: 0,
                t: 0.5,
            }),
        });
        l.roofs.push(Roof {
            id: 4,
            outline: corners,
            holes: Vec::new(),
            kind: Default::default(),
            height: Default::default(),
        });
        l.lights.push(Light { id: 5, ..light() });
        d.next_id = 6;
        duplicate(&mut d, 0).unwrap();
        assert_eq!(heights(&d), [0.0, 0.0]);
        let copy = &d.levels[0];
        let mut ids: Vec<ElementId> = Kind::ALL
            .into_iter()
            .flat_map(|k| copy.refs(k))
            .map(|r| r.id)
            .collect();
        ids.sort();
        assert_eq!(ids, [6, 7, 8, 9, 10]);
        assert_eq!(d.next_id, 11);
        let wall = copy.walls[0].id;
        assert_eq!(copy.tiles[0].wall, Some(wall));
        assert_eq!(copy.portals[0].wall.unwrap().wall, wall);
        assert_eq!(d.levels[1].tiles[0].wall, Some(1), "the original's kept");
    }

    #[test]
    fn heights_and_roofs_are_saved_only_when_set_and_put_right_if_damaged() {
        let mut d = doc();
        let saved = String::from_utf8(d.to_json().unwrap()).unwrap();
        assert!(!saved.contains("elevation") && !saved.contains("roofs"));
        d.levels[0].elevation = -2.5;
        d.levels[0].roofs.push(Roof {
            id: 9,
            outline: vec![Vec2::ZERO, Vec2::X, Vec2::Y],
            holes: Vec::new(),
            kind: crate::RoofKind::Opening,
            height: Default::default(),
        });
        let again = Document::from_json(&d.to_json().unwrap()).unwrap();
        assert_eq!(again.levels[0].elevation, -2.5);
        assert_eq!(again.levels[0].roofs, d.levels[0].roofs);
        assert!(again.next_id > 9);

        // Two levels with one id, and a height that's no number.
        d.levels.push(d.levels[0].clone());
        d.levels[1].elevation = f32::INFINITY;
        d.repair().unwrap();
        assert_ne!(d.levels[0].id, d.levels[1].id);
        assert_eq!(d.levels[1].elevation, 0.0);
    }
}
