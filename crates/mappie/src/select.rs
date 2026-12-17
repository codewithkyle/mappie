//! The select tool: pick, move, rotate and scale elements.
//!
//! Selection is explicit and easy to drop: clicking empty map, Esc, or
//! switching level or document clears it, and kinds turned off in the
//! filter can't stay selected.
//!
//! Double-clicking a tiled area or wall edits its points instead of its
//! transform: drag a point to move it, double-click an edge to add one,
//! and Delete removes the picked one.
//!
//! Doors and windows set in walls can be picked on their own; dragging one
//! slides it along its wall, or onto another.
//!
//! Alt+clicking something asks the app for the tool that makes more of it.

use std::collections::{BTreeMap, BTreeSet};

use eframe::egui::{self, Color32, CursorIcon, Key, Modifiers, PointerButton, Pos2, Stroke};
use glam::Vec2;
use mappie_doc::area::Change;
use mappie_doc::arrange::{self, Arrange};
use mappie_doc::edit::{Edit, EditBuilder, Element, ElementRef, History, Kind, Similarity};
use mappie_doc::points::{self, Vertex};
use mappie_doc::portals::{self, Search};
use mappie_doc::terrain::{Region, TerrainChange};
use mappie_doc::{Document, ElementId, Level, Light, Terrain};
use mappie_render::mesh::{PATH_SUBDIVISIONS, path_centerline};

use crate::brush::Painted;
use crate::pick::{self, Filter, Quad, Shape, Sprites};
use crate::theme;
use crate::tools::ToolState;
use crate::viewport::View;
use mappie_assets::AssetLibrary;

pub type Selection = BTreeSet<ElementRef>;

pub(crate) const ACCENT: Color32 = Color32::from_rgb(64, 160, 255);
/// Screen-space sizes, in UI points.
pub(crate) const HANDLE_RADIUS: f32 = 4.5;
pub(crate) const HANDLE_GRAB: f32 = 8.0;
const ROTATE_KNOB_GAP: f32 = 22.0;
pub(crate) const LIGHT_ICON_RADIUS: f32 = 7.0;
const PICK_SLOP: f32 = 4.0;
/// Shift-rotation steps.
const ROTATE_STEP: f32 = std::f32::consts::PI / 12.0;

/// What changed, so the app knows what to redraw.
#[derive(Debug, Default, Clone, Copy)]
pub struct Changed {
    /// Element geometry changed: rebuild the meshes.
    pub geometry: bool,
    /// Lighting should be recomputed.
    pub lighting: bool,
    /// The terrain's settings or textures changed: rebuild it.
    pub terrain: bool,
    /// These terrain samples were painted.
    pub painted: Option<Region>,
}

impl Changed {
    pub(crate) const EDIT: Changed = Changed {
        geometry: true,
        lighting: true,
        terrain: false,
        painted: None,
    };
    /// What's drawn changed, but not how it's lit.
    pub(crate) const DRAWN: Changed = Changed {
        lighting: false,
        ..Self::EDIT
    };

    pub fn merge(&mut self, other: Changed) {
        self.geometry |= other.geometry;
        self.lighting |= other.lighting;
        self.terrain |= other.terrain;
        self.painted = match (self.painted, other.painted) {
            (Some(a), Some(b)) => Some(a.union(b)),
            (a, b) => a.or(b),
        };
    }
}

/// The open document's editable state.
pub struct Target<'a> {
    pub doc: &'a mut Document,
    pub level: usize,
    pub history: &'a mut History,
    pub selection: &'a mut Selection,
}

impl Target<'_> {
    pub(crate) fn level(&self) -> &Level {
        &self.doc.levels[self.level]
    }

    /// Selected elements that still exist, with their collection index,
    /// plus what goes where they go: the walls built around selected tiles,
    /// and the portals set in those and other selected walls.
    fn selected(&self) -> Vec<(usize, Element)> {
        let level = self.level();
        let mut out = level.elements_where(|r| self.selection.contains(&r));
        let mut walls: BTreeSet<ElementId> = self
            .selection
            .iter()
            .filter(|r| r.kind == Kind::Wall)
            .map(|r| r.id)
            .collect();
        let room_walls: Vec<ElementId> = out
            .iter()
            .filter_map(|(_, e)| match e {
                Element::Tiles(t) => t.wall,
                _ => None,
            })
            .collect();
        for id in room_walls {
            if let Some(i) = level.walls.iter().position(|w| w.id == id)
                && walls.insert(id)
            {
                out.push((i, Element::Wall(level.walls[i].clone())));
            }
        }
        for (i, p) in level.portals.iter().enumerate() {
            let door = ElementRef {
                kind: Kind::Portal,
                id: p.id,
            };
            if !self.selection.contains(&door) && p.wall.is_some_and(|at| walls.contains(&at.wall))
            {
                out.push((i, Element::Portal(p.clone())));
            }
        }
        out
    }

    /// What moves as one rigid group: the selection, minus doors set in
    /// walls that aren't moving with them.
    fn rigid(&self) -> Vec<(usize, Element)> {
        let mut out = self.selected();
        let walls: BTreeSet<ElementId> = out
            .iter()
            .filter(|(_, e)| e.kind() == Kind::Wall)
            .map(|(_, e)| e.id())
            .collect();
        out.retain(|(_, e)| match e {
            Element::Portal(p) => p.wall.is_none_or(|at| walls.contains(&at.wall)),
            _ => true,
        });
        out
    }

    /// Slides doors set in walls by `delta`, staying where they are if
    /// they'd end up off the wall or in the way of another.
    fn slide(&mut self, delta: Vec2) -> Changed {
        let selected = self.selected();
        let rigid: BTreeSet<ElementRef> = self.rigid().iter().map(|(_, e)| e.reference()).collect();
        let mut b = EditBuilder::new(self.doc, self.level, "Nudge");
        for (_, e) in selected {
            let r = e.reference();
            let Element::Portal(door) = e else { continue };
            if door.wall.is_none() || rigid.contains(&r) {
                continue;
            }
            let search = Search {
                reach: delta.length(),
                radius: door.radius,
                snap: None,
                ignore: Some(door.id),
            };
            let at = door.transform.position + delta;
            if let Some(spot) = portals::find_spot(b.level(), at, search).filter(|s| s.fits) {
                let flipped = portals::is_flipped(b.level(), &door);
                let mut moved = door;
                spot.seat(&mut moved, flipped);
                b.modify(Element::Portal(moved));
            }
        }
        let edit = b.finish();
        self.commit(edit)
    }

    pub(crate) fn commit(&mut self, edit: Edit) -> Changed {
        if edit.is_empty() {
            return Changed::default();
        }
        self.history.push(edit);
        Changed::EDIT
    }

    /// Records a brush stroke that has already been applied.
    pub(crate) fn commit_terrain(&mut self, label: &str, change: TerrainChange) -> Changed {
        self.history.push(Edit::terrain(label, self.level, change));
        Changed {
            lighting: true,
            ..Changed::default()
        }
    }

    /// Records a stroke or fill of something painted (a cave, water,
    /// smoke) that has already been applied.
    pub(crate) fn commit_painted<T: Painted>(&mut self, label: &str, change: Change<T>) -> Changed {
        self.history.push(Edit::painted(label, self.level, change));
        T::CHANGED
    }

    /// Replaces what's painted on the level (or takes it away) as one undo
    /// step; `merge` folds it into the last step if that was the same kind
    /// of change, as when dragging a slider.
    pub fn set_painted<T: Painted>(&mut self, it: Option<T>, label: &str, merge: bool) -> Changed {
        let slot = T::on(&mut self.doc.levels[self.level]);
        // Choosing what's already chosen is no step to undo.
        if *slot == it {
            return Changed::default();
        }
        let before = std::mem::replace(slot, it.clone());
        let change = Change::Replaced { before, after: it };
        self.history
            .push_merging(Edit::painted(label, self.level, change), merge);
        T::CHANGED
    }

    /// Replaces the level's terrain as one undo step; `merge` folds it
    /// into the last step if that was the same kind of change, as when
    /// dragging a slider.
    pub fn set_terrain(&mut self, terrain: Terrain, label: &str, merge: bool) -> Changed {
        let before = self.doc.levels[self.level].terrain.replace(terrain.clone());
        let change = TerrainChange::Replaced {
            before,
            after: Some(terrain),
        };
        self.history
            .push_merging(Edit::terrain(label, self.level, change), merge);
        Changed {
            lighting: true,
            terrain: true,
            ..Changed::default()
        }
    }

    pub fn delete(&mut self) -> Changed {
        self.delete_as("Delete")
    }

    /// Deletes the selection and what goes with it, as an undo step called `label`.
    pub fn delete_as(&mut self, label: &str) -> Changed {
        let refs: Vec<ElementRef> = self.selected().iter().map(|(_, e)| e.reference()).collect();
        let mut b = EditBuilder::new(self.doc, self.level, label);
        for r in refs {
            b.remove(r);
        }
        self.selection.clear();
        let edit = b.finish();
        self.commit(edit)
    }

    /// Copies the selection, shifted by `offset`, and selects the copies.
    pub fn duplicate(&mut self, offset: Vec2) -> Changed {
        let mut originals = self.selected();
        // Keep the copies' stacking order the same as the originals'.
        originals.sort_by_key(|(i, e)| (e.kind(), *i));
        let mut b = EditBuilder::new(self.doc, self.level, "Duplicate");
        // Walls sort before portals, so their copies' ids are known by the
        // time the portals set in them are copied. Tiles sort first, so
        // their copies get their wall's copy afterwards.
        let mut wall_copies = BTreeMap::new();
        let mut rooms = Vec::new();
        let mut copies = Selection::new();
        for (_, e) in &originals {
            let mut copy = e.transformed(&Similarity::translate(offset));
            if let Element::Portal(p) = &mut copy
                && let Some(at) = &mut p.wall
            {
                if let Some(&wall) = wall_copies.get(&at.wall) {
                    at.wall = wall;
                    b.add(copy);
                }
                continue;
            }
            let r = b.add(copy.clone());
            if r.kind == Kind::Wall {
                wall_copies.insert(e.id(), r.id);
            }
            if let Element::Tiles(t) = &mut copy {
                t.id = r.id;
                rooms.push(copy);
            }
            // Walls that came along with their tiles stay with them.
            if self.selection.contains(&e.reference()) {
                copies.insert(r);
            }
        }
        for mut room in rooms {
            if let Element::Tiles(t) = &mut room {
                t.wall = t.wall.and_then(|w| wall_copies.get(&w).copied());
            }
            b.modify(room);
        }
        // Doors set in a wall that isn't being copied have nowhere to go.
        if !copies.is_empty() {
            *self.selection = copies;
        }
        let edit = b.finish();
        self.commit(edit)
    }

    /// Moves the selection in the drawing order, among the others of its
    /// kind on its layer. `sprites` gives the size of each piece of art,
    /// for telling what overlaps what.
    pub fn arrange(&mut self, how: Arrange, sprites: &Sprites) -> Changed {
        let cell = self.doc.grid.cell_size;
        let selection = &*self.selection;
        let bounds = |e: &Element| {
            let q = Quad::aabb(Shape::of(e, cell, sprites).extent())?;
            Some((q.center - q.half, q.center + q.half))
        };
        let mut b = EditBuilder::new(self.doc, self.level, how.label());
        arrange::arrange(&mut b, &|r| selection.contains(&r), how, &bounds);
        let edit = b.finish();
        self.commit(edit)
    }

    /// How far copies go from their originals: a whole cell when floor
    /// tiles or patterns are copied, so the copies' tiles stay on the grid.
    pub fn duplicate_offset(&self) -> Vec2 {
        let cell = self.doc.grid.cell_size;
        let tiled = |e: &Element| matches!(e.kind(), Kind::Tiles | Kind::Pattern);
        let floors = self.selected().iter().any(|(_, e)| tiled(e));
        Vec2::splat(if floors { cell } else { cell * 0.5 })
    }

    pub fn transform(&mut self, s: &Similarity, label: &str) -> Changed {
        let selected = self.rigid();
        let mut b = EditBuilder::new(self.doc, self.level, label);
        for (_, e) in selected {
            b.modify(e.transformed(s));
        }
        let edit = b.finish();
        self.commit(edit)
    }

    /// Mirrors selected objects left to right, swaps the sides of selected
    /// paths and turns selected doors to face the other way.
    pub fn flip(&mut self) -> Changed {
        let selected = self.selected();
        let mut b = EditBuilder::new(self.doc, self.level, "Flip");
        for (_, mut e) in selected {
            let picked = self.selection.contains(&e.reference());
            match &mut e {
                Element::Object(o) => o.mirror = !o.mirror,
                Element::Path(p) => p.points.reverse(),
                Element::Portal(p) if picked => p.turn_around(),
                _ => continue,
            }
            b.modify(e);
        }
        let edit = b.finish();
        self.commit(edit)
    }

    pub fn select_all(&mut self, filter: Filter) {
        *self.selection = pick::all(self.level(), filter).into_iter().collect();
    }

    /// Drops selected elements that no longer exist, that `filter` hides,
    /// or that already go along with something selected (doors in a
    /// selected wall or room).
    pub fn prune(&mut self, filter: Filter) {
        if self.selection.is_empty() {
            return;
        }
        let level = &self.doc.levels[self.level];
        let found = level.elements_where(|r| self.selection.contains(&r));
        let walls: BTreeSet<ElementId> = found
            .iter()
            .filter_map(|(_, e)| match e {
                Element::Wall(w) => Some(w.id),
                Element::Tiles(t) => t.wall,
                _ => None,
            })
            .collect();
        *self.selection = found
            .iter()
            .filter(|(_, e)| {
                filter.allows(e.kind())
                    && match e {
                        Element::Portal(p) => !p.wall.is_some_and(|at| walls.contains(&at.wall)),
                        _ => true,
                    }
            })
            .map(|(_, e)| e.reference())
            .collect();
    }
}

/// Rotation as the user sees it, for snapping.
fn rotation(e: &Element) -> f32 {
    match e {
        Element::Tiles(t) => t.rotation,
        Element::Pattern(p) => p.shape_rotation,
        Element::Path(p) => p.transform.rotation,
        Element::Object(o) => o.transform.rotation,
        Element::Wall(_) | Element::Roof(_) => 0.0,
        Element::Portal(p) => p.direction.map_or(p.transform.rotation, |d| d.y.atan2(d.x)),
        Element::Light(l) => l.rotation,
    }
}

#[derive(Debug, Clone, Copy)]
enum Handle {
    /// Corner `i` of the selection box (clockwise from top-left).
    Corner(usize),
    Rotate,
}

enum GestureKind {
    /// Moves `anchor` to multiples of `step` when snapping.
    Move {
        anchor: Vec2,
        step: f32,
    },
    /// Slides a door set in a wall, `offset` from the pointer.
    Slide {
        offset: Vec2,
    },
    /// Drags one point, which started at `from`.
    Point {
        vertex: Vertex,
        from: Vec2,
    },
    Rotate {
        pivot: Vec2,
    },
    Scale {
        pivot: Vec2,
        handle: Vec2,
    },
    Marquee {
        additive: bool,
    },
}

struct Gesture {
    kind: GestureKind,
    /// World positions where the drag began and where the pointer is now.
    press: Vec2,
    current: Vec2,
    /// The selection as it was when the gesture began.
    start: Vec<(usize, Element)>,
    /// What the preview on show was made from, so a frame that would make
    /// the same one again (the pointer held still, or moving within a
    /// snap step) rebuilds nothing.
    shown: Option<Shown>,
    /// For an Alt-drag, which drags copies: what was selected before they
    /// were made. The copies are the history's last step, and the drag
    /// becomes part of it, so one undo takes back both.
    copied_from: Option<Selection>,
}

#[derive(PartialEq)]
enum Shown {
    /// The pointer's place, and whether it was snapping.
    At(Vec2, bool),
    By(Similarity),
}

/// What was Alt+clicked, to make more of.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum MoreOf {
    Element(ElementRef),
    /// Nothing that can be selected, but maybe something painted here.
    Ground(Vec2),
}

pub struct SelectTool {
    pub filter: Filter,
    /// Snap moved elements to the grid. Ctrl inverts it while dragging.
    pub snap: bool,
    gesture: Option<Gesture>,
    /// The element whose points are being edited, and the point picked.
    points: Option<ElementRef>,
    point: Option<Vertex>,
    /// What the pointer was last over, outlined to show what a click picks.
    pub(crate) hovered: Option<ElementRef>,
    /// Set by an Alt+click, for the app to switch tools ([`App::make_more`]).
    ///
    /// [`App::make_more`]: crate::app::App::make_more
    pub(crate) more_of: Option<MoreOf>,
}

impl Default for SelectTool {
    fn default() -> Self {
        Self {
            filter: Filter::default(),
            snap: true,
            gesture: None,
            points: None,
            point: None,
            hovered: None,
            more_of: None,
        }
    }
}

impl ToolState for SelectTool {
    /// A drag moves, turns or resizes things as it goes.
    fn is_changing_map(&self) -> bool {
        self.is_busy()
    }

    /// A drag is put back with [`SelectTool::cancel`], which needs the map.
    fn cancel_drawing(&mut self) {}

    /// Drops whatever it's partway through without putting anything back:
    /// its drag holds places in the level that was showing.
    fn forget_level(&mut self) {
        self.gesture = None;
        self.points = None;
        self.point = None;
        self.hovered = None;
        self.more_of = None;
    }

    /// It places nothing of its own.
    fn assets_changed(&mut self, _: &AssetLibrary) {}
}

impl SelectTool {
    pub fn is_busy(&self) -> bool {
        self.gesture.is_some()
    }

    /// The element whose points are being edited.
    pub fn editing_points(&self) -> Option<ElementRef> {
        self.points
    }

    /// Starts or stops editing `r`'s points.
    pub fn edit_points(&mut self, r: Option<ElementRef>) {
        self.points = r.filter(|r| points::editable(r.kind));
        self.point = None;
    }

    /// Stops editing points unless the element is still all that's selected.
    fn check_points(&mut self, t: &Target) {
        let alone = |r: &ElementRef| {
            t.selection.len() == 1 && t.selection.contains(r) && t.level().element(*r).is_some()
        };
        if !self.points.as_ref().is_some_and(alone) {
            self.edit_points(None);
        }
        if self.point.is_some_and(|v| point_of(t.level(), v).is_none()) {
            self.point = None;
        }
    }

    /// Abandons a drag in progress, putting everything back.
    pub fn cancel(&mut self, t: &mut Target) -> Changed {
        let Some(g) = self.gesture.take() else {
            return Changed::default();
        };
        if matches!(g.kind, GestureKind::Marquee { .. }) {
            return Changed::default();
        }
        let level = &mut t.doc.levels[t.level];
        for (i, e) in g.start {
            level.replace(i, e);
        }
        if let Some(originals) = g.copied_from {
            t.history.retract(t.doc);
            *t.selection = originals;
        }
        Changed::EDIT
    }

    pub fn options_ui(&mut self, ui: &mut egui::Ui) {
        theme::section(ui, "Clicks can select");
        ui.horizontal_wrapped(|ui| {
            for kind in Kind::ALL {
                let mut on = self.filter.allows(kind);
                let label = match kind {
                    Kind::Tiles => "Floors",
                    Kind::Pattern => "Patterns",
                    Kind::Path => "Paths",
                    Kind::Object => "Objects",
                    Kind::Wall => "Walls",
                    Kind::Portal => "Portals",
                    Kind::Light => "Lights",
                    Kind::Roof => "Roofs",
                };
                let r = ui.toggle_value(&mut on, label);
                let r = match kind {
                    Kind::Tiles => r.on_hover_text(
                        "Room floors. A room's floor takes its walls along when moved or deleted.",
                    ),
                    Kind::Portal => r.on_hover_text(
                        "Doors and windows. Drag one set in a wall to slide it along; it \
                         also moves with its wall.",
                    ),
                    Kind::Pattern => r.on_hover_text(
                        "Shapes filled with floor tiles, drawn with the Pattern tool or brought \
                         in from Dungeondraft.",
                    ),
                    Kind::Roof => r.on_hover_text(
                        "Roofs and openings drawn with the Roof tool. Only their outlines \
                         show, as dashed lines.",
                    ),
                    _ => r,
                };
                if r.changed() {
                    self.filter.set(kind, on);
                }
            }
        });
        ui.checkbox(&mut self.snap, "Snap to grid").on_hover_text(
            "Snap moves to half grid cells, and floors and patterns to whole cells so \
             their tiles stay on the grid. Hold Ctrl while dragging to invert.",
        );
    }

    /// Handles input over the map and draws the selection on top of it.
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        response: &egui::Response,
        view: &View,
        panning: bool,
        t: &mut Target,
        sprites: &Sprites,
    ) -> Changed {
        let mut changed = Changed::default();
        let cell = t.doc.grid.cell_size;
        let wpp = view.world_per_point();
        let slop = PICK_SLOP * wpp;
        let light_slop = LIGHT_ICON_RADIUS * wpp;
        let modifiers = ui.input(|i| i.modifiers);
        t.prune(self.filter);
        self.check_points(t);

        let sel_box = |t: &Target| {
            let shapes: Vec<Shape> = t
                .rigid()
                .iter()
                .map(|(_, e)| Shape::of(e, cell, sprites))
                .collect();
            pick::selection_box(&shapes)
        };
        let filter = self.filter;
        let hits_at = |t: &Target, p: Vec2| {
            let mut hits = pick::hits(t.level(), filter, cell, sprites, p, slop);
            // Light icons are bigger than the general pick slop.
            if filter.allows(Kind::Light) {
                hits.retain(|r| r.kind != Kind::Light);
                let lights = t.level().lights.iter().rev();
                let near = lights.filter(|l| l.position.distance(p) <= light_slop);
                let icons = near.map(|l| ElementRef {
                    kind: Kind::Light,
                    id: l.id,
                });
                hits.splice(0..0, icons.collect::<Vec<_>>());
            }
            hits
        };

        // Keyboard.
        if !panning && !ui.ctx().egui_wants_keyboard_input() {
            if self.gesture.is_some() {
                if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
                    changed.merge(self.cancel(t));
                }
            } else {
                changed.merge(self.keyboard(ui, t, sel_box(t)));
            }
        }

        // Pointer.
        let pointer = ui.input(|i| i.pointer.latest_pos());
        let world = |p: Pos2| view.to_world(p);
        // Points replace the transform box while they're being edited.
        let box_now = sel_box(t).filter(|_| self.points.is_none());
        let handle_at = |p: Pos2| box_now.and_then(|b| handle_at(view, &b, p));
        let editing = self.points;
        let vertex_at =
            |t: &Target, p: Pos2| editing.and_then(|r| vertex_at(t.level(), r, view, p));

        if self.gesture.is_some() {
            if let Some(p) = pointer {
                changed.merge(self.update(t, world(p), modifiers, cell));
            }
            if !response.dragged_by(PointerButton::Primary) {
                changed.merge(self.finish(t, cell, sprites));
            }
        } else if !panning && response.drag_started_by(PointerButton::Primary) {
            let origin = ui.input(|i| i.pointer.press_origin()).or(pointer);
            if let Some(origin) = origin {
                let start = world(origin);
                let mut copied_from = None;
                let kind = match (vertex_at(t, origin), handle_at(origin).zip(box_now)) {
                    (Some(vertex), _) => {
                        self.point = Some(vertex);
                        let from = point_of(t.level(), vertex).unwrap_or(start);
                        GestureKind::Point { vertex, from }
                    }
                    (None, Some((handle, b))) => {
                        let corners = b.corners();
                        match handle {
                            Handle::Rotate => GestureKind::Rotate { pivot: b.center },
                            Handle::Corner(i) => GestureKind::Scale {
                                pivot: if modifiers.alt {
                                    b.center
                                } else {
                                    corners[(i + 2) % 4]
                                },
                                handle: corners[i],
                            },
                        }
                    }
                    (None, None) => {
                        let (kind, c, originals) = grab(t, &hits_at(t, start), start, modifiers);
                        changed.merge(c);
                        copied_from = originals;
                        kind
                    }
                };
                let affected = match kind {
                    GestureKind::Point { vertex, .. } => {
                        let level = t.level();
                        points::affected(level, vertex.element)
                            .into_iter()
                            .filter_map(|e| Some((level.index_of(e.reference())?, e)))
                            .collect()
                    }
                    GestureKind::Slide { .. } => t.selected(),
                    _ => t.rigid(),
                };
                self.gesture = Some(Gesture {
                    kind,
                    press: start,
                    current: start,
                    start: affected,
                    shown: None,
                    copied_from,
                });
                if let Some(p) = pointer {
                    changed.merge(self.update(t, world(p), modifiers, cell));
                }
            }
        } else if !panning
            && response.clicked_by(PointerButton::Primary)
            && let Some(p) = response.interact_pointer_pos()
        {
            let hits = hits_at(t, world(p));
            let edge = editing.and_then(|r| edge_at(t.level(), r, world(p), HANDLE_GRAB * wpp));
            if wants_more(modifiers) {
                let top = hits.first().copied();
                self.more_of = Some(top.map_or(MoreOf::Ground(world(p)), MoreOf::Element));
            } else if let Some(r) = editing.filter(|r| edge.is_some() || hits.contains(r)) {
                // Clicks on the element being edited pick points, or add one.
                self.point = vertex_at(t, p);
                if self.point.is_none()
                    && response.double_clicked()
                    && let Some((ring, i, at)) = edge
                {
                    let mut b = EditBuilder::new(t.doc, t.level, "Add point");
                    for e in points::insert_point(b.level(), r, ring, i, at) {
                        b.modify(e);
                    }
                    let edit = b.finish();
                    changed.merge(t.commit(edit));
                    self.point = Some(Vertex {
                        element: r,
                        ring,
                        index: i + 1,
                    });
                }
            } else {
                click(t, &hits, modifiers);
                let one = t
                    .selection
                    .first()
                    .copied()
                    .filter(|_| t.selection.len() == 1);
                if response.double_clicked() && one.is_some_and(|r| hits.contains(&r)) {
                    self.edit_points(one);
                }
            }
        }

        // Cursor.
        if let Some(g) = &self.gesture {
            let icon = match g.kind {
                GestureKind::Move { .. }
                | GestureKind::Slide { .. }
                | GestureKind::Point { .. } => CursorIcon::Grabbing,
                GestureKind::Rotate { .. } => CursorIcon::Grabbing,
                GestureKind::Scale { .. } => CursorIcon::Crosshair,
                GestureKind::Marquee { .. } => CursorIcon::Default,
            };
            ui.ctx().set_cursor_icon(icon);
        } else if response
            .hover_pos()
            .filter(|_| !panning)
            .is_some_and(|p| vertex_at(t, p).is_some())
        {
            ui.ctx().set_cursor_icon(CursorIcon::Grab);
        } else if let Some(h) = response
            .hover_pos()
            .filter(|_| !panning)
            .and_then(&handle_at)
        {
            ui.ctx().set_cursor_icon(match h {
                Handle::Corner(0 | 2) => CursorIcon::ResizeNwSe,
                Handle::Corner(_) => CursorIcon::ResizeNeSw,
                Handle::Rotate => CursorIcon::Grab,
            });
        } else if response.hovered() && !panning && wants_more(modifiers) {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }

        // Overlay.
        let painter = ui.painter_at(view.rect);
        let hover = response
            .hover_pos()
            .filter(|_| self.gesture.is_none() && !panning)
            .and_then(|p| hits_at(t, world(p)).first().copied())
            .filter(|r| !t.selection.contains(r));
        self.hovered = hover;
        self.paint(&painter, view, t, sprites, hover, pointer);
        changed
    }

    fn keyboard(&mut self, ui: &egui::Ui, t: &mut Target, sel_box: Option<Quad>) -> Changed {
        let cell = t.doc.grid.cell_size;
        let pivot = sel_box.map_or(Vec2::ZERO, |b| b.center);
        let mut changed = Changed::default();
        let key = |m: Modifiers, k: Key| ui.input_mut(|i| i.consume_key(m, k));

        if key(Modifiers::NONE, Key::Escape) {
            if self.points.is_some() {
                self.edit_points(None);
            } else {
                t.selection.clear();
            }
        }
        if key(Modifiers::COMMAND, Key::A) {
            t.select_all(self.filter);
        }
        if t.selection.is_empty() {
            return changed;
        }
        if key(Modifiers::NONE, Key::Delete) || key(Modifiers::NONE, Key::Backspace) {
            if let Some(v) = self.point {
                let mut b = EditBuilder::new(t.doc, t.level, "Delete point");
                for e in points::remove_point(b.level(), v) {
                    b.modify(e);
                }
                let edit = b.finish();
                changed.merge(t.commit(edit));
                self.point = None;
            } else if self.points.is_none() {
                changed.merge(t.delete());
            }
        }
        if key(Modifiers::COMMAND, Key::D) {
            changed.merge(t.duplicate(t.duplicate_offset()));
        }
        if key(Modifiers::NONE, Key::F) {
            changed.merge(t.flip());
            // Flipping a path turns its points around.
            self.point = None;
        }
        for (m, angle) in [
            (Modifiers::SHIFT, -std::f32::consts::FRAC_PI_2),
            (Modifiers::NONE, std::f32::consts::FRAC_PI_2),
        ] {
            if key(m, Key::R) {
                let s = Similarity {
                    pivot,
                    rotation: angle,
                    ..Default::default()
                };
                changed.merge(t.transform(&s, "Rotate"));
            }
        }
        for (k, dir) in [
            (Key::ArrowLeft, Vec2::NEG_X),
            (Key::ArrowRight, Vec2::X),
            (Key::ArrowUp, Vec2::NEG_Y),
            (Key::ArrowDown, Vec2::Y),
        ] {
            for (m, step) in [(Modifiers::SHIFT, cell), (Modifiers::NONE, cell / 8.0)] {
                if key(m, k) {
                    changed.merge(t.transform(&Similarity::translate(dir * step), "Nudge"));
                    changed.merge(t.slide(dir * step));
                }
            }
        }
        changed
    }

    /// Previews the gesture with the pointer at `p`.
    fn update(&mut self, t: &mut Target, p: Vec2, modifiers: Modifiers, cell: f32) -> Changed {
        let Some(g) = &mut self.gesture else {
            return Changed::default();
        };
        g.current = p;
        let snap = self.snap != modifiers.command;
        let s = match g.kind {
            GestureKind::Marquee { .. } => return Changed::default(),
            GestureKind::Slide { offset } => {
                let now = Shown::At(p, snap);
                if g.shown.as_ref() == Some(&now) {
                    return Changed::default();
                }
                g.shown = Some(now);
                let level = &mut t.doc.levels[t.level];
                if let [(i, Element::Portal(door))] = g.start.as_slice() {
                    let search = Search {
                        reach: cell * crate::doors::REACH,
                        radius: door.radius,
                        snap: snap.then_some(cell * 0.5),
                        ignore: Some(door.id),
                    };
                    // Stay at the last good spot until there's another.
                    if let Some(spot) =
                        portals::find_spot(level, p + offset, search).filter(|s| s.fits)
                    {
                        let flipped = portals::is_flipped(level, door);
                        let mut moved = door.clone();
                        spot.seat(&mut moved, flipped);
                        level.replace(*i, Element::Portal(moved));
                    }
                }
                return Changed {
                    geometry: true,
                    ..Changed::default()
                };
            }
            GestureKind::Point { vertex, from } => {
                let mut to = from + p - g.press;
                // Paths are drawn freehand, so theirs only snap on request.
                let snap = if vertex.element.kind == Kind::Path {
                    modifiers.command
                } else {
                    snap
                };
                if snap {
                    let step = cell * 0.5;
                    to = (to / step).round() * step;
                }
                let now = Shown::At(to, snap);
                if g.shown.as_ref() == Some(&now) {
                    return Changed::default();
                }
                g.shown = Some(now);
                let level = &mut t.doc.levels[t.level];
                for (i, e) in &g.start {
                    level.replace(*i, e.clone());
                }
                for e in points::move_point(level, vertex, to) {
                    if let Some(i) = level.index_of(e.reference()) {
                        level.replace(i, e);
                    }
                }
                return Changed {
                    geometry: true,
                    ..Changed::default()
                };
            }
            GestureKind::Move { anchor, step } => {
                let mut delta = p - g.press;
                if snap {
                    delta = ((anchor + delta) / step).round() * step - anchor;
                }
                Similarity::translate(delta)
            }
            GestureKind::Rotate { pivot } => {
                let angle = |q: Vec2| (q - pivot).y.atan2((q - pivot).x);
                let mut delta = angle(p) - angle(g.press);
                if modifiers.shift {
                    // Snap the result: a lone element to absolute angles, a group by steps.
                    let base = match g.start.as_slice() {
                        [(_, e)] => rotation(e),
                        _ => 0.0,
                    };
                    delta = ((base + delta) / ROTATE_STEP).round() * ROTATE_STEP - base;
                }
                Similarity {
                    pivot,
                    rotation: delta,
                    ..Default::default()
                }
            }
            GestureKind::Scale { pivot, handle } => {
                let axis = handle - pivot;
                let scale = ((p - pivot).dot(axis) / axis.length_squared().max(1e-6)).max(0.01);
                Similarity {
                    pivot,
                    scale,
                    ..Default::default()
                }
            }
        };
        if g.shown.as_ref() == Some(&Shown::By(s)) {
            return Changed::default();
        }
        g.shown = Some(Shown::By(s));
        let level = &mut t.doc.levels[t.level];
        for (i, e) in &g.start {
            level.replace(*i, e.transformed(&s));
        }
        Changed {
            geometry: true,
            // Moving lights is worth relighting live; everything else waits for release.
            lighting: g.start.iter().any(|(_, e)| e.kind() == Kind::Light),
            ..Changed::default()
        }
    }

    /// Ends the gesture, recording it in the history.
    fn finish(&mut self, t: &mut Target, cell: f32, sprites: &Sprites) -> Changed {
        let Some(g) = self.gesture.take() else {
            return Changed::default();
        };
        let label = match g.kind {
            GestureKind::Marquee { additive } => {
                let found = pick::in_box(t.level(), self.filter, cell, sprites, g.press, g.current);
                if !additive {
                    t.selection.clear();
                }
                t.selection.extend(found);
                return Changed::default();
            }
            GestureKind::Move { .. } | GestureKind::Slide { .. } => "Move",
            GestureKind::Point { .. } => "Move point",
            GestureKind::Rotate { .. } => "Rotate",
            GestureKind::Scale { .. } => "Scale",
        };
        let mut b = EditBuilder::new(t.doc, t.level, label);
        for (_, e) in g.start {
            b.modified_from(e);
        }
        let edit = b.finish();
        let mut changed = match g.copied_from {
            None => t.commit(edit),
            // Copies dragged nowhere would sit unseen on their originals.
            Some(originals) if edit.is_empty() => {
                t.history.retract(t.doc);
                *t.selection = originals;
                return Changed::EDIT;
            }
            Some(_) => {
                t.history.amend(edit);
                Changed::EDIT
            }
        };
        changed.geometry = false;
        changed
    }

    fn paint(
        &self,
        painter: &egui::Painter,
        view: &View,
        t: &Target,
        sprites: &Sprites,
        hover: Option<ElementRef>,
        pointer: Option<Pos2>,
    ) {
        let cell = t.doc.grid.cell_size;
        let level = t.level();
        let thin = Stroke::new(1.0, ACCENT);
        let shadow = Stroke::new(3.0, Color32::from_black_alpha(110));
        let outline = |e: &Element, stroke: Stroke| {
            let screen =
                |pts: &[Vec2]| -> Vec<Pos2> { pts.iter().map(|&p| view.to_screen(p)).collect() };
            match Shape::of(e, cell, sprites) {
                Shape::Sprite { quad, .. } => {
                    let pts = screen(&quad.corners());
                    painter.add(egui::Shape::closed_line(pts.clone(), shadow));
                    painter.add(egui::Shape::closed_line(pts, stroke));
                }
                Shape::Polygon(rings) => {
                    for ring in rings {
                        painter.add(egui::Shape::closed_line(screen(&ring), stroke));
                    }
                }
                Shape::Line { points, closed, .. } => {
                    let pts = screen(&points);
                    if closed {
                        painter.add(egui::Shape::closed_line(pts, stroke));
                    } else {
                        painter.add(egui::Shape::line(pts, stroke));
                    }
                }
                Shape::Light { center, radius } => {
                    let r = radius / view.world_per_point();
                    painter.circle_stroke(view.to_screen(center), r, stroke);
                }
            }
        };

        if self.filter.allows(Kind::Roof) {
            crate::roofs::paint_outlines(painter, view, Some(level));
        }
        if let Some(e) = hover.and_then(|r| level.element(r)) {
            outline(&e, Stroke::new(1.0, ACCENT.gamma_multiply(0.6)));
        }

        // Light icons, so lights can be found and grabbed.
        if self.filter.allows(Kind::Light) {
            paint_light_icons(painter, view, &level.lights, |r| {
                t.selection.contains(&r) || hover == Some(r)
            });
        }

        let selected = t.selected();
        for (_, e) in &selected {
            // Several lights' ranges would just be clutter; their icons show selection.
            if e.kind() != Kind::Light || selected.len() == 1 {
                outline(e, thin);
            }
        }

        // Transform box and handles.
        let shapes: Vec<Shape> = t
            .rigid()
            .iter()
            .map(|(_, e)| Shape::of(e, cell, sprites))
            .collect();
        let hide_box = self.points.is_some()
            || matches!(
                self.gesture,
                Some(Gesture {
                    kind: GestureKind::Move { .. } | GestureKind::Marquee { .. },
                    ..
                })
            );
        if let Some(b) = pick::selection_box(&shapes).filter(|_| !hide_box) {
            let corners = b.corners().map(|c| view.to_screen(c));
            if selected.len() > 1 {
                painter.add(egui::Shape::dashed_line(
                    &[corners[0], corners[1], corners[2], corners[3], corners[0]],
                    thin,
                    4.0,
                    3.0,
                ));
            }
            let (top, knob) = rotate_knob(view, &b);
            painter.line_segment([top, knob], thin);
            painter.circle(knob, HANDLE_RADIUS, Color32::WHITE, thin);
            for c in corners {
                let r = egui::Rect::from_center_size(c, egui::Vec2::splat(HANDLE_RADIUS * 2.0));
                painter.rect(r, 1.0, Color32::WHITE, thin, egui::StrokeKind::Middle);
            }
        }

        // Points being edited, and where double-clicking would add one.
        if let Some(e) = self.points.and_then(|r| level.element(r)) {
            let hovered = pointer
                .filter(|_| self.gesture.is_none())
                .and_then(|p| vertex_at(level, e.reference(), view, p));
            if hovered.is_none()
                && self.gesture.is_none()
                && let Some(p) = pointer
                && let Some((_, _, at)) = edge_at(
                    level,
                    e.reference(),
                    view.to_world(p),
                    HANDLE_GRAB * view.world_per_point(),
                )
            {
                painter.circle(
                    view.to_screen(at),
                    HANDLE_RADIUS - 1.5,
                    Color32::TRANSPARENT,
                    thin,
                );
            }
            for (ring, (pts, _)) in points::rings(&e).into_iter().enumerate() {
                for (index, &p) in pts.iter().enumerate() {
                    let v = Vertex {
                        element: e.reference(),
                        ring,
                        index,
                    };
                    let fill = if self.point == Some(v) || hovered == Some(v) {
                        ACCENT
                    } else {
                        Color32::WHITE
                    };
                    painter.circle(view.to_screen(p), HANDLE_RADIUS, fill, thin);
                }
            }
        }

        // Marquee.
        if let (Some(g), Some(p)) = (&self.gesture, pointer)
            && matches!(g.kind, GestureKind::Marquee { .. })
        {
            let r = egui::Rect::from_two_pos(view.to_screen(g.press), p);
            painter.rect(
                r,
                0.0,
                ACCENT.gamma_multiply(0.12),
                thin,
                egui::StrokeKind::Middle,
            );
        }
    }
}

/// The colour that marks what blocks only vision.
pub(crate) const VISION_ONLY: Color32 = Color32::from_rgb(80, 220, 190);

/// Marks `lines` (world space), things that block only vision, with a
/// dashed line: Mappie's lighting doesn't show them.
pub(crate) fn paint_vision_only(painter: &egui::Painter, view: &View, lines: &[Vec<Vec2>]) {
    let under = Stroke::new(3.5, Color32::from_black_alpha(140));
    let over = Stroke::new(1.5, VISION_ONLY);
    for line in lines {
        let pts: Vec<Pos2> = line.iter().map(|&p| view.to_screen(p)).collect();
        painter.add(egui::Shape::line(pts.clone(), under));
        painter.add(egui::Shape::dashed_line(&pts, over, 6.0, 4.0));
    }
}

/// Screen distance between the arrows on a one-way line, in points.
const ONE_WAY_SPACING: f32 = 44.0;
/// How long each of those arrows is, in points.
const ONE_WAY_ARROW: f32 = 14.0;

/// Marks `lines` (world space), walls and paths that block one way, with
/// arrows across them every so often pointing the way sight and light get
/// through: from the left of each line, as its points run, to its right,
/// the side it stops. A line too short for more has one in its middle.
pub(crate) fn paint_one_way(painter: &egui::Painter, view: &View, lines: &[Vec<Vec2>]) {
    let under = Stroke::new(4.0, Color32::from_black_alpha(160));
    let over = Stroke::new(2.0, Color32::WHITE);
    for line in lines {
        let pts: Vec<Pos2> = line.iter().map(|&p| view.to_screen(p)).collect();
        for (at, along) in spaced_along(&pts, ONE_WAY_SPACING) {
            // With y down, the right of the way along is (-y, x).
            let across = egui::vec2(-along.y, along.x);
            let half = across * (ONE_WAY_ARROW * 0.5);
            let (tail, tip) = (at - half, at + half);
            let barb = ONE_WAY_ARROW * 0.4;
            let heads = [
                tip - across * barb + along * barb,
                tip - across * barb - along * barb,
            ];
            for stroke in [under, over] {
                painter.line_segment([tail, tip], stroke);
                for h in heads {
                    painter.line_segment([tip, h], stroke);
                }
            }
        }
    }
}

/// Points along the polyline `pts`, about `spacing` apart and centred on
/// it, each with the unit direction of the line there.
fn spaced_along(pts: &[Pos2], spacing: f32) -> Vec<(Pos2, egui::Vec2)> {
    let lengths: Vec<f32> = pts.windows(2).map(|s| (s[1] - s[0]).length()).collect();
    let total: f32 = lengths.iter().sum();
    if total <= 0.0 {
        return Vec::new();
    }
    let count = (total / spacing).floor().max(1.0) as usize;
    let step = total / count as f32;
    let mut out = Vec::with_capacity(count);
    let (mut seg, mut start) = (0, 0.0);
    for i in 0..count {
        let d = (i as f32 + 0.5) * step;
        while seg + 1 < lengths.len() && start + lengths[seg] < d {
            start += lengths[seg];
            seg += 1;
        }
        let len = lengths[seg];
        if len <= 0.0 {
            continue;
        }
        let along = (pts[seg + 1] - pts[seg]) / len;
        out.push((pts[seg] + along * (d - start), along));
    }
    out
}

/// Where a sight line stops short of another, in the export dialog.
pub(crate) const GAP: Color32 = Color32::from_rgb(255, 150, 40);

/// Marks each gap (world space): a ring round the loose end and a line
/// across to what it nearly meets, so it can be found at any zoom.
pub(crate) fn paint_gaps(painter: &egui::Painter, view: &View, gaps: &[mappie_render::vtt::Gap]) {
    let under = Stroke::new(4.0, Color32::from_black_alpha(160));
    let over = Stroke::new(2.0, GAP);
    for g in gaps {
        let (end, near) = (view.to_screen(g.end), view.to_screen(g.near));
        for stroke in [under, over] {
            painter.line_segment([end, near], stroke);
            painter.circle_stroke(end, 9.0, stroke);
        }
    }
}

/// Draws each light's icon, ringed if `highlighted`.
pub(crate) fn paint_light_icons(
    painter: &egui::Painter,
    view: &View,
    lights: &[Light],
    highlighted: impl Fn(ElementRef) -> bool,
) {
    for l in lights {
        let r = ElementRef {
            kind: Kind::Light,
            id: l.id,
        };
        let c = view.to_screen(l.position);
        let [red, g, b, _] = l.color.to_array();
        let ring = if highlighted(r) {
            ACCENT
        } else {
            Color32::from_gray(20)
        };
        painter.circle(
            c,
            LIGHT_ICON_RADIUS - 1.0,
            Color32::from_rgb(red, g, b),
            Stroke::new(2.0, ring),
        );
        painter.circle_filled(c, 2.0, Color32::from_gray(20));
    }
}

/// Ground cover that a drag only moves once it's selected; otherwise the
/// drag box-selects what's on it, as over empty map.
fn is_ground(kind: Kind) -> bool {
    matches!(kind, Kind::Tiles | Kind::Pattern | Kind::Roof)
}

/// Picks what a drag starting at `press` grabs, updating the selection.
/// Dragging anything already selected moves the whole selection, even if
/// it's beneath something else; empty space or unselected ground starts a
/// marquee.
fn grab(
    t: &mut Target,
    hits: &[ElementRef],
    press: Vec2,
    modifiers: Modifiers,
) -> (GestureKind, Changed, Option<Selection>) {
    let mut changed = Changed::default();
    let mut copied_from = None;
    let grabbed = hits
        .iter()
        .find(|r| t.selection.contains(r))
        // A roof is picked by its outline before whatever lies under it,
        // but that mustn't keep a wall or a post along its edge from
        // being dragged: one that isn't selected is passed over here.
        .or(hits
            .iter()
            .find(|r| r.kind != Kind::Roof)
            .filter(|r| !is_ground(r.kind)))
        .copied();
    let Some(mut grabbed) = grabbed else {
        if !modifiers.shift {
            t.selection.clear();
        }
        return (
            GestureKind::Marquee {
                additive: modifiers.shift,
            },
            changed,
            None,
        );
    };
    if !t.selection.contains(&grabbed) {
        if !modifiers.shift {
            t.selection.clear();
        }
        t.selection.insert(grabbed);
    }
    // A door set in a wall slides along it, unless its wall is moving too.
    if let Some(Element::Portal(door)) = t.level().element(grabbed)
        && door.wall.is_some()
        && !t.rigid().iter().any(|(_, e)| e.reference() == grabbed)
    {
        *t.selection = [grabbed].into_iter().collect();
        return (
            GestureKind::Slide {
                offset: door.transform.position - press,
            },
            changed,
            None,
        );
    }
    // Alt-drag drags a copy, leaving the original behind.
    if modifiers.alt {
        let originals: Vec<ElementRef> = t.selection.iter().copied().collect();
        let before = t.history.state();
        changed.merge(t.duplicate(Vec2::ZERO));
        if t.history.state() != before {
            copied_from = Some(originals.iter().copied().collect());
        }
        // Copies get increasing ids in the originals' stacking order, so
        // match the grabbed one up by its rank.
        let mut by_stack = originals.clone();
        by_stack.sort_by_key(|&r| (r.kind, t.level().index_of(r)));
        let rank = by_stack.iter().position(|&r| r == grabbed);
        let mut copies: Vec<ElementRef> = t.selection.iter().copied().collect();
        copies.sort_by_key(|r| r.id);
        if let Some(copy) = rank.and_then(|i| copies.get(i)) {
            grabbed = *copy;
        }
    }
    // Floor tiles and patterns snap to whole cells, keeping their tiles on
    // the grid; anything else snaps to half cells by the grabbed element's
    // position.
    let cell = t.doc.grid.cell_size;
    let floor = t.selected().into_iter().find_map(|(_, e)| match e {
        Element::Tiles(f) => Some(f.origin),
        Element::Pattern(p) => Some(p.transform.position),
        _ => None,
    });
    let (anchor, step) = match floor {
        Some(origin) => (origin, cell),
        None => (
            t.level().element(grabbed).map_or(press, |e| e.position()),
            cell * 0.5,
        ),
    };
    (GestureKind::Move { anchor, step }, changed, copied_from)
}

/// Where `v` is, if it still exists.
fn point_of(level: &Level, v: Vertex) -> Option<Vec2> {
    let e = level.element(v.element)?;
    points::rings(&e).get(v.ring)?.0.get(v.index).copied()
}

/// The point of `r` under screen position `p`, nearest first.
fn vertex_at(level: &Level, r: ElementRef, view: &View, p: Pos2) -> Option<Vertex> {
    let e = level.element(r)?;
    let mut best: Option<(f32, Vertex)> = None;
    for (ring, (pts, _)) in points::rings(&e).into_iter().enumerate() {
        for (index, &q) in pts.iter().enumerate() {
            let d = view.to_screen(q).distance(p);
            if d <= HANDLE_GRAB && best.is_none_or(|(b, _)| d < b) {
                best = Some((
                    d,
                    Vertex {
                        element: r,
                        ring,
                        index,
                    },
                ));
            }
        }
    }
    best.map(|(_, v)| v)
}

/// The edge of `r` within `slop` of world point `p`: its ring, the index
/// of the point it starts at, and the nearest spot on it.
fn edge_at(level: &Level, r: ElementRef, p: Vec2, slop: f32) -> Option<(usize, usize, Vec2)> {
    let e = level.element(r)?;
    let mut best: Option<(f32, (usize, usize, Vec2))> = None;
    for (ring, (mut pts, closed)) in points::rings(&e).into_iter().enumerate() {
        let n = pts.len();
        let edges = if closed { n } else { n.saturating_sub(1) };
        if closed {
            pts.extend(pts.first().copied());
        }
        let (line, pieces) = match curve_of(&e, edges) {
            Some(curve) => (curve, PATH_SUBDIVISIONS),
            None => (pts, 1),
        };
        for (i, piece) in line.windows(2).enumerate() {
            let (a, b) = (piece[0], piece[1]);
            let ab = b - a;
            let t = ((p - a).dot(ab) / ab.length_squared().max(1e-6)).clamp(0.0, 1.0);
            let at = a + ab * t;
            let d = at.distance(p);
            if d <= slop && best.is_none_or(|(b, _)| d < b) {
                best = Some((d, (ring, i / pieces, at)));
            }
        }
    }
    best.map(|(_, hit)| hit)
}

/// The curve a smoothed path with `edges` edges is drawn along, cut into
/// `PATH_SUBDIVISIONS` pieces per edge. `None` for anything drawn straight.
fn curve_of(e: &Element, edges: usize) -> Option<Vec<Vec2>> {
    let Element::Path(path) = e else { return None };
    let curve = path_centerline(path);
    (curve.len() == edges * PATH_SUBDIVISIONS + 1).then_some(curve)
}

/// Whether a click with these keys is for making more of what's clicked:
/// Alt alone.
fn wants_more(modifiers: Modifiers) -> bool {
    modifiers.alt && !modifiers.shift && !modifiers.command
}

/// A click without dragging: select the top element under the pointer.
/// Shift toggles it in the selection; Ctrl picks the next one down each
/// click, to reach things buried under others.
fn click(t: &mut Target, hits: &[ElementRef], modifiers: Modifiers) {
    let Some(&top) = hits.first() else {
        if !modifiers.shift {
            t.selection.clear();
        }
        return;
    };
    if modifiers.shift {
        if !t.selection.remove(&top) {
            t.selection.insert(top);
        }
        return;
    }
    let pick = if modifiers.command {
        let current = match t.selection.iter().collect::<Vec<_>>().as_slice() {
            [only] => hits.iter().position(|r| r == *only),
            _ => None,
        };
        current.map_or(top, |i| hits[(i + 1) % hits.len()])
    } else {
        top
    };
    t.selection.clear();
    t.selection.insert(pick);
}

/// The rotate knob: where it attaches to the box's top edge, and the knob.
pub(crate) fn rotate_knob(view: &View, b: &Quad) -> (Pos2, Pos2) {
    let up = Vec2::from_angle(b.rotation).rotate(Vec2::NEG_Y);
    let top = b.center + up * b.half.y;
    let knob = top + up * ROTATE_KNOB_GAP * view.world_per_point();
    (view.to_screen(top), view.to_screen(knob))
}

fn handle_at(view: &View, b: &Quad, p: Pos2) -> Option<Handle> {
    let (_, knob) = rotate_knob(view, b);
    if knob.distance(p) <= HANDLE_GRAB {
        return Some(Handle::Rotate);
    }
    b.corners()
        .iter()
        .position(|&c| view.to_screen(c).distance(p) <= HANDLE_GRAB)
        .map(Handle::Corner)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mappie_doc::{Color, Grid, Level, Portal, Tiles, Transform, Wall, WallAttachment};

    const WALL: ElementRef = ElementRef {
        kind: Kind::Wall,
        id: 1,
    };
    const DOOR: ElementRef = ElementRef {
        kind: Kind::Portal,
        id: 2,
    };
    const ROOM: ElementRef = ElementRef {
        kind: Kind::Tiles,
        id: 3,
    };

    /// A wall with a door set in its middle, along a room's floor.
    fn doc() -> Document {
        let wall = Wall {
            id: 1,
            points: vec![Vec2::ZERO, Vec2::new(512.0, 0.0)],
            closed: false,
            texture: "wall".into(),
            color: Color::WHITE,
            kind: 0,
            joint: 0,
            normalize_uv: false,
            shadow: false,
            blocks: mappie_doc::Blocks::LightAndVision,
            blocked_side: Default::default(),
        };
        let door = Portal {
            id: 2,
            transform: Transform {
                position: Vec2::new(256.0, 0.0),
                ..Default::default()
            },
            direction: None,
            texture: "door".into(),
            radius: 64.0,
            closed: true,
            kind: None,
            wall: Some(WallAttachment {
                wall: 1,
                segment: 0,
                t: 0.5,
            }),
        };
        // A floor the wall was built around.
        let room = Tiles {
            id: 3,
            outline: vec![Vec2::ZERO, Vec2::new(512.0, 0.0), Vec2::splat(512.0)],
            holes: Vec::new(),
            tileset: "stone".into(),
            color: Color::WHITE,
            origin: Vec2::ZERO,
            rotation: 0.0,
            wall: Some(1),
        };
        Document {
            format: mappie_doc::FORMAT_NAME.into(),
            version: mappie_doc::FORMAT_VERSION,
            grid: Grid {
                cell_size: 256.0,
                width: 4,
                height: 4,
                color: Color::BLACK,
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
                walls: vec![wall],
                portals: vec![door],
                tiles: vec![room],
                ..Default::default()
            }],
            imported_from: None,
        }
    }

    fn with_wall_selected(f: impl FnOnce(&mut Target)) -> (Document, Selection) {
        with_selected(WALL, f)
    }

    fn with_selected(r: ElementRef, f: impl FnOnce(&mut Target)) -> (Document, Selection) {
        let mut doc = doc();
        let mut history = History::default();
        let mut selection = Selection::from([r]);
        f(&mut Target {
            doc: &mut doc,
            level: 0,
            history: &mut history,
            selection: &mut selection,
        });
        (doc, selection)
    }

    #[test]
    fn doors_move_with_their_wall() {
        let s = Similarity {
            pivot: Vec2::ZERO,
            offset: Vec2::new(100.0, 50.0),
            rotation: 0.0,
            scale: 2.0,
        };
        let (doc, selection) = with_wall_selected(|t| {
            t.transform(&s, "Scale");
        });
        let level = &doc.levels[0];
        assert_eq!(level.walls[0].points[1], Vec2::new(1124.0, 50.0));
        assert_eq!(level.portals[0].transform.position, Vec2::new(612.0, 50.0));
        // The opening doesn't grow, so neither does the door.
        assert_eq!(level.portals[0].transform.scale, Vec2::ONE);
        assert_eq!(selection, Selection::from([WALL]));
    }

    #[test]
    fn duplicated_walls_get_their_own_doors() {
        let (doc, selection) = with_wall_selected(|t| {
            t.duplicate(Vec2::new(0.0, 256.0));
        });
        let level = &doc.levels[0];
        assert_eq!(level.walls.len(), 2);
        assert_eq!(level.portals.len(), 2);
        let copy = level.walls[1].id;
        assert_eq!(level.portals[1].wall.unwrap().wall, copy);
        assert_eq!(level.portals[1].transform.position, Vec2::new(256.0, 256.0));
        assert_eq!(
            selection,
            Selection::from([ElementRef {
                kind: Kind::Wall,
                id: copy
            }])
        );
    }

    #[test]
    fn deleting_a_wall_deletes_its_doors() {
        let mut doc = doc();
        let mut history = History::default();
        let mut selection = Selection::from([WALL]);
        let mut t = Target {
            doc: &mut doc,
            level: 0,
            history: &mut history,
            selection: &mut selection,
        };
        t.delete();
        assert!(t.level().walls.is_empty() && t.level().portals.is_empty());
        t.history.undo(t.doc);
        assert_eq!(t.level().walls.len(), 1);
        assert_eq!(t.level().portals.len(), 1);
    }

    #[test]
    fn doors_go_with_a_selected_wall() {
        let (_, selection) = with_wall_selected(|t| {
            t.selection.insert(DOOR);
            t.prune(Filter::default());
        });
        assert_eq!(selection, Selection::from([WALL]));
    }

    #[test]
    fn a_door_can_be_selected_without_its_wall() {
        let (doc, selection) = with_selected(DOOR, |t| {
            t.prune(Filter::default());
            // Rotating and moving as a group leaves it set in its wall.
            t.transform(&Similarity::translate(Vec2::new(0.0, 50.0)), "Move");
            t.flip();
        });
        assert_eq!(selection, Selection::from([DOOR]));
        let door = &doc.levels[0].portals[0];
        assert_eq!(door.transform.position, Vec2::new(256.0, 0.0));
        assert_eq!(door.transform.rotation, std::f32::consts::PI);
    }

    #[test]
    fn nudged_doors_stay_on_their_wall() {
        let (doc, _) = with_selected(DOOR, |t| {
            t.slide(Vec2::new(32.0, 0.0));
            // Nudging across the wall has nowhere to go.
            t.slide(Vec2::new(0.0, 32.0));
        });
        let door = &doc.levels[0].portals[0];
        assert_eq!(door.transform.position, Vec2::new(288.0, 0.0));
        assert_eq!(door.wall.unwrap().wall, WALL.id);
    }

    #[test]
    fn deleting_a_door_keeps_its_wall() {
        let (doc, selection) = with_selected(DOOR, |t| {
            t.delete();
        });
        assert!(selection.is_empty() && doc.levels[0].portals.is_empty());
        assert_eq!(doc.levels[0].walls.len(), 1);
    }

    #[test]
    fn rooms_take_their_walls_along() {
        let (doc, _) = with_selected(ROOM, |t| {
            t.transform(&Similarity::translate(Vec2::new(256.0, 0.0)), "Move");
        });
        let level = &doc.levels[0];
        assert_eq!(level.tiles[0].outline[0], Vec2::new(256.0, 0.0));
        assert_eq!(
            level.tiles[0].origin,
            Vec2::new(256.0, 0.0),
            "tiles move too"
        );
        assert_eq!(level.walls[0].points[0], Vec2::new(256.0, 0.0));
        assert_eq!(level.portals[0].transform.position, Vec2::new(512.0, 0.0));

        // Moving the wall alone leaves the floor.
        let (doc, _) = with_wall_selected(|t| {
            t.transform(&Similarity::translate(Vec2::new(256.0, 0.0)), "Move");
        });
        assert_eq!(doc.levels[0].tiles[0].outline[0], Vec2::ZERO);
    }

    #[test]
    fn duplicated_rooms_get_their_own_walls() {
        let (doc, selection) = with_selected(ROOM, |t| {
            t.duplicate(Vec2::new(0.0, 1024.0));
        });
        let level = &doc.levels[0];
        let (room, wall) = (&level.tiles[1], &level.walls[1]);
        assert_eq!(room.wall, Some(wall.id));
        assert_eq!(level.portals[1].wall.unwrap().wall, wall.id);
        assert_eq!(wall.points[0], Vec2::new(0.0, 1024.0));
        assert_eq!(
            selection,
            Selection::from([ElementRef {
                kind: Kind::Tiles,
                id: room.id
            }]),
            "the wall copy goes with the room copy"
        );
    }

    #[test]
    fn deleting_a_room_deletes_its_walls() {
        let mut doc = doc();
        let mut history = History::default();
        let mut selection = Selection::from([ROOM]);
        let mut t = Target {
            doc: &mut doc,
            level: 0,
            history: &mut history,
            selection: &mut selection,
        };
        t.delete();
        let level = t.level();
        assert!(level.tiles.is_empty() && level.walls.is_empty() && level.portals.is_empty());
        t.history.undo(t.doc);
        assert_eq!(t.level().tiles.len(), 1);
        assert_eq!(t.level().walls.len(), 1);
    }

    #[test]
    fn dragging_unselected_ground_box_selects() {
        let (_, selection) = with_selected(WALL, |t| {
            let (kind, _, _) = grab(t, &[ROOM], Vec2::ONE, Modifiers::NONE);
            assert!(matches!(kind, GestureKind::Marquee { additive: false }));
            assert!(t.selection.is_empty());

            t.selection.insert(ROOM);
            let (kind, _, _) = grab(t, &[ROOM], Vec2::ONE, Modifiers::NONE);
            assert!(matches!(kind, GestureKind::Move { .. }));
        });
        assert_eq!(selection, Selection::from([ROOM]));
    }
}
