//! The water tool: paint water anywhere. It's drawn by Mappie's own shader,
//! deep in the middle and shallow towards the shore, so it needs no assets.
//!
//! Brush modes paint, erase or smooth the water; the shape mode fills a
//! drawn shape (the room tool's drawing) and cuts it out with Alt.
//! Right-dragging, or Alt, does the opposite of the brush.

use eframe::egui::{self, Color32, Sense};
use mappie_doc::area::{Mask, StrokeMode};
use mappie_doc::water::{Style, WaterChange};
use mappie_doc::{Color, Grid, Level, Water};

use crate::brush::{self, AreaBrush, Change, Job, Painted};
use crate::select::{ACCENT, Changed, Target};
use crate::theme::{self, icon};
use crate::viewport::View;

/// The ground the style swatches show water over.
const SWATCH_GROUND: [f32; 3] = [0.77, 0.68, 0.48];

/// The groups of settings that fold away under the water's.
pub const FOAM: &str = "Foam";
pub const WET_SHORE: &str = "Wet shore";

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

impl Painted for Water {
    /// Water is all one mask.
    type Part = ();
    const AREA: () = ();

    fn on(level: &mut Level) -> &mut Option<Self> {
        &mut level.water
    }

    fn mask(&self, (): ()) -> &Mask {
        &self.area
    }

    fn mask_mut(&mut self, (): ()) -> &mut Mask {
        &mut self.area
    }

    fn fits(&self, grid: &Grid) -> bool {
        self.area.fits(grid)
    }

    fn fit(&mut self, grid: &Grid) {
        Water::fit(self, grid);
    }

    fn commit(t: &mut Target, label: &str, change: Change<Self>) -> Changed {
        let change = match change {
            Change::Replaced { before, after } => WaterChange::Replaced { before, after },
            Change::Painted { change, .. } => WaterChange::Painted(change),
        };
        t.commit_water(label, change)
    }
}

pub struct WaterTool {
    pub mode: Mode,
    /// The look new water gets.
    pub style: Style,
    brush: AreaBrush<Water>,
}

impl Default for WaterTool {
    fn default() -> Self {
        Self {
            mode: Mode::Paint,
            style: Style::POND,
            brush: AreaBrush::default(),
        }
    }
}

impl WaterTool {
    /// A stroke is being painted.
    pub fn is_busy(&self) -> bool {
        self.brush.is_busy()
    }

    /// Forgets what's in progress, because the map it was on has gone.
    pub fn cancel(&mut self) {
        self.brush.cancel();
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
        if brush::mode_buttons(ui, &MODES, &mut self.mode) {
            self.brush.cancel_shape();
        }
        self.brush
            .options_ui(ui, "water brush", self.mode == Mode::Shape);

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
            ui.label("Ripples").on_hover_text(
                "How lively the surface is. The Water effects on the Global page \
                     set how it bends and gathers light.",
            );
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

        // The edges are set once, if at all, so they fold away.
        let off = |on: bool| if on { "" } else { "off" };
        theme::fold(ui, FOAM, off(w.foam), false, |ui| {
            theme::form(ui, "water foam", |ui| {
                let name = ui.label("Foam");
                if ui
                    .checkbox(&mut w.foam, "")
                    .labelled_by(name.id)
                    .on_hover_text("A broken line of foam along the shore")
                    .changed()
                {
                    label = Some("Change water foam");
                    merge = false;
                }
                ui.end_row();
                if !w.foam {
                    return;
                }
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
        });
        theme::fold(ui, WET_SHORE, off(w.wet_edge), false, |ui| {
            theme::form(ui, "water wet edge", |ui| {
                let name = ui.label("Wet shore");
                if ui
                    .checkbox(&mut w.wet_edge, "")
                    .labelled_by(name.id)
                    .on_hover_text("Darken the ground just outside the water")
                    .changed()
                {
                    label = Some("Change wet shore");
                    merge = false;
                }
                ui.end_row();
                if !w.wet_edge {
                    return;
                }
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
        });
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
        let (mode, style) = (self.mode, self.style);
        let job = Job {
            shape: mode == Mode::Shape,
            start: &|opposite| {
                let stroke = match mode {
                    Mode::Smooth if !opposite => StrokeMode::Smooth,
                    _ if (mode == Mode::Erase) != opposite => StrokeMode::Erase,
                    _ => StrokeMode::Paint,
                };
                ((), stroke)
            },
            make: &|grid| style.apply(Water::new(grid)),
            stroke: &|(), stroke| match stroke {
                StrokeMode::Smooth => "Smooth water",
                StrokeMode::Erase => "Erase water",
                StrokeMode::Paint => "Paint water",
            },
            fill: ["Fill water", "Cut water"],
            ring: None,
        };
        self.brush.ui(ui, response, view, panning, t, &job)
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
