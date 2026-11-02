//! The select tool: pick, move, rotate and scale elements.
//!
//! Selection is explicit and easy to drop: clicking empty map, Esc, or
//! switching level or document clears it, and kinds turned off in the
//! filter can't stay selected.

use std::collections::{BTreeMap, BTreeSet};

use eframe::egui::{self, Color32, CursorIcon, Key, Modifiers, PointerButton, Pos2, Stroke};
use glam::Vec2;
use mappie_doc::edit::{Edit, EditBuilder, Element, ElementRef, History, Kind, Similarity};
use mappie_doc::{Document, ElementId};

use crate::pick::{self, Filter, Quad, Shape, Sprites};
use crate::viewport::View;

pub type Selection = BTreeSet<ElementRef>;

const ACCENT: Color32 = Color32::from_rgb(64, 160, 255);
/// Screen-space sizes, in UI points.
const HANDLE_RADIUS: f32 = 4.5;
const HANDLE_GRAB: f32 = 8.0;
const ROTATE_KNOB_GAP: f32 = 22.0;
const LIGHT_ICON_RADIUS: f32 = 7.0;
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
}

impl Changed {
    const EDIT: Changed = Changed {
        geometry: true,
        lighting: true,
    };

    pub fn merge(&mut self, other: Changed) {
        self.geometry |= other.geometry;
        self.lighting |= other.lighting;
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
    fn level(&self) -> &mappie_doc::Level {
        &self.doc.levels[self.level]
    }

    /// Selected elements that still exist, with their collection index,
    /// plus what goes where they go: the walls built around selected tiles,
    /// and the portals set in those and other selected walls.
    fn selected(&self) -> Vec<(usize, Element)> {
        let level = self.level();
        let mut out: Vec<(usize, Element)> = self
            .selection
            .iter()
            .filter_map(|&r| {
                let i = level.index_of(r)?;
                Some((i, level.element_at(r.kind, i)?))
            })
            .collect();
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
            if p.wall.is_some_and(|at| walls.contains(&at.wall)) {
                out.push((i, Element::Portal(p.clone())));
            }
        }
        out
    }

    fn commit(&mut self, edit: Edit) -> Changed {
        if edit.is_empty() {
            return Changed::default();
        }
        self.history.push(edit);
        Changed::EDIT
    }

    pub fn delete(&mut self) -> Changed {
        let refs: Vec<ElementRef> = self.selected().iter().map(|(_, e)| e.reference()).collect();
        let mut b = EditBuilder::new(self.doc, self.level, "Delete");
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
        *self.selection = copies;
        let edit = b.finish();
        self.commit(edit)
    }

    pub fn transform(&mut self, s: &Similarity, label: &str) -> Changed {
        let selected = self.selected();
        let mut b = EditBuilder::new(self.doc, self.level, label);
        for (_, e) in selected {
            b.modify(e.transformed(s));
        }
        let edit = b.finish();
        self.commit(edit)
    }

    /// Mirrors selected objects left to right.
    pub fn flip(&mut self) -> Changed {
        let selected = self.selected();
        let mut b = EditBuilder::new(self.doc, self.level, "Flip");
        for (_, mut e) in selected {
            if let Element::Object(o) = &mut e {
                o.mirror = !o.mirror;
                b.modify(e);
            }
        }
        let edit = b.finish();
        self.commit(edit)
    }

    pub fn select_all(&mut self, filter: Filter) {
        *self.selection = pick::all(self.level(), filter).into_iter().collect();
    }

    /// Drops selected elements that no longer exist, that `filter` hides,
    /// or that go with something else (portals set in walls).
    pub fn prune(&mut self, filter: Filter) {
        let level = &self.doc.levels[self.level];
        self.selection.retain(|&r| {
            filter.allows(r.kind) && level.element(r).is_some_and(|e| pick::selectable(&e))
        });
    }
}

/// Rotation as the user sees it, for snapping.
fn rotation(e: &Element) -> f32 {
    match e {
        Element::Tiles(t) => t.rotation,
        Element::Pattern(p) => p.shape_rotation,
        Element::Path(p) => p.transform.rotation,
        Element::Object(o) => o.transform.rotation,
        Element::Wall(_) => 0.0,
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
    Move { anchor: Vec2 },
    Rotate { pivot: Vec2 },
    Scale { pivot: Vec2, handle: Vec2 },
    Marquee { additive: bool },
}

struct Gesture {
    kind: GestureKind,
    /// World positions where the drag began and where the pointer is now.
    press: Vec2,
    current: Vec2,
    /// The selection as it was when the gesture began.
    start: Vec<(usize, Element)>,
}

pub struct SelectTool {
    pub filter: Filter,
    /// Snap moved elements to half grid cells. Ctrl inverts it while dragging.
    pub snap: bool,
    gesture: Option<Gesture>,
}

impl Default for SelectTool {
    fn default() -> Self {
        Self {
            filter: Filter::default(),
            snap: true,
            gesture: None,
        }
    }
}

impl SelectTool {
    pub fn is_busy(&self) -> bool {
        self.gesture.is_some()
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
        Changed::EDIT
    }

    pub fn options_ui(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.label("Pick:");
            for kind in Kind::ALL {
                let mut on = self.filter.allows(kind);
                let label = match kind {
                    Kind::Tiles => "Tiles",
                    Kind::Pattern => "Floors",
                    Kind::Path => "Paths",
                    Kind::Object => "Objects",
                    Kind::Wall => "Walls",
                    Kind::Portal => "Portals",
                    Kind::Light => "Lights",
                };
                let r = ui.toggle_value(&mut on, label);
                let r = match kind {
                    Kind::Tiles => r.on_hover_text(
                        "Floor tiles. A room's tiles take its walls along when moved or deleted.",
                    ),
                    Kind::Portal => r.on_hover_text(
                        "Freestanding doors and windows. Ones set in walls move with their wall.",
                    ),
                    _ => r,
                };
                if r.changed() {
                    self.filter.set(kind, on);
                }
            }
            ui.separator();
            ui.checkbox(&mut self.snap, "Snap").on_hover_text(
                "Snap moves to half grid cells. Hold Ctrl while dragging to invert.",
            );
        });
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

        let sel_box = |t: &Target| {
            let shapes: Vec<Shape> = t
                .selected()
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
        if !ui.ctx().egui_wants_keyboard_input() {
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
        let box_now = sel_box(t);
        let handle_at = |p: Pos2| box_now.and_then(|b| handle_at(view, &b, p));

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
                let kind = match handle_at(origin).zip(box_now) {
                    Some((handle, b)) => {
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
                    None => {
                        let (kind, c) = grab(t, &hits_at(t, start), start, modifiers);
                        changed.merge(c);
                        kind
                    }
                };
                self.gesture = Some(Gesture {
                    kind,
                    press: start,
                    current: start,
                    start: t.selected(),
                });
                if let Some(p) = pointer {
                    changed.merge(self.update(t, world(p), modifiers, cell));
                }
            }
        } else if !panning
            && response.clicked_by(PointerButton::Primary)
            && let Some(p) = response.interact_pointer_pos()
        {
            click(t, &hits_at(t, world(p)), modifiers);
        }

        // Cursor.
        if let Some(g) = &self.gesture {
            let icon = match g.kind {
                GestureKind::Move { .. } => CursorIcon::Grabbing,
                GestureKind::Rotate { .. } => CursorIcon::Grabbing,
                GestureKind::Scale { .. } => CursorIcon::Crosshair,
                GestureKind::Marquee { .. } => CursorIcon::Default,
            };
            ui.ctx().set_cursor_icon(icon);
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
        }

        // Overlay.
        let painter = ui.painter_at(view.rect);
        let hover = response
            .hover_pos()
            .filter(|_| self.gesture.is_none() && !panning)
            .and_then(|p| hits_at(t, world(p)).first().copied())
            .filter(|r| !t.selection.contains(r));
        self.paint(&painter, view, t, sprites, hover, pointer);
        changed
    }

    fn keyboard(&mut self, ui: &egui::Ui, t: &mut Target, sel_box: Option<Quad>) -> Changed {
        let cell = t.doc.grid.cell_size;
        let pivot = sel_box.map_or(Vec2::ZERO, |b| b.center);
        let mut changed = Changed::default();
        let key = |m: Modifiers, k: Key| ui.input_mut(|i| i.consume_key(m, k));

        if key(Modifiers::NONE, Key::Escape) {
            t.selection.clear();
        }
        if key(Modifiers::COMMAND, Key::A) {
            t.select_all(self.filter);
        }
        if t.selection.is_empty() {
            return changed;
        }
        if key(Modifiers::NONE, Key::Delete) || key(Modifiers::NONE, Key::Backspace) {
            changed.merge(t.delete());
        }
        if key(Modifiers::COMMAND, Key::D) {
            changed.merge(t.duplicate(Vec2::splat(cell * 0.5)));
        }
        if key(Modifiers::NONE, Key::F) {
            changed.merge(t.flip());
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
        let s = match g.kind {
            GestureKind::Marquee { .. } => return Changed::default(),
            GestureKind::Move { anchor } => {
                let mut delta = p - g.press;
                if self.snap != modifiers.command {
                    let step = cell * 0.5;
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
        let level = &mut t.doc.levels[t.level];
        for (i, e) in &g.start {
            level.replace(*i, e.transformed(&s));
        }
        Changed {
            geometry: true,
            // Moving lights is worth relighting live; everything else waits for release.
            lighting: g.start.iter().any(|(_, e)| e.kind() == Kind::Light),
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
            GestureKind::Move { .. } => "Move",
            GestureKind::Rotate { .. } => "Rotate",
            GestureKind::Scale { .. } => "Scale",
        };
        let mut b = EditBuilder::new(t.doc, t.level, label);
        for (_, e) in g.start {
            b.modified_from(e);
        }
        let edit = b.finish();
        let mut changed = t.commit(edit);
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

        if let Some(e) = hover.and_then(|r| level.element(r)) {
            outline(&e, Stroke::new(1.0, ACCENT.gamma_multiply(0.6)));
        }

        // Light icons, so lights can be found and grabbed.
        if self.filter.allows(Kind::Light) {
            for l in &level.lights {
                let r = ElementRef {
                    kind: Kind::Light,
                    id: l.id,
                };
                let c = view.to_screen(l.position);
                let [red, g, b, _] = l.color.to_array();
                let ring = if t.selection.contains(&r) || hover == Some(r) {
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

        let selected = t.selected();
        for (_, e) in &selected {
            // Several lights' ranges would just be clutter; their icons show selection.
            if e.kind() != Kind::Light || selected.len() == 1 {
                outline(e, thin);
            }
        }

        // Transform box and handles.
        let shapes: Vec<Shape> = selected
            .iter()
            .map(|(_, e)| Shape::of(e, cell, sprites))
            .collect();
        let dragging_box = matches!(
            self.gesture,
            Some(Gesture {
                kind: GestureKind::Move { .. } | GestureKind::Marquee { .. },
                ..
            })
        );
        if let Some(b) = pick::selection_box(&shapes).filter(|_| !dragging_box) {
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

/// Ground cover that a drag only moves once it's selected; otherwise the
/// drag box-selects what's on it, as over empty map.
fn is_ground(kind: Kind) -> bool {
    matches!(kind, Kind::Tiles | Kind::Pattern)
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
) -> (GestureKind, Changed) {
    let mut changed = Changed::default();
    let grabbed = hits
        .iter()
        .find(|r| t.selection.contains(r))
        .or(hits.first().filter(|r| !is_ground(r.kind)))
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
        );
    };
    if !t.selection.contains(&grabbed) {
        if !modifiers.shift {
            t.selection.clear();
        }
        t.selection.insert(grabbed);
    }
    // Alt-drag drags a copy, leaving the original behind.
    if modifiers.alt {
        let originals: Vec<ElementRef> = t.selection.iter().copied().collect();
        changed.merge(t.duplicate(Vec2::ZERO));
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
    let anchor = t.level().element(grabbed).map_or(press, |e| e.position());
    (GestureKind::Move { anchor }, changed)
}

/// A click without dragging: select the top element under the pointer.
/// Shift toggles it in the selection; Alt picks the next one down each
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
    let pick = if modifiers.alt {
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
            block_light: true,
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
    fn doors_in_walls_cant_stay_selected() {
        let (_, selection) = with_wall_selected(|t| {
            t.selection.insert(DOOR);
            t.prune(Filter::default());
        });
        assert_eq!(selection, Selection::from([WALL]));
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
            let (kind, _) = grab(t, &[ROOM], Vec2::ONE, Modifiers::NONE);
            assert!(matches!(kind, GestureKind::Marquee { additive: false }));
            assert!(t.selection.is_empty());

            t.selection.insert(ROOM);
            let (kind, _) = grab(t, &[ROOM], Vec2::ONE, Modifiers::NONE);
            assert!(matches!(kind, GestureKind::Move { .. }));
        });
        assert_eq!(selection, Selection::from([ROOM]));
    }
}
