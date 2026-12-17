//! The light tool: pick a light's shape, then click the map to place it,
//! or drag out from where it goes to set how far it reaches. Ctrl and the
//! wheel set that too, before it's placed.

use eframe::egui::{self, Color32, CursorIcon, Key, Modifiers, PointerButton, Pos2, Rect};
use glam::Vec2;
use mappie_assets::AssetLibrary;
use mappie_doc::edit::{EditBuilder, Element};
use mappie_doc::{AssetPath, Color, Light};

use crate::objects::{AssetBrowser, Catalog, Wheel};
use crate::select::{self, ACCENT, Changed, LIGHT_ICON_RADIUS, Target};
use crate::theme;
use crate::thumbs::{Form, Thumbnails};
use crate::tools::ToolState;
use crate::viewport::View;

/// Built into Dungeondraft, so it's always there to start with.
const DEFAULT_TEXTURE: &str = "res://textures/lights/point.png";
/// The warm firelight most of the sample maps' lights use.
const DEFAULT_COLOR: Color = Color::rgba(0xff, 0xad, 0x58, 0xff);
/// Range limits, in cells.
const MIN_RANGE: f32 = 0.5;
const MAX_RANGE: f32 = 40.0;
/// The shortest range the wheel goes down to, so that it stays on whole
/// cells from there.
const MIN_WHEEL_RANGE: f32 = 1.0;
/// How strongly the preview adds its light to the map.
const PREVIEW_STRENGTH: f32 = 0.6;

pub struct LightTool {
    pub browser: AssetBrowser,
    /// The light's shape.
    pub chosen: Option<AssetPath>,
    /// In cells.
    pub range: f32,
    pub intensity: f32,
    pub color: Color,
    /// Radians, clockwise.
    pub rotation: f32,
    pub shadows: bool,
    /// Snap to half cells. Moving with Ctrl held inverts it.
    pub snap: bool,
    wheel: Wheel,
    /// Where a drag setting the range started.
    drag: Option<Vec2>,
}

impl Default for LightTool {
    fn default() -> Self {
        Self {
            browser: AssetBrowser::new("lights", "light"),
            chosen: Some(DEFAULT_TEXTURE.to_owned()),
            range: 5.0,
            intensity: 1.0,
            color: DEFAULT_COLOR,
            rotation: 0.0,
            shadows: true,
            snap: false,
            wheel: Wheel::default(),
            drag: None,
        }
    }
}

impl ToolState for LightTool {
    /// A drag only sets how far the next light will reach.
    fn is_changing_map(&self) -> bool {
        false
    }

    fn cancel_drawing(&mut self) {
        self.drag = None;
    }

    fn forget_level(&mut self) {}

    fn assets_changed(&mut self, assets: &AssetLibrary) {
        self.browser.forget_results();
        if !self.chosen.as_ref().is_some_and(|p| assets.contains(p)) {
            self.chosen = assets
                .contains(DEFAULT_TEXTURE)
                .then(|| DEFAULT_TEXTURE.to_owned());
        }
    }
}

impl LightTool {
    /// The light shapes to choose from.
    pub fn assets_ui(&mut self, ui: &mut egui::Ui, catalog: &Catalog, thumbs: &mut Thumbnails) {
        self.browser.ui(ui, catalog, thumbs, &mut self.chosen);
    }

    /// How the next light will be placed.
    pub fn options_ui(
        &mut self,
        ui: &mut egui::Ui,
        catalog: &Catalog,
        thumbs: &mut Thumbnails,
        lighting_on: bool,
    ) {
        if !lighting_on {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                "Lighting is off, so lights won't show until it's on.",
            );
        }
        catalog.chosen_ui(ui, self.chosen.as_ref(), Form::Thumb, thumbs);
        theme::form(ui, "light options", |ui| {
            ui.label("Range");
            ui.add(
                egui::Slider::new(&mut self.range, MIN_RANGE..=MAX_RANGE)
                    // One picked up from the map can be past the ends.
                    .clamping(egui::SliderClamping::Edits)
                    .logarithmic(true)
                    .max_decimals(1),
            );
            ui.end_row();
            ui.label("Intensity");
            ui.add(
                egui::Slider::new(&mut self.intensity, 0.0..=3.0)
                    .clamping(egui::SliderClamping::Edits)
                    .max_decimals(2),
            );
            ui.end_row();
            ui.label("Color");
            let c = self.color;
            let mut rgb = [c.r, c.g, c.b];
            if ui.color_edit_button_srgb(&mut rgb).changed() {
                self.color = Color::rgba(rgb[0], rgb[1], rgb[2], c.a);
            }
            ui.end_row();
            ui.label("Rotation");
            let mut degrees = self.rotation.to_degrees();
            if ui
                .add(
                    egui::DragValue::new(&mut degrees)
                        .range(-theme::FAR..=theme::FAR)
                        .suffix("°")
                        .speed(1.0),
                )
                .changed()
            {
                self.rotation = degrees.rem_euclid(360.0).to_radians();
            }
            ui.end_row();
        });
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut self.shadows, "Shadows")
                .on_hover_text("Walls and other blockers cast shadows from this light.");
            ui.checkbox(&mut self.snap, "Snap")
                .on_hover_text("Snap to half grid cells. Hold Ctrl while moving to invert.");
        });
    }

    /// Takes this frame's Ctrl wheel notches, before the map sees them.
    /// Returns whether the map must leave the wheel alone.
    pub fn claim_wheel(&mut self, ui: &egui::Ui) -> bool {
        let chosen = self.chosen.is_some();
        self.wheel.claim(ui, |m| chosen && m.command)
    }

    /// Handles input over the map and shows the light about to be placed.
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        response: &egui::Response,
        view: &View,
        panning: bool,
        t: &mut Target,
        thumbs: &mut Thumbnails,
    ) -> Changed {
        let mut changed = Changed::default();
        let modifiers = ui.input(|i| i.modifiers);
        if !panning && response.hovered() {
            // A drag sets the range itself.
            let takes = self.chosen.is_some() && modifiers.command && self.drag.is_none();
            let steps = self.wheel.steps(takes);
            if steps != 0.0 {
                self.step_range(steps);
                // The slider beside the map has already been drawn.
                ui.ctx().request_repaint();
            }
        }
        if !panning && !ui.ctx().egui_wants_keyboard_input() {
            let key = |m: Modifiers, k: Key| ui.input_mut(|i| i.consume_key(m, k));
            if self.drag.is_some() && key(Modifiers::NONE, Key::Escape) {
                self.cancel_drawing();
            }
            if key(Modifiers::SHIFT, Key::R) {
                self.turn(-std::f32::consts::FRAC_PI_2);
            } else if key(Modifiers::NONE, Key::R) {
                self.turn(std::f32::consts::FRAC_PI_2);
            }
        }

        let cell = t.doc.grid.cell_size;
        let step = cell * 0.5;
        let snapping = self.wheel.snaps(self.snap);
        let snap = |p: Vec2| {
            if snapping {
                (p / step).round() * step
            } else {
                p
            }
        };
        let pointer = ui
            .input(|i| i.pointer.latest_pos())
            .map(|p| view.to_world(p));
        let picking = modifiers.alt;
        let icon_reach = LIGHT_ICON_RADIUS * view.world_per_point();

        if let Some(center) = self.drag {
            if let Some(p) = pointer {
                self.set_range_from(center.distance(p) / cell);
            }
            if !response.dragged_by(PointerButton::Primary) {
                self.drag = None;
                changed.merge(self.place(t, center));
            }
        } else if !panning && !picking && response.drag_started_by(PointerButton::Primary) {
            let origin = ui.input(|i| i.pointer.press_origin());
            self.drag = origin.map(|p| snap(view.to_world(p)));
        } else if !panning
            && response.clicked_by(PointerButton::Primary)
            && let Some(p) = response.interact_pointer_pos()
        {
            if picking {
                self.pick_up(t, view.to_world(p), icon_reach);
            } else {
                changed.merge(self.place(t, snap(view.to_world(p))));
            }
        }

        let hovered = response.hovered() && !panning;
        if hovered {
            ui.ctx().set_cursor_icon(if picking {
                CursorIcon::PointingHand
            } else {
                CursorIcon::Crosshair
            });
        }
        let painter = ui.painter_at(view.rect);
        let center = self
            .drag
            .or_else(|| pointer.filter(|_| hovered && !picking).map(snap));
        if let Some(center) = center {
            self.paint(&painter, view, center, cell, thumbs);
        }
        let under = pointer
            .filter(|_| hovered && picking)
            .and_then(|p| light_at(t, p, icon_reach));
        select::paint_light_icons(&painter, view, &t.level().lights, |r| {
            t.selection.contains(&r) || under.is_some_and(|l| l == r.id)
        });
        changed
    }

    /// Sets the range a drag reached; a drag too short to mean one leaves
    /// it alone.
    fn set_range_from(&mut self, cells: f32) {
        if cells >= MIN_RANGE {
            self.range = cells.min(MAX_RANGE);
        }
    }

    /// Changes the range by whole cells, within its limits.
    fn step_range(&mut self, cells: f32) {
        if cells > 0.0 {
            self.range = (self.range + cells).min(MAX_RANGE);
        } else if cells < 0.0 && self.range > MIN_WHEEL_RANGE {
            self.range = (self.range + cells).max(MIN_WHEEL_RANGE);
        }
    }

    fn turn(&mut self, by: f32) {
        self.rotation = (self.rotation + by).rem_euclid(std::f32::consts::TAU);
    }

    /// How far the light will reach, and a glow of its shape and color.
    fn paint(
        &self,
        painter: &egui::Painter,
        view: &View,
        center: Vec2,
        cell: f32,
        thumbs: &mut Thumbnails,
    ) {
        let at = view.to_screen(center);
        let radius = self.range * cell / view.world_per_point();
        if let Some((texture, _)) = self.chosen.as_deref().and_then(|p| thumbs.preview(p)) {
            let rect = Rect::from_center_size(at, egui::Vec2::splat(radius * 2.0));
            let mut mesh = egui::Mesh::with_texture(texture.id());
            mesh.add_rect_with_uv(
                rect,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                glow(self.color),
            );
            mesh.rotate(egui::emath::Rot2::from_angle(self.rotation), at);
            painter.add(mesh);
        }
        let stroke = egui::Stroke::new(1.0, ACCENT);
        painter.circle_stroke(at, radius, stroke);
        painter.circle_stroke(at, 3.0, stroke);
        if self.drag.is_some() || self.wheel.is_scaling() {
            // Over the top of the circle, or the map's if that's out of view.
            let top = (at.y - radius - 4.0).max(view.rect.top() + 20.0);
            painter.text(
                Pos2::new(at.x, top),
                egui::Align2::CENTER_BOTTOM,
                format!("{:.1} cells", self.range),
                egui::FontId::proportional(13.0),
                Color32::WHITE,
            );
        }
    }

    fn place(&self, t: &mut Target, position: Vec2) -> Changed {
        let Some(texture) = self.chosen.clone() else {
            return Changed::default();
        };
        let mut b = EditBuilder::new(t.doc, t.level, "Place light");
        let placed = b.add(Element::Light(Light {
            id: 0,
            position,
            rotation: self.rotation,
            range: self.range,
            intensity: self.intensity,
            color: self.color,
            texture,
            shadows: self.shadows,
            height: Default::default(),
        }));
        let edit = b.finish();
        *t.selection = [placed].into_iter().collect();
        t.commit(edit)
    }

    /// Makes the light at `p` the one to place, as it is.
    fn pick_up(&mut self, t: &Target, p: Vec2, reach: f32) {
        let Some(id) = light_at(t, p, reach) else {
            return;
        };
        if let Some(l) = t.level().lights.iter().find(|l| l.id == id) {
            self.match_to(l);
        }
    }

    /// Sets the next light to be as `l` is.
    pub fn match_to(&mut self, l: &Light) {
        self.chosen = Some(l.texture.clone());
        self.range = l.range;
        self.intensity = l.intensity;
        self.color = l.color;
        self.rotation = l.rotation.rem_euclid(std::f32::consts::TAU);
        self.shadows = l.shadows;
        self.browser.reveal();
    }
}

/// The topmost light whose icon is at `p`.
fn light_at(t: &Target, p: Vec2, reach: f32) -> Option<mappie_doc::ElementId> {
    let mut lights = t.level().lights.iter().rev();
    lights
        .find(|l| l.position.distance(p) <= reach)
        .map(|l| l.id)
}

/// A vertex tint that adds `color` to the map: light textures are white
/// glows on black, and alpha 0 makes egui add them instead of covering it.
fn glow(color: Color) -> Color32 {
    let [r, g, b] = [color.r, color.g, color.b].map(|c| (c as f32 * PREVIEW_STRENGTH) as u8);
    Color32::from_rgba_premultiplied(r, g, b, 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_drags_keep_the_range_and_long_ones_stop_at_the_limit() {
        let mut tool = LightTool::default();
        tool.set_range_from(0.1);
        assert_eq!(tool.range, 5.0);
        tool.set_range_from(7.5);
        assert_eq!(tool.range, 7.5);
        tool.set_range_from(500.0);
        assert_eq!(tool.range, MAX_RANGE);
    }

    #[test]
    fn the_wheel_steps_the_range_by_whole_cells_within_its_limits() {
        let mut tool = LightTool::default();
        let mut step = |from: f32, cells: f32| {
            tool.range = from;
            tool.step_range(cells);
            tool.range
        };
        assert_eq!(step(5.0, 1.0), 6.0);
        assert_eq!(step(5.0, -3.0), 2.0);
        assert_eq!(step(5.5, 1.0), 6.5);
        assert_eq!(step(2.0, -5.0), 1.0);
        assert_eq!(step(39.5, 1.0), MAX_RANGE);
        // Already shorter than the wheel goes, it isn't made longer.
        assert_eq!(step(0.5, -1.0), 0.5);
    }

    #[test]
    fn the_preview_adds_light() {
        let c = glow(Color::rgba(255, 100, 0, 255));
        assert_eq!(c.a(), 0);
        assert_eq!((c.r(), c.g(), c.b()), (153, 60, 0));
    }
}
