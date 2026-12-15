//! The smoke tool: paint smoke, fog, haze or dust over the map, or lay it
//! over the whole of it. It's drawn by Mappie's own shader, so it needs no
//! assets.
//!
//! Brush modes paint or erase it, as thickly as the brush is strong; the
//! shape mode fills a drawn shape (the room tool's drawing) and cuts it out
//! with Alt. Right-dragging, or Alt, does the opposite of the brush.

use eframe::egui::{self, Color32, Sense};
use mappie_doc::area::{Mask, StrokeMode};
use mappie_doc::smoke::{MAX_EDGE, SmokeChange, Style};
use mappie_doc::{Color, Grid, Level, Smoke};

use crate::brush::{self, AreaBrush, Change, Job, Painted};
use crate::panels::MAX_SHUFFLED_SEED;
use crate::select::{ACCENT, Changed, Target};
use crate::theme::{self, icon};
use crate::viewport::View;

/// The ground the style swatches show smoke over.
const SWATCH_GROUND: [f32; 3] = [0.30, 0.34, 0.24];

/// The groups of settings that fold away under the smoke's.
pub const WIND: &str = "Wind";
pub const PATTERN: &str = "Billow pattern";

/// What the tool does on the map.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Paint,
    Erase,
    /// Fill a drawn shape.
    Shape,
}

const MODES: [(Mode, &str, &str, &str); 3] = [
    (
        Mode::Paint,
        icon::PAINT_BRUSH,
        "Paint",
        "Paint smoke. Right-drag or hold Alt to erase.",
    ),
    (Mode::Erase, icon::ERASER, "Erase", "Erase smoke"),
    (
        Mode::Shape,
        icon::POLYGON,
        "Shape",
        "Fill a shape: drag a rectangle or click corners. Hold Alt when finishing to cut it out.",
    ),
];

impl Painted for Smoke {
    /// Smoke is all one mask.
    type Part = ();
    const AREA: () = ();
    const THIN: bool = true;

    fn on(level: &mut Level) -> &mut Option<Self> {
        &mut level.smoke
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
        Smoke::fit(self, grid);
    }

    fn commit(t: &mut Target, label: &str, change: Change<Self>) -> Changed {
        let change = match change {
            Change::Replaced { before, after } => SmokeChange::Replaced { before, after },
            Change::Painted { change, .. } => SmokeChange::Painted(change),
        };
        t.commit_smoke(label, change)
    }
}

pub struct SmokeTool {
    pub mode: Mode,
    /// The look new smoke gets.
    pub style: Style,
    pub(crate) brush: AreaBrush<Smoke>,
}

impl Default for SmokeTool {
    fn default() -> Self {
        Self {
            mode: Mode::Paint,
            style: Style::SMOKE,
            // Wide and soft, as smoke is.
            brush: AreaBrush::new(2.0, 0.7),
        }
    }
}

impl SmokeTool {
    /// A stroke is being painted.
    pub fn is_busy(&self) -> bool {
        self.brush.is_busy()
    }

    /// Forgets what's in progress, because the map it was on has gone.
    pub fn cancel(&mut self) {
        self.brush.cancel();
    }

    /// The ready-made looks. Choosing one changes the level's smoke, if it
    /// has some; returns it changed.
    pub fn assets_ui(&mut self, ui: &mut egui::Ui, smoke: Option<&Smoke>) -> Option<Smoke> {
        let smoke = smoke.filter(|s| !s.is_empty());
        ui.strong("Looks");
        ui.weak("Drawn by Mappie, so no packs are needed. Fine-tune them in Properties.");
        ui.add_space(4.0);
        let mut chosen = None;
        let width = ui.available_width();
        let columns = ((width / 120.0).floor() as usize).max(1);
        let size = egui::vec2((width - 6.0 * (columns - 1) as f32) / columns as f32, 64.0);
        egui::Grid::new("smoke styles")
            .spacing([6.0, 6.0])
            .show(ui, |ui| {
                for (i, style) in Style::ALL.iter().enumerate() {
                    let on = smoke.map_or(self.style == *style, |s| style.matches(s));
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
        smoke.map(|s| style.apply(s.clone()))
    }

    /// The brush, then the settings of the level's smoke, on a map of
    /// `grid`. Returns the smoke changed (or gone), what to call that, and
    /// whether it continues the last change (a slider being dragged).
    pub fn options_ui(
        &mut self,
        ui: &mut egui::Ui,
        smoke: Option<&Smoke>,
        grid: &Grid,
    ) -> Option<(Option<Smoke>, &'static str, bool)> {
        theme::section(ui, "Brush");
        if brush::mode_buttons(ui, &MODES, &mut self.mode) {
            self.brush.cancel_shape();
        }
        self.brush
            .options_ui(ui, "smoke brush", self.mode == Mode::Shape);

        theme::section(ui, "Smoke");
        let there = smoke.is_some();
        if !there {
            ui.weak("This level has none yet. Paint some on the map, or cover all of it here.");
        }
        // With none there, the whole map's slider makes some.
        let mut s = smoke
            .cloned()
            .unwrap_or_else(|| self.style.apply(Smoke::new(grid)));
        let mut label = None;
        let mut merge = true;
        theme::form(ui, "smoke settings", |ui| {
            let mut slider = |ui: &mut egui::Ui, name, tip, value, range, label_, log: bool| {
                let l = ui.label(name).on_hover_text(tip);
                let slider = egui::Slider::new(value, range)
                    .logarithmic(log)
                    .max_decimals(2);
                if ui.add(slider).labelled_by(l.id).changed() {
                    label = Some(label_);
                }
                ui.end_row();
            };
            slider(
                ui,
                "Whole map",
                "How much lies over all of the map, wherever it's painted",
                &mut s.everywhere,
                0.0..=1.0,
                "Change smoke over the map",
                false,
            );
            if !there {
                return;
            }
            slider(
                ui,
                "Thickness",
                "How much of what's beneath it hides where there's most of it",
                &mut s.thickness,
                0.05..=1.0,
                "Change smoke thickness",
                false,
            );
            slider(
                ui,
                "Billows",
                "0 for an even haze, 1 for separate billows and wisps",
                &mut s.patchiness,
                0.0..=1.0,
                "Change smoke billows",
                false,
            );
            slider(
                ui,
                "Size",
                "How big the billows are, in cells",
                &mut s.size,
                0.5..=32.0,
                "Change smoke size",
                true,
            );
            slider(
                ui,
                "Soft edge",
                "How far it takes to fade out where the paint ends, in cells",
                &mut s.edge,
                0.0..=MAX_EDGE,
                "Change smoke edge",
                false,
            );
            ui.label("Colour")
                .on_hover_text("Its colour in full light. The light where it is lights it.");
            if theme::color_button(ui, &mut s.color).changed() {
                label = Some("Change smoke colour");
            }
            ui.end_row();
        });
        if !there {
            // Back at nothing, there's still nothing to keep.
            return label.filter(|_| !s.is_empty()).map(|l| (Some(s), l, merge));
        }

        theme::fold(ui, WIND, "", false, |ui| {
            theme::form(ui, "smoke wind", |ui| {
                let name = ui
                    .label("Blows to")
                    .on_hover_text("0° is the top of the map, 90° its right");
                ui.horizontal(|ui| {
                    let dial = theme::dial(ui, &mut s.wind, "Wind direction");
                    let number = ui
                        .add(
                            egui::DragValue::new(&mut s.wind)
                                .range(0.0..=360.0)
                                .speed(1.0)
                                .max_decimals(0)
                                .suffix("°"),
                        )
                        .labelled_by(name.id);
                    if dial.changed() || number.changed() {
                        label = Some("Change wind");
                    }
                });
                ui.end_row();
                let name = ui
                    .label("Streaks")
                    .on_hover_text("How far the wind draws it out, from round billows to streaks");
                if ui
                    .add(egui::Slider::new(&mut s.streaks, 0.0..=1.0).max_decimals(2))
                    .labelled_by(name.id)
                    .changed()
                {
                    label = Some("Change smoke streaks");
                }
                ui.end_row();
                let name = ui.label("Drift").on_hover_text(
                    "How fast it moves, in cells a second, with View > Moving Water and \
                     Smoke on. Exports hold still.",
                );
                if ui
                    .add(egui::Slider::new(&mut s.drift, 0.0..=3.0).max_decimals(2))
                    .labelled_by(name.id)
                    .changed()
                {
                    label = Some("Change smoke drift");
                }
                ui.end_row();
            });
        });
        theme::fold(ui, PATTERN, "", false, |ui| {
            theme::form(ui, "smoke pattern", |ui| {
                let name = ui.label("Seed").on_hover_text(
                    "Each number scatters the billows differently, and always the same way",
                );
                ui.horizontal(|ui| {
                    if ui
                        .add(egui::DragValue::new(&mut s.seed).speed(0.2))
                        .labelled_by(name.id)
                        .changed()
                    {
                        label = Some("Change smoke seed");
                    }
                    if theme::icon_button(ui, icon::SHUFFLE, false, true, "New billows")
                        .on_hover_text("New billows, from a seed picked at random")
                        .clicked()
                    {
                        s.seed = fastrand::u32(0..=MAX_SHUFFLED_SEED);
                        label = Some("Change smoke seed");
                        merge = false;
                    }
                });
                ui.end_row();
                for (name, value, tip) in [
                    (
                        "Offset X",
                        &mut s.offset.x,
                        "Moves the billows right, in cells (below 0, left). What's painted stays.",
                    ),
                    (
                        "Offset Y",
                        &mut s.offset.y,
                        "Moves the billows down, in cells (below 0, up). What's painted stays.",
                    ),
                ] {
                    let name = ui.label(name).on_hover_text(tip);
                    if ui
                        .add(egui::DragValue::new(value).speed(0.05).max_decimals(2))
                        .labelled_by(name.id)
                        .changed()
                    {
                        label = Some("Move smoke billows");
                    }
                    ui.end_row();
                }
            });
        });
        ui.add_space(4.0);
        if ui.button(format!("{} Remove smoke", icon::TRASH)).clicked() {
            return Some((None, "Remove smoke", false));
        }
        label.map(|l| (Some(s), l, merge))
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
                let erase = (mode == Mode::Erase) != opposite;
                let stroke = if erase {
                    StrokeMode::Erase
                } else {
                    StrokeMode::Paint
                };
                ((), stroke)
            },
            make: &|grid| style.apply(Smoke::new(grid)),
            stroke: &|(), stroke| match stroke {
                StrokeMode::Erase => "Erase smoke",
                _ => "Paint smoke",
            },
            fill: ["Fill smoke", "Cut smoke"],
            ring: None,
        };
        self.brush.ui(ui, response, view, panning, t, &job)
    }
}

/// A style's button: it thickening from left to right over mossy ground,
/// with its name.
fn swatch(ui: &mut egui::Ui, style: &Style, size: egui::Vec2, on: bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, style.name));
    let painter = ui.painter_at(rect);
    let over = |c: Color, a: f32| {
        let [r, g, b, _] = c.to_f32();
        let mix = |s: f32, g: f32| ((s * a + g * (1.0 - a)) * 255.0).round() as u8;
        Color32::from_rgb(
            mix(r, SWATCH_GROUND[0]),
            mix(g, SWATCH_GROUND[1]),
            mix(b, SWATCH_GROUND[2]),
        )
    };
    let band = rect.shrink(1.0);
    let steps = 24;
    for i in 0..steps {
        let t = i as f32 / (steps - 1) as f32;
        let x0 = band.left() + band.width() * i as f32 / steps as f32;
        let x1 = band.left() + band.width() * (i + 1) as f32 / steps as f32 + 0.5;
        let amount = t * t * (3.0 - 2.0 * t) * style.thickness;
        let r = egui::Rect::from_x_y_ranges(x0..=x1, band.y_range());
        painter.rect_filled(r, 0.0, over(style.color, amount));
    }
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
