//! Changing what draws over what.
//!
//! A level draws layer by layer; on a layer patterns go down first, then
//! paths, then objects, and among elements of one kind the later one in
//! the level is on top. Floors all draw under the layers, walls and
//! portals between them, each in the same later-is-on-top order. So
//! arranging moves elements within their collections, and never past
//! another kind or layer: that's what an element's layer is for.

use glam::Vec2;

use crate::Level;
use crate::edit::{EditBuilder, Element, ElementRef, Kind};

/// Which way to move the selection in the drawing order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Arrange {
    /// Over everything else of its kind on its layer.
    ToFront,
    /// Over the next thing that covers part of it.
    Forward,
    /// Under the next thing it covers part of.
    Backward,
    /// Under everything else of its kind on its layer.
    ToBack,
}

impl Arrange {
    pub const ALL: [Arrange; 4] = [
        Arrange::ToFront,
        Arrange::Forward,
        Arrange::Backward,
        Arrange::ToBack,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Arrange::ToFront => "Bring to Front",
            Arrange::Forward => "Bring Forward",
            Arrange::Backward => "Send Backward",
            Arrange::ToBack => "Send to Back",
        }
    }
}

/// Whether the order of `kind`'s elements shows. Lights have no order:
/// their light adds up the same whichever comes first.
pub fn has_order(kind: Kind) -> bool {
    !matches!(kind, Kind::Light | Kind::Roof)
}

/// The opposite corners of the box around an element.
pub type Bounds = (Vec2, Vec2);

/// One element of a collection, as arranging sees it.
#[derive(Debug, Clone, Copy)]
struct Slot {
    layer: i32,
    selected: bool,
}

/// `kind`'s collection, in order. Kinds without layers are all on one.
fn slots(level: &Level, kind: Kind, selected: &dyn Fn(ElementRef) -> bool) -> Vec<Slot> {
    let slot = |id, layer| Slot {
        layer,
        selected: selected(ElementRef { kind, id }),
    };
    match kind {
        Kind::Tiles => level.tiles.iter().map(|e| slot(e.id, 0)).collect(),
        Kind::Pattern => level.patterns.iter().map(|e| slot(e.id, e.layer)).collect(),
        Kind::Path => level.paths.iter().map(|e| slot(e.id, e.layer)).collect(),
        Kind::Object => level.objects.iter().map(|e| slot(e.id, e.layer)).collect(),
        Kind::Wall => level.walls.iter().map(|e| slot(e.id, 0)).collect(),
        Kind::Portal => level.portals.iter().map(|e| slot(e.id, 0)).collect(),
        Kind::Light => level.lights.iter().map(|e| slot(e.id, 0)).collect(),
        Kind::Roof => level.roofs.iter().map(|e| slot(e.id, 0)).collect(),
    }
}

/// The moves that arrange `slots`' selected ones: which slot goes to which
/// place, each as the collection stands once the moves before it are made.
/// The selected keep their own order. `overlap` says whether two slots
/// cover some of the same ground.
fn plan(
    slots: &[Slot],
    how: Arrange,
    overlap: &mut dyn FnMut(usize, usize) -> bool,
) -> Vec<(usize, usize)> {
    let n = slots.len();
    let up = matches!(how, Arrange::ToFront | Arrange::Forward);
    // From the top down when moving up and the bottom up when moving down,
    // so each lands on the right side of the ones moved before it.
    let mut chosen: Vec<usize> = (0..n).filter(|&i| slots[i].selected).collect();
    if matches!(how, Arrange::Forward | Arrange::ToBack) {
        chosen.reverse();
    }
    let mut moves = Vec::new();
    match how {
        Arrange::ToFront | Arrange::ToBack => {
            // A layer is left alone if its selected are already past all
            // its others, so nothing is recorded for a change nobody sees.
            let in_the_way = |s: usize| {
                let mut beyond = if up { s + 1..n } else { 0..s };
                beyond.any(|u| !slots[u].selected && slots[u].layer == slots[s].layer)
            };
            let layers: Vec<i32> = chosen
                .iter()
                .filter(|&&s| in_the_way(s))
                .map(|&s| slots[s].layer)
                .collect();
            let end = if up { n - 1 } else { 0 };
            for s in chosen {
                if layers.contains(&slots[s].layer) {
                    moves.push((s, end));
                }
            }
        }
        Arrange::Forward | Arrange::Backward => {
            let mut order: Vec<usize> = (0..n).collect();
            for s in chosen {
                let Some(at) = order.iter().position(|&x| x == s) else {
                    continue;
                };
                let mut passes = |u: usize| {
                    !slots[u].selected && slots[u].layer == slots[s].layer && overlap(s, u)
                };
                // It takes the place of the nearest one it overlaps, which
                // shifts along to its other side.
                let to = if up {
                    (at + 1..n).find(|&i| passes(order[i]))
                } else {
                    (0..at).rev().find(|&i| passes(order[i]))
                };
                if let Some(to) = to {
                    order.remove(at);
                    order.insert(to, s);
                    moves.push((s, to));
                }
            }
        }
    }
    moves
}

fn overlapping(a: Option<Bounds>, b: Option<Bounds>) -> bool {
    let (Some((a_min, a_max)), Some((b_min, b_max))) = (a, b) else {
        return false;
    };
    // Sharing only an edge isn't covering anything.
    a_min.cmplt(b_max).all() && b_min.cmplt(a_max).all()
}

/// Moves the elements `selected` picks out in the drawing order, among the
/// others of their kind on their layer. `bounds` gives the box around an
/// element, for finding the next one over or under it. Nothing is recorded
/// if they're already where `how` would put them.
pub fn arrange(
    b: &mut EditBuilder,
    selected: &dyn Fn(ElementRef) -> bool,
    how: Arrange,
    bounds: &dyn Fn(&Element) -> Option<Bounds>,
) {
    for kind in Kind::ALL.into_iter().filter(|&k| has_order(k)) {
        let level = b.level();
        let slots = slots(level, kind, selected);
        if !slots.iter().any(|s| s.selected) {
            continue;
        }
        // Boxes are worked out as they're asked for: most are never needed.
        let mut boxes: Vec<Option<Option<Bounds>>> = vec![None; slots.len()];
        let mut bounds_of = |i: usize| {
            *boxes[i].get_or_insert_with(|| level.element_at(kind, i).and_then(|e| bounds(&e)))
        };
        let moves = plan(&slots, how, &mut |a, b| {
            overlapping(bounds_of(a), bounds_of(b))
        });
        let ids: Vec<ElementRef> = level.refs(kind);
        for (slot, to) in moves {
            b.move_to(ids[slot], to);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edit::History;
    use crate::{Blocks, Document, ElementId, Object, Pattern, Transform};

    /// A 10-unit square object with its corner at `x`, 0.
    fn object(id: ElementId, x: f32, layer: i32) -> Object {
        Object {
            in_water: false,
            wiggle: 0.0,
            glow: Default::default(),
            id,
            transform: Transform {
                position: Vec2::new(x, 0.0),
                ..Default::default()
            },
            mirror: false,
            texture: "res://rug.png".into(),
            layer,
            shadow: false,
            blocks: Blocks::None,
            custom_color: None,
            height: Default::default(),
        }
    }

    fn doc(objects: Vec<Object>) -> Document {
        let mut doc = Document::new(4, 4);
        doc.next_id = 100;
        doc.levels[0].objects = objects;
        doc
    }

    fn square(e: &Element) -> Option<Bounds> {
        let p = e.position();
        Some((p, p + 10.0))
    }

    fn ids(doc: &Document) -> Vec<ElementId> {
        doc.levels[0].objects.iter().map(|o| o.id).collect()
    }

    fn run(doc: &mut Document, picked: &[ElementId], how: Arrange) -> crate::edit::Edit {
        let mut b = EditBuilder::new(doc, 0, how.label());
        let selected = |r: ElementRef| r.kind == Kind::Object && picked.contains(&r.id);
        arrange(&mut b, &selected, how, &square);
        b.finish()
    }

    #[test]
    fn to_front_and_back_keep_the_selections_own_order() {
        let mut d = doc((1..=5).map(|id| object(id, 0.0, 100)).collect());
        assert!(!run(&mut d, &[2, 4], Arrange::ToFront).is_empty());
        assert_eq!(ids(&d), [1, 3, 5, 2, 4]);
        assert!(!run(&mut d, &[5, 4], Arrange::ToBack).is_empty());
        assert_eq!(ids(&d), [5, 4, 1, 3, 2]);
    }

    #[test]
    fn nothing_is_recorded_when_its_already_there() {
        // 3 is the top of layer 100, though one on layer 200 comes after.
        let mut d = doc(vec![
            object(1, 0.0, 100),
            object(3, 0.0, 100),
            object(4, 0.0, 200),
        ]);
        assert!(run(&mut d, &[3], Arrange::ToFront).is_empty());
        assert!(run(&mut d, &[3], Arrange::Forward).is_empty());
        assert!(run(&mut d, &[1], Arrange::ToBack).is_empty());
        assert!(run(&mut d, &[1], Arrange::Backward).is_empty());
        assert!(run(&mut d, &[4], Arrange::ToBack).is_empty());
        assert_eq!(ids(&d), [1, 3, 4]);
    }

    #[test]
    fn forward_and_backward_step_past_what_overlaps() {
        // 2 is far away and 3 on another layer: neither is in 1's way.
        let mut d = doc(vec![
            object(1, 0.0, 100),
            object(2, 500.0, 100),
            object(3, 0.0, 200),
            object(4, 5.0, 100),
            object(5, 5.0, 100),
        ]);
        run(&mut d, &[1], Arrange::Forward);
        assert_eq!(ids(&d), [2, 3, 4, 1, 5]);
        run(&mut d, &[1], Arrange::Forward);
        assert_eq!(ids(&d), [2, 3, 4, 5, 1]);
        assert!(run(&mut d, &[1], Arrange::Forward).is_empty());
        run(&mut d, &[1], Arrange::Backward);
        assert_eq!(ids(&d), [2, 3, 4, 1, 5]);
        run(&mut d, &[1], Arrange::Backward);
        assert_eq!(ids(&d), [2, 3, 1, 4, 5]);
        assert!(run(&mut d, &[1], Arrange::Backward).is_empty());
    }

    #[test]
    fn a_group_steps_together() {
        let mut d = doc((1..=4).map(|id| object(id, 0.0, 100)).collect());
        run(&mut d, &[1, 2], Arrange::Forward);
        assert_eq!(ids(&d), [3, 1, 2, 4]);
        run(&mut d, &[1, 2], Arrange::Forward);
        assert_eq!(ids(&d), [3, 4, 1, 2]);
        run(&mut d, &[1, 2], Arrange::Backward);
        assert_eq!(ids(&d), [3, 1, 2, 4]);
        // Each steps past its own neighbour.
        let mut d = doc(vec![
            object(1, 0.0, 100),
            object(2, 5.0, 100),
            object(3, 500.0, 100),
            object(4, 505.0, 100),
        ]);
        run(&mut d, &[1, 3], Arrange::Forward);
        assert_eq!(ids(&d), [2, 1, 4, 3]);
    }

    #[test]
    fn edges_that_only_touch_dont_overlap() {
        let mut d = doc(vec![object(1, 0.0, 100), object(2, 10.0, 100)]);
        assert!(run(&mut d, &[1], Arrange::Forward).is_empty());
    }

    #[test]
    fn each_kind_is_arranged_among_its_own() {
        let pattern = |id| Pattern {
            id,
            transform: Transform::default(),
            shape_rotation: 0.0,
            points: vec![Vec2::ZERO, Vec2::X * 10.0, Vec2::ONE * 10.0],
            layer: 100,
            color: crate::Color::WHITE,
            outline: false,
            texture: "res://rug.png".into(),
            glow: None,
        };
        let mut d = doc(vec![object(1, 0.0, 100), object(2, 0.0, 100)]);
        d.levels[0].patterns = vec![pattern(11), pattern(12)];
        let mut b = EditBuilder::new(&mut d, 0, "Send to Back");
        let selected = |r: ElementRef| [2, 12].contains(&r.id);
        arrange(&mut b, &selected, Arrange::ToBack, &square);
        b.finish();
        assert_eq!(ids(&d), [2, 1]);
        let patterns: Vec<_> = d.levels[0].patterns.iter().map(|p| p.id).collect();
        assert_eq!(patterns, [12, 11]);
    }

    #[test]
    fn undo_puts_them_back() {
        let mut d = doc((1..=5).map(|id| object(id, 0.0, 100)).collect());
        let mut h = History::default();
        let edit = run(&mut d, &[1, 3], Arrange::ToFront);
        assert_eq!(edit.touched(true).len(), 2);
        h.push(edit);
        assert_eq!(ids(&d), [2, 4, 5, 1, 3]);
        h.undo(&mut d);
        assert_eq!(ids(&d), [1, 2, 3, 4, 5]);
        h.redo(&mut d);
        assert_eq!(ids(&d), [2, 4, 5, 1, 3]);
    }
}
