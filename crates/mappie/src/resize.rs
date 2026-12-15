//! Adding cells to, or taking them off, each side of the map.

use eframe::egui::{self, Align, Color32, Layout, RichText, Sense, Stroke};
use mappie_doc::Grid;
use mappie_doc::edit::Kind;
use mappie_doc::resize::Margins;

use crate::app::App;
use crate::new_map::{MAX_SIDE, MIN_SIDE};
use crate::theme::{self, icon};

/// How wide each side's controls are, and how big the picture between them is.
const STEPPER: f32 = 118.0;
const PICTURE: f32 = 136.0;
const WIDTH: f32 = STEPPER * 2.0 + PICTURE + 12.0;
/// Room for what a resize removes, so the controls stay under the pointer
/// as the message comes and goes.
const NOTICE: f32 = 36.0;

const KEPT: Color32 = Color32::from_rgb(84, 90, 102);
const ADDED: Color32 = Color32::from_rgb(62, 142, 92);
const REMOVED: Color32 = Color32::from_rgb(176, 64, 64);

/// A side's name over a number with a button either side. `other` is what
/// the opposite side is set to and `side` the map's size that way, which
/// between them limit how far this one can go.
fn stepper(ui: &mut egui::Ui, name: &str, value: &mut i32, side: u32, other: i32) {
    let limit = |end: u32| end as i32 - side as i32 - other;
    let (low, high) = (limit(MIN_SIDE), limit(MAX_SIDE));
    ui.allocate_ui_with_layout(
        egui::vec2(STEPPER, 48.0),
        Layout::top_down(Align::Center),
        |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.label(name);
            ui.horizontal(|ui| {
                let less = format!("{name} one less");
                if theme::icon_button(ui, icon::MINUS, false, *value > low, &less).clicked() {
                    *value -= 1;
                }
                ui.add_sized(
                    [44.0, 24.0],
                    egui::DragValue::new(value)
                        .range(low..=high)
                        .speed(0.1)
                        .custom_formatter(|n, _| {
                            if n > 0.0 {
                                format!("+{n}")
                            } else {
                                n.to_string()
                            }
                        }),
                );
                let more = format!("{name} one more");
                if theme::icon_button(ui, icon::PLUS, false, *value < high, &more).clicked() {
                    *value += 1;
                }
            });
        },
    );
}

/// The top or bottom side's controls, centered.
fn centered_stepper(ui: &mut egui::Ui, name: &str, value: &mut i32, side: u32, other: i32) {
    ui.horizontal(|ui| {
        ui.add_space((WIDTH - STEPPER) / 2.0);
        stepper(ui, name, value, side, other);
    });
}

/// The map as it is and as it will be: what's added and what's cut off.
fn picture(ui: &mut egui::Ui, grid: &Grid, m: Margins) {
    let (area, _) = ui.allocate_exact_size(egui::Vec2::splat(PICTURE), Sense::hover());
    let old = egui::Rect::from_min_size(
        egui::Pos2::ZERO,
        egui::vec2(grid.width as f32, grid.height as f32),
    );
    let new = egui::Rect::from_min_max(
        egui::pos2(-m.left as f32, -m.top as f32),
        egui::pos2(old.max.x + m.right as f32, old.max.y + m.bottom as f32),
    );
    let all = old.union(new);
    let scale = (area.size() - egui::Vec2::splat(4.0)).min_elem() / all.size().max_elem();
    let origin = area.center() - all.center().to_vec2() * scale;
    let place = |r: egui::Rect| {
        egui::Rect::from_min_max(
            origin + r.min.to_vec2() * scale,
            origin + r.max.to_vec2() * scale,
        )
    };
    let painter = ui.painter_at(area);
    painter.rect_filled(area, 4.0, ui.visuals().extreme_bg_color);
    painter.rect_filled(place(new), 0.0, ADDED);
    painter.rect_filled(place(old), 0.0, REMOVED);
    let kept = old.intersect(new);
    if kept.is_positive() {
        painter.rect_filled(place(kept), 0.0, KEPT);
    }
    painter.rect_stroke(
        place(new),
        0.0,
        Stroke::new(1.0, Color32::WHITE),
        egui::StrokeKind::Inside,
    );
}

/// `1 object, 3 walls`.
pub(crate) fn counted(removes: &std::collections::BTreeMap<Kind, usize>) -> String {
    let parts: Vec<String> = removes
        .iter()
        .map(|(kind, &n)| {
            let name = kind.name();
            format!("{n} {name}{}", if n == 1 { "" } else { "s" })
        })
        .collect();
    parts.join(", ")
}

impl App {
    pub(crate) fn open_resize(&mut self) {
        if self.doc.is_some() && !self.is_busy() {
            self.resize = Some(Margins::default());
        }
    }

    pub(crate) fn resize_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut m) = self.resize else { return };
        let Some(open) = &self.doc else {
            self.resize = None;
            return;
        };
        let doc = &open.doc;
        let grid = &doc.grid;
        let mut choice = None;
        egui::Modal::new(egui::Id::unique("resize map")).show(ctx, |ui| {
            ui.set_width(WIDTH);
            ui.heading("Resize Map");
            ui.label("Add squares to any side, or take them off.");
            ui.add_space(8.0);
            let bottom = m.bottom;
            centered_stepper(ui, "Top", &mut m.top, grid.height, bottom);
            ui.allocate_ui_with_layout(
                egui::vec2(WIDTH, PICTURE),
                Layout::left_to_right(Align::Center),
                |ui| {
                    let right = m.right;
                    stepper(ui, "Left", &mut m.left, grid.width, right);
                    picture(ui, grid, m);
                    let left = m.left;
                    stepper(ui, "Right", &mut m.right, grid.width, left);
                },
            );
            let top = m.top;
            centered_stepper(ui, "Bottom", &mut m.bottom, grid.height, top);
            ui.add_space(8.0);
            let size = m.size(grid);
            ui.vertical_centered(|ui| {
                ui.label(
                    RichText::new(format!("{} × {} cells", size.x, size.y))
                        .size(15.0)
                        .strong(),
                );
                ui.weak(format!("Now {} × {}", grid.width, grid.height));
            });
            let removes = m.removes(doc);
            ui.add_space(4.0);
            ui.allocate_ui(egui::vec2(WIDTH, NOTICE), |ui| {
                ui.set_min_height(NOTICE);
                if !removes.is_empty() {
                    ui.label(format!(
                        "These end up off the map and will be removed: {}.",
                        counted(&removes)
                    ));
                }
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(!m.is_zero(), egui::Button::new("Resize"))
                    .clicked()
                {
                    choice = Some(true);
                }
                if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    choice = Some(false);
                }
            });
        });
        self.resize = Some(m);
        if let Some(resize) = choice {
            self.resize = None;
            if resize {
                self.resize_map(m);
            }
        }
    }

    /// Resizes the open map, showing all of it afterwards.
    pub(crate) fn resize_map(&mut self, margins: Margins) {
        if self.is_busy() || margins.is_zero() {
            return;
        }
        let Some(open) = &mut self.doc else { return };
        let edit = margins.resize_map(&mut open.doc, self.level);
        open.history.push(edit);
        self.load_level(self.level);
        self.viewport.fit_pending = true;
    }
}
