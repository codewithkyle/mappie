//! Drawing a line point by point, which the wall and path tools share.
//!
//! Drag for a straight run, or click point by point and finish with Enter
//! or a double-click, or on the first point to close the loop. Points snap
//! to half cells; Ctrl inverts snapping.

use eframe::egui::{self, Color32, CursorIcon, Key, Modifiers, PointerButton, Pos2, Stroke};
use glam::Vec2;

use crate::select::{ACCENT, HANDLE_GRAB, HANDLE_RADIUS};
use crate::viewport::View;

/// A line that's been drawn.
pub struct Finished {
    pub points: Vec<Vec2>,
    pub closed: bool,
}

#[derive(Default)]
pub struct Line {
    points: Vec<Vec2>,
    dragging: bool,
    /// This drag started the line, so letting go finishes it.
    straight: bool,
}

/// How far apart points snap right now, if they do.
pub fn step(ui: &egui::Ui, snap: bool, cell: f32) -> Option<f32> {
    (snap != ui.input(|i| i.modifiers.command)).then_some(cell * 0.5)
}

/// `p` moved to the nearest multiple of `step`, if there is one.
pub fn snapped(p: Vec2, step: Option<f32>) -> Vec2 {
    step.map_or(p, |s| (p / s).round() * s)
}

impl Line {
    pub fn is_drawing(&self) -> bool {
        !self.points.is_empty()
    }

    pub fn cancel(&mut self) {
        *self = Self::default();
    }

    fn take(&mut self, closed: bool) -> Option<Finished> {
        let points = std::mem::take(&mut self.points);
        self.dragging = false;
        Some(Finished { points, closed })
    }

    /// Handles a click or release at `p`. A double-click finishes only on
    /// the point just placed, since egui counts any two quick clicks as one.
    fn place(&mut self, p: Pos2, double: bool, view: &View, step: Option<f32>) -> Option<Finished> {
        let near = |c: Vec2| view.to_screen(c).distance(p) <= HANDLE_GRAB;
        if self.points.len() >= 3 && near(self.points[0]) {
            return self.take(true);
        }
        if double && self.points.len() >= 2 && self.points.last().is_some_and(|&c| near(c)) {
            return self.take(false);
        }
        let point = snapped(view.to_world(p), step);
        if self.points.last() != Some(&point) {
            self.points.push(point);
        }
        None
    }

    /// Handles input over the map. Returns the line once it's finished.
    pub fn update(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
        view: &View,
        panning: bool,
        step: Option<f32>,
    ) -> Option<Finished> {
        if !panning && !ui.ctx().egui_wants_keyboard_input() {
            let key = |k: Key| ui.input_mut(|i| i.consume_key(Modifiers::NONE, k));
            if self.is_drawing() && key(Key::Escape) {
                self.cancel();
            }
            if key(Key::Backspace) {
                self.points.pop();
            }
            if self.points.len() >= 2 && key(Key::Enter) {
                return self.take(false);
            }
        }

        let pointer = ui.input(|i| i.pointer.latest_pos());
        if self.dragging {
            if !response.dragged_by(PointerButton::Primary) {
                self.dragging = false;
                let finished = pointer.and_then(|p| self.place(p, false, view, step));
                if finished.is_some() {
                    return finished;
                }
                if std::mem::take(&mut self.straight) && self.points.len() >= 2 {
                    return self.take(false);
                }
            }
        } else if !panning && response.drag_started_by(PointerButton::Primary) {
            self.dragging = true;
            self.straight = self.points.is_empty();
            if self.straight {
                let origin = ui.input(|i| i.pointer.press_origin()).or(pointer);
                self.points
                    .extend(origin.map(|p| snapped(view.to_world(p), step)));
            }
        } else if !panning
            && response.clicked_by(PointerButton::Primary)
            && let Some(p) = response.interact_pointer_pos()
        {
            // Quick clicks along the line can make this one count as a third.
            let double = response.double_clicked() || response.triple_clicked();
            return self.place(p, double, view, step);
        }
        None
    }

    /// Whether finishing at the pointer would close the loop.
    fn closing(&self, pointer: Option<Pos2>, view: &View) -> bool {
        self.points.len() >= 3
            && pointer.is_some_and(|p| view.to_screen(self.points[0]).distance(p) <= HANDLE_GRAB)
    }

    /// The line so far with the pointer as its next point, and whether it
    /// would close there.
    pub fn preview(&self, ui: &egui::Ui, view: &View, step: Option<f32>) -> (Vec<Vec2>, bool) {
        let pointer = ui.input(|i| i.pointer.latest_pos());
        let closing = self.closing(pointer, view);
        let mut points = self.points.clone();
        if !closing && self.is_drawing() {
            points.extend(pointer.map(|p| snapped(view.to_world(p), step)));
        }
        (points, closing)
    }

    /// Draws the line so far and where the next point would go.
    pub fn paint(
        &self,
        ui: &egui::Ui,
        response: &egui::Response,
        view: &View,
        panning: bool,
        step: Option<f32>,
    ) {
        let hovered = response.hovered() && !panning;
        if hovered {
            ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
        }
        let painter = ui.painter_at(view.rect);
        let stroke = Stroke::new(1.5, ACCENT);
        let (line, closing) = self.preview(ui, view, step);
        let screen: Vec<Pos2> = line.iter().map(|&p| view.to_screen(p)).collect();
        painter.add(egui::Shape::line(screen, stroke));
        for (i, &c) in self.points.iter().enumerate() {
            let fill = if i == 0 && closing {
                ACCENT
            } else {
                Color32::WHITE
            };
            let center = view.to_screen(c);
            painter.circle(center, HANDLE_RADIUS, fill, Stroke::new(1.0, ACCENT));
        }
        let pointer = ui.input(|i| i.pointer.latest_pos());
        if let Some(p) = pointer.filter(|_| hovered && !closing) {
            let at = view.to_screen(snapped(view.to_world(p), step));
            painter.circle_stroke(at, 3.0, stroke);
        }
    }
}
