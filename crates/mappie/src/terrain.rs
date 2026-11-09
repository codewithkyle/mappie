//! The terrain tool: pick one of the map's textures and brush it on.

use eframe::egui::{self, CursorIcon, Key, Modifiers, Sense};
use glam::Vec2;
use mappie_doc::terrain::{Brush, Stroke};
use mappie_doc::{Grid, Terrain};

use crate::browser;
use crate::objects::{AssetBrowser, Catalog};
use crate::select::{ACCENT, Changed, Target};
use crate::theme;
use crate::thumbs::{Form, Thumbnails};
use crate::viewport::View;

/// What a level starts with when terrain is first turned on: Dungeondraft's
/// built-ins, so they're always there.
pub const STARTING_TEXTURES: [&str; 4] = [
    "res://textures/terrain/terrain_grass.png",
    "res://textures/terrain/terrain_dirt.png",
    "res://textures/terrain/terrain_gravel.png",
    "res://textures/terrain/terrain_sand.png",
];
/// How many slots the renderer blends.
const DRAWN_SLOTS: usize = 4;
/// Radius limits, in cells.
const MIN_RADIUS: f32 = 0.25;
const MAX_RADIUS: f32 = 40.0;
/// What one press of [ or ] changes the radius by.
const RADIUS_STEP: f32 = 1.25;

pub struct TerrainTool {
    pub browser: AssetBrowser,
    /// Which of the map's textures the brush paints.
    pub slot: usize,
    /// In cells.
    pub radius: f32,
    pub strength: f32,
    pub softness: f32,
    /// The stroke being painted and where the brush last was.
    stroke: Option<(Stroke, Vec2)>,
}

impl Default for TerrainTool {
    fn default() -> Self {
        Self {
            browser: AssetBrowser::new("terrain", "texture").showing(Form::Swatch),
            slot: 0,
            radius: 2.0,
            strength: 1.0,
            softness: 0.5,
            stroke: None,
        }
    }
}

impl TerrainTool {
    /// Whether a stroke is being painted.
    pub fn is_busy(&self) -> bool {
        self.stroke.is_some()
    }

    /// The asset packs changed.
    pub fn assets_changed(&mut self) {
        self.browser.forget_results();
    }

    /// Forgets the stroke, because the map it was on has gone.
    pub fn forget(&mut self) {
        self.stroke = None;
    }

    /// The textures being painted with and the ones to swap them for.
    /// Returns new terrain, and what to call the change, if one was swapped.
    pub fn assets_ui(
        &mut self,
        ui: &mut egui::Ui,
        catalog: &Catalog,
        thumbs: &mut Thumbnails,
        terrain: Option<&Terrain>,
    ) -> Option<(Terrain, &'static str)> {
        let Some(terrain) = terrain.filter(|t| t.enabled) else {
            ui.weak("This level has no terrain. Turn it on in Properties to paint.");
            return None;
        };
        ui.strong("Painting with");
        for (i, path) in terrain.slots.iter().take(DRAWN_SLOTS).enumerate() {
            let path = path.as_deref();
            let name = path.map_or("Empty".to_owned(), |p| name_of(catalog, p));
            let on = i == self.slot;
            let row = browser::row(
                ui,
                path.unwrap_or_default(),
                &name,
                Form::Swatch,
                thumbs,
                on,
                Sense::click(),
            );
            if row.on_hover_text(format!("Key {}", i + 1)).clicked() {
                self.slot = i;
            }
        }
        if terrain.slots.len() > DRAWN_SLOTS {
            ui.weak(format!(
                "This map has {} textures, but only the first {DRAWN_SLOTS} are drawn so far.",
                terrain.slots.len()
            ));
        }

        ui.add_space(6.0);
        ui.strong(format!("Swap texture {} for", self.slot + 1))
            .on_hover_text("Changes it everywhere it's already painted");
        let current = terrain.slots.get(self.slot).cloned().flatten();
        let mut chosen = current.clone();
        self.browser.ui(ui, catalog, thumbs, &mut chosen);
        if chosen != current
            && let Some(path) = chosen
        {
            let drawn = &terrain.slots[..terrain.slots.len().min(DRAWN_SLOTS)];
            if let Some(i) = drawn.iter().position(|s| s.as_ref() == Some(&path)) {
                // Already on the map, so paint with that one.
                self.slot = i;
            } else if self.slot < terrain.slots.len() {
                let mut t = terrain.clone();
                t.slots[self.slot] = Some(path);
                return Some((t, "Change terrain texture"));
            }
        }
        None
    }

    /// The brush and terrain settings. Returns new terrain, and what to
    /// call the change, if the settings were edited.
    pub fn options_ui(
        &mut self,
        ui: &mut egui::Ui,
        terrain: Option<&Terrain>,
        grid: &Grid,
    ) -> Option<(Terrain, &'static str)> {
        theme::section(ui, "Terrain");
        let mut on = terrain.is_some_and(|t| t.enabled);
        if ui.checkbox(&mut on, "Terrain on").changed() {
            let mut t = terrain.cloned().unwrap_or_else(|| {
                let slots = STARTING_TEXTURES.map(|p| Some(p.to_owned()));
                Terrain::new(grid, slots.to_vec())
            });
            t.enabled = on;
            let label = if on {
                "Turn terrain on"
            } else {
                "Turn terrain off"
            };
            return Some((t, label));
        }
        let terrain = terrain.filter(|t| t.enabled)?;

        let mut edited = None;
        let mut smooth = terrain.smooth_blending;
        let blending = ui
            .checkbox(&mut smooth, "Smooth blending")
            .on_hover_text("Fade textures evenly instead of following their bumps and cracks.");
        if blending.changed() {
            let mut t = terrain.clone();
            t.smooth_blending = smooth;
            edited = Some((t, "Change terrain blending"));
        }
        theme::section(ui, "Brush");
        theme::form(ui, "brush", |ui| {
            ui.label("Radius");
            ui.add(
                egui::Slider::new(&mut self.radius, MIN_RADIUS..=MAX_RADIUS)
                    .logarithmic(true)
                    .max_decimals(2),
            );
            ui.end_row();
            ui.label("Strength")
                .on_hover_text("How much one stroke replaces what's under it");
            ui.add(egui::Slider::new(&mut self.strength, 0.05..=1.0).max_decimals(2));
            ui.end_row();
            ui.label("Softness")
                .on_hover_text("How much of the brush fades out towards its edge");
            ui.add(egui::Slider::new(&mut self.softness, 0.0..=1.0).max_decimals(2));
            ui.end_row();
        });
        edited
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
        let (alt, pressed, down) = ui.input(|i| {
            (
                i.modifiers.alt,
                i.pointer.primary_pressed(),
                i.pointer.primary_down(),
            )
        });
        let pointer = ui
            .input(|i| i.pointer.latest_pos())
            .map(|p| view.to_world(p));
        let hovered = response.hovered() && !panning;
        let can_paint = self.can_paint(t);

        if pressed
            && hovered
            && self.stroke.is_none()
            && let Some(p) = pointer
        {
            if alt {
                self.pick_up(t, p);
            } else if can_paint {
                self.begin(t, p);
            }
        }
        let cell = t.doc.grid.cell_size;
        let brush = Brush {
            radius: self.radius * cell,
            strength: self.strength,
            softness: self.softness,
        };
        let level = t.level;
        if let Some((stroke, last)) = &mut self.stroke
            && let Some(terrain) = &mut t.doc.levels[level].terrain
            && let Some(p) = pointer
        {
            changed.painted = stroke.paint(terrain, *last, p, &brush);
            *last = p;
        }
        if !down {
            changed.merge(self.finish(t));
        }

        if hovered {
            ui.ctx().set_cursor_icon(if alt {
                CursorIcon::PointingHand
            } else if can_paint {
                CursorIcon::Crosshair
            } else {
                CursorIcon::NotAllowed
            });
        }
        if let Some(p) = pointer.filter(|_| (hovered && !alt) || self.is_busy()) {
            self.paint_brush(ui, view, p, &brush);
        }
        changed
    }

    fn keyboard(&mut self, ui: &egui::Ui, t: &mut Target) -> Changed {
        let key = |k: Key| ui.input_mut(|i| i.consume_key(Modifiers::NONE, k));
        if key(Key::OpenBracket) {
            self.radius = (self.radius / RADIUS_STEP).max(MIN_RADIUS);
        }
        if key(Key::CloseBracket) {
            self.radius = (self.radius * RADIUS_STEP).min(MAX_RADIUS);
        }
        let slots = t.level().terrain.as_ref().map_or(0, |x| x.slots.len());
        for (i, k) in [Key::Num1, Key::Num2, Key::Num3, Key::Num4]
            .into_iter()
            .enumerate()
        {
            if i < slots && key(k) {
                self.slot = i;
            }
        }
        if self.is_busy() && key(Key::Escape) {
            return self.abandon(t);
        }
        Changed::default()
    }

    /// Whether the terrain's on and the chosen slot has a texture.
    fn can_paint(&self, t: &Target) -> bool {
        t.level()
            .terrain
            .as_ref()
            .filter(|x| x.enabled)
            .and_then(|x| x.slots.get(self.slot))
            .is_some_and(Option::is_some)
    }

    fn begin(&mut self, t: &Target, p: Vec2) {
        let Some(terrain) = &t.level().terrain else {
            return;
        };
        self.stroke = Stroke::begin(terrain, &t.doc.grid, self.slot).map(|s| (s, p));
    }

    /// Ends the stroke as one undo step.
    fn finish(&mut self, t: &mut Target) -> Changed {
        let Some((stroke, _)) = self.stroke.take() else {
            return Changed::default();
        };
        let Some(change) = t.level().terrain.as_ref().and_then(|x| stroke.finish(x)) else {
            return Changed::default();
        };
        t.commit_terrain("Paint terrain", change)
    }

    /// Takes back the stroke being painted.
    fn abandon(&mut self, t: &mut Target) -> Changed {
        let level = t.level;
        let painted = self
            .stroke
            .take()
            .zip(t.doc.levels[level].terrain.as_mut())
            .and_then(|((stroke, _), terrain)| stroke.cancel(terrain));
        Changed {
            painted,
            ..Changed::default()
        }
    }

    /// Paints with the texture that's strongest at `p` from now on.
    fn pick_up(&mut self, t: &Target, p: Vec2) {
        let found = t
            .level()
            .terrain
            .as_ref()
            .and_then(|x| x.strongest_slot(&t.doc.grid, p, DRAWN_SLOTS));
        if let Some(slot) = found {
            self.slot = slot;
            self.browser.reveal();
        }
    }

    /// A ring at the brush's edge, and one where it starts to fade.
    fn paint_brush(&self, ui: &egui::Ui, view: &View, p: Vec2, brush: &Brush) {
        let painter = ui.painter_at(view.rect);
        let at = view.to_screen(p);
        let radius = brush.radius / view.world_per_point();
        painter.circle_stroke(at, radius, egui::Stroke::new(1.5, ACCENT));
        if brush.softness > 0.0 {
            let inner = radius * (1.0 - brush.softness);
            painter.circle_stroke(
                at,
                inner,
                egui::Stroke::new(1.0, ACCENT.gamma_multiply(0.5)),
            );
        }
    }
}

/// `path`'s name in the catalog, or else its file name.
fn name_of(catalog: &Catalog, path: &str) -> String {
    match catalog.assets.iter().find(|a| a.path == path) {
        Some(a) => a.name.clone(),
        None => {
            let file = path.rsplit('/').next().unwrap_or(path);
            let stem = file.rsplit_once('.').map_or(file, |(s, _)| s);
            stem.replace('_', " ")
        }
    }
}
