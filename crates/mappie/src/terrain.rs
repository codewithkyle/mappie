//! The terrain tool: pick one of the map's textures and brush it on.

use eframe::egui::{self, CursorIcon, Key, Modifiers, Sense};
use glam::Vec2;
use mappie_assets::AssetLibrary;
use mappie_doc::terrain::{Brush, MAX_SLOTS, Stroke};
use mappie_doc::{Color, Grid, Terrain};

use crate::objects::{AssetBrowser, Catalog};
use crate::select::{ACCENT, Changed, Target};
use crate::theme::{self, icon};
use crate::thumbs::{Form, Thumbnails};
use crate::tools::ToolState;
use crate::viewport::View;
use crate::{browser, inspector};

/// Grounds a new map can start with: Dungeondraft's built-ins.
pub const STARTING_TEXTURES: [&str; 4] = [
    "res://textures/terrain/terrain_grass.png",
    "res://textures/terrain/terrain_dirt.png",
    "res://textures/terrain/terrain_gravel.png",
    "res://textures/terrain/terrain_sand.png",
];
/// The colour a glow on terrain `texture` starts with: its brightest
/// strong colour.
pub fn glow_start(assets: &AssetLibrary, texture: &str) -> Color {
    match assets.load_image(texture) {
        Ok(img) => mappie_render::glow::color_of_ground(&mappie_assets::shrink(img, 256)),
        Err(_) => Color::WHITE,
    }
}

/// Keys that choose the first layers.
const LAYER_KEYS: [Key; 9] = [
    Key::Num1,
    Key::Num2,
    Key::Num3,
    Key::Num4,
    Key::Num5,
    Key::Num6,
    Key::Num7,
    Key::Num8,
    Key::Num9,
];
/// How tall the list of layers gets before it scrolls.
const LIST_HEIGHT: f32 = 240.0;

/// What an untextured layer looks like: the gray the renderer shows.
const UNTEXTURED: egui::Color32 = egui::Color32::from_gray(128);

/// What's carried while a layer is dragged to a new place: its index.
struct LayerDrag(usize);
/// The biggest the brush gets, in cells.
const MAX_RADIUS: f32 = 40.0;

/// The groups of settings that fold away under the terrain brush's.
pub const LAYER_GLOW: &str = "Layer glow";
pub const TERRAIN: &str = "Terrain";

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
    /// Scroll the list of layers to the chosen one next time it's shown.
    reveal: bool,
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
            reveal: false,
        }
    }
}

impl ToolState for TerrainTool {
    /// A stroke paints the ground as it goes.
    fn is_changing_map(&self) -> bool {
        self.is_busy()
    }

    fn cancel_drawing(&mut self) {}

    fn forget_level(&mut self) {
        self.stroke = None;
    }

    fn assets_changed(&mut self, _: &AssetLibrary) {
        self.browser.forget_results();
    }
}

impl TerrainTool {
    /// Whether a stroke is being painted.
    pub fn is_busy(&self) -> bool {
        self.stroke.is_some()
    }

    /// The layers being painted with and the textures to give them.
    /// Returns new terrain, and what to call the change, if they changed.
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
        let count = terrain.slots.len();
        self.slot = self.slot.min(count.saturating_sub(1));
        let mut changed = None;

        ui.horizontal(|ui| {
            ui.strong("Layers");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let remove = theme::icon_button(ui, icon::TRASH, false, count > 1, "Remove layer")
                    .on_hover_text("Remove this layer. What's painted with it goes to the others.");
                if remove.clicked() {
                    changed = Some(self.remove(terrain, self.slot));
                }
                let add = theme::icon_button(ui, icon::PLUS, false, count < MAX_SLOTS, "Add layer")
                    .on_hover_text("Add a layer to paint with");
                if add.clicked() {
                    let mut t = terrain.clone();
                    t.add_slot(None);
                    self.choose(t.slots.len() - 1);
                    changed = Some((t, "Add terrain layer"));
                }
            });
        });
        if changed.is_some() {
            return changed;
        }

        let rows = egui::ScrollArea::vertical()
            .id_salt("terrain layers")
            .max_height((ui.available_height() * 0.45).max(LIST_HEIGHT))
            .show(ui, |ui| self.layer_rows(ui, catalog, thumbs, terrain))
            .inner;
        if let Some(edit) = rows {
            return Some(edit);
        }

        ui.add_space(6.0);
        let current = terrain.slots.get(self.slot).cloned().flatten();
        let heading = match &current {
            Some(path) => format!("Swap {} for", name_of(catalog, path)),
            None => "Pick a texture for this layer".to_owned(),
        };
        ui.strong(heading)
            .on_hover_text("Changes it everywhere it's already painted");
        let mut chosen = current.clone();
        self.browser.ui(ui, catalog, thumbs, &mut chosen);
        if chosen != current
            && let Some(path) = chosen
        {
            if let Some(i) = terrain.slots.iter().position(|s| s.as_ref() == Some(&path)) {
                // Already a layer, so paint with that one.
                self.choose(i);
            } else {
                let mut t = terrain.clone();
                t.slots[self.slot] = Some(path);
                return Some((t, "Change terrain texture"));
            }
        }
        None
    }

    /// A row for each layer: click to paint with it, drag to move it.
    fn layer_rows(
        &mut self,
        ui: &mut egui::Ui,
        catalog: &Catalog,
        thumbs: &mut Thumbnails,
        terrain: &Terrain,
    ) -> Option<(Terrain, &'static str)> {
        let dragging = egui::DragAndDrop::payload::<LayerDrag>(ui.ctx()).map(|d| d.0);
        let mut rects = Vec::with_capacity(terrain.slots.len());
        let mut edit = None;
        for (i, path) in terrain.slots.iter().enumerate() {
            let path = path.as_deref();
            let name = path.map_or("Untextured".to_owned(), |p| name_of(catalog, p));
            let on = i == self.slot || dragging == Some(i);
            let row = browser::row(
                ui,
                path.unwrap_or_default(),
                &name,
                Form::Swatch,
                thumbs,
                on,
                Sense::click_and_drag(),
            );
            if path.is_none() {
                let swatch = browser::picture_rect(row.rect, Form::Swatch);
                ui.painter().rect_filled(swatch, 2.0, UNTEXTURED);
            }
            if self.reveal && i == self.slot {
                row.scroll_to_me(None);
                self.reveal = false;
            }
            row.dnd_set_drag_payload(LayerDrag(i));
            if row.drag_started() {
                self.slot = i;
            }
            let row = if i < LAYER_KEYS.len() {
                row.on_hover_text(format!("Key {}  ·  Drag to move", i + 1))
            } else {
                row.on_hover_text("Drag to move")
            };
            if row.clicked() {
                self.slot = i;
            }
            row.context_menu(|ui| {
                let remove =
                    ui.add_enabled(terrain.slots.len() > 1, egui::Button::new("Remove layer"));
                if remove.clicked() {
                    edit = Some(self.remove(terrain, i));
                }
            });
            rects.push(row.rect);
        }
        if edit.is_some() {
            return edit;
        }

        // Where a dragged layer would land: the gap nearest the pointer.
        let from = dragging?;
        ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
        let pointer = ui.input(|i| i.pointer.latest_pos())?;
        // Near the top or bottom of the list, it scrolls to show more.
        let shown = ui.clip_rect();
        let edge = browser::ROW;
        let up = (shown.top() + edge - pointer.y).clamp(0.0, edge);
        let down = (pointer.y - (shown.bottom() - edge)).clamp(0.0, edge);
        if (up > 0.0 || down > 0.0) && shown.expand(edge).contains(pointer) {
            ui.scroll_with_delta(egui::vec2(0.0, (up - down) * 0.5));
            ui.ctx().request_repaint();
        }
        let (first, last) = (rects.first()?, rects.last()?);
        let list = first
            .union(*last)
            .expand2(egui::vec2(0.0, first.height() / 2.0));
        if !list.contains(pointer) {
            return None;
        }
        let gap = rects.iter().filter(|r| r.center().y < pointer.y).count();
        let y = match gap {
            0 => first.top(),
            g if g == rects.len() => last.bottom(),
            g => (rects[g - 1].bottom() + rects[g].top()) / 2.0,
        };
        let y = y.clamp(shown.top() + 1.0, shown.bottom() - 1.0);
        ui.painter()
            .hline(list.x_range(), y, egui::Stroke::new(2.0, ACCENT));
        let to = if gap > from { gap - 1 } else { gap };
        let released = ui.input(|i| i.pointer.any_released());
        if !released || to == from {
            return None;
        }
        egui::DragAndDrop::clear_payload(ui.ctx());
        let mut t = terrain.clone();
        t.move_slot(from, to);
        self.slot = to;
        Some((t, "Move terrain layer"))
    }

    /// Paints with layer `i` from now on, and shows it in the list.
    fn choose(&mut self, i: usize) {
        self.slot = i;
        self.reveal = true;
    }

    /// Terrain without layer `i`, keeping the same layer chosen if it's still there.
    fn remove(&mut self, terrain: &Terrain, i: usize) -> (Terrain, &'static str) {
        let mut t = terrain.clone();
        t.remove_slot(i);
        if self.slot > i || self.slot == t.slots.len() {
            self.slot = self.slot.saturating_sub(1);
        }
        (t, "Remove terrain layer")
    }

    /// The brush and terrain settings. Returns new terrain, and what to
    /// call the change, if the settings were edited.
    /// The terrain's settings and the brush's. `glow_start` gives the
    /// colour a texture's glow starts with. Returns new terrain, what to
    /// call the change and whether it continues the last frame's.
    pub fn options_ui(
        &mut self,
        ui: &mut egui::Ui,
        terrain: Option<&Terrain>,
        grid: &Grid,
        glow_start: &dyn Fn(&str) -> Color,
    ) -> Option<(Terrain, &'static str, bool)> {
        let toggle = |ui: &mut egui::Ui| {
            let mut on = terrain.is_some_and(|t| t.enabled);
            if !ui.checkbox(&mut on, "Terrain on").changed() {
                return None;
            }
            let mut t = terrain
                .cloned()
                .unwrap_or_else(|| Terrain::new(grid, vec![None]));
            t.enabled = on;
            let label = if on {
                "Turn terrain on"
            } else {
                "Turn terrain off"
            };
            Some((t, label, false))
        };
        // Without terrain there's nothing to paint, so turning it on is
        // all there is to do.
        let Some(terrain) = terrain.filter(|t| t.enabled) else {
            theme::section(ui, "Terrain");
            return toggle(ui);
        };

        theme::section(ui, "Brush");
        theme::form(ui, "brush", |ui| {
            ui.label("Radius");
            ui.add(
                egui::Slider::new(&mut self.radius, crate::brush::MIN_RADIUS..=MAX_RADIUS)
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

        let mut edited = None;
        if let Some(Some(texture)) = terrain.slots.get(self.slot) {
            let glowing = terrain.glow.contains_key(texture);
            let note = if glowing { "on" } else { "" };
            theme::fold(ui, LAYER_GLOW, note, false, |ui| {
                ui.weak(format!(
                    "Wherever layer {}'s texture is painted.",
                    self.slot + 1
                ));
                theme::form(ui, "terrain glow", |ui| {
                    let mut glows = [terrain.glow.get(texture).copied()];
                    let start = |_| glow_start(texture);
                    if let Some((label, merge)) = inspector::glow_rows(ui, &mut glows, &start) {
                        let mut t = terrain.clone();
                        match glows[0] {
                            Some(g) => t.glow.insert(texture.clone(), g),
                            None => t.glow.remove(texture),
                        };
                        edited = Some((t, label, merge));
                    }
                });
            });
        }
        theme::fold(ui, TERRAIN, "", false, |ui| {
            let mut smooth = terrain.smooth_blending;
            let blending = ui
                .checkbox(&mut smooth, "Smooth blending")
                .on_hover_text("Fade textures evenly instead of following their bumps and cracks.");
            if blending.changed() {
                let mut t = terrain.clone();
                t.smooth_blending = smooth;
                edited = Some((t, "Change terrain blending", false));
            }
            if let Some(off) = toggle(ui) {
                edited = Some(off);
            }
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
            crate::brush::ring(ui, view, p, &brush, ACCENT);
        }
        changed
    }

    fn keyboard(&mut self, ui: &egui::Ui, t: &mut Target) -> Changed {
        crate::brush::radius_keys(ui, &mut self.radius, MAX_RADIUS);
        let key = |k: Key| ui.input_mut(|i| i.consume_key(Modifiers::NONE, k));
        let slots = t.level().terrain.as_ref().map_or(0, |x| x.slots.len());
        for (i, k) in LAYER_KEYS.into_iter().enumerate() {
            if i < slots && key(k) {
                self.choose(i);
            }
        }
        if self.is_busy() && key(Key::Escape) {
            return self.abandon(t);
        }
        Changed::default()
    }

    /// Whether the terrain's on and has the chosen layer.
    fn can_paint(&self, t: &Target) -> bool {
        t.level()
            .terrain
            .as_ref()
            .is_some_and(|x| x.enabled && self.slot < x.slots.len())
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
        let terrain = t.level().terrain.as_ref();
        if let Some(slot) = terrain.and_then(|x| x.strongest_slot(&t.doc.grid, p)) {
            self.match_to(slot);
        }
    }

    /// Paints with the texture in `slot` from now on.
    pub fn match_to(&mut self, slot: usize) {
        self.choose(slot);
        self.browser.reveal();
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
