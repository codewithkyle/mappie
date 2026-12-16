//! A map's levels as a list: making, copying, removing, naming and ordering
//! them, and how high each stands.
//!
//! [`Level::elevation`] is the only thing that decides how levels affect
//! each other. Their order is only how they're listed: floors of a building
//! and versions of one place (by day and by night, as Dungeondraft's maps
//! often have) look the same in a list, but versions share a height.

use std::collections::BTreeMap;

use crate::edit::Edit;
use crate::{Document, ElementId, Level};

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

/// Makes an empty level beside `doc`'s level `beside`, a wall's height over
/// or under it and next to it in the list. It's lit as that one is, so the
/// floors of a building share their daylight. The step's level is the new
/// one's index.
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
    let level = Level {
        id: fresh_id(doc),
        elevation,
        ambient_light: from.ambient_light,
        sun: from.sun,
        sky: from.sky,
        look: from.look,
        ..Level::named(name)
    };
    let label = match side {
        Side::Above => "Add level above",
        Side::Below => "Add level below",
    };
    put_in(doc, index, level, label)
}

/// Copies `doc`'s level `index` to just above it in the list, at the same
/// height: another version of it. What's on the copy gets ids of its own.
pub fn duplicate(doc: &mut Document, index: usize) -> Option<Edit> {
    let mut copy = doc.levels.get(index)?.clone();
    copy.id = fresh_id(doc);
    copy.name = unused_name(doc, &format!("{} copy", copy.name));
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
/// isn't a step of its own, like its sun, as it was then), or the name or
/// height it doesn't have now.
#[derive(Debug, Clone)]
pub enum LevelsChange {
    Added {
        index: usize,
        held: Option<Box<Level>>,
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
}

impl LevelsChange {
    /// Makes the change, or takes it back.
    pub(crate) fn apply(&mut self, doc: &mut Document, undo: bool) {
        let levels = &mut doc.levels;
        // As in `Level::put`, losing track of the levels is a bug to find in
        // testing but not worth the user's unsaved map.
        let n = levels.len();
        match self {
            Self::Added { index, held } | Self::Removed { index, held } if held.is_some() => {
                debug_assert!(*index <= n);
                if let Some(level) = held.take() {
                    levels.insert((*index).min(n), *level);
                }
            }
            Self::Added { index, held } | Self::Removed { index, held } => {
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
        }
    }

    /// The index of the level it has just put into the map, if it has.
    pub(crate) fn brought(&self) -> Option<usize> {
        match self {
            Self::Added { index, held: None } | Self::Removed { index, held: None } => Some(*index),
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
        d.levels[0].sun.angle = 77.0;
        h.undo(&mut d);
        assert_eq!(d.levels.len(), 1);
        h.redo(&mut d);
        assert_eq!(d.levels[0].sun.angle, 77.0);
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
