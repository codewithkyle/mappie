//! Undoable edits: elements added, removed or replaced on one level.
//!
//! An [`Edit`] records only the elements it touched, so history stays small
//! on big maps. Changes apply in order, each against the state the previous
//! one left, and undo replays their inverses in reverse.

use glam::Vec2;

use crate::cave::CaveChange;
use crate::resize::Resize;
use crate::terrain::TerrainChange;
use crate::water::WaterChange;
use crate::{Document, ElementId, Level, Light, Object, PathElement, Pattern, Portal, Tiles, Wall};

/// The element types that can be selected and edited as a unit. Ordered
/// bottom to top within a layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    Tiles,
    Pattern,
    Path,
    Object,
    Wall,
    Portal,
    Light,
}

impl Kind {
    pub const ALL: [Kind; 7] = [
        Kind::Tiles,
        Kind::Pattern,
        Kind::Path,
        Kind::Object,
        Kind::Wall,
        Kind::Portal,
        Kind::Light,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Kind::Tiles => "floor",
            Kind::Pattern => "pattern",
            Kind::Path => "path",
            Kind::Object => "object",
            Kind::Wall => "wall",
            Kind::Portal => "portal",
            Kind::Light => "light",
        }
    }
}

/// Identifies an element on a level. Ids are unique within a document.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ElementRef {
    pub kind: Kind,
    pub id: ElementId,
}

/// An owned copy of one element.
#[derive(Debug, Clone, PartialEq)]
pub enum Element {
    Tiles(Tiles),
    Pattern(Pattern),
    Path(PathElement),
    Object(Object),
    Wall(Wall),
    Portal(Portal),
    Light(Light),
}

/// A move, rotation and uniform scale about `pivot`:
/// `p' = pivot + rotate(p - pivot) * scale + offset`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Similarity {
    pub pivot: Vec2,
    pub offset: Vec2,
    /// Radians, clockwise (y points down).
    pub rotation: f32,
    pub scale: f32,
}

impl Default for Similarity {
    fn default() -> Self {
        Self {
            pivot: Vec2::ZERO,
            offset: Vec2::ZERO,
            rotation: 0.0,
            scale: 1.0,
        }
    }
}

impl Similarity {
    pub fn translate(offset: Vec2) -> Self {
        Self {
            offset,
            ..Self::default()
        }
    }

    pub fn apply(&self, p: Vec2) -> Vec2 {
        self.pivot
            + Vec2::from_angle(self.rotation).rotate(p - self.pivot) * self.scale
            + self.offset
    }
}

impl Element {
    pub fn kind(&self) -> Kind {
        match self {
            Element::Tiles(_) => Kind::Tiles,
            Element::Pattern(_) => Kind::Pattern,
            Element::Path(_) => Kind::Path,
            Element::Object(_) => Kind::Object,
            Element::Wall(_) => Kind::Wall,
            Element::Portal(_) => Kind::Portal,
            Element::Light(_) => Kind::Light,
        }
    }

    pub fn id(&self) -> ElementId {
        match self {
            Element::Tiles(e) => e.id,
            Element::Pattern(e) => e.id,
            Element::Path(e) => e.id,
            Element::Object(e) => e.id,
            Element::Wall(e) => e.id,
            Element::Portal(e) => e.id,
            Element::Light(e) => e.id,
        }
    }

    pub fn reference(&self) -> ElementRef {
        ElementRef {
            kind: self.kind(),
            id: self.id(),
        }
    }

    fn set_id(&mut self, id: ElementId) {
        match self {
            Element::Tiles(e) => e.id = id,
            Element::Pattern(e) => e.id = id,
            Element::Path(e) => e.id = id,
            Element::Object(e) => e.id = id,
            Element::Wall(e) => e.id = id,
            Element::Portal(e) => e.id = id,
            Element::Light(e) => e.id = id,
        }
    }

    pub fn position(&self) -> Vec2 {
        match self {
            // Room corners usually sit on the grid too.
            Element::Tiles(e) => e.outline.first().copied().unwrap_or_default(),
            Element::Pattern(e) => e.transform.position,
            Element::Path(e) => e.transform.position,
            Element::Object(e) => e.transform.position,
            // Wall corners usually sit on the grid, so moves snap by one.
            Element::Wall(e) => e.points.first().copied().unwrap_or_default(),
            Element::Portal(e) => e.transform.position,
            Element::Light(e) => e.position,
        }
    }

    /// The element moved as a rigid body by `s`. Scaling multiplies each
    /// element's own scale; a light's scale is its range. A wall's or tiled
    /// area's corners spread apart instead: tiles keep their size, and so
    /// do portals in walls, since the openings they cut don't scale.
    pub fn transformed(&self, s: &Similarity) -> Element {
        let mut e = self.clone();
        match &mut e {
            Element::Tiles(t) => {
                for p in t.outline.iter_mut().chain(t.holes.iter_mut().flatten()) {
                    *p = s.apply(*p);
                }
                t.origin = s.apply(t.origin);
                t.rotation += s.rotation;
            }
            Element::Pattern(p) => {
                p.transform.position = s.apply(p.transform.position);
                p.transform.rotation += s.rotation;
                p.shape_rotation += s.rotation;
                p.transform.scale *= s.scale;
            }
            Element::Path(p) => {
                p.transform.position = s.apply(p.transform.position);
                p.transform.rotation += s.rotation;
                p.transform.scale *= s.scale;
            }
            Element::Object(o) => {
                o.transform.position = s.apply(o.transform.position);
                // A mirrored sprite still turns the same way on screen.
                o.transform.rotation += s.rotation;
                o.transform.scale *= s.scale;
            }
            Element::Wall(w) => {
                for p in &mut w.points {
                    *p = s.apply(*p);
                }
            }
            Element::Portal(p) => {
                p.transform.position = s.apply(p.transform.position);
                p.transform.rotation += s.rotation;
                if p.wall.is_none() {
                    p.transform.scale *= s.scale;
                }
                if let Some(d) = &mut p.direction {
                    *d = Vec2::from_angle(s.rotation).rotate(*d);
                }
            }
            Element::Light(l) => {
                l.position = s.apply(l.position);
                l.rotation += s.rotation;
                l.range *= s.scale;
            }
        }
        e
    }
}

impl Level {
    /// Index of `r` in its collection.
    pub fn index_of(&self, r: ElementRef) -> Option<usize> {
        match r.kind {
            Kind::Tiles => self.tiles.iter().position(|e| e.id == r.id),
            Kind::Pattern => self.patterns.iter().position(|e| e.id == r.id),
            Kind::Path => self.paths.iter().position(|e| e.id == r.id),
            Kind::Object => self.objects.iter().position(|e| e.id == r.id),
            Kind::Wall => self.walls.iter().position(|e| e.id == r.id),
            Kind::Portal => self.portals.iter().position(|e| e.id == r.id),
            Kind::Light => self.lights.iter().position(|e| e.id == r.id),
        }
    }

    pub fn len_of(&self, kind: Kind) -> usize {
        match kind {
            Kind::Tiles => self.tiles.len(),
            Kind::Pattern => self.patterns.len(),
            Kind::Path => self.paths.len(),
            Kind::Object => self.objects.len(),
            Kind::Wall => self.walls.len(),
            Kind::Portal => self.portals.len(),
            Kind::Light => self.lights.len(),
        }
    }

    pub fn element_at(&self, kind: Kind, index: usize) -> Option<Element> {
        Some(match kind {
            Kind::Tiles => Element::Tiles(self.tiles.get(index)?.clone()),
            Kind::Pattern => Element::Pattern(self.patterns.get(index)?.clone()),
            Kind::Path => Element::Path(self.paths.get(index)?.clone()),
            Kind::Object => Element::Object(self.objects.get(index)?.clone()),
            Kind::Wall => Element::Wall(self.walls.get(index)?.clone()),
            Kind::Portal => Element::Portal(self.portals.get(index)?.clone()),
            Kind::Light => Element::Light(self.lights.get(index)?.clone()),
        })
    }

    pub fn element(&self, r: ElementRef) -> Option<Element> {
        self.element_at(r.kind, self.index_of(r)?)
    }

    /// Every element of `kind`, in collection order.
    pub fn refs(&self, kind: Kind) -> Vec<ElementRef> {
        (0..self.len_of(kind))
            .filter_map(|i| self.element_at(kind, i).map(|e| e.reference()))
            .collect()
    }

    /// Overwrites the element at `index` (same kind) without recording history.
    /// Used for live previews; record the result with an [`EditBuilder`].
    pub fn replace(&mut self, index: usize, e: Element) {
        self.put(index, e, true);
    }

    fn put(&mut self, index: usize, e: Element, replace: bool) {
        macro_rules! put {
            ($vec:expr, $v:expr) => {
                if replace {
                    $vec[index] = $v
                } else {
                    $vec.insert(index, $v)
                }
            };
        }
        match e {
            Element::Tiles(v) => put!(self.tiles, v),
            Element::Pattern(v) => put!(self.patterns, v),
            Element::Path(v) => put!(self.paths, v),
            Element::Object(v) => put!(self.objects, v),
            Element::Wall(v) => put!(self.walls, v),
            Element::Portal(v) => put!(self.portals, v),
            Element::Light(v) => put!(self.lights, v),
        }
    }

    fn take(&mut self, kind: Kind, index: usize) {
        match kind {
            Kind::Tiles => drop(self.tiles.remove(index)),
            Kind::Pattern => drop(self.patterns.remove(index)),
            Kind::Path => drop(self.paths.remove(index)),
            Kind::Object => drop(self.objects.remove(index)),
            Kind::Wall => drop(self.walls.remove(index)),
            Kind::Portal => drop(self.portals.remove(index)),
            Kind::Light => drop(self.lights.remove(index)),
        }
    }
}

/// One element added (`before` is `None`), removed (`after` is `None`) or
/// replaced, at `index` in its collection.
#[derive(Debug, Clone)]
struct Change {
    index: usize,
    before: Option<Element>,
    after: Option<Element>,
}

impl Change {
    fn apply(level: &mut Level, index: usize, from: &Option<Element>, to: &Option<Element>) {
        match (from, to) {
            (Some(_), Some(e)) => level.put(index, e.clone(), true),
            (None, Some(e)) => level.put(index, e.clone(), false),
            (Some(e), None) => level.take(e.kind(), index),
            (None, None) => {}
        }
    }
}

/// One undoable step.
#[derive(Debug, Clone)]
pub struct Edit {
    pub label: String,
    pub level: usize,
    changes: Vec<Change>,
    terrain: Option<TerrainChange>,
    cave: Option<CaveChange>,
    water: Option<WaterChange>,
    resize: Option<Resize>,
}

impl Edit {
    /// A step that changed only the terrain, which has already been applied.
    pub fn terrain(label: impl Into<String>, level: usize, change: TerrainChange) -> Self {
        Self {
            label: label.into(),
            level,
            changes: Vec::new(),
            terrain: Some(change),
            cave: None,
            water: None,
            resize: None,
        }
    }

    /// A step that changed only the cave, which has already been applied.
    pub fn cave(label: impl Into<String>, level: usize, change: CaveChange) -> Self {
        Self {
            label: label.into(),
            level,
            changes: Vec::new(),
            terrain: None,
            cave: Some(change),
            water: None,
            resize: None,
        }
    }

    /// A step that changed only the water, which has already been applied.
    pub fn water(label: impl Into<String>, level: usize, change: WaterChange) -> Self {
        Self {
            label: label.into(),
            level,
            changes: Vec::new(),
            terrain: None,
            cave: None,
            water: Some(change),
            resize: None,
        }
    }

    /// A step that resized the map, which has already been applied.
    pub(crate) fn resize(label: impl Into<String>, level: usize, change: Resize) -> Self {
        Self {
            label: label.into(),
            level,
            changes: Vec::new(),
            terrain: None,
            cave: None,
            water: None,
            resize: Some(change),
        }
    }

    pub fn resizes_map(&self) -> bool {
        self.resize.is_some()
    }

    pub fn changes_terrain(&self) -> bool {
        self.terrain.is_some()
    }

    pub fn changes_cave(&self) -> bool {
        self.cave.is_some()
    }

    pub fn changes_water(&self) -> bool {
        self.water.is_some()
    }

    pub fn is_empty(&self) -> bool {
        self.changes.is_empty()
            && self.terrain.is_none()
            && self.cave.is_none()
            && self.water.is_none()
            && self.resize.is_none()
    }

    fn redo(&self, doc: &mut Document) {
        if let Some(r) = &self.resize {
            return r.redo(doc);
        }
        let level = &mut doc.levels[self.level];
        for c in &self.changes {
            Change::apply(level, c.index, &c.before, &c.after);
        }
        if let Some(t) = &self.terrain {
            t.apply(level, &doc.grid, false);
        }
        if let Some(c) = &self.cave {
            c.apply(level, false);
        }
        if let Some(w) = &self.water {
            w.apply(level, false);
        }
    }

    /// Takes the edit back without going through a history, for one that
    /// was never recorded.
    pub fn undo(&self, doc: &mut Document) {
        if let Some(r) = &self.resize {
            return r.undo(doc);
        }
        let level = &mut doc.levels[self.level];
        for c in self.changes.iter().rev() {
            Change::apply(level, c.index, &c.after, &c.before);
        }
        if let Some(t) = &self.terrain {
            t.apply(level, &doc.grid, true);
        }
        if let Some(w) = &self.water {
            w.apply(level, true);
        }
        if let Some(c) = &self.cave {
            c.apply(level, true);
        }
    }

    /// Adds the element changes of `later`, which followed this one.
    pub fn extend(&mut self, later: Edit) {
        self.changes.extend(later.changes);
    }

    /// Elements that exist after the edit (`after = true`) or before it.
    pub fn touched(&self, after: bool) -> Vec<ElementRef> {
        let mut out: Vec<ElementRef> = self
            .changes
            .iter()
            .filter_map(|c| if after { &c.after } else { &c.before }.as_ref())
            .map(Element::reference)
            .collect();
        out.sort();
        out.dedup();
        out
    }
}

/// Applies changes to a level while recording them into an [`Edit`].
pub struct EditBuilder<'a> {
    doc: &'a mut Document,
    edit: Edit,
}

impl<'a> EditBuilder<'a> {
    pub fn new(doc: &'a mut Document, level: usize, label: impl Into<String>) -> Self {
        Self {
            doc,
            edit: Edit {
                label: label.into(),
                level,
                changes: Vec::new(),
                terrain: None,
                cave: None,
                water: None,
                resize: None,
            },
        }
    }

    pub fn level(&self) -> &Level {
        &self.doc.levels[self.edit.level]
    }

    fn push(&mut self, change: Change) {
        Change::apply(
            &mut self.doc.levels[self.edit.level],
            change.index,
            &change.before,
            &change.after,
        );
        self.edit.changes.push(change);
    }

    /// Replaces the element `e` refers to with `e`. Unchanged elements and
    /// ones that no longer exist are skipped.
    pub fn modify(&mut self, e: Element) {
        let Some(index) = self.level().index_of(e.reference()) else {
            return;
        };
        let before = self.level().element_at(e.kind(), index);
        if before.as_ref() != Some(&e) {
            self.push(Change {
                index,
                before,
                after: Some(e),
            });
        }
    }

    /// Records that the element now at `index` was `before` when the edit
    /// started (e.g. after a live preview wrote it directly).
    pub fn modified_from(&mut self, before: Element) {
        let level = &self.doc.levels[self.edit.level];
        let Some(index) = level.index_of(before.reference()) else {
            return;
        };
        let after = level.element_at(before.kind(), index);
        if after.as_ref() != Some(&before) {
            // Already applied; record without re-applying.
            self.edit.changes.push(Change {
                index,
                before: Some(before),
                after,
            });
        }
    }

    pub fn remove(&mut self, r: ElementRef) {
        let Some(index) = self.level().index_of(r) else {
            return;
        };
        let before = self.level().element_at(r.kind, index);
        self.push(Change {
            index,
            before,
            after: None,
        });
    }

    /// Appends `e` on top of its collection with a fresh id, which is returned.
    pub fn add(&mut self, mut e: Element) -> ElementRef {
        let id = self.doc.next_id;
        self.doc.next_id += 1;
        e.set_id(id);
        let index = self.level().len_of(e.kind());
        let r = e.reference();
        self.push(Change {
            index,
            before: None,
            after: Some(e),
        });
        r
    }

    pub fn finish(self) -> Edit {
        self.edit
    }
}

/// Undo and redo stacks for one document.
#[derive(Debug, Default)]
pub struct History {
    undo: Vec<(u64, Edit)>,
    redo: Vec<(u64, Edit)>,
    next_serial: u64,
}

/// Oldest edits are dropped past this many.
const HISTORY_LIMIT: usize = 500;

impl History {
    /// Records an edit that has already been applied. Empty edits are ignored.
    pub fn push(&mut self, edit: Edit) {
        if edit.is_empty() {
            return;
        }
        self.next_serial += 1;
        self.undo.push((self.next_serial, edit));
        if self.undo.len() > HISTORY_LIMIT {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    /// Like [`History::push`], but if `merge` is set and the last edit has
    /// the same label and elements, folds into it, so e.g. dragging a value
    /// is one undo step.
    pub fn push_merging(&mut self, edit: Edit, merge: bool) {
        if let Some((serial, last)) = self.undo.last_mut()
            && merge
            && self.redo.is_empty()
            && last.label == edit.label
            && last.level == edit.level
            && last.touched(true) == edit.touched(true)
        {
            last.changes.extend(edit.changes);
            if let (
                Some(CaveChange::Replaced { after, .. }),
                Some(CaveChange::Replaced { after: now, .. }),
            ) = (&mut last.cave, edit.cave)
            {
                *after = now;
            }
            if let (
                Some(WaterChange::Replaced { after, .. }),
                Some(WaterChange::Replaced { after: now, .. }),
            ) = (&mut last.water, edit.water)
            {
                *after = now;
            }
            if let (
                Some(TerrainChange::Replaced { after, .. }),
                Some(TerrainChange::Replaced { after: now, .. }),
            ) = (&mut last.terrain, edit.terrain)
            {
                *after = now;
            }
            self.next_serial += 1;
            *serial = self.next_serial;
            return;
        }
        self.push(edit);
    }

    pub fn undo(&mut self, doc: &mut Document) -> Option<&Edit> {
        let entry = self.undo.pop()?;
        entry.1.undo(doc);
        self.redo.push(entry);
        self.redo.last().map(|e| &e.1)
    }

    pub fn redo(&mut self, doc: &mut Document) -> Option<&Edit> {
        let entry = self.redo.pop()?;
        entry.1.redo(doc);
        self.undo.push(entry);
        self.undo.last().map(|e| &e.1)
    }

    pub fn undo_label(&self) -> Option<&str> {
        self.undo.last().map(|e| e.1.label.as_str())
    }

    pub fn redo_label(&self) -> Option<&str> {
        self.redo.last().map(|e| e.1.label.as_str())
    }

    /// Identifies the current state: equal values mean the same document
    /// contents, as far as recorded edits go.
    pub fn state(&self) -> u64 {
        self.undo.last().map_or(0, |e| e.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Blocks, Grid, Transform};

    fn object(id: ElementId, x: f32) -> Object {
        Object {
            glow: Default::default(),
            id,
            transform: Transform {
                position: Vec2::new(x, 0.0),
                ..Default::default()
            },
            mirror: false,
            texture: "res://chair.png".into(),
            layer: 100,
            shadow: false,
            blocks: Blocks::None,
            custom_color: None,
            height: Default::default(),
        }
    }

    fn doc() -> Document {
        Document {
            format: crate::FORMAT_NAME.into(),
            version: crate::FORMAT_VERSION,
            grid: Grid {
                cell_size: 256.0,
                width: 4,
                height: 4,
                color: crate::Color::BLACK,
                texture: None,
            },
            packs: Vec::new(),
            uses_default_assets: true,
            next_id: 10,
            object_shadows: Default::default(),
            lighting: Default::default(),
            levels: vec![Level {
                objects: vec![object(1, 0.0), object(2, 10.0), object(3, 20.0)],
                ..Default::default()
            }],
            imported_from: None,
        }
    }

    fn xs(doc: &Document) -> Vec<(ElementId, f32)> {
        doc.levels[0]
            .objects
            .iter()
            .map(|o| (o.id, o.transform.position.x))
            .collect()
    }

    fn obj(id: ElementId) -> ElementRef {
        ElementRef {
            kind: Kind::Object,
            id,
        }
    }

    #[test]
    fn undo_redo_mixed_edit() {
        let mut d = doc();
        let original = xs(&d);
        let mut b = EditBuilder::new(&mut d, 0, "mixed");
        b.remove(obj(1));
        b.remove(obj(3));
        let moved = b
            .level()
            .element(obj(2))
            .unwrap()
            .transformed(&Similarity::translate(Vec2::new(5.0, 0.0)));
        b.modify(moved);
        let added = b.add(Element::Object(object(0, 99.0)));
        let edit = b.finish();
        assert_eq!(added.id, 10);
        assert_eq!(d.next_id, 11);
        let after = xs(&d);
        assert_eq!(after, [(2, 15.0), (10, 99.0)]);

        let mut h = History::default();
        h.push(edit);
        let touched = h.undo(&mut d).unwrap().touched(false);
        assert_eq!(touched, [obj(1), obj(2), obj(3)]);
        assert_eq!(xs(&d), original);
        h.redo(&mut d);
        assert_eq!(xs(&d), after);
        assert!(h.redo(&mut d).is_none());
    }

    #[test]
    fn live_preview_then_record() {
        let mut d = doc();
        let before = d.levels[0].element(obj(3)).unwrap();
        let s = Similarity {
            pivot: Vec2::ZERO,
            rotation: std::f32::consts::FRAC_PI_2,
            ..Default::default()
        };
        d.levels[0].replace(2, before.transformed(&s));
        assert!((d.levels[0].objects[2].transform.position - Vec2::new(0.0, 20.0)).length() < 1e-4);

        let mut b = EditBuilder::new(&mut d, 0, "rotate");
        b.modified_from(before.clone());
        let unchanged = b.level().element(obj(1)).unwrap();
        b.modified_from(unchanged); // skipped
        let edit = b.finish();
        assert_eq!(edit.touched(true), [obj(3)]);

        let mut h = History::default();
        h.push(edit);
        let state = h.state();
        h.undo(&mut d);
        assert_eq!(d.levels[0].element(obj(3)), Some(before));
        assert_ne!(h.state(), state);
        h.redo(&mut d);
        assert_eq!(h.state(), state);
    }

    #[test]
    fn merged_edits_undo_together() {
        let mut d = doc();
        let mut h = History::default();
        for (x, merge) in [(1.0, false), (2.0, true), (3.0, true)] {
            let e = d.levels[0]
                .element(obj(1))
                .unwrap()
                .transformed(&Similarity::translate(Vec2::new(x, 0.0)));
            let mut b = EditBuilder::new(&mut d, 0, "Edit position");
            b.modify(e);
            h.push_merging(b.finish(), merge);
        }
        assert_eq!(d.levels[0].objects[0].transform.position.x, 6.0);
        h.undo(&mut d);
        assert_eq!(d.levels[0].objects[0].transform.position.x, 0.0);
        assert!(h.undo_label().is_none());
    }

    #[test]
    fn new_edit_clears_redo() {
        let mut d = doc();
        let mut h = History::default();
        let mut b = EditBuilder::new(&mut d, 0, "delete");
        b.remove(obj(1));
        h.push(b.finish());
        h.undo(&mut d);
        let mut b = EditBuilder::new(&mut d, 0, "delete");
        b.remove(obj(2));
        h.push(b.finish());
        assert!(h.redo_label().is_none());
        assert_eq!(h.undo_label(), Some("delete"));
    }
}
