//! Starting a map from scratch.

use eframe::egui::{self, RichText};
use mappie_assets::AssetLibrary;
use mappie_doc::sun::TimeOfDay;
use mappie_doc::{Document, Terrain};

use crate::app::{App, Pending};
use crate::browser;
use crate::terrain::STARTING_TEXTURES;
use crate::theme::{self, icon};
use crate::thumbs::{Form, Thumbnails};

/// Limits on a side of the map, in cells.
pub(crate) const MIN_SIDE: u32 = 1;
pub(crate) const MAX_SIDE: u32 = 1000;
/// What each of [`STARTING_TEXTURES`] is called.
const GROUND_NAMES: [&str; 4] = ["Grass", "Dirt", "Gravel", "Sand"];

/// What covers a new map.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Ground {
    /// No terrain at all.
    None,
    /// One terrain layer without a texture, to give one later.
    #[default]
    Untextured,
    /// One terrain layer of this one of [`STARTING_TEXTURES`].
    Texture(usize),
}

/// What the new map will be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NewMap {
    pub width: u32,
    pub height: u32,
    pub ground: Ground,
    /// How it's lit to start with: the sun or moon and the ambient light.
    pub time: TimeOfDay,
}

impl Default for NewMap {
    fn default() -> Self {
        Self {
            width: 20,
            height: 20,
            ground: Ground::default(),
            time: TimeOfDay::default(),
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
            let label = ui.label("Time of day").on_hover_text(
                "How it's lit: the sun or moon and the light in the shade. \
                 Change either later on the Global page.",
            );
            egui::ComboBox::from_id_salt("time of day")
                .selected_text(self.time.name())
                .show_ui(ui, |ui| {
                    for t in TimeOfDay::ALL {
                        ui.selectable_value(&mut self.time, t, t.name());
                    }
                })
                .response
                .labelled_by(label.id);
            ui.end_row();
        });
        theme::section(ui, "Ground");
        ui.horizontal(|ui| {
            choice(ui, "Untextured", |ui| {
                let on = self.ground == Ground::Untextured;
                if browser::blank_cell(ui, icon::SQUARE, "Untextured", on)
                    .on_hover_text("Start with terrain and choose its texture later")
                    .clicked()
                {
                    self.ground = Ground::Untextured;
                }
            });
            let textures = STARTING_TEXTURES.iter().zip(GROUND_NAMES);
            for (i, (path, name)) in textures.enumerate().filter(|_| has_ground(assets)) {
                choice(ui, name, |ui| {
                    let on = self.ground == Ground::Texture(i);
                    let cell = browser::cell(ui, path, name, Form::Swatch, thumbs, on);
                    if cell.clicked() {
                        self.ground = Ground::Texture(i);
                    }
                });
            }
            choice(ui, "None", |ui| {
                let on = self.ground == Ground::None;
                if browser::blank_cell(ui, icon::PROHIBIT, "No ground", on)
                    .on_hover_text("Start with no terrain")
                    .clicked()
                {
                    self.ground = Ground::None;
                }
            });
        });
    }

    fn document(&self, assets: &AssetLibrary) -> Document {
        let mut doc = Document::new(self.width, self.height);
        self.time.apply(&mut doc.levels[0]);
        doc.levels[0].look = mappie_doc::Look::new_map();
        let texture = match self.ground {
            Ground::None => return doc,
            Ground::Texture(i) if has_ground(assets) => Some(STARTING_TEXTURES[i].to_owned()),
            _ => None,
        };
        doc.levels[0].terrain = Some(Terrain::new(&doc.grid, vec![texture]));
        doc
    }
}

/// The ground textures are Dungeondraft's own, so they may not be there.
fn has_ground(assets: &AssetLibrary) -> bool {
    STARTING_TEXTURES.iter().all(|p| assets.contains(p))
}

/// A square to choose with its name under it.
fn choice(ui: &mut egui::Ui, name: &str, add: impl FnOnce(&mut egui::Ui)) {
    let cell = browser::cell_size(ui.ctx());
    ui.allocate_ui(egui::vec2(cell, cell + 18.0), |ui| {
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
