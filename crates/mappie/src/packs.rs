//! Loading asset packs, and the window for saying where they are.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use eframe::egui::{self, Align, Layout, RichText, WidgetText};
use mappie_assets::AssetLibrary;

use crate::app::App;
use crate::objects::Catalog;
use crate::room::{Asset, room_assets};
use crate::settings;
use crate::theme::{self, icon};

/// Object, door, light and terrain assets.
pub type Catalogs = (Catalog, Catalog, Catalog, Catalog);

/// Everything read from the packs.
pub struct Library {
    pub assets: Arc<AssetLibrary>,
    pub errors: Vec<String>,
    /// How many packs each folder or file held.
    pub found: HashMap<PathBuf, usize>,
    pub tilesets: Vec<Asset>,
    pub walls: Vec<Asset>,
}

/// Reads Dungeondraft's own assets and every pack in `sources`, which are
/// folders of packs or single pack files.
pub fn load(dungeondraft: Option<&Path>, sources: &[PathBuf]) -> Library {
    let mut lib = AssetLibrary::new();
    let mut errors = Vec::new();
    let mut found = HashMap::new();
    match dungeondraft {
        Some(dd) => {
            if let Err(e) = lib.add_pack(dd) {
                errors.push(format!("Dungeondraft assets ({}): {e}", dd.display()));
            }
        }
        None => errors.push(
            "Dungeondraft's own assets aren't set up yet. Find them in File, Asset Packs."
                .to_owned(),
        ),
    }
    for source in sources {
        let packs = if source.is_dir() {
            mappie_assets::find_packs(source)
        } else {
            Ok(vec![source.clone()])
        };
        match packs {
            Ok(packs) => {
                let mut opened = 0;
                for pack in packs {
                    match lib.add_pack(&pack) {
                        Ok(_) => opened += 1,
                        Err(e) => errors.push(format!("{}: {e}", pack.display())),
                    }
                }
                found.insert(source.clone(), opened);
            }
            Err(e) => errors.push(format!("{}: {e}", source.display())),
        }
    }
    let (tilesets, walls) = room_assets(&lib);
    Library {
        assets: Arc::new(lib),
        errors,
        found,
        tilesets,
        walls,
    }
}

pub fn catalogs(assets: &AssetLibrary) -> Catalogs {
    (
        Catalog::new(assets, "objects"),
        Catalog::new(assets, "portals"),
        Catalog::new(assets, "lights"),
        Catalog::new(assets, "terrain"),
    )
}

/// What the window was asked to do.
enum Action {
    ChooseDungeondraft,
    AddFolder,
    AddFiles,
    Remove(PathBuf),
    Close,
}

impl App {
    pub(crate) fn open_packs(&mut self) {
        if !self.is_busy() {
            self.packs_open = true;
        }
    }

    pub(crate) fn packs_dialog(&mut self, ctx: &egui::Context) {
        if !self.packs_open {
            return;
        }
        let mut action = None;
        egui::Modal::new(egui::Id::unique("packs")).show(ctx, |ui| {
            ui.set_width(560.0);
            ui.heading("Asset Packs");
            action = self.packs_ui(ui);
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                action = Some(Action::Close);
            }
        });
        match action {
            Some(Action::ChooseDungeondraft) => {
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("Dungeondraft assets", &["pck"])
                    .set_file_name("Dungeondraft.pck")
                    .pick_file()
                {
                    self.set_dungeondraft(path);
                }
            }
            Some(Action::AddFolder) => {
                if let Some(folder) = rfd::FileDialog::new().pick_folder() {
                    self.add_pack_sources(vec![folder]);
                }
            }
            Some(Action::AddFiles) => {
                if let Some(files) = rfd::FileDialog::new()
                    .add_filter("Dungeondraft pack", &["dungeondraft_pack"])
                    .pick_files()
                {
                    self.add_pack_sources(files);
                }
            }
            Some(Action::Remove(path)) => self.remove_pack_source(&path),
            Some(Action::Close) => self.packs_open = false,
            None => {}
        }
    }

    fn packs_ui(&self, ui: &mut egui::Ui) -> Option<Action> {
        let mut action = None;
        let loading = self.packs_job.is_some();
        ui.add_enabled_ui(!loading, |ui| {
            theme::section(ui, "Dungeondraft's own assets");
            let path = self.dungeondraft.as_deref();
            let (path, change) = match path {
                Some(path) => (path, "Change…"),
                None => (Path::new("Not set"), "Find…"),
            };
            if row(ui, icon::PACKAGE, path, "".into(), |ui| {
                ui.button(change).clicked()
            }) {
                action = Some(Action::ChooseDungeondraft);
            }

            theme::section(ui, "Where your packs are");
            for source in &self.command_line_packs {
                let note = format!("{} · this run only", self.pack_count(source));
                let note = WidgetText::from(RichText::new(note).weak());
                row(ui, source_icon(source), source, note, |_| false);
            }
            for source in &self.settings.packs {
                let note = self.pack_count(source);
                let note = if self.packs_found.get(source) == Some(&0) {
                    RichText::new(note).color(ui.visuals().warn_fg_color)
                } else {
                    RichText::new(note).weak()
                };
                let remove = row(ui, source_icon(source), source, note.into(), |ui| {
                    theme::icon_button(ui, icon::X, false, true, "Remove")
                        .on_hover_text("Stop using these packs. The files are left alone.")
                        .clicked()
                });
                if remove {
                    action = Some(Action::Remove(source.clone()));
                }
            }
            if self.command_line_packs.is_empty() && self.settings.packs.is_empty() {
                ui.weak("None yet. Add the folder you keep your Dungeondraft packs in.");
            }
            ui.horizontal(|ui| {
                if ui
                    .button(format!("{} Add Folder…", icon::FOLDER_PLUS))
                    .clicked()
                {
                    action = Some(Action::AddFolder);
                }
                if ui
                    .button(format!("{} Add Pack Files…", icon::FILE_PLUS))
                    .clicked()
                {
                    action = Some(Action::AddFiles);
                }
            });
        });

        let packs = self.assets.packs();
        theme::section(ui, &format!("Loaded ({})", packs.len()));
        egui::ScrollArea::vertical()
            .id_salt("loaded packs")
            .auto_shrink([false, true])
            .max_height(220.0)
            .show(ui, |ui| {
                self.asset_errors_ui(ui);
                for pack in packs {
                    ui.horizontal(|ui| {
                        ui.label(pack.name());
                        if let Some(author) = pack.meta.as_ref().map(|m| &m.author)
                            && !author.is_empty()
                        {
                            ui.weak(author);
                        }
                    });
                }
            });

        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui.button("Close").clicked() {
                action = Some(Action::Close);
            }
            if loading {
                ui.spinner();
                ui.weak("Loading packs…");
            }
        });
        action
    }

    /// How many packs a folder or file held, in words.
    fn pack_count(&self, source: &Path) -> String {
        match self.packs_found.get(source) {
            Some(0) => "no packs found".to_owned(),
            Some(1) => "1 pack".to_owned(),
            Some(n) => format!("{n} packs"),
            None => String::new(),
        }
    }

    /// Starts using these folders and pack files, and remembers them.
    pub(crate) fn add_pack_sources(&mut self, paths: Vec<PathBuf>) {
        let mut known: Vec<PathBuf> = self
            .command_line_packs
            .iter()
            .chain(&self.settings.packs)
            .map(|p| settings::absolute(p))
            .collect();
        let before = self.settings.packs.len();
        for path in paths {
            let absolute = settings::absolute(&path);
            if !known.contains(&absolute) {
                known.push(absolute.clone());
                self.settings.packs.push(absolute);
            }
        }
        if self.settings.packs.len() != before {
            self.save_settings();
            self.reload_packs();
        }
    }

    pub(crate) fn remove_pack_source(&mut self, path: &Path) {
        self.settings.packs.retain(|p| p != path);
        self.save_settings();
        self.reload_packs();
    }

    fn set_dungeondraft(&mut self, path: PathBuf) {
        self.settings.dungeondraft = Some(path.clone());
        self.dungeondraft = Some(path);
        self.save_settings();
        self.reload_packs();
    }

    /// Reads the packs again in the background. The window stops further
    /// changes until it's finished, so there's only ever one of these.
    fn reload_packs(&mut self) {
        let dungeondraft = self.dungeondraft.clone();
        let sources: Vec<PathBuf> = self
            .command_line_packs
            .iter()
            .chain(&self.settings.packs)
            .cloned()
            .collect();
        self.packs_job = Some(std::thread::spawn(move || {
            let library = load(dungeondraft.as_deref(), &sources);
            let catalogs = catalogs(&library.assets);
            (library, catalogs)
        }));
    }
}

fn source_icon(source: &Path) -> &'static str {
    if source.is_dir() {
        icon::FOLDER
    } else {
        icon::PACKAGE
    }
}

/// A line naming a file or folder, with a note and a control at the far end.
/// Returns what `control` does.
fn row(
    ui: &mut egui::Ui,
    glyph: &str,
    path: &Path,
    note: WidgetText,
    control: impl FnOnce(&mut egui::Ui) -> bool,
) -> bool {
    let size = egui::vec2(ui.available_width(), 26.0);
    let layout = Layout::right_to_left(Align::Center);
    ui.allocate_ui_with_layout(size, layout, |ui| {
        let done = control(ui);
        ui.label(note);
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            ui.label(glyph);
            let text = path.display().to_string();
            ui.add(egui::Label::new(text.as_str()).truncate())
                .on_hover_text(text);
        });
        done
    })
    .inner
}
