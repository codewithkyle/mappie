//! The water tool: paint water anywhere. It's drawn by Mappie's own shader,
//! deep in the middle and shallow towards the shore, so it needs no assets.
//!
//! Brush modes paint, erase or smooth the water; the shape mode fills a
//! drawn shape (the room tool's drawing) and cuts it out with Alt.
//! Right-dragging, or Alt, does the opposite of the brush.

use eframe::egui::{self, Color32, CursorIcon, Key, Modifiers, Sense};
use glam::Vec2;
use mappie_doc::area::{MaskChange, Stroke, StrokeMode};
use mappie_doc::terrain::Brush;
use mappie_doc::water::{Style, WaterChange};
use mappie_doc::{Color, Water};

use crate::line;
use crate::polygon::Polygon;
use crate::select::{ACCENT, Changed, Target};
use crate::theme::{self, icon};
use crate::viewport::View;

const CUT: Color32 = Color32::from_rgb(255, 96, 80);
/// Radius limits, in cells.
const MIN_RADIUS: f32 = 0.25;
const MAX_RADIUS: f32 = 20.0;
/// What one press of [ or ] changes the radius by.
const RADIUS_STEP: f32 = 1.25;
/// The ground the style swatches show water over.
const SWATCH_GROUND: [f32; 3] = [0.77, 0.68, 0.48];

/// What the tool does on the map.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Paint,
    Erase,
    Smooth,
    /// Fill a drawn shape.
    Shape,
}

const MODES: [(Mode, &str, &str, &str); 4] = [
    (
        Mode::Paint,
        icon::PAINT_BRUSH,
        "Paint",
        "Paint water. Right-drag or hold Alt to erase.",
    ),
    (Mode::Erase, icon::ERASER, "Erase", "Erase water"),
    (
        Mode::Smooth,
        icon::DROP,
        "Smooth",
        "Round off the shore where you brush",
    ),
    (
        Mode::Shape,
        icon::POLYGON,
        "Shape",
        "Fill a shape: drag a rectangle or click corners. Hold Alt when finishing to cut it out.",
    ),
];

/// A brush stroke in progress.
struct Painting {
    stroke: Stroke,
    erasing: bool,
    /// Where the brush last was.
    last: Vec2,
    /// The water as it was, if the stroke had to make it (or make it fit
    /// the map) first; undo then puts all of it back.
    before: Option<Option<Water>>,
}

pub struct WaterTool {
    pub mode: Mode,
    /// In cells.
    pub radius: f32,
    pub softness: f32,
    /// Snap shape corners to half cells.
    pub snap: bool,
    /// The look new water gets.
    pub style: Style,
    painting: Option<Painting>,
    shape: Polygon,
}

impl Default for WaterTool {
    fn default() -> Self {
        Self {
            mode: Mode::Paint,
            radius: 1.5,
            softness: 0.3,
            snap: true,
            style: Style::POND,
            painting: None,
            shape: Polygon::default(),
        }
    }
}

impl WaterTool {
    /// A stroke is being painted.
    pub fn is_busy(&self) -> bool {
        self.painting.is_some()
    }

    /// Forgets what's in progress, because the map it was on has gone.
    pub fn cancel(&mut self) {
        self.painting = None;
        self.shape.cancel();
    }

    /// The ready-made looks. Choosing one changes the level's water, if it
    /// has some; returns it changed.
    pub fn assets_ui(&mut self, ui: &mut egui::Ui, water: Option<&Water>) -> Option<Water> {
        let water = water.filter(|w| !w.is_empty());
        ui.strong("Looks");
        ui.weak("Drawn by Mappie, so no packs are needed. Fine-tune the colours in Properties.");
        ui.add_space(4.0);
        let mut chosen = None;
        let width = ui.available_width();
        let columns = ((width / 120.0).floor() as usize).max(1);
        let size = egui::vec2((width - 6.0 * (columns - 1) as f32) / columns as f32, 64.0);
        egui::Grid::new("water styles")
            .spacing([6.0, 6.0])
            .show(ui, |ui| {
                for (i, style) in Style::ALL.iter().enumerate() {
                    let on = water.map_or(self.style == *style, |w| style.matches(w));
                    if swatch(ui, style, size, on).clicked() {
                        chosen = Some(*style);
                    }
                    if (i + 1) % columns == 0 {
                        ui.end_row();
                    }
                }
            });
        let style = chosen?;
        self.style = style;
        water.map(|w| style.apply(w.clone()))
    }

    /// The brush, then the level's water's settings. Returns the water
    /// changed (or gone), what to call that, and whether it continues the
    /// last change (a slider or colour being dragged).
    pub fn options_ui(
        &mut self,
        ui: &mut egui::Ui,
        water: Option<&Water>,
    ) -> Option<(Option<Water>, &'static str, bool)> {
        theme::section(ui, "Brush");
        ui.horizontal_wrapped(|ui| {
            for (mode, glyph, name, about) in MODES {
                let on = self.mode == mode;
                let button = egui::Button::selectable(on, format!("{glyph} {name}"));
                if ui.add(button).on_hover_text(about).clicked() {
                    self.mode = mode;
                    self.shape.cancel();
                }
            }
        });
        if self.mode == Mode::Shape {
            ui.checkbox(&mut self.snap, "Snap to grid")
                .on_hover_text("Snap corners to half grid cells. Hold Ctrl to invert.");
        } else {
            theme::form(ui, "water brush", |ui| {
                ui.label("Radius");
                ui.add(
                    egui::Slider::new(&mut self.radius, MIN_RADIUS..=MAX_RADIUS)
                        .logarithmic(true)
                        .max_decimals(2),
                );
                ui.end_row();
                ui.label("Softness")
                    .on_hover_text("How much of the brush fades out towards its edge");
                ui.add(egui::Slider::new(&mut self.softness, 0.0..=1.0).max_decimals(2));
                ui.end_row();
            });
        }

        theme::section(ui, "Water");
        let Some(water) = water.filter(|w| !w.is_empty()) else {
            ui.weak("This level has no water yet. Paint some on the map.");
            return None;
        };
        let mut w = water.clone();
        let mut label = None;
        let mut merge = true;
        let alpha = "The colour's opacity is how much it hides what's beneath";
        theme::form(ui, "water settings", |ui| {
            ui.label("Deep").on_hover_text(alpha);
            if color_ui(ui, &mut w.deep_color) {
                label = Some("Change deep water colour");
            }
            ui.end_row();
            ui.label("Shallow").on_hover_text(alpha);
            if color_ui(ui, &mut w.shallow_color) {
                label = Some("Change shallow water colour");
            }
            ui.end_row();
            ui.label("Depth")
                .on_hover_text("How far from the shore it takes to become deep, in cells");
            if ui
                .add(egui::Slider::new(&mut w.depth, 0.0..=10.0).max_decimals(2))
                .changed()
            {
                label = Some("Change water depth");
            }
            ui.end_row();
            ui.label("Ripples")
                .on_hover_text("Ripples on the surface and light on the bottom");
            if ui
                .add(egui::Slider::new(&mut w.ripples, 0.0..=1.0).max_decimals(2))
                .changed()
            {
                label = Some("Change water ripples");
            }
            ui.end_row();
            ui.label("Shine")
                .on_hover_text("How much light the water throws onto what's around it");
            if ui
                .add(egui::Slider::new(&mut w.shine, 0.0..=1.0).max_decimals(2))
                .changed()
            {
                label = Some("Change water shine");
            }
            ui.end_row();
        });

        ui.add_space(4.0);
        if ui
            .checkbox(&mut w.foam, "Foam")
            .on_hover_text("A broken line of foam along the shore")
            .changed()
        {
            label = Some("Change water foam");
            merge = false;
        }
        if w.foam {
            theme::form(ui, "water foam", |ui| {
                ui.label("Colour");
                if color_ui(ui, &mut w.foam_color) {
                    label = Some("Change foam colour");
                }
                ui.end_row();
                ui.label("Width").on_hover_text("In cells");
                if ui
                    .add(egui::Slider::new(&mut w.foam_width, 0.02..=1.0).max_decimals(2))
                    .changed()
                {
                    label = Some("Change foam width");
                }
                ui.end_row();
            });
        }
        if ui
            .checkbox(&mut w.wet_edge, "Wet shore")
            .on_hover_text("Darken the ground just outside the water")
            .changed()
        {
            label = Some("Change wet shore");
            merge = false;
        }
        if w.wet_edge {
            theme::form(ui, "water wet edge", |ui| {
                ui.label("Colour");
                if color_ui(ui, &mut w.wet_color) {
                    label = Some("Change wet shore colour");
                }
                ui.end_row();
                ui.label("Width").on_hover_text("In cells");
                if ui
                    .add(egui::Slider::new(&mut w.wet_width, 0.05..=3.0).max_decimals(2))
                    .changed()
                {
                    label = Some("Change wet shore width");
                }
                ui.end_row();
            });
        }
        ui.add_space(4.0);
        if ui.button(format!("{} Remove water", icon::TRASH)).clicked() {
            return Some((None, "Remove water", false));
        }
        label.map(|l| (Some(w), l, merge))
    }

    /// Handles painting and shows the brush.
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        response: &egui::Response,
        view: &View,
        panning: bool,
        t: &mut Target,
    ) -> Changed {
        let mut changed = Changed::default();
        if !panning && !ui.ctx().egui_wants_keyboard_input() {
            changed.merge(self.keyboard(ui, t));
        }
        if self.mode == Mode::Shape {
            let cut = ui.input(|i| i.modifiers.alt);
            let step = line::step(ui, self.snap, t.doc.grid.cell_size);
            let finished = self.shape.update(ui, response, view, panning, step);
            self.shape.paint(
                ui,
                response,
                view,
                panning,
                step,
                if cut { CUT } else { ACCENT },
            );
            if let Some(shape) = finished {
                changed.merge(self.fill(t, &shape, !cut));
            }
            return changed;
        }

        let (alt, pressed, secondary, down) = ui.input(|i| {
            (
                i.modifiers.alt,
                i.pointer.primary_pressed(),
                i.pointer.secondary_pressed(),
                i.pointer.primary_down() || i.pointer.secondary_down(),
            )
        });
        let pointer = ui
            .input(|i| i.pointer.latest_pos())
            .map(|p| view.to_world(p));
        let hovered = response.hovered() && !panning;
        let opposite = alt || secondary;
        if (pressed || secondary)
            && hovered
            && self.painting.is_none()
            && let Some(p) = pointer
        {
            self.begin(t, p, opposite);
        }
        let cell = t.doc.grid.cell_size;
        let brush = Brush {
            radius: self.radius * cell,
            strength: 1.0,
            softness: self.softness,
        };
        let level = t.level;
        if let Some(painting) = &mut self.painting
            && let Some(water) = &mut t.doc.levels[level].water
            && let Some(p) = pointer
        {
            if painting
                .stroke
                .paint(&mut water.area, painting.last, p, &brush)
                .is_some()
            {
                changed.geometry = true;
            }
            painting.last = p;
        }
        if !down {
            changed.merge(self.finish(t));
        }

        if hovered {
            ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
        }
        if let Some(p) = pointer.filter(|_| hovered || self.is_busy()) {
            let erasing = self
                .painting
                .as_ref()
                .map_or(self.erasing_now(opposite), |p| p.erasing);
            paint_brush(ui, view, p, &brush, erasing);
        }
        changed
    }

    /// Whether the brush takes away, given whether its opposite is held.
    fn erasing_now(&self, opposite: bool) -> bool {
        (self.mode == Mode::Erase) != opposite
    }

    fn keyboard(&mut self, ui: &egui::Ui, t: &mut Target) -> Changed {
        let key = |k: Key| ui.input_mut(|i| i.consume_key(Modifiers::NONE, k));
        if key(Key::OpenBracket) {
            self.radius = (self.radius / RADIUS_STEP).max(MIN_RADIUS);
        }
        if key(Key::CloseBracket) {
            self.radius = (self.radius * RADIUS_STEP).min(MAX_RADIUS);
        }
        if self.is_busy() && key(Key::Escape) {
            return self.abandon(t);
        }
        Changed::default()
    }

    /// Starts a stroke at `p`, making the water first if there isn't any.
    fn begin(&mut self, t: &mut Target, p: Vec2, opposite: bool) {
        let mode = match self.mode {
            Mode::Smooth if !opposite => StrokeMode::Smooth,
            _ if self.erasing_now(opposite) => StrokeMode::Erase,
            _ => StrokeMode::Paint,
        };
        let before = self.prepare(t);
        let cell = t.doc.grid.cell_size;
        let Some(water) = &t.doc.levels[t.level].water else {
            return;
        };
        self.painting = Some(Painting {
            stroke: Stroke::begin(&water.area, cell, mode),
            erasing: mode == StrokeMode::Erase,
            last: p,
            before,
        });
    }

    /// Makes sure the level has water that fits the map. Returns the water
    /// as it was if it had to change it.
    fn prepare(&self, t: &mut Target) -> Option<Option<Water>> {
        let grid = t.doc.grid.clone();
        let level = &mut t.doc.levels[t.level];
        match &mut level.water {
            Some(w) if w.area.fits(&grid) => None,
            Some(w) => {
                let old = w.clone();
                w.fit(&grid);
                Some(Some(old))
            }
            None => {
                level.water = Some(self.style.apply(Water::new(&grid)));
                Some(None)
            }
        }
    }

    /// Ends the stroke as one undo step.
    fn finish(&mut self, t: &mut Target) -> Changed {
        let Some(painting) = self.painting.take() else {
            return Changed::default();
        };
        let label = if self.mode == Mode::Smooth {
            "Smooth water"
        } else if painting.erasing {
            "Erase water"
        } else {
            "Paint water"
        };
        let level = t.level;
        let Some(water) = &t.doc.levels[level].water else {
            return Changed::default();
        };
        let painted = painting.stroke.finish(&water.area);
        let change = match painting.before {
            Some(before) if painted.is_some() => WaterChange::Replaced {
                before,
                after: Some(water.clone()),
            },
            Some(before) => {
                // Nothing was painted, so take back making the water.
                t.doc.levels[level].water = before;
                return Changed::default();
            }
            None => match painted {
                Some(change) => WaterChange::Painted(change),
                None => return Changed::default(),
            },
        };
        t.commit_water(label, change)
    }

    /// Takes back the stroke being painted.
    fn abandon(&mut self, t: &mut Target) -> Changed {
        let Some(painting) = self.painting.take() else {
            return Changed::default();
        };
        let level = &mut t.doc.levels[t.level];
        match painting.before {
            Some(before) => level.water = before,
            None => {
                if let Some(water) = &mut level.water {
                    painting.stroke.cancel(&mut water.area);
                }
            }
        }
        Changed {
            geometry: true,
            ..Changed::default()
        }
    }

    /// Fills `shape` with water, or cuts it out if `inside` is false.
    fn fill(&mut self, t: &mut Target, shape: &[Vec2], inside: bool) -> Changed {
        let before = self.prepare(t);
        let cell = t.doc.grid.cell_size;
        let level = t.level;
        let Some(water) = &mut t.doc.levels[level].water else {
            return Changed::default();
        };
        let old = water.area.clone();
        let region = water.area.fill(&[shape.to_vec()], inside, cell);
        let label = if inside { "Fill water" } else { "Cut water" };
        let change = match (before, region) {
            (Some(before), Some(_)) => WaterChange::Replaced {
                before,
                after: Some(water.clone()),
            },
            (Some(before), None) => {
                t.doc.levels[level].water = before;
                return Changed::default();
            }
            (None, Some(region)) => match MaskChange::between(&old, &water.area, region) {
                Some(change) => WaterChange::Painted(change),
                None => return Changed::default(),
            },
            (None, None) => return Changed::default(),
        };
        t.commit_water(label, change)
    }
}

/// A ring at the brush's edge, and one where it starts to fade.
fn paint_brush(ui: &egui::Ui, view: &View, p: Vec2, brush: &Brush, erasing: bool) {
    let color = if erasing { CUT } else { ACCENT };
    let painter = ui.painter_at(view.rect);
    let at = view.to_screen(p);
    let radius = brush.radius / view.world_per_point();
    painter.circle_stroke(at, radius, egui::Stroke::new(1.5, color));
    if brush.softness > 0.0 {
        let inner = radius * (1.0 - brush.softness);
        painter.circle_stroke(at, inner, egui::Stroke::new(1.0, color.gamma_multiply(0.5)));
    }
}

/// A style's button: its water from shallow (left) to deep (right) over
/// sandy ground, with its name.
fn swatch(ui: &mut egui::Ui, style: &Style, size: egui::Vec2, on: bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, style.name));
    let painter = ui.painter_at(rect);
    let over = |c: Color, a: f32| {
        let [r, g, b, alpha] = c.to_f32();
        let alpha = alpha * a;
        let mix = |w: f32, g: f32| ((w * alpha + g * (1.0 - alpha)) * 255.0).round() as u8;
        Color32::from_rgb(
            mix(r, SWATCH_GROUND[0]),
            mix(g, SWATCH_GROUND[1]),
            mix(b, SWATCH_GROUND[2]),
        )
    };
    let band = rect.shrink(1.0);
    let steps = 16;
    for i in 0..steps {
        let t = i as f32 / (steps - 1) as f32;
        let x0 = band.left() + band.width() * i as f32 / steps as f32;
        let x1 = band.left() + band.width() * (i + 1) as f32 / steps as f32 + 0.5;
        let c = lerp(style.shallow, style.deep, t);
        let r = egui::Rect::from_x_y_ranges(x0..=x1, band.y_range());
        painter.rect_filled(r, 0.0, over(c, 1.0));
    }
    // The foam and wet ground along the left edge.
    let edge = egui::Rect::from_x_y_ranges(band.left()..=band.left() + 3.0, band.y_range());
    painter.rect_filled(edge, 0.0, over(style.foam, 0.8));
    let name = egui::Rect::from_x_y_ranges(band.x_range(), band.bottom() - 18.0..=band.bottom());
    painter.rect_filled(name, 0.0, Color32::from_black_alpha(140));
    painter.text(
        name.center(),
        egui::Align2::CENTER_CENTER,
        style.name,
        egui::FontId::proportional(12.0),
        Color32::WHITE,
    );
    let stroke = if on {
        egui::Stroke::new(2.0, ACCENT)
    } else if response.hovered() {
        egui::Stroke::new(1.0, ui.visuals().widgets.hovered.fg_stroke.color)
    } else {
        egui::Stroke::new(1.0, ui.visuals().widgets.noninteractive.bg_stroke.color)
    };
    painter.rect_stroke(rect, 2.0, stroke, egui::StrokeKind::Inside);
    response
}

fn lerp(a: Color, b: Color, t: f32) -> Color {
    let (a, b) = (a.to_f32(), b.to_f32());
    let c = |i: usize| ((a[i] + (b[i] - a[i]) * t) * 255.0).round() as u8;
    Color::rgba(c(0), c(1), c(2), c(3))
}

/// A colour button with opacity. Returns whether it changed.
fn color_ui(ui: &mut egui::Ui, color: &mut Color) -> bool {
    let mut rgba = [color.r, color.g, color.b, color.a];
    let changed = ui.color_edit_button_srgba_unmultiplied(&mut rgba).changed();
    if changed {
        *color = Color::rgba(rgba[0], rgba[1], rgba[2], rgba[3]);
    }
    changed
}
