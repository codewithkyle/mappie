//! Drawing a closed shape, which the room and pattern tools share.
//!
//! Drag for a rectangle, or click corner by corner and finish on the first
//! corner (or double-click the last one, or Enter). Backspace drops the
//! last corner and Esc the whole shape.

use eframe::egui::{self, Color32, CursorIcon, Key, Modifiers, PointerButton, Pos2, Stroke};
use glam::Vec2;

use crate::select::{HANDLE_GRAB, HANDLE_RADIUS};
use crate::viewport::View;

#[derive(Default)]
pub struct Polygon {
    /// Corners placed so far.
    corners: Vec<Vec2>,
    /// Where a rectangle drag started.
    drag: Option<Vec2>,
}

fn snapped(p: Vec2, step: Option<f32>) -> Vec2 {
    step.map_or(p, |s| (p / s).round() * s)
}

impl Polygon {
    /// A shape is being drawn.
    pub fn is_busy(&self) -> bool {
        self.drag.is_some() || !self.corners.is_empty()
    }

    pub fn cancel(&mut self) {
        self.drag = None;
        self.corners.clear();
    }

    /// Close enough to the first corner to finish there.
    fn closing(&self, p: Option<Pos2>, view: &View) -> bool {
        self.corners.len() >= 3
            && p.is_some_and(|p| view.to_screen(self.corners[0]).distance(p) <= HANDLE_GRAB)
    }

    /// Handles input over the map, snapping corners to `step`. Returns the
    /// shape's corners once it's finished.
    pub fn update(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
        view: &View,
        panning: bool,
        step: Option<f32>,
    ) -> Option<Vec<Vec2>> {
        let pointer = ui.input(|i| i.pointer.latest_pos());
        let at = pointer.map(|p| snapped(view.to_world(p), step));

        if !panning && !ui.ctx().egui_wants_keyboard_input() {
            let key = |k: Key| ui.input_mut(|i| i.consume_key(Modifiers::NONE, k));
            if self.is_busy() && key(Key::Escape) {
                self.cancel();
            }
            if key(Key::Backspace) {
                self.corners.pop();
            }
            // Not consumed, so a tool can read Alt+Enter too.
            if self.corners.len() >= 3 && ui.input(|i| i.key_pressed(Key::Enter)) {
                return Some(std::mem::take(&mut self.corners));
            }
        }

        if let Some(start) = self.drag {
            if !response.dragged_by(PointerButton::Primary) {
                self.drag = None;
                let end = at?;
                let (lo, hi) = (start.min(end), start.max(end));
                if (hi - lo).min_element() > 0.0 {
                    return Some(vec![lo, Vec2::new(hi.x, lo.y), hi, Vec2::new(lo.x, hi.y)]);
                }
            }
        } else if !panning
            && self.corners.is_empty()
            && response.drag_started_by(PointerButton::Primary)
        {
            let origin = ui.input(|i| i.pointer.press_origin()).or(pointer);
            self.drag = origin.map(|p| snapped(view.to_world(p), step));
        } else if !panning
            && response.clicked_by(PointerButton::Primary)
            && let Some(p) = response.interact_pointer_pos()
        {
            // egui counts any two quick clicks as a double-click, so only
            // one on the corner just placed finishes.
            let on_last = self
                .corners
                .last()
                .is_some_and(|&c| view.to_screen(c).distance(p) <= HANDLE_GRAB);
            let finish = self.closing(Some(p), view)
                || (response.double_clicked() && on_last && self.corners.len() >= 3);
            if finish {
                return Some(std::mem::take(&mut self.corners));
            }
            let corner = snapped(view.to_world(p), step);
            if self.corners.last() != Some(&corner) {
                self.corners.push(corner);
            }
        }
        None
    }

    /// Draws the shape so far in `color`, and where the next corner would go.
    pub fn paint(
        &self,
        ui: &egui::Ui,
        response: &egui::Response,
        view: &View,
        panning: bool,
        step: Option<f32>,
        color: Color32,
    ) {
        let hovered = response.hovered() && !panning;
        if hovered {
            ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
        }
        let pointer = ui.input(|i| i.pointer.latest_pos());
        let at = pointer.map(|p| snapped(view.to_world(p), step));
        let painter = ui.painter_at(view.rect);
        let stroke = Stroke::new(1.5, color);
        let screen = |p: Vec2| view.to_screen(p);
        if let (Some(start), Some(end)) = (self.drag, at) {
            let rect = egui::Rect::from_two_pos(screen(start), screen(end));
            painter.rect(
                rect,
                0.0,
                color.gamma_multiply(0.2),
                stroke,
                egui::StrokeKind::Middle,
            );
        } else if !self.corners.is_empty() {
            let mut line: Vec<Pos2> = self.corners.iter().map(|&p| screen(p)).collect();
            let finishing = self.closing(pointer, view);
            if let Some(p) = at.filter(|_| !finishing) {
                line.push(screen(p));
            }
            if line.len() >= 3 {
                // Where the shape will close.
                let back = [*line.last().unwrap(), line[0]];
                painter.line_segment(back, Stroke::new(1.0, color.gamma_multiply(0.5)));
            }
            painter.add(egui::Shape::line(line, stroke));
            for (i, &c) in self.corners.iter().enumerate() {
                let fill = if i == 0 && finishing {
                    color
                } else {
                    Color32::WHITE
                };
                painter.circle(screen(c), HANDLE_RADIUS, fill, Stroke::new(1.0, color));
            }
        }
        if let Some(p) = at.filter(|_| hovered) {
            painter.circle_stroke(screen(p), 3.0, stroke);
        }
    }
}
