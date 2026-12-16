//! The brush that paints areas onto a level, which the cave, water and smoke
//! tools all are: paint, erase or smooth with a round brush, or fill a drawn
//! shape (the room tool's drawing) and cut it out with Alt. Right-dragging,
//! or Alt, does the opposite of the brush.
//!
//! Each tool says what it paints ([`Painted`]) and what its modes mean
//! ([`Job`]); everything that happens on the map is here.

use eframe::egui::{self, Color32, CursorIcon, Key, Modifiers};
use glam::Vec2;
use mappie_doc::Grid;
use mappie_doc::area::{self, Change, MaskChange, Stroke, StrokeMode};
use mappie_doc::terrain::Brush;

use crate::line;
use crate::polygon::Polygon;
use crate::select::{ACCENT, Changed, Target};
use crate::theme;
use crate::viewport::View;

/// What a brush that takes away, or a shape being cut out, is drawn in.
pub const CUT: Color32 = Color32::from_rgb(255, 96, 80);
/// The smallest a brush gets, in cells.
pub const MIN_RADIUS: f32 = 0.25;
/// The biggest an area brush gets, in cells.
const MAX_RADIUS: f32 = 20.0;
/// What one press of [ or ] changes the radius by.
const RADIUS_STEP: f32 = 1.25;

/// Makes the brush smaller with [ and bigger with ], between `MIN_RADIUS`
/// and `max` cells.
pub fn radius_keys(ui: &egui::Ui, radius: &mut f32, max: f32) {
    let key = |k: Key| ui.input_mut(|i| i.consume_key(Modifiers::NONE, k));
    if key(Key::OpenBracket) {
        *radius = (*radius / RADIUS_STEP).max(MIN_RADIUS);
    }
    if key(Key::CloseBracket) {
        *radius = (*radius * RADIUS_STEP).min(max);
    }
}

/// A ring at the brush's edge, and one where it starts to fade.
pub fn ring(ui: &egui::Ui, view: &View, p: Vec2, brush: &Brush, color: Color32) {
    let painter = ui.painter_at(view.rect);
    let at = view.to_screen(p);
    let radius = brush.radius / view.world_per_point();
    painter.circle_stroke(at, radius, egui::Stroke::new(1.5, color));
    if brush.softness > 0.0 {
        let inner = radius * (1.0 - brush.softness);
        painter.circle_stroke(at, inner, egui::Stroke::new(1.0, color.gamma_multiply(0.5)));
    }
}

/// A row of buttons to choose one of `modes` (each with its icon, name and
/// what it does). Returns whether another was chosen.
pub fn mode_buttons<M: Copy + PartialEq>(
    ui: &mut egui::Ui,
    modes: &[(M, &str, &str, &str)],
    mode: &mut M,
) -> bool {
    let mut chosen = false;
    ui.horizontal_wrapped(|ui| {
        for &(m, glyph, name, about) in modes {
            let button = egui::Button::selectable(*mode == m, format!("{glyph} {name}"));
            if ui.add(button).on_hover_text(about).clicked() {
                *mode = m;
                chosen = true;
            }
        }
    });
    chosen
}

/// The ready-made looks of something painted, as a grid of buttons that
/// fills the width. `about` says what they are, `name` and `on` what each
/// is called and whether it's the one in use, and `paint` draws one into
/// its button. Returns the one clicked.
pub fn looks<S: Copy>(
    ui: &mut egui::Ui,
    id: &str,
    about: &str,
    styles: &[S],
    name: impl Fn(&S) -> &'static str,
    on: impl Fn(&S) -> bool,
    paint: impl Fn(&egui::Painter, egui::Rect, &S),
) -> Option<S> {
    ui.strong("Looks");
    ui.weak(about);
    ui.add_space(4.0);
    let mut chosen = None;
    let width = ui.available_width();
    let columns = ((width / 120.0).floor() as usize).max(1);
    let size = egui::vec2((width - 6.0 * (columns - 1) as f32) / columns as f32, 64.0);
    egui::Grid::new(id).spacing([6.0, 6.0]).show(ui, |ui| {
        for (i, style) in styles.iter().enumerate() {
            let draw = |painter: &egui::Painter, band: egui::Rect| paint(painter, band, style);
            if swatch(ui, name(style), size, on(style), draw).clicked() {
                chosen = Some(*style);
            }
            if (i + 1) % columns == 0 {
                ui.end_row();
            }
        }
    });
    chosen
}

/// A look's button: whatever `paint` draws of it, with its name along the
/// bottom, and outlined when it's the one in use.
fn swatch(
    ui: &mut egui::Ui,
    name: &str,
    size: egui::Vec2,
    on: bool,
    paint: impl Fn(&egui::Painter, egui::Rect),
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, name));
    let painter = ui.painter_at(rect);
    let band = rect.shrink(1.0);
    paint(&painter, band);
    let label = egui::Rect::from_x_y_ranges(band.x_range(), band.bottom() - 18.0..=band.bottom());
    painter.rect_filled(label, 0.0, Color32::from_black_alpha(140));
    painter.text(
        label.center(),
        egui::Align2::CENTER_CENTER,
        name,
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

/// Something painted on a level ([`area::Painted`]: a cave, water, smoke)
/// that the brush can paint. What it adds is all a new one has to say to
/// get the brush, the shapes, and undo for both.
pub trait Painted: area::Painted + PartialEq {
    /// The mask drawn shapes fill.
    const AREA: Self::Part;
    /// Whether there can be a little of it, so the brush has a strength.
    /// The others are either there or not.
    const THIN: bool = false;
    /// What has to be done again when it changes: everything, unless light
    /// takes no notice of it.
    const CHANGED: Changed = Changed::EDIT;

    /// Whether its masks are the right size for the map.
    fn fits(&self, grid: &Grid) -> bool;
    /// Makes them so, starting any that aren't empty.
    fn fit(&mut self, grid: &Grid);
}

/// What the tool's mode means for the brush just now.
pub struct Job<'a, T: Painted> {
    /// Fill drawn shapes instead of brushing.
    pub shape: bool,
    /// What a press starts, given whether the opposite is asked for
    /// (Alt, or the right button).
    pub start: &'a dyn Fn(bool) -> (T::Part, StrokeMode),
    /// A new one, for a level that has none.
    pub make: &'a dyn Fn(&Grid) -> T,
    /// What to call a stroke in the undo history.
    pub stroke: &'a dyn Fn(T::Part, StrokeMode) -> &'static str,
    /// What to call filling a shape, and cutting one out.
    pub fill: [&'static str; 2],
    /// The brush's colour, if not the usual one.
    pub ring: Option<Color32>,
}

/// A brush stroke in progress.
struct Painting<T: Painted> {
    stroke: Stroke,
    part: T::Part,
    mode: StrokeMode,
    /// Where the brush last was.
    last: Vec2,
    /// What was there, if the stroke had to make it (or make it fit the
    /// map) first; undo then puts all of it back.
    before: Option<Option<T>>,
}

pub struct AreaBrush<T: Painted> {
    /// In cells.
    pub radius: f32,
    pub softness: f32,
    /// How much of it one stroke paints or takes away, 0..1, for what can
    /// be thin ([`Painted::THIN`]).
    pub strength: f32,
    /// Snap shape corners to half cells.
    pub snap: bool,
    painting: Option<Painting<T>>,
    shape: Polygon,
}

impl<T: Painted> Default for AreaBrush<T> {
    fn default() -> Self {
        Self {
            radius: 1.5,
            softness: 0.3,
            strength: 1.0,
            snap: true,
            painting: None,
            shape: Polygon::default(),
        }
    }
}

impl<T: Painted> AreaBrush<T> {
    /// One that starts `radius` cells big and this soft.
    pub fn new(radius: f32, softness: f32) -> Self {
        Self {
            radius,
            softness,
            ..Self::default()
        }
    }

    /// A stroke is being painted.
    pub fn is_busy(&self) -> bool {
        self.painting.is_some()
    }

    /// Forgets what's in progress, because the map it was on has gone.
    pub fn forget(&mut self) {
        self.painting = None;
        self.shape.cancel();
    }

    /// Forgets a shape that's partly drawn, because the mode changed.
    pub fn cancel_shape(&mut self) {
        self.shape.cancel();
    }

    /// The brush's settings, or the shape's when `shape` is set.
    pub fn options_ui(&mut self, ui: &mut egui::Ui, id: &str, shape: bool) {
        if shape {
            ui.checkbox(&mut self.snap, "Snap to grid")
                .on_hover_text("Snap corners to half grid cells. Hold Ctrl to invert.");
            return;
        }
        theme::form(ui, id, |ui| {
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
            if T::THIN {
                let label = ui.label("Strength").on_hover_text(
                    "How much one stroke paints or takes away. Go over a spot again to add more.",
                );
                ui.add(egui::Slider::new(&mut self.strength, 0.05..=1.0).max_decimals(2))
                    .labelled_by(label.id);
                ui.end_row();
            }
        });
    }

    /// Handles painting and shows the brush.
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        response: &egui::Response,
        view: &View,
        panning: bool,
        t: &mut Target,
        job: &Job<T>,
    ) -> Changed {
        let mut changed = Changed::default();
        if !panning && !ui.ctx().egui_wants_keyboard_input() {
            radius_keys(ui, &mut self.radius, MAX_RADIUS);
            let escape = |i: &mut egui::InputState| i.consume_key(Modifiers::NONE, Key::Escape);
            if self.is_busy() && ui.input_mut(escape) {
                changed.merge(self.abandon(t));
            }
        }
        if job.shape {
            let cut = ui.input(|i| i.modifiers.alt);
            let step = line::step(ui, self.snap, t.doc.grid.cell_size);
            let finished = self.shape.update(ui, response, view, panning, step);
            let color = if cut { CUT } else { ACCENT };
            self.shape.paint(ui, response, view, panning, step, color);
            if let Some(shape) = finished {
                changed.merge(Self::fill(t, &shape, !cut, job));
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
            self.begin(t, p, (job.start)(opposite), job);
        }
        let cell = t.doc.grid.cell_size;
        let brush = Brush {
            radius: self.radius * cell,
            strength: if T::THIN { self.strength } else { 1.0 },
            softness: self.softness,
        };
        if let Some(painting) = &mut self.painting
            && let Some(it) = T::on(&mut t.doc.levels[t.level])
            && let Some(p) = pointer
        {
            let mask = it.mask_mut(painting.part);
            if painting
                .stroke
                .paint(mask, painting.last, p, &brush)
                .is_some()
            {
                changed.geometry = true;
            }
            painting.last = p;
        }
        if !down {
            changed.merge(self.finish(t, job));
        }

        if hovered {
            ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
        }
        if let Some(p) = pointer.filter(|_| hovered || self.is_busy()) {
            // A stroke goes on doing what it began doing, whatever's held now.
            let mode = self
                .painting
                .as_ref()
                .map_or_else(|| (job.start)(opposite).1, |p| p.mode);
            let usual = if mode == StrokeMode::Erase {
                CUT
            } else {
                ACCENT
            };
            ring(ui, view, p, &brush, job.ring.unwrap_or(usual));
        }
        changed
    }

    /// Starts a stroke at `p`, making what it paints first if there's none.
    fn begin(
        &mut self,
        t: &mut Target,
        p: Vec2,
        (part, mode): (T::Part, StrokeMode),
        job: &Job<T>,
    ) {
        let before = Self::prepare(t, job);
        let cell = t.doc.grid.cell_size;
        let Some(it) = T::on(&mut t.doc.levels[t.level]) else {
            return;
        };
        self.painting = Some(Painting {
            stroke: Stroke::begin(it.mask(part), cell, mode),
            part,
            mode,
            last: p,
            before,
        });
    }

    /// Makes sure the level has one that fits the map. Returns what was
    /// there if that had to change.
    fn prepare(t: &mut Target, job: &Job<T>) -> Option<Option<T>> {
        let grid = t.doc.grid.clone();
        let slot = T::on(&mut t.doc.levels[t.level]);
        match slot {
            Some(it) if it.fits(&grid) => None,
            Some(it) => {
                let old = it.clone();
                it.fit(&grid);
                Some(Some(old))
            }
            None => {
                *slot = Some((job.make)(&grid));
                Some(None)
            }
        }
    }

    /// Ends the stroke as one undo step.
    fn finish(&mut self, t: &mut Target, job: &Job<T>) -> Changed {
        let Some(painting) = self.painting.take() else {
            return Changed::default();
        };
        let label = (job.stroke)(painting.part, painting.mode);
        let slot = T::on(&mut t.doc.levels[t.level]);
        let Some(it) = slot.as_ref() else {
            return Changed::default();
        };
        let painted = painting.stroke.finish(it.mask(painting.part));
        let change = match (painting.before, painted) {
            (Some(before), Some(_)) => Change::Replaced {
                before,
                after: Some(it.clone()),
            },
            (Some(before), None) => {
                // Nothing was painted, so take back making it.
                *slot = before;
                return Changed::default();
            }
            (None, Some(change)) => Change::Painted {
                part: painting.part,
                change,
            },
            (None, None) => return Changed::default(),
        };
        t.commit_painted(label, change)
    }

    /// Takes back the stroke being painted.
    fn abandon(&mut self, t: &mut Target) -> Changed {
        let Some(painting) = self.painting.take() else {
            return Changed::default();
        };
        let slot = T::on(&mut t.doc.levels[t.level]);
        match painting.before {
            Some(before) => *slot = before,
            None => {
                if let Some(it) = slot {
                    painting.stroke.cancel(it.mask_mut(painting.part));
                }
            }
        }
        Changed {
            geometry: true,
            ..Changed::default()
        }
    }

    /// Fills `shape`, or cuts it out if `inside` is false.
    fn fill(t: &mut Target, shape: &[Vec2], inside: bool, job: &Job<T>) -> Changed {
        let before = Self::prepare(t, job);
        let cell = t.doc.grid.cell_size;
        let slot = T::on(&mut t.doc.levels[t.level]);
        let Some(it) = slot.as_mut() else {
            return Changed::default();
        };
        let old = it.mask(T::AREA).clone();
        let region = it.mask_mut(T::AREA).fill(&[shape.to_vec()], inside, cell);
        let label = job.fill[usize::from(!inside)];
        let change = match (before, region) {
            (Some(before), Some(_)) => Change::Replaced {
                before,
                after: Some(it.clone()),
            },
            (Some(before), None) => {
                *slot = before;
                return Changed::default();
            }
            (None, Some(region)) => match MaskChange::between(&old, it.mask(T::AREA), region) {
                Some(change) => Change::Painted {
                    part: T::AREA,
                    change,
                },
                None => return Changed::default(),
            },
            (None, None) => return Changed::default(),
        };
        t.commit_painted(label, change)
    }
}
