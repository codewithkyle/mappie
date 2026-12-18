//! Undoable edits: elements added, removed or replaced on one level.
//!
//! An [`Edit`] records only the elements it touched, so history stays small
//! on big maps. Changes apply in order, each against the state the previous
//! one left, and undo replays their inverses in reverse.

use glam::Vec2;

use crate::area::Painted;
use crate::cave::CaveChange;
use crate::levels::LevelsChange;
use crate::resize::Resize;
use crate::smoke::SmokeChange;
use crate::terrain::TerrainChange;
use crate::water::WaterChange;
use crate::{
    Document, ElementId, Level, Light, Object, PathElement, Pattern, Portal, Roof, Tiles, Wall,
};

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
    Roof,
}

impl Kind {
    pub const ALL: [Kind; 8] = [
        Kind::Tiles,
        Kind::Pattern,
        Kind::Path,
        Kind::Object,
        Kind::Wall,
        Kind::Portal,
        Kind::Light,
        Kind::Roof,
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
            Kind::Roof => "roof",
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
    Roof(Roof),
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
            Element::Roof(_) => Kind::Roof,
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
            Element::Roof(e) => e.id,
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
            Element::Roof(e) => e.id = id,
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
            Element::Roof(e) => e.outline.first().copied().unwrap_or_default(),
        }
    }

    /// A floor or pattern with its art turned a quarter clockwise, or back if
    /// not `clockwise`, about where it's laid from. Its shape stays put.
    /// `None` for anything else.
    pub fn with_art_turned(&self, clockwise: bool) -> Option<Element> {
        let mut e = self.clone();
        let rotation = match &mut e {
            Element::Tiles(t) => &mut t.rotation,
            Element::Pattern(p) => &mut p.transform.rotation,
            _ => return None,
        };
        use std::f32::consts::{FRAC_PI_2, TAU};
        let turned = (*rotation + if clockwise { FRAC_PI_2 } else { -FRAC_PI_2 }).rem_euclid(TAU);
        // So that four turns are none, however the angles round.
        let quarters = (turned / FRAC_PI_2).round();
        *rotation = if (turned - quarters * FRAC_PI_2).abs() < 1e-4 {
            quarters.rem_euclid(4.0) * FRAC_PI_2
        } else {
            turned
        };
        Some(e)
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
            Element::Roof(r) => {
                for p in r.outline.iter_mut().chain(r.holes.iter_mut().flatten()) {
                    *p = s.apply(*p);
                }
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
            Kind::Roof => self.roofs.iter().position(|e| e.id == r.id),
        }
    }

    /// The highest id any of its elements has.
    pub(crate) fn highest_id(&self) -> ElementId {
        let highest = |kind| match kind {
            Kind::Tiles => self.tiles.iter().map(|e| e.id).max(),
            Kind::Pattern => self.patterns.iter().map(|e| e.id).max(),
            Kind::Path => self.paths.iter().map(|e| e.id).max(),
            Kind::Object => self.objects.iter().map(|e| e.id).max(),
            Kind::Wall => self.walls.iter().map(|e| e.id).max(),
            Kind::Portal => self.portals.iter().map(|e| e.id).max(),
            Kind::Light => self.lights.iter().map(|e| e.id).max(),
            Kind::Roof => self.roofs.iter().map(|e| e.id).max(),
        };
        Kind::ALL.into_iter().filter_map(highest).max().unwrap_or(0)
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
            Kind::Roof => self.roofs.len(),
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
            Kind::Roof => Element::Roof(self.roofs.get(index)?.clone()),
        })
    }

    pub fn element(&self, r: ElementRef) -> Option<Element> {
        self.element_at(r.kind, self.index_of(r)?)
    }

    /// The elements `wanted` picks out, each with its index in its
    /// collection, in [`ElementRef`] order. One pass over the level,
    /// however many are wanted: looking each up by id is a pass apiece,
    /// which is too slow to do every frame for a big selection.
    pub fn elements_where(&self, wanted: impl Fn(ElementRef) -> bool) -> Vec<(usize, Element)> {
        let mut out = Vec::new();
        macro_rules! pick {
            ($vec:expr, $kind:expr, $variant:path) => {
                for (i, e) in $vec.iter().enumerate() {
                    let r = ElementRef {
                        kind: $kind,
                        id: e.id,
                    };
                    if wanted(r) {
                        out.push((i, $variant(e.clone())));
                    }
                }
            };
        }
        for kind in Kind::ALL {
            match kind {
                Kind::Tiles => pick!(self.tiles, kind, Element::Tiles),
                Kind::Pattern => pick!(self.patterns, kind, Element::Pattern),
                Kind::Path => pick!(self.paths, kind, Element::Path),
                Kind::Object => pick!(self.objects, kind, Element::Object),
                Kind::Wall => pick!(self.walls, kind, Element::Wall),
                Kind::Portal => pick!(self.portals, kind, Element::Portal),
                Kind::Light => pick!(self.lights, kind, Element::Light),
                Kind::Roof => pick!(self.roofs, kind, Element::Roof),
            }
        }
        out.sort_by_key(|(_, e)| e.reference());
        out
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

    // An index past the end means whoever asked lost track of the level
    // (a preview from before something else changed it, say). That's a bug
    // to find in testing, but not worth the user's unsaved map: the change
    // is left out, or lands at the end, and the app carries on.
    fn put(&mut self, index: usize, e: Element, replace: bool) {
        macro_rules! put {
            ($vec:expr, $v:expr) => {{
                debug_assert!(index < $vec.len() + usize::from(!replace));
                if !replace {
                    $vec.insert(index.min($vec.len()), $v)
                } else if let Some(slot) = $vec.get_mut(index) {
                    *slot = $v
                }
            }};
        }
        match e {
            Element::Tiles(v) => put!(self.tiles, v),
            Element::Pattern(v) => put!(self.patterns, v),
            Element::Path(v) => put!(self.paths, v),
            Element::Object(v) => put!(self.objects, v),
            Element::Wall(v) => put!(self.walls, v),
            Element::Portal(v) => put!(self.portals, v),
            Element::Light(v) => put!(self.lights, v),
            Element::Roof(v) => put!(self.roofs, v),
        }
    }

    fn take(&mut self, kind: Kind, index: usize) {
        macro_rules! take {
            ($vec:expr) => {{
                debug_assert!(index < $vec.len());
                if index < $vec.len() {
                    $vec.remove(index);
                }
            }};
        }
        match kind {
            Kind::Tiles => take!(self.tiles),
            Kind::Pattern => take!(self.patterns),
            Kind::Path => take!(self.paths),
            Kind::Object => take!(self.objects),
            Kind::Wall => take!(self.walls),
            Kind::Portal => take!(self.portals),
            Kind::Light => take!(self.lights),
            Kind::Roof => take!(self.roofs),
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

/// What a step changed that isn't an element: one thing, of one of these
/// kinds. A new kind of step is a variant here, and then everything a step
/// does with it ([`Payload::apply`], [`Payload::folds`], [`Payload::fold`])
/// has to say what, or it doesn't compile.
// Few are kept, so their size doesn't matter.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone)]
pub enum Payload {
    Terrain(TerrainChange),
    Cave(CaveChange),
    Water(WaterChange),
    Smoke(SmokeChange),
    /// The map's size, which is every level's.
    Resize(Resize),
    /// The list of levels itself.
    Levels(LevelsChange),
}

impl Payload {
    /// Makes the change to `level`, or takes it back. Those that aren't
    /// about one level ([`Payload::Resize`], [`Payload::Levels`]) are the
    /// edit's to apply.
    fn apply(&self, level: &mut Level, grid: &crate::Grid, undo: bool) {
        match self {
            Self::Terrain(t) => t.apply(level, grid, undo),
            Self::Cave(c) => c.apply(level, undo),
            Self::Water(w) => w.apply(level, undo),
            Self::Smoke(s) => s.apply(level, undo),
            Self::Resize(_) | Self::Levels(_) => {}
        }
    }

    /// Whether `later`, which followed this, can be folded into it as one
    /// step without losing any of either: both replace the same whole
    /// thing, where only the latest replacement matters. Anything else is
    /// kept as a step of its own.
    fn folds(&self, later: &Self) -> bool {
        match (self, later) {
            (Self::Terrain(a), Self::Terrain(b)) => {
                let whole = |c: &TerrainChange| matches!(c, TerrainChange::Replaced { .. });
                whole(a) && whole(b)
            }
            (Self::Cave(a), Self::Cave(b)) => a.is_whole() && b.is_whole(),
            (Self::Water(a), Self::Water(b)) => a.is_whole() && b.is_whole(),
            (Self::Smoke(a), Self::Smoke(b)) => a.is_whole() && b.is_whole(),
            (Self::Levels(a), Self::Levels(b)) => a.folds(b),
            _ => false,
        }
    }

    /// Takes in `later`, which [`Payload::folds`] into this: what to go
    /// back to stays, and what to come back to is `later`'s.
    fn fold(&mut self, later: Self) {
        match (self, later) {
            (
                Self::Terrain(TerrainChange::Replaced { after, .. }),
                Self::Terrain(TerrainChange::Replaced { after: now, .. }),
            ) => *after = now,
            (Self::Cave(a), Self::Cave(b)) => a.fold(b),
            (Self::Water(a), Self::Water(b)) => a.fold(b),
            (Self::Smoke(a), Self::Smoke(b)) => a.fold(b),
            // A folded rename or height already knows what to go back to,
            // and the map has what to come back to.
            _ => {}
        }
    }
}

/// One undoable step.
#[derive(Debug, Clone)]
pub struct Edit {
    pub label: String,
    pub level: usize,
    changes: Vec<Change>,
    /// What else it changed, if it wasn't only elements.
    payload: Option<Payload>,
}

impl Edit {
    /// A step with nothing in it yet.
    fn empty(label: impl Into<String>, level: usize) -> Self {
        Self {
            label: label.into(),
            level,
            changes: Vec::new(),
            payload: None,
        }
    }

    /// A step that changed only what `payload` says, which has already
    /// been applied.
    pub(crate) fn with(label: impl Into<String>, level: usize, payload: Payload) -> Self {
        Self {
            payload: Some(payload),
            ..Self::empty(label, level)
        }
    }

    /// A step that changed only the terrain, which has already been applied.
    pub fn terrain(label: impl Into<String>, level: usize, change: TerrainChange) -> Self {
        Self::with(label, level, Payload::Terrain(change))
    }

    /// A step that changed only something painted on the level (its cave,
    /// water or smoke), which has already been applied.
    pub fn painted<T: Painted>(
        label: impl Into<String>,
        level: usize,
        change: crate::area::Change<T>,
    ) -> Self {
        Self::with(label, level, T::payload(change))
    }

    /// A step that resized the map, which has already been applied.
    pub(crate) fn resize(label: impl Into<String>, level: usize, change: Resize) -> Self {
        Self::with(label, level, Payload::Resize(change))
    }

    /// A step that added, took away or rearranged levels, or changed one's
    /// name or height, which has already been applied.
    pub(crate) fn levels(label: impl Into<String>, level: usize, change: LevelsChange) -> Self {
        Self::with(label, level, Payload::Levels(change))
    }

    pub fn resizes_map(&self) -> bool {
        matches!(self.payload, Some(Payload::Resize(_)))
    }

    /// Whether it's about the levels themselves rather than what's on one.
    pub fn changes_levels(&self) -> bool {
        matches!(self.payload, Some(Payload::Levels(_)))
    }

    /// The index of the level it has just brought into `doc`, by being made
    /// or taken back, if it did.
    pub fn brought_level(&self) -> Option<usize> {
        match &self.payload {
            Some(Payload::Levels(l)) => l.brought(),
            _ => None,
        }
    }

    pub fn changes_terrain(&self) -> bool {
        matches!(self.payload, Some(Payload::Terrain(_)))
    }

    pub fn is_empty(&self) -> bool {
        self.changes.is_empty() && self.payload.is_none()
    }

    /// Makes the edit again, or makes it on a copy of the document it was
    /// made on.
    pub fn redo(&mut self, doc: &mut Document) {
        self.apply(doc, false);
    }

    /// Takes the edit back without going through a history, for one that
    /// was never recorded.
    pub fn undo(&mut self, doc: &mut Document) {
        self.apply(doc, true);
    }

    fn apply(&mut self, doc: &mut Document, undo: bool) {
        match &mut self.payload {
            Some(Payload::Resize(r)) if undo => return r.undo(doc),
            Some(Payload::Resize(r)) => return r.redo(doc),
            Some(Payload::Levels(l)) => return l.apply(doc, undo),
            _ => {}
        }
        let Some(level) = doc.levels.get_mut(self.level) else {
            debug_assert!(false, "an edit to a level that isn't there");
            return;
        };
        if undo {
            for c in self.changes.iter().rev() {
                Change::apply(level, c.index, &c.after, &c.before);
            }
        } else {
            for c in &self.changes {
                Change::apply(level, c.index, &c.before, &c.after);
            }
        }
        if let Some(payload) = &self.payload {
            payload.apply(level, &doc.grid, undo);
        }
    }

    /// Takes in `later`, which followed this one and [`Edit::folds`] into
    /// it: its element changes, and the latest of whatever else both
    /// replaced.
    pub fn extend(&mut self, later: Edit) {
        debug_assert!(self.folds(&later), "steps that don't fold together");
        self.changes.extend(later.changes);
        if let (Some(mine), Some(theirs)) = (&mut self.payload, later.payload) {
            mine.fold(theirs);
        }
    }

    /// Whether `later`, which followed this one, can be folded into it as
    /// one step without losing any of either: both change elements only,
    /// or both replace the same whole thing ([`Payload::folds`]).
    fn folds(&self, later: &Edit) -> bool {
        match (&self.payload, &later.payload) {
            (None, None) => true,
            (Some(a), Some(b)) => a.folds(b),
            _ => false,
        }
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
            edit: Edit::empty(label, level),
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

    /// Moves `r` to `index` in its collection (the last place, if that's
    /// past the end). Later in a collection draws over earlier, among
    /// elements of one kind on one layer.
    pub fn move_to(&mut self, r: ElementRef, index: usize) {
        let Some(from) = self.level().index_of(r) else {
            return;
        };
        let to = index.min(self.level().len_of(r.kind).saturating_sub(1));
        if to == from {
            return;
        }
        let e = self.level().element_at(r.kind, from);
        self.push(Change {
            index: from,
            before: e.clone(),
            after: None,
        });
        self.push(Change {
            index: to,
            before: None,
            after: e,
        });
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
    /// The state everything can be undone back to: 0 until the oldest
    /// edits start being dropped, then the last one dropped.
    floor: u64,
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
            self.floor = self.undo.remove(0).0;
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
            && last.folds(&edit)
        {
            last.extend(edit);
            self.next_serial += 1;
            *serial = self.next_serial;
            return;
        }
        self.push(edit);
    }

    /// Makes `edit`, already applied, part of the last step rather than a
    /// step of its own: what a tool does next to something it has just
    /// recorded, like dragging the copies an Alt-drag made.
    pub fn amend(&mut self, edit: Edit) {
        if edit.is_empty() {
            return;
        }
        match self.undo.last_mut() {
            Some((serial, last)) if last.level == edit.level && last.folds(&edit) => {
                last.extend(edit);
                self.next_serial += 1;
                *serial = self.next_serial;
            }
            _ => self.push(edit),
        }
    }

    /// Takes the last step back for good, as if it had never been made:
    /// it can't be redone. For a tool abandoning what it has just recorded.
    pub fn retract(&mut self, doc: &mut Document) {
        if let Some((_, mut edit)) = self.undo.pop() {
            edit.undo(doc);
        }
    }

    pub fn undo(&mut self, doc: &mut Document) -> Option<&Edit> {
        let mut entry = self.undo.pop()?;
        entry.1.undo(doc);
        self.redo.push(entry);
        self.redo.last().map(|e| &e.1)
    }

    pub fn redo(&mut self, doc: &mut Document) -> Option<&Edit> {
        let mut entry = self.redo.pop()?;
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
        self.undo.last().map_or(self.floor, |e| e.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Blocks, Cave, Grid, Transform};

    fn object(id: ElementId, x: f32) -> Object {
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
            water_effects: Default::default(),
            luts: Vec::new(),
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
    fn art_turns_without_its_shape() {
        use std::f32::consts::FRAC_PI_2;
        let pattern = Pattern {
            id: 1,
            transform: Transform {
                position: Vec2::new(256.0, 512.0),
                ..Default::default()
            },
            shape_rotation: 0.5,
            points: vec![Vec2::ZERO, Vec2::new(300.0, 0.0), Vec2::new(0.0, 200.0)],
            layer: 100,
            color: crate::Color::WHITE,
            outline: false,
            texture: "roof".into(),
            glow: None,
        };
        let start = Element::Pattern(pattern.clone());
        let Some(Element::Pattern(turned)) = start.with_art_turned(true) else {
            panic!("patterns turn");
        };
        assert_eq!(turned.transform.rotation, FRAC_PI_2);
        assert_eq!(turned.outline(), pattern.outline());
        // Back again, or on all the way round, is where it was.
        let back = Element::Pattern(turned).with_art_turned(false);
        assert_eq!(back.as_ref(), Some(&start));
        let round = (0..4).fold(start.clone(), |e, _| e.with_art_turned(false).unwrap());
        assert_eq!(round, start);
        assert_eq!(Element::Object(object(1, 0.0)).with_art_turned(true), None);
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
    fn the_state_after_undoing_everything_isnt_the_start_once_edits_are_dropped() {
        let mut d = doc();
        let mut h = History::default();
        let start = h.state();
        for x in 0..=HISTORY_LIMIT {
            let mut b = EditBuilder::new(&mut d, 0, "Move");
            b.modify(Element::Object(object(1, 1000.0 + x as f32)));
            h.push(b.finish());
        }
        while h.undo(&mut d).is_some() {}
        // The oldest move was dropped, so it can't be taken back.
        assert_eq!(d.levels[0].objects[0].transform.position.x, 1000.0);
        assert_ne!(h.state(), start);
    }

    #[test]
    fn steps_that_cant_be_folded_together_stay_apart() {
        let mut d = doc();
        d.levels[0].cave = Some(Cave::default());
        let mut h = History::default();
        let replaced = |d: &Document| CaveChange::Replaced {
            before: None,
            after: d.levels[0].cave.clone(),
        };
        h.push_merging(Edit::painted("Cave", 0, replaced(&d)), true);
        h.push_merging(Edit::painted("Cave", 0, replaced(&d)), true);
        let once = h.state();
        // A change of another sort under the same name isn't swallowed.
        let b = EditBuilder::new(&mut d, 0, "Cave");
        let mut plain = b.finish();
        plain.changes.push(Change {
            index: 0,
            before: None,
            after: None,
        });
        h.push_merging(plain, true);
        assert_ne!(h.state(), once);
        assert_eq!(h.undo.len(), 2);
    }

    #[test]
    fn a_change_that_lost_track_of_the_level_doesnt_bring_it_down() {
        let mut level = doc().levels.remove(0);
        let before = level.objects.clone();
        // Release builds carry on; debug builds stop here so it's found.
        if cfg!(debug_assertions) {
            return;
        }
        level.replace(99, Element::Object(object(7, 0.0)));
        level.take(Kind::Object, 99);
        assert_eq!(level.objects, before);
    }

    #[test]
    fn a_step_can_be_added_to_or_taken_back_for_good() {
        let mut d = doc();
        let mut h = History::default();
        let mut b = EditBuilder::new(&mut d, 0, "Duplicate");
        let copy = b.add(Element::Object(object(0, 5.0)));
        h.push(b.finish());
        let mut b = EditBuilder::new(&mut d, 0, "Move");
        b.modify(Element::Object(object(copy.id, 9.0)));
        h.amend(b.finish());
        let level = |d: &Document| d.levels[0].clone();
        assert_eq!(level(&d).element(copy).unwrap().position().x, 9.0);
        // One step takes back both the copy and its move.
        assert_eq!(h.undo_label(), Some("Duplicate"));
        h.undo(&mut d);
        assert_eq!(level(&d).element(copy), None);
        assert_eq!(h.undo_label(), None);
        h.redo(&mut d);
        assert_eq!(level(&d).element(copy).unwrap().position().x, 9.0);

        h.retract(&mut d);
        assert_eq!(level(&d).element(copy), None);
        assert_eq!(h.redo_label(), None);
    }

    #[test]
    fn a_step_added_to_keeps_the_latest_of_what_both_replaced() {
        use crate::Smoke;
        use crate::smoke::SmokeChange;
        let mut d = doc();
        let mut h = History::default();
        let thin = Smoke {
            everywhere: 0.2,
            ..Smoke::new(&d.grid)
        };
        let thick = Smoke {
            everywhere: 0.8,
            ..thin.clone()
        };
        let step = |before: Option<&Smoke>, after: &Smoke| {
            let change = SmokeChange::Replaced {
                before: before.cloned(),
                after: Some(after.clone()),
            };
            Edit::painted("Smoke", 0, change)
        };
        d.levels[0].smoke = Some(thin.clone());
        h.push(step(None, &thin));
        d.levels[0].smoke = Some(thick.clone());
        // It used to keep the first step's smoke and drop this one's.
        h.amend(step(Some(&thin), &thick));
        h.undo(&mut d);
        assert_eq!(d.levels[0].smoke, None);
        assert!(h.undo(&mut d).is_none(), "one step");
        h.redo(&mut d);
        assert_eq!(d.levels[0].smoke, Some(thick));

        // What can't be folded in is a step of its own.
        let mut b = EditBuilder::new(&mut d, 0, "Delete");
        b.remove(obj(1));
        h.amend(b.finish());
        h.undo(&mut d);
        assert_eq!(xs(&d).len(), 3);
        assert!(d.levels[0].smoke.is_some());
    }

    #[test]
    fn elements_are_picked_out_in_one_pass() {
        let d = doc();
        let level = &d.levels[0];
        let all = level.elements_where(|_| true);
        assert_eq!(
            all.len(),
            Kind::ALL.iter().map(|&k| level.len_of(k)).sum::<usize>()
        );
        for (i, e) in &all {
            assert_eq!(level.index_of(e.reference()), Some(*i));
        }
        assert!(level.elements_where(|_| false).is_empty());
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
