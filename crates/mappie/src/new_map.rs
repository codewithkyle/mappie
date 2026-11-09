//! Starting a map from scratch.

use eframe::egui::{self, RichText};
use mappie_assets::AssetLibrary;
use mappie_doc::{Document, Terrain};

use crate::app::{App, Pending};
use crate::browser::{self, CELL};
use crate::terrain::STARTING_TEXTURES;
use crate::theme::{self, icon};
use crate::thumbs::{Form, Thumbnails};

/// Limits on a side of the map, in cells.
const MIN_SIDE: u32 = 4;
const MAX_SIDE: u32 = 256;
/// Common sizes to start from: name, width, height.
const PRESETS: [(&str, u32, u32); 3] = [("Small", 20, 15), ("Medium", 40, 30), ("Large", 70, 50)];
/// What each of [`STARTING_TEXTURES`] is called.
const GROUND_NAMES: [&str; 4] = ["Grass", "Dirt", "Gravel", "Sand"];

/// What the new map will be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NewMap {
    pub width: u32,
    pub height: u32,
    /// Which of [`STARTING_TEXTURES`] covers the map, if any.
    pub ground: Option<usize>,
}

impl Default for NewMap {
    fn default() -> Self {
        Self {
            width: 40,
            height: 30,
            ground: Some(0),
        }
    }
}

impl NewMap {
    fn ui(&mut self, ui: &mut egui::Ui, assets: &AssetLibrary, thumbs: &mut Thumbnails) {
        theme::form(ui, "new map", |ui| {
            for (label, side) in [("Width", &mut self.width), ("Height", &mut self.height)] {
                ui.label(label);
                ui.add(
                    egui::DragValue::new(side)
                        .range(MIN_SIDE..=MAX_SIDE)
                        .suffix(" cells"),
                );
                ui.end_row();
            }
        });
        ui.horizontal(|ui| {
            for (name, width, height) in PRESETS {
                let on = (self.width, self.height) == (width, height);
                if ui
                    .selectable_label(on, name)
                    .on_hover_text(format!("{width} × {height} cells"))
                    .clicked()
                {
                    (self.width, self.height) = (width, height);
                }
            }
        });
        if !has_ground(assets) {
            return;
        }
        theme::section(ui, "Ground");
        ui.horizontal(|ui| {
            for (i, (path, name)) in STARTING_TEXTURES.iter().zip(GROUND_NAMES).enumerate() {
                choice(ui, name, |ui| {
                    let cell =
                        browser::cell(ui, path, name, Form::Swatch, thumbs, self.ground == Some(i));
                    if cell.clicked() {
                        self.ground = Some(i);
                    }
                });
            }
            choice(ui, "None", |ui| {
                let on = self.ground.is_none();
                if browser::blank_cell(ui, icon::PROHIBIT, "No ground", on)
                    .on_hover_text("Start with no terrain")
                    .clicked()
                {
                    self.ground = None;
                }
            });
        });
    }

    fn document(&self, assets: &AssetLibrary) -> Document {
        let mut doc = Document::new(self.width, self.height);
        if let Some(ground) = self.ground.filter(|_| has_ground(assets)) {
            let mut slots = STARTING_TEXTURES.map(|p| Some(p.to_owned())).to_vec();
            slots.swap(0, ground);
            doc.levels[0].terrain = Some(Terrain::new(&doc.grid, slots));
        }
        doc
    }
}

/// The ground textures are Dungeondraft's own, so they may not be there.
fn has_ground(assets: &AssetLibrary) -> bool {
    STARTING_TEXTURES.iter().all(|p| assets.contains(p))
}

/// A square to choose with its name under it.
fn choice(ui: &mut egui::Ui, name: &str, add: impl FnOnce(&mut egui::Ui)) {
    ui.allocate_ui(egui::vec2(CELL, CELL + 18.0), |ui| {
        ui.vertical_centered(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            add(ui);
            ui.label(RichText::new(name).small());
        });
    });
}

impl App {
    pub(crate) fn open_new_map(&mut self) {
        if !self.is_busy() {
            self.new_map_open = true;
        }
    }

    pub(crate) fn new_map_dialog(&mut self, ctx: &egui::Context) {
        if !self.new_map_open {
            return;
        }
        let mut choice = None;
        egui::Modal::new(egui::Id::unique("new map")).show(ctx, |ui| {
            ui.set_width(380.0);
            ui.heading("New Map");
            ui.add_space(4.0);
            self.new_map.ui(ui, &self.assets, &mut self.thumbs);
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button("Create").clicked() {
                    choice = Some(true);
                }
                if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    choice = Some(false);
                }
            });
        });
        if let Some(create) = choice {
            self.new_map_open = false;
            if create {
                self.request(ctx, Pending::Create(self.new_map));
            }
        }
    }

    /// Replaces what's open with the map `new` describes.
    pub(crate) fn create(&mut self, new: NewMap) {
        let doc = new.document(&self.assets);
        self.show_document(doc, None, Vec::new());
    }
}
