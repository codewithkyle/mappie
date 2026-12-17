//! Loading asset packs, and the window for choosing which ones to use.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use eframe::egui::{self, Align, Layout, RichText, Sense, TextWrapMode, UiBuilder};
use mappie_assets::AssetLibrary;

use crate::app::App;
use crate::objects::Catalog;
use crate::room::{Asset, LineAssets, line_assets};
use crate::settings;
use crate::theme::{self, icon};

/// Object, door, light and terrain assets.
pub type Catalogs = (Catalog, Catalog, Catalog, Catalog);

/// Height of a line in the list of packs.
const ROW: f32 = 28.0;
const AUTHOR_WIDTH: f32 = 170.0;
const VERSION_WIDTH: f32 = 56.0;

/// Which packs to read.
#[derive(Clone)]
pub struct Wanted {
    /// Dungeondraft's own assets.
    pub dungeondraft: Option<PathBuf>,
    /// Folders and pack files whose packs are always on.
    pub always: Vec<PathBuf>,
    /// Folders and pack files whose packs can be turned on.
    pub offered: Vec<PathBuf>,
    /// The ids of the packs in `offered` to use.
    pub turned_on: Vec<String>,
}

/// A pack that can be turned on.
pub struct Available {
    pub path: PathBuf,
    pub id: String,
    pub name: String,
    pub author: String,
    pub version: String,
    /// It came from the command line, so it can't be turned off.
    pub always: bool,
}

impl Available {
    /// Finds out what the pack at `path` is. A pack that doesn't say goes by
    /// its file name.
    fn read(path: &Path, always: bool) -> Result<Self, mappie_assets::Error> {
        let meta = mappie_assets::pack_meta(path)?;
        let stem = path
            .file_stem()
            .map_or_else(String::new, |s| s.to_string_lossy().into_owned());
        let meta = meta.unwrap_or_else(|| mappie_assets::PackMeta {
            id: stem.clone(),
            name: stem,
            author: String::new(),
            version: String::new(),
            custom_color_overrides: None,
        });
        Ok(Self {
            path: path.to_owned(),
            id: meta.id,
            name: meta.name,
            author: meta.author,
            version: meta.version,
            always,
        })
    }
}

/// Everything read from the packs.
pub struct Library {
    pub assets: Arc<AssetLibrary>,
    pub errors: Vec<String>,
    /// How many packs each folder or file held.
    pub found: HashMap<PathBuf, usize>,
    pub available: Vec<Available>,
    pub tilesets: Vec<Asset>,
    pub walls: Vec<Asset>,
    pub paths: Vec<Asset>,
    pub fills: Vec<Asset>,
    pub cave_floors: Vec<Asset>,
    pub cave_walls: Vec<Asset>,
}

/// Looks through every folder for packs, then reads Dungeondraft's own assets
/// and the packs that are on.
pub fn load(wanted: &Wanted) -> Library {
    let mut lib = AssetLibrary::new();
    let mut errors = Vec::new();
    match &wanted.dungeondraft {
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

    let mut found = HashMap::new();
    let mut available: Vec<Available> = Vec::new();
    let always = wanted.always.iter().map(|s| (s, true));
    for (source, always) in always.chain(wanted.offered.iter().map(|s| (s, false))) {
        let packs = if source.is_dir() {
            mappie_assets::find_packs(source)
        } else {
            Ok(vec![source.clone()])
        };
        let packs = match packs {
            Ok(packs) => packs,
            Err(e) => {
                errors.push(format!("{}: {e}", source.display()));
                continue;
            }
        };
        let mut opened = 0;
        for path in packs {
            match Available::read(&path, always) {
                Ok(pack) => {
                    opened += 1;
                    if !available.iter().any(|p| p.id == pack.id) {
                        available.push(pack);
                    }
                }
                Err(e) => errors.push(format!("{}: {e}", path.display())),
            }
        }
        found.insert(source.clone(), opened);
    }
    available.sort_by_cached_key(|p| p.name.to_lowercase());

    for pack in &available {
        if (pack.always || wanted.turned_on.contains(&pack.id))
            && let Err(e) = lib.add_pack(&pack.path)
        {
            errors.push(format!("{}: {e}", pack.path.display()));
        }
    }
    let LineAssets {
        tilesets,
        walls,
        paths,
        fills,
    } = line_assets(&lib);
    let (cave_floors, cave_walls) = crate::caves::cave_assets(&lib, &tilesets);
    Library {
        assets: Arc::new(lib),
        errors,
        found,
        available,
        tilesets,
        walls,
        paths,
        fills,
        cave_floors,
        cave_walls,
    }
}

pub fn catalogs(assets: &AssetLibrary) -> Catalogs {
    // Read while there's a thread to do it on.
    assets.surface_color("");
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
    Turn(Vec<String>, bool),
    Close,
}

impl App {
    pub(crate) fn open_packs(&mut self) {
        if !self.is_busy() {
            self.packs_open = true;
        }
    }

    pub(crate) fn is_on(&self, pack: &Available) -> bool {
        pack.always || self.settings.turned_on.contains(&pack.id)
    }

    pub(crate) fn packs_dialog(&mut self, ctx: &egui::Context) {
        if !self.packs_open {
            return;
        }
        let mut action = None;
        egui::Modal::new(egui::Id::unique("packs")).show(ctx, |ui| {
            ui.set_width(660.0);
            ui.heading("Asset Packs");
            ui.add_space(4.0);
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
            Some(Action::Turn(ids, on)) => self.turn_packs(&ids, on),
            Some(Action::Close) => self.packs_open = false,
            None => {}
        }
    }

    fn packs_ui(&mut self, ui: &mut egui::Ui) -> Option<Action> {
        let mut action = None;
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.packs_search)
                    .hint_text(format!("{} Search packs", icon::MAGNIFYING_GLASS))
                    .desired_width(240.0),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .button(format!("{} Add Pack Files…", icon::FILE_PLUS))
                    .clicked()
                {
                    action = Some(Action::AddFiles);
                }
                if ui
                    .button(format!("{} Add Folder…", icon::FOLDER_PLUS))
                    .clicked()
                {
                    action = Some(Action::AddFolder);
                }
            });
        });
        ui.add_space(2.0);

        let search = self.packs_search.trim().to_lowercase();
        let shown: Vec<&Available> = self
            .packs_available
            .iter()
            .filter(|p| {
                p.name.to_lowercase().contains(&search) || p.author.to_lowercase().contains(&search)
            })
            .collect();
        let on = self
            .packs_available
            .iter()
            .filter(|p| self.is_on(p))
            .count();
        if !self.packs_available.is_empty() {
            ui.horizontal(|ui| {
                ui.weak(format!("{on} of {} on", self.packs_available.len()));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let turnable = || {
                        shown
                            .iter()
                            .filter(|p| !p.always)
                            .map(|p| p.id.clone())
                            .collect::<Vec<_>>()
                    };
                    if ui
                        .button("Turn All Off")
                        .on_hover_text("Turn off every pack listed")
                        .clicked()
                    {
                        action = Some(Action::Turn(turnable(), false));
                    }
                    if ui
                        .button("Turn All On")
                        .on_hover_text("Turn on every pack listed")
                        .clicked()
                    {
                        action = Some(Action::Turn(turnable(), true));
                    }
                });
            });
        }

        let height = (ui.ctx().content_rect().height() - 300.0).clamp(140.0, 420.0);
        egui::Frame::new()
            .fill(ui.visuals().extreme_bg_color)
            .corner_radius(4.0)
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("packs list")
                    .auto_shrink(false)
                    .max_height(height)
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        for (i, pack) in shown.iter().enumerate() {
                            let on = self.is_on(pack);
                            if pack_row(ui, pack, on, i % 2 == 1) {
                                action = Some(Action::Turn(vec![pack.id.clone()], !on));
                            }
                        }
                        if shown.is_empty() {
                            ui.add_space(height * 0.4);
                            ui.vertical_centered(|ui| {
                                ui.weak(if self.packs_available.is_empty() {
                                    "No packs yet. Add the folder you keep your Dungeondraft packs in."
                                } else {
                                    "No packs match that search."
                                });
                            });
                        }
                    });
            });

        if !self.asset_errors.is_empty() {
            ui.add_space(4.0);
            egui::ScrollArea::vertical()
                .id_salt("pack errors")
                .max_height(64.0)
                .show(ui, |ui| {
                    let warn = ui.visuals().warn_fg_color;
                    for e in &self.asset_errors {
                        let text = RichText::new(format!("{} {e}", icon::WARNING)).color(warn);
                        ui.add(egui::Label::new(text).truncate())
                            .on_hover_text(e.as_str());
                    }
                });
        }

        ui.add_space(4.0);
        let unset = self.packs_available.is_empty() || self.dungeondraft.is_none();
        egui::CollapsingHeader::new("Locations")
            .id_salt("pack locations")
            .default_open(unset)
            .show(ui, |ui| {
                if let Some(a) = self.locations_ui(ui) {
                    action = Some(a);
                }
            });

        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui.button("Done").clicked() {
                action = Some(Action::Close);
            }
            if self.packs_job.is_some() {
                ui.spinner();
                ui.weak("Loading packs…");
            }
        });
        action
    }

    /// Where Dungeondraft's own assets and the packs are kept.
    fn locations_ui(&self, ui: &mut egui::Ui) -> Option<Action> {
        let mut action = None;
        let (place, change) = match &self.dungeondraft {
            Some(path) => (path.display().to_string(), "Change…"),
            None => ("Not set".to_owned(), "Find…"),
        };
        if row(
            ui,
            icon::PACKAGE,
            "Dungeondraft's own assets",
            &place,
            "",
            |ui| ui.button(change).clicked(),
        ) {
            action = Some(Action::ChooseDungeondraft);
        }
        for source in &self.command_line_packs {
            let note = format!("{}, this run only", self.pack_count(source));
            let place = source.display().to_string();
            row(
                ui,
                source_icon(source),
                short(source),
                &place,
                &note,
                |_| false,
            );
        }
        for source in &self.settings.packs {
            let place = source.display().to_string();
            let note = self.pack_count(source);
            let remove = row(
                ui,
                source_icon(source),
                short(source),
                &place,
                &note,
                |ui| {
                    theme::icon_button(ui, icon::X, false, true, "Remove")
                        .on_hover_text("Stop using these packs. The files are left alone.")
                        .clicked()
                },
            );
            if remove {
                action = Some(Action::Remove(source.clone()));
            }
        }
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

    /// Lists the packs in these folders and files, and remembers them. Their
    /// packs start off.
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

    /// Turns the packs with these ids on or off.
    pub(crate) fn turn_packs(&mut self, ids: &[String], on: bool) {
        let turned_on = &mut self.settings.turned_on;
        let before = turned_on.clone();
        turned_on.retain(|id| !ids.contains(id));
        if on {
            turned_on.extend_from_slice(ids);
        }
        turned_on.sort();
        if *turned_on != before {
            self.save_settings();
            self.reload_packs();
        }
    }

    fn set_dungeondraft(&mut self, path: PathBuf) {
        self.settings.dungeondraft = Some(path.clone());
        self.dungeondraft = Some(path);
        self.save_settings();
        self.reload_packs();
    }

    /// Reads the packs again in the background. If that's already happening,
    /// it's done over once finished, so there's only ever one of these and
    /// the window can keep taking changes.
    pub(crate) fn reload_packs(&mut self) {
        if self.packs_job.is_some() {
            self.packs_stale = true;
            return;
        }
        let wanted = Wanted {
            dungeondraft: self.dungeondraft.clone(),
            always: self.command_line_packs.clone(),
            offered: self.settings.packs.clone(),
            turned_on: self.settings.turned_on.clone(),
        };
        self.packs_job = Some(std::thread::spawn(move || {
            let library = load(&wanted);
            let catalogs = catalogs(&library.assets);
            (library, catalogs)
        }));
    }

    /// Notes which packs the open map needs that are off, so that it can ask.
    pub(crate) fn ask_about_map_packs(&mut self) {
        let Some(open) = &self.doc else { return };
        let used = open.doc.used_packs();
        self.packs_question = None;
        self.map_packs = self
            .packs_available
            .iter()
            .filter(|p| used.contains(p.id.as_str()) && !self.is_on(p))
            .map(|p| p.id.clone())
            .collect();
    }

    pub(crate) fn map_packs_dialog(&mut self, ctx: &egui::Context) {
        if self.map_packs.is_empty() {
            return;
        }
        let mut choice = None;
        let one = self.map_packs.len() == 1;
        let (heading, said) = match &self.packs_question {
            None if one => (
                "Turn on this map's packs?".to_owned(),
                "This map uses a pack that's off. Without it, some of the map will be missing."
                    .to_owned(),
            ),
            None => (
                "Turn on this map's packs?".to_owned(),
                "This map uses packs that are off. Without them, some of the map will be missing."
                    .to_owned(),
            ),
            Some(what) if one => (
                "Turn on the pack it needs?".to_owned(),
                format!("{what} uses a pack that's off. Without it, some pieces will be missing."),
            ),
            Some(what) => (
                "Turn on the packs it needs?".to_owned(),
                format!(
                    "{what} uses packs that are off. Without them, some pieces will be missing."
                ),
            ),
        };
        egui::Modal::new(egui::Id::unique("map packs")).show(ctx, |ui| {
            ui.set_width(420.0);
            ui.heading(heading);
            ui.add_space(4.0);
            ui.label(said);
            ui.add_space(4.0);
            egui::ScrollArea::vertical()
                .id_salt("map packs list")
                .max_height(220.0)
                .show(ui, |ui| {
                    for pack in &self.packs_available {
                        if self.map_packs.contains(&pack.id) {
                            ui.label(format!("{} {}", icon::PACKAGE, pack.name));
                        }
                    }
                });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button("Turn On").clicked() {
                    choice = Some(true);
                }
                if ui.button("Leave Off").clicked()
                    || ui.input(|i| i.key_pressed(egui::Key::Escape))
                {
                    choice = Some(false);
                }
            });
        });
        if let Some(turn_on) = choice {
            let ids = std::mem::take(&mut self.map_packs);
            self.packs_question = None;
            if turn_on {
                self.turn_packs(&ids, true);
            } else {
                self.declined_packs.extend(ids);
            }
        }
    }
}

fn source_icon(source: &Path) -> &'static str {
    if source.is_dir() {
        icon::FOLDER
    } else {
        icon::PACKAGE
    }
}

/// The last part of a path, which is the part that tells them apart.
fn short(path: &Path) -> &str {
    path.file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("")
}

/// A line of the list of packs. Clicking anywhere on it counts. Returns
/// whether it was clicked.
fn pack_row(ui: &mut egui::Ui, pack: &Available, on: bool, stripe: bool) -> bool {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW), Sense::hover());
    let sense = if pack.always {
        Sense::hover()
    } else {
        Sense::click()
    };
    let line = ui.interact(rect, ui.scope_id().with(&pack.id), sense);
    let fill = ui.visuals().faint_bg_color;
    if line.contains_pointer() && !pack.always {
        ui.painter()
            .rect_filled(rect, 0.0, ui.visuals().widgets.hovered.weak_bg_fill);
    } else if stripe {
        ui.painter().rect_filled(rect, 0.0, fill);
    }

    let layout = Layout::right_to_left(Align::Center);
    let inner = rect.shrink2(egui::vec2(8.0, 0.0));
    let mut row = ui.new_child(UiBuilder::new().max_rect(inner).layout(layout));
    slot(&mut row, VERSION_WIDTH, &pack.version);
    slot(&mut row, AUTHOR_WIDTH, &pack.author);
    let tick = row
        .with_layout(Layout::left_to_right(Align::Center), |ui| {
            ui.style_mut().wrap_mode = Some(TextWrapMode::Truncate);
            let mut on = on;
            let tick = egui::Checkbox::new(&mut on, pack.name.as_str());
            ui.add_enabled(!pack.always, tick)
        })
        .inner;
    let tick = if pack.always {
        tick.on_disabled_hover_text("Given on the command line, so it's always on for this run.")
    } else {
        tick.on_hover_text(pack.name.as_str())
    };
    tick.clicked() || line.clicked()
}

/// A column of faint text at the end of a line.
fn slot(ui: &mut egui::Ui, width: f32, text: &str) {
    let layout = Layout::left_to_right(Align::Center);
    ui.allocate_ui_with_layout(egui::vec2(width, ROW), layout, |ui| {
        ui.set_min_width(width);
        ui.add(
            egui::Label::new(RichText::new(text).weak())
                .truncate()
                .selectable(false),
        );
    });
}

/// A line naming a file or folder, with a note and a control at the far end.
/// Hovering shows where it is. Returns what `control` does.
fn row(
    ui: &mut egui::Ui,
    glyph: &str,
    name: &str,
    place: &str,
    note: &str,
    control: impl FnOnce(&mut egui::Ui) -> bool,
) -> bool {
    let size = egui::vec2(ui.available_width(), 26.0);
    let layout = Layout::right_to_left(Align::Center);
    ui.allocate_ui_with_layout(size, layout, |ui| {
        let done = control(ui);
        ui.weak(note);
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            ui.label(glyph);
            ui.add(egui::Label::new(name).truncate())
                .on_hover_text(place);
        });
        done
    })
    .inner
}
