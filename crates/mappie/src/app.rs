use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use eframe::egui;
use eframe::egui_wgpu::RenderState;
use mappie_assets::AssetLibrary;
use mappie_doc::edit::{EditBuilder, Element, History};
use mappie_doc::{Color, Document};
use mappie_render::{LoadReport, Renderer, ViewOptions};

use crate::Args;
use crate::doors::DoorTool;
use crate::export;
use crate::inspector;
use crate::lights::LightTool;
use crate::objects::{Catalog, ObjectTool};
use crate::pick::Sprite;
use crate::room::{Asset, RoomTool, room_assets};
use crate::select::{Changed, SelectTool, Selection, Target};
use crate::terrain::TerrainTool;
use crate::thumbs::Thumbnails;
use crate::viewport::Viewport;

pub struct App {
    pub(crate) render_state: RenderState,
    assets: Arc<AssetLibrary>,
    /// Problems loading asset packs at startup.
    asset_errors: Vec<String>,
    pub(crate) doc: Option<OpenDoc>,
    pub(crate) level: usize,
    pub(crate) viewport: Viewport,
    view: ViewOptions,
    pub(crate) tool: Tool,
    pub(crate) select: SelectTool,
    pub(crate) room: RoomTool,
    pub(crate) objects: ObjectTool,
    pub(crate) doors: DoorTool,
    pub(crate) lights: LightTool,
    pub(crate) terrain: TerrainTool,
    /// Floor tilesets and wall textures the room tool offers.
    pub(crate) tilesets: Vec<Asset>,
    pub(crate) wall_textures: Vec<Asset>,
    /// Object, door, light and terrain assets, gathered in the background at startup.
    pub(crate) catalog: Option<Catalog>,
    pub(crate) door_catalog: Option<Catalog>,
    pub(crate) light_catalog: Option<Catalog>,
    pub(crate) terrain_catalog: Option<Catalog>,
    catalog_job: Option<JoinHandle<(Catalog, Catalog, Catalog, Catalog)>>,
    pub(crate) thumbs: Thumbnails,
    /// Waiting on the unsaved-changes prompt before doing this.
    confirm: Option<Pending>,
    /// The export dialog is showing.
    export_open: bool,
    pub(crate) export: export::Settings,
    /// An image being written to disk; gives where it went.
    pub(crate) export_job: Option<JoinHandle<Result<PathBuf, String>>>,
    /// The last image exported and when, to say so for a while.
    exported: Option<(PathBuf, Instant)>,
    /// Unsaved changes were dealt with; let the window close.
    allow_close: bool,
    title: String,
    pub(crate) error: Option<String>,
}

pub(crate) struct OpenDoc {
    pub(crate) doc: Document,
    path: PathBuf,
    import_warnings: Vec<String>,
    report: LoadReport,
    pub(crate) history: History,
    pub(crate) selection: Selection,
    /// `history.state()` when last saved.
    saved_state: u64,
    /// Map-wide settings (lighting, shadows) changed since the last save.
    settings_changed: bool,
}

impl OpenDoc {
    fn is_dirty(&self) -> bool {
        self.settings_changed || self.history.state() != self.saved_state
    }

    fn name(&self) -> String {
        self.path
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
    }
}

/// What the primary button does on the map.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tool {
    Select,
    Room,
    Object,
    Door,
    Light,
    Terrain,
}

/// Each tool with its name and shortcut key.
const TOOLS: [(Tool, &str, &str); 6] = [
    (Tool::Select, "Select", "V"),
    (Tool::Room, "Room", "B"),
    (Tool::Object, "Object", "O"),
    (Tool::Door, "Door", "D"),
    (Tool::Light, "Light", "L"),
    (Tool::Terrain, "Terrain", "T"),
];

/// Something that discards the open document once unsaved changes are
/// saved or dropped.
#[derive(Debug, Clone)]
enum Pending {
    /// Ask for a map and open it.
    Open,
    Quit,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, args: Args) -> Self {
        let render_state = cc
            .wgpu_render_state
            .clone()
            .expect("Mappie needs the wgpu backend");
        let renderer = Renderer::new(
            &render_state.device,
            &render_state.queue,
            render_state.target_format,
        );
        render_state
            .renderer
            .write()
            .callback_resources
            .insert(renderer);

        let (assets, asset_errors) = load_assets(&args.dd, &args.packs);
        let assets = Arc::new(assets);
        let (tilesets, wall_textures) = room_assets(&assets);
        let thumbs = Thumbnails::new(assets.clone(), cc.egui_ctx.clone());
        let catalog_job = {
            let assets = assets.clone();
            std::thread::spawn(move || {
                (
                    Catalog::new(&assets, "objects"),
                    Catalog::new(&assets, "portals"),
                    Catalog::new(&assets, "lights"),
                    Catalog::new(&assets, "terrain"),
                )
            })
        };
        let mut app = Self {
            render_state,
            assets,
            asset_errors,
            doc: None,
            level: 0,
            viewport: Viewport::default(),
            view: ViewOptions::default(),
            tool: Tool::Select,
            select: SelectTool::default(),
            room: RoomTool::default(),
            objects: ObjectTool::default(),
            doors: DoorTool::default(),
            lights: LightTool::default(),
            terrain: TerrainTool::default(),
            tilesets,
            wall_textures,
            catalog: None,
            door_catalog: None,
            light_catalog: None,
            terrain_catalog: None,
            catalog_job: Some(catalog_job),
            thumbs,
            confirm: None,
            export_open: false,
            export: export::Settings::default(),
            export_job: None,
            exported: None,
            allow_close: false,
            title: String::new(),
            error: None,
        };
        if let Some(map) = &args.map {
            app.open(map);
        }
        app
    }

    fn open(&mut self, path: &Path) {
        match open_document(path) {
            Ok((doc, import_warnings)) => {
                self.doc = Some(OpenDoc {
                    doc,
                    path: path.to_owned(),
                    import_warnings,
                    report: LoadReport::default(),
                    history: History::default(),
                    selection: Selection::new(),
                    saved_state: 0,
                    settings_changed: false,
                });
                self.load_level(0);
                self.viewport.fit_pending = true;
                self.error = None;
            }
            Err(e) => self.error = Some(format!("{e:#}")),
        }
    }

    fn load_level(&mut self, index: usize) {
        self.room.cancel();
        self.lights.cancel();
        self.terrain.forget();
        self.objects.forget();
        let Some(open) = &mut self.doc else { return };
        if index != self.level {
            open.selection.clear();
        }
        self.level = index;
        let rs = &self.render_state;
        let mut renderer = rs.renderer.write();
        let r = renderer.callback_resources.get_mut::<Renderer>().unwrap();
        open.report = r.load_level(&rs.device, &rs.queue, &open.doc, index, &self.assets);
    }

    /// Recomputes lighting after lights or lighting settings change.
    fn relight(&mut self) {
        self.refresh(Changed {
            lighting: true,
            ..Changed::default()
        });
    }

    /// Brings the renderer up to date after the level's elements change.
    fn refresh(&mut self, changed: Changed) {
        let Some(open) = &mut self.doc else { return };
        if !changed.geometry && !changed.lighting && !changed.terrain && changed.painted.is_none() {
            return;
        }
        let rs = &self.render_state;
        let mut renderer = rs.renderer.write();
        let r = renderer.callback_resources.get_mut::<Renderer>().unwrap();
        let mut failed = Vec::new();
        if changed.terrain {
            failed = r.update_terrain(&rs.device, &rs.queue, &open.doc, self.level, &self.assets);
        } else if let Some(region) = changed.painted {
            r.paint_terrain(&rs.queue, &open.doc, self.level, region);
        }
        if changed.geometry {
            failed.extend(r.update_level(
                &rs.device,
                &rs.queue,
                &open.doc,
                self.level,
                &self.assets,
            ));
        }
        for f in failed {
            if !open.report.failed.contains(&f) {
                open.report.failed.push(f);
            }
        }
        if changed.lighting {
            r.relight(&rs.device, &rs.queue, &open.doc, self.level, &self.assets);
        }
    }

    /// Runs `f` on the open document's current level and redraws what it changed.
    fn edit(&mut self, f: impl FnOnce(&mut Target) -> Changed) {
        if self.is_busy() {
            return;
        }
        let Some(open) = &mut self.doc else { return };
        let changed = f(&mut Target {
            doc: &mut open.doc,
            level: self.level,
            history: &mut open.history,
            selection: &mut open.selection,
        });
        self.refresh(changed);
    }

    fn undo(&mut self, redo: bool) {
        if self.is_busy() {
            return;
        }
        let Some(open) = &mut self.doc else { return };
        let edit = if redo {
            open.history.redo(&mut open.doc)
        } else {
            open.history.undo(&mut open.doc)
        };
        let Some(edit) = edit else { return };
        // Select what the step touched, so it's visible what changed.
        let (level, touched, terrain) = (edit.level, edit.touched(redo), edit.changes_terrain());
        if level == self.level {
            self.refresh(Changed {
                geometry: true,
                lighting: true,
                terrain,
                painted: None,
            });
        } else {
            self.load_level(level);
        }
        if let Some(open) = &mut self.doc {
            let level = &open.doc.levels[self.level];
            open.selection = touched
                .into_iter()
                .filter(|&r| level.element(r).is_some())
                .collect();
        }
    }

    /// A tool is partway through something that undo or switching tools
    /// would disturb.
    fn is_busy(&self) -> bool {
        self.select.is_busy() || self.terrain.is_busy() || self.objects.is_busy()
    }

    /// A dialog is waiting for an answer, so the map shouldn't react.
    fn is_modal(&self) -> bool {
        self.confirm.is_some() || self.export_open
    }

    fn is_dirty(&self) -> bool {
        self.doc.as_ref().is_some_and(OpenDoc::is_dirty)
    }

    /// Saves in place if the map is already a .mappie file. Returns whether it saved.
    fn save(&mut self) -> bool {
        let Some(open) = &self.doc else { return false };
        if open.path.extension().is_none_or(|e| e != "mappie") {
            return self.save_as();
        }
        let path = open.path.clone();
        self.save_to(path)
    }

    /// Returns whether it saved.
    fn save_as(&mut self) -> bool {
        let Some(open) = &self.doc else { return false };
        let stem = open
            .path
            .file_stem()
            .map_or("map".into(), |s| s.to_string_lossy().into_owned());
        let Some(path) = rfd::FileDialog::new()
            .add_filter("Mappie map", &["mappie"])
            .set_file_name(format!("{stem}.mappie"))
            .save_file()
        else {
            return false;
        };
        self.save_to(path)
    }

    fn save_to(&mut self, path: PathBuf) -> bool {
        let Some(open) = &mut self.doc else {
            return false;
        };
        match open.doc.save(&path) {
            Ok(()) => {
                open.path = path;
                open.saved_state = open.history.state();
                open.settings_changed = false;
                true
            }
            Err(e) => {
                self.error = Some(format!("Saving {}: {e}", path.display()));
                false
            }
        }
    }

    fn open_export(&mut self) {
        if self.doc.is_some() && self.export_job.is_none() && !self.is_busy() {
            self.export_open = true;
        }
    }

    fn export_dialog(&mut self, ctx: &egui::Context) {
        if !self.export_open {
            return;
        }
        let Some(open) = &self.doc else {
            self.export_open = false;
            return;
        };
        let doc = &open.doc;
        let mut choice = None;
        egui::Modal::new(egui::Id::unique("export")).show(ctx, |ui| {
            ui.set_width(360.0);
            ui.heading("Export Image");
            if doc.levels.len() > 1 {
                ui.label(format!("Level: {}", doc.levels[self.level].name));
            }
            ui.add_space(4.0);
            self.export.ui(ui, &doc.grid, doc.lighting.enabled);
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let allowed = self.export.problem(&doc.grid).is_none();
                if ui
                    .add_enabled(allowed, egui::Button::new("Export…"))
                    .clicked()
                {
                    choice = Some(true);
                }
                if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    choice = Some(false);
                }
            });
        });
        if let Some(export) = choice {
            self.export_open = false;
            if export {
                self.export_as();
            }
        }
    }

    /// Asks where to put the image, then exports it.
    fn export_as(&mut self) {
        let Some(open) = &self.doc else { return };
        let stem = open
            .path
            .file_stem()
            .map_or("map".into(), |s| s.to_string_lossy().into_owned());
        let name = match open.doc.levels.len() {
            0 | 1 => stem,
            _ => format!("{stem} - {}", open.doc.levels[self.level].name),
        };
        let extension = self.export.format.extension();
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("Image", &[extension])
            .set_file_name(format!("{name}.{extension}"))
            .save_file()
        {
            self.export_to(path);
        }
    }

    /// Draws the current level, then writes it to `path` in the background.
    pub(crate) fn export_to(&mut self, path: PathBuf) {
        let Some(open) = &self.doc else { return };
        if self.export_job.is_some() {
            return;
        }
        let (path, format) = self.export.destination(path);
        let settings = export::Settings {
            format,
            ..self.export
        };
        let grid = &open.doc.grid;
        if let Some(problem) = settings.problem(grid) {
            self.error = Some(problem);
            return;
        }
        let rs = &self.render_state;
        let mut renderer = rs.renderer.write();
        let r = renderer.callback_resources.get_mut::<Renderer>().unwrap();
        let drawn = r.render_image(
            &rs.device,
            &rs.queue,
            &settings.camera(grid),
            settings.size(grid),
            &settings.view(),
        );
        match drawn {
            Ok(image) => {
                self.error = None;
                self.exported = None;
                self.export_job = Some(std::thread::spawn(move || {
                    export::save(&image, &path, format).map(|()| path)
                }));
            }
            Err(e) => self.error = Some(format!("Exporting: {e}")),
        }
    }

    fn finish_export(&mut self) {
        let Some(job) = self.export_job.take_if(|j| j.is_finished()) else {
            return;
        };
        match job.join() {
            Ok(Ok(path)) => self.exported = Some((path, Instant::now())),
            Ok(Err(e)) => self.error = Some(e),
            Err(_) => self.error = Some("Exporting failed unexpectedly.".to_owned()),
        }
    }

    /// Does `action`, first asking about unsaved changes if there are any.
    fn request(&mut self, ctx: &egui::Context, action: Pending) {
        if self.is_dirty() {
            self.confirm = Some(action);
        } else {
            self.perform(ctx, action);
        }
    }

    fn perform(&mut self, ctx: &egui::Context, action: Pending) {
        match action {
            Pending::Open => {
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("Maps", &["mappie", "dungeondraft_map"])
                    .pick_file()
                {
                    self.open(&path);
                }
            }
            Pending::Quit => {
                self.allow_close = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    fn confirm_dialog(&mut self, ctx: &egui::Context) {
        let Some(action) = self.confirm.clone() else {
            return;
        };
        let name = self.doc.as_ref().map(OpenDoc::name).unwrap_or_default();
        let mut choice = None;
        egui::Modal::new(egui::Id::unique("unsaved")).show(ctx, |ui| {
            ui.set_width(320.0);
            ui.heading("Unsaved changes");
            ui.label(format!("Save changes to {name} first?"));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button("Save").clicked() {
                    choice = Some(0);
                }
                if ui.button("Don't save").clicked() {
                    choice = Some(1);
                }
                if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    choice = Some(2);
                }
            });
        });
        match choice {
            Some(0) => {
                self.confirm = None;
                if self.save() {
                    self.perform(ctx, action);
                }
            }
            Some(1) => {
                self.confirm = None;
                self.perform(ctx, action);
            }
            Some(_) => self.confirm = None,
            None => {}
        }
    }

    fn menu_bar(&mut self, ui: &mut egui::Ui) {
        let has_doc = self.doc.is_some();
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("File", |ui| {
                if ui.button("Open…").clicked() {
                    self.request(ui.ctx(), Pending::Open);
                }
                if ui
                    .add_enabled(has_doc, egui::Button::new("Save").shortcut_text("Ctrl+S"))
                    .clicked()
                {
                    self.save();
                }
                if ui
                    .add_enabled(
                        has_doc,
                        egui::Button::new("Save As…").shortcut_text("Ctrl+Shift+S"),
                    )
                    .clicked()
                {
                    self.save_as();
                }
                ui.separator();
                if ui
                    .add_enabled(
                        has_doc && self.export_job.is_none(),
                        egui::Button::new("Export Image…").shortcut_text("Ctrl+E"),
                    )
                    .clicked()
                {
                    self.open_export();
                }
                ui.separator();
                if ui.button("Quit").clicked() {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                }
            });
            ui.menu_button("Edit", |ui| {
                let history = self.doc.as_ref().map(|o| &o.history);
                let undo = history
                    .and_then(History::undo_label)
                    .map(|l| format!("Undo {l}"));
                let redo = history
                    .and_then(History::redo_label)
                    .map(|l| format!("Redo {l}"));
                let selected = self.doc.as_ref().is_some_and(|o| !o.selection.is_empty());
                let item = |ui: &mut egui::Ui, enabled: bool, text: &str, keys: &str| {
                    ui.add_enabled(enabled, egui::Button::new(text).shortcut_text(keys))
                        .clicked()
                };
                if item(
                    ui,
                    undo.is_some(),
                    undo.as_deref().unwrap_or("Undo"),
                    "Ctrl+Z",
                ) {
                    self.undo(false);
                }
                if item(
                    ui,
                    redo.is_some(),
                    redo.as_deref().unwrap_or("Redo"),
                    "Ctrl+Shift+Z",
                ) {
                    self.undo(true);
                }
                ui.separator();
                if item(ui, selected, "Duplicate", "Ctrl+D") {
                    self.edit(|t| t.duplicate(t.duplicate_offset()));
                }
                if item(ui, selected, "Delete", "Del") {
                    self.edit(|t| t.delete());
                }
                ui.separator();
                if item(ui, has_doc, "Select All", "Ctrl+A") {
                    let filter = self.select.filter;
                    self.edit(|t| {
                        t.select_all(filter);
                        Changed::default()
                    });
                }
                if item(ui, selected, "Deselect", "Esc") {
                    self.edit(|t| {
                        t.selection.clear();
                        Changed::default()
                    });
                }
            });
            ui.menu_button("Tools", |ui| {
                for (tool, label, keys) in TOOLS {
                    let on = self.tool == tool;
                    if ui
                        .add(egui::Button::selectable(on, label).shortcut_text(keys))
                        .clicked()
                    {
                        self.set_tool(tool);
                    }
                }
            });
            ui.menu_button("View", |ui| {
                if ui.button("Fit map (Home)").clicked() {
                    self.viewport.fit_pending = true;
                }
                ui.checkbox(&mut self.view.show_grid, "Grid (G)");
            });
            ui.menu_button("Help", |ui| {
                ui.set_min_width(320.0);
                egui::Grid::new("keys").num_columns(2).show(ui, |ui| {
                    for (keys, what) in CONTROLS {
                        ui.label(*keys);
                        ui.label(*what);
                        ui.end_row();
                    }
                });
            });
        });
    }

    fn side_panel(&mut self, ui: &mut egui::Ui) {
        let Some(open) = &self.doc else {
            ui.label("No map open.");
            ui.label("File → Open… to load a .dungeondraft_map or .mappie file.");
            self.packs_section(ui);
            return;
        };
        let doc = &open.doc;
        ui.heading(
            open.path
                .file_name()
                .map_or_else(String::new, |n| n.to_string_lossy().into_owned()),
        );
        ui.label(format!("{} × {} cells", doc.grid.width, doc.grid.height));

        let mut switch_to = None;
        if doc.levels.len() > 1 {
            egui::ComboBox::from_label("Level")
                .selected_text(&doc.levels[self.level].name)
                .show_ui(ui, |ui| {
                    for (i, level) in doc.levels.iter().enumerate() {
                        if ui.selectable_label(i == self.level, &level.name).clicked()
                            && i != self.level
                        {
                            switch_to = Some(i);
                        }
                    }
                });
        }

        if let Some(level) = doc.levels.get(self.level) {
            ui.separator();
            egui::Grid::new("counts").num_columns(2).show(ui, |ui| {
                for (name, n) in [
                    ("Objects", level.objects.len()),
                    ("Walls", level.walls.len()),
                    ("Portals", level.portals.len()),
                    ("Paths", level.paths.len()),
                    ("Patterns", level.patterns.len()),
                    ("Tiles", level.tiles.len()),
                    ("Lights", level.lights.len()),
                ] {
                    ui.label(name);
                    ui.label(n.to_string());
                    ui.end_row();
                }
            });
        }

        ui.separator();
        let report = &open.report;
        ui.label(format!(
            "{} textures loaded in {:.2?}",
            report.textures - report.failed.len(),
            report.elapsed
        ));
        if !report.failed.is_empty() {
            let mut by_pack: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
            for (path, _) in &report.failed {
                by_pack
                    .entry(dd_format::map::pack_id(path).unwrap_or("built-in"))
                    .or_default()
                    .push(path);
            }
            egui::CollapsingHeader::new(format!("⚠ {} missing textures", report.failed.len()))
                .id_salt("missing")
                .show(ui, |ui| {
                    for (pack, paths) in by_pack {
                        let name = doc
                            .packs
                            .iter()
                            .find(|p| p.id == pack)
                            .map_or(pack, |p| p.name.as_str());
                        egui::CollapsingHeader::new(format!("{name} ({})", paths.len()))
                            .id_salt(pack)
                            .show(ui, |ui| {
                                for p in paths {
                                    ui.small(p);
                                }
                            });
                    }
                });
        }
        if !open.import_warnings.is_empty() {
            egui::CollapsingHeader::new(format!("Import notes ({})", open.import_warnings.len()))
                .id_salt("import")
                .show(ui, |ui| {
                    for w in &open.import_warnings {
                        ui.small(w);
                    }
                });
        }
        if let Some(i) = switch_to {
            self.load_level(i);
        }
        ui.separator();
        ui.horizontal(|ui| {
            for (tool, label, tip) in TOOLS {
                if ui
                    .selectable_label(self.tool == tool, label)
                    .on_hover_text(tip)
                    .clicked()
                {
                    self.set_tool(tool);
                }
            }
        });
        match self.tool {
            Tool::Select => self.selection_section(ui),
            Tool::Room => {
                ui.strong("Room");
                self.room
                    .options_ui(ui, &self.tilesets, &self.wall_textures, &mut self.thumbs);
            }
            Tool::Object => {
                ui.strong("Object");
                self.collect_catalogs();
                let Some(catalog) = &self.catalog else {
                    gathering(ui);
                    return;
                };
                let Some(open) = &self.doc else { return };
                let level = &open.doc.levels[self.level];
                self.objects
                    .options_ui(ui, catalog, &mut self.thumbs, level);
            }
            Tool::Door => {
                ui.strong("Door");
                self.collect_catalogs();
                let Some(catalog) = &self.door_catalog else {
                    gathering(ui);
                    return;
                };
                self.doors.options_ui(ui, catalog, &mut self.thumbs);
            }
            Tool::Light => {
                ui.strong("Light");
                self.collect_catalogs();
                let Some(catalog) = &self.light_catalog else {
                    gathering(ui);
                    return;
                };
                let lighting_on = self.doc.as_ref().is_none_or(|o| o.doc.lighting.enabled);
                self.lights
                    .options_ui(ui, catalog, &mut self.thumbs, lighting_on);
            }
            Tool::Terrain => {
                ui.strong("Terrain");
                self.collect_catalogs();
                let Some(catalog) = &self.terrain_catalog else {
                    gathering(ui);
                    return;
                };
                let Some(open) = &self.doc else { return };
                let edited = self.terrain.options_ui(
                    ui,
                    catalog,
                    &mut self.thumbs,
                    open.doc.levels[self.level].terrain.as_ref(),
                    &open.doc.grid,
                );
                if let Some((terrain, label)) = edited {
                    self.edit(|t| t.set_terrain(terrain, label));
                }
            }
        }
        self.lighting_section(ui);
        self.shadow_section(ui);
        self.packs_section(ui);
    }

    /// Takes in the catalogs once the background job has made them.
    fn collect_catalogs(&mut self) {
        if let Some(job) = self.catalog_job.take_if(|j| j.is_finished())
            && let Ok((objects, doors, lights, terrain)) = job.join()
        {
            self.catalog = Some(objects);
            self.door_catalog = Some(doors);
            self.light_catalog = Some(lights);
            self.terrain_catalog = Some(terrain);
        }
    }

    /// Map-wide object shadow settings; edits re-render live.
    fn lighting_section(&mut self, ui: &mut egui::Ui) {
        let Some(open) = &mut self.doc else { return };
        let Some(level) = open.doc.levels.get_mut(self.level) else {
            return;
        };
        let lighting = &mut open.doc.lighting;
        let before = (*lighting, level.ambient_light);
        ui.separator();
        ui.strong("Lighting");
        ui.checkbox(&mut lighting.enabled, "Enabled");
        ui.add_enabled_ui(lighting.enabled, |ui| {
            egui::Grid::new("lighting").num_columns(2).show(ui, |ui| {
                ui.label("Ambient");
                let c = level.ambient_light;
                let mut rgb = [c.r, c.g, c.b];
                if ui.color_edit_button_srgb(&mut rgb).changed() {
                    level.ambient_light = Color::rgba(rgb[0], rgb[1], rgb[2], c.a);
                }
                ui.end_row();

                ui.label("Brightness");
                ui.add(egui::Slider::new(&mut lighting.brightness, 0.0..=3.0));
                ui.end_row();

                ui.label("Shadow softness")
                    .on_hover_text("Size of each light's glowing core");
                ui.add(egui::Slider::new(&mut lighting.light_size, 0.0..=256.0).integer());
                ui.end_row();

                ui.label("Bounce")
                    .on_hover_text("How much light lit surfaces reflect onto their surroundings");
                ui.add(egui::Slider::new(&mut lighting.bounce, 0.0..=6.0));
                ui.end_row();

                ui.label("Bounce reach")
                    .on_hover_text("How far reflected light carries, in world units");
                ui.add(egui::Slider::new(&mut lighting.bounce_reach, 32.0..=2048.0).integer());
                ui.end_row();
            });
        });
        if (*lighting, level.ambient_light) != before {
            open.settings_changed = true;
            self.relight();
        }
    }

    fn shadow_section(&mut self, ui: &mut egui::Ui) {
        let Some(open) = &mut self.doc else { return };
        let shadow = &mut open.doc.object_shadows;
        let before = *shadow;
        ui.separator();
        ui.strong("Object shadows");
        ui.checkbox(&mut shadow.enabled, "Enabled");
        ui.add_enabled_ui(shadow.enabled, |ui| {
            egui::Grid::new("shadow").num_columns(2).show(ui, |ui| {
                ui.label("Color");
                let mut rgba = egui::Rgba::from(egui::Color32::from_rgba_unmultiplied(
                    shadow.color.r,
                    shadow.color.g,
                    shadow.color.b,
                    shadow.color.a,
                ));
                if egui::color_picker::color_edit_button_rgba(
                    ui,
                    &mut rgba,
                    egui::color_picker::Alpha::OnlyBlend,
                )
                .changed()
                {
                    let [r, g, b, a] = egui::Color32::from(rgba).to_srgba_unmultiplied();
                    shadow.color = Color::rgba(r, g, b, a);
                }
                ui.end_row();

                ui.label("Opacity");
                let mut opacity = shadow.color.a as f32 / 255.0;
                if ui.add(egui::Slider::new(&mut opacity, 0.0..=1.0)).changed() {
                    shadow.color.a = (opacity * 255.0).round() as u8;
                }
                ui.end_row();

                ui.label("Softness");
                ui.add(egui::Slider::new(&mut shadow.blur, 0.0..=128.0).integer());
                ui.end_row();

                // Edit the offset as distance + light angle; it's easier to reason about.
                let mut distance = shadow.offset.length();
                let mut angle = shadow.offset.y.atan2(shadow.offset.x).to_degrees();
                ui.label("Distance");
                let d = ui.add(egui::Slider::new(&mut distance, 0.0..=128.0).integer());
                ui.end_row();
                ui.label("Angle");
                let a = ui.add(egui::Slider::new(&mut angle, -180.0..=180.0).suffix("°"));
                ui.end_row();
                if d.changed() || a.changed() {
                    shadow.offset = glam::Vec2::from_angle(angle.to_radians()) * distance;
                }
            });
        });
        if *shadow != before {
            open.settings_changed = true;
            let level = self.level;
            self.load_level(level);
        }
    }

    fn set_tool(&mut self, tool: Tool) {
        if self.is_busy() {
            return;
        }
        self.room.cancel();
        self.lights.cancel();
        self.tool = tool;
    }

    /// What's selected, with its properties editable for a single element.
    fn selection_section(&mut self, ui: &mut egui::Ui) {
        let Some(open) = &mut self.doc else { return };
        ui.strong("Selection");
        self.select.options_ui(ui);
        let level = &open.doc.levels[self.level];
        let selected: Vec<Element> = open
            .selection
            .iter()
            .filter_map(|&r| level.element(r))
            .collect();
        let edited = match selected.as_slice() {
            [] => {
                ui.weak("Nothing selected. Click to select, drag on empty map to box-select.");
                None
            }
            [one] => {
                if mappie_doc::points::editable(one.kind()) {
                    let r = one.reference();
                    let mut on = self.select.editing_points() == Some(r);
                    let toggle = ui.toggle_value(&mut on, "Edit points");
                    let toggle = toggle.on_hover_text(
                        "Or double-click it. Drag points to move them, double-click an edge \
                         to add one, Delete removes the picked one, Esc finishes. A room's \
                         floor and walls keep their shared corners together.",
                    );
                    if toggle.changed() {
                        self.select.edit_points(on.then_some(r));
                    }
                }
                inspector::ui(ui, one, open.doc.grid.cell_size)
                    .map(|(e, label, merge)| (vec![e], label, merge))
            }
            many => {
                let mut counts = BTreeMap::new();
                for e in many {
                    *counts.entry(e.kind()).or_insert(0) += 1;
                }
                let parts: Vec<String> = counts
                    .iter()
                    .map(|(k, n)| format!("{n} {}{}", k.name(), if *n == 1 { "" } else { "s" }))
                    .collect();
                ui.label(format!("{} selected: {}", many.len(), parts.join(", ")));
                inspector::group_ui(ui, many).map(|(es, label)| (es, label, false))
            }
        };
        if let Some((es, label, merge)) = edited {
            let mut b = EditBuilder::new(&mut open.doc, self.level, label);
            for e in es {
                b.modify(e);
            }
            open.history.push_merging(b.finish(), merge);
            self.refresh(Changed {
                geometry: true,
                lighting: true,
                ..Changed::default()
            });
        }
    }

    fn packs_section(&self, ui: &mut egui::Ui) {
        egui::CollapsingHeader::new(format!("Asset packs ({})", self.assets.packs().len()))
            .id_salt("packs")
            .show(ui, |ui| {
                for pack in self.assets.packs() {
                    ui.small(pack.name());
                }
                for e in &self.asset_errors {
                    ui.colored_label(ui.visuals().warn_fg_color, e);
                }
            });
    }

    fn status_bar(&self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(format!("Zoom {:.0}%", self.viewport.camera.zoom * 100.0));
            if let Some(open) = self.doc.as_ref().filter(|o| !o.selection.is_empty()) {
                ui.separator();
                ui.label(format!("{} selected", open.selection.len()));
            }
            if let (Some(w), Some(open)) = (self.viewport.cursor_world, &self.doc) {
                let cell = w / open.doc.grid.cell_size;
                ui.separator();
                ui.label(format!(
                    "{:.0}, {:.0}  (cell {:.1}, {:.1})",
                    w.x, w.y, cell.x, cell.y
                ));
            }
            if self.export_job.is_some() {
                ui.separator();
                ui.spinner();
                ui.label("Exporting…");
            } else if let Some((path, when)) = &self.exported
                && when.elapsed() < EXPORTED_NOTICE
                && let Some(name) = path.file_name()
            {
                ui.separator();
                ui.label(format!("Exported {}", name.to_string_lossy()))
                    .on_hover_text(path.display().to_string());
            }
            if let Some(e) = &self.error {
                ui.separator();
                ui.colored_label(ui.visuals().error_fg_color, e);
            }
        });
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if ctx.input(|i| i.viewport().close_requested()) && !self.allow_close && self.is_dirty() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.confirm = Some(Pending::Quit);
        }
        let title = match &self.doc {
            Some(open) => format!(
                "{}{} — Mappie",
                if open.is_dirty() { "• " } else { "" },
                open.name()
            ),
            None => "Mappie".to_owned(),
        };
        if title != self.title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title = title;
        }

        self.thumbs.begin_frame();
        self.finish_export();
        if !self.is_modal() {
            self.shortcuts(&ctx);
        }

        egui::Panel::top("menu").show(ui, |ui| self.menu_bar(ui));
        egui::Panel::bottom("status").show(ui, |ui| self.status_bar(ui));
        egui::Panel::left("info")
            .resizable(true)
            .default_size(280.0)
            .show(ui, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| self.side_panel(ui));
            });
        let modal = self.is_modal();
        let changed = egui::CentralPanel::no_frame()
            .show(ui, |ui| {
                let Some(open) = &mut self.doc else {
                    ui.centered_and_justified(|ui| ui.label("Open a map to get started (Ctrl+O)"));
                    return Changed::default();
                };
                let (response, view) = self.viewport.ui(ui, open.doc.grid.world_size(), self.view);
                if self.tool == Tool::Room {
                    let level = &open.doc.levels[self.level];
                    self.room
                        .choose_defaults(level, &self.tilesets, &self.wall_textures);
                }
                let guard = self.render_state.renderer.read();
                let r = guard.callback_resources.get::<Renderer>().unwrap();
                let sprites = |p: &str| {
                    r.sprite(p).map(|t| Sprite {
                        size: t.size.as_vec2(),
                        alpha: t.alpha.as_ref(),
                    })
                };
                let mut target = Target {
                    doc: &mut open.doc,
                    level: self.level,
                    history: &mut open.history,
                    selection: &mut open.selection,
                };
                let panning = self.viewport.panning || modal;
                match self.tool {
                    Tool::Select => {
                        self.select
                            .ui(ui, &response, &view, panning, &mut target, &sprites)
                    }
                    Tool::Room => self.room.ui(ui, &response, &view, panning, &mut target),
                    Tool::Object => self.objects.ui(
                        ui,
                        &response,
                        &view,
                        panning,
                        &mut target,
                        &sprites,
                        &mut self.thumbs,
                    ),
                    Tool::Door => self.doors.ui(
                        ui,
                        &response,
                        &view,
                        panning,
                        &mut target,
                        &sprites,
                        &mut self.thumbs,
                    ),
                    Tool::Light => {
                        self.lights
                            .ui(ui, &response, &view, panning, &mut target, &mut self.thumbs)
                    }
                    Tool::Terrain => self.terrain.ui(ui, &response, &view, panning, &mut target),
                }
            })
            .inner;
        // Esc with nothing left to cancel goes back to selecting.
        if self.tool != Tool::Select
            && !modal
            && !ctx.egui_wants_keyboard_input()
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            self.set_tool(Tool::Select);
        }
        self.refresh(changed);
        self.confirm_dialog(&ctx);
        self.export_dialog(&ctx);
        self.thumbs.end_frame();
    }

    /// An export still being written gets to finish.
    fn on_exit(&mut self) {
        if let Some(job) = self.export_job.take() {
            let _ = job.join();
        }
    }
}

impl App {
    /// App-wide shortcuts. The select tool handles its own.
    fn shortcuts(&mut self, ctx: &egui::Context) {
        use egui::{Key, Modifiers};
        let typing = ctx.egui_wants_keyboard_input();
        let key = |m: Modifiers, k: Key| ctx.input_mut(|i| i.consume_key(m, k));
        if key(Modifiers::COMMAND, Key::O) {
            self.request(ctx, Pending::Open);
        }
        if key(Modifiers::COMMAND | Modifiers::SHIFT, Key::S) {
            self.save_as();
        } else if key(Modifiers::COMMAND, Key::S) {
            self.save();
        }
        if typing {
            return;
        }
        if key(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z) || key(Modifiers::COMMAND, Key::Y) {
            self.undo(true);
        } else if key(Modifiers::COMMAND, Key::Z) {
            self.undo(false);
        }
        if key(Modifiers::COMMAND, Key::E) {
            self.open_export();
        }
        if key(Modifiers::NONE, Key::Home) {
            self.viewport.fit_pending = true;
        }
        if key(Modifiers::NONE, Key::G) {
            self.view.show_grid ^= true;
        }
        for (tool, _, k) in TOOLS {
            if let Some(k) = Key::from_name(k)
                && key(Modifiers::NONE, k)
            {
                self.set_tool(tool);
            }
        }
    }
}

/// Shown while the asset catalogs are still being made.
fn gathering(ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        ui.spinner();
        ui.weak("Gathering assets from the packs…");
    });
}

/// How long the status bar says an export finished.
const EXPORTED_NOTICE: Duration = Duration::from_secs(10);

/// Shown under Help.
const CONTROLS: &[(&str, &str)] = &[
    (
        "V / B / O / D / L / T",
        "Select / Room / Object / Door / Light / Terrain tool",
    ),
    ("Room: drag", "Draw a rectangular room"),
    (
        "Room: click corners",
        "Draw any shape; finish on the first corner, double-click or Enter",
    ),
    (
        "Room: Alt",
        "Cut the shape out instead (hold when finishing)",
    ),
    ("Room: Backspace", "Remove the last corner"),
    ("Room: Esc", "Drop the shape, or back to Select"),
    ("Object: click", "Place the chosen object"),
    (
        "Object: drag",
        "Scatter it along the drag; Esc takes it back",
    ),
    ("Object: R / Shift+R, F", "Turn it 90° / −90°, flip it"),
    ("Object: Alt+click", "Pick up an object's look from the map"),
    ("Object: Esc", "Back to Select"),
    ("Door: click a wall", "Set the chosen door or window there"),
    ("Door: F", "Face it the other way"),
    ("Door: Alt+click", "Pick up a door from the map"),
    ("Door: Esc", "Back to Select"),
    ("Light: click", "Place the light"),
    ("Light: drag", "Place it, dragging out to set its range"),
    ("Light: R / Shift+R", "Turn it 90° / −90°"),
    (
        "Light: Alt+click",
        "Pick up a light's settings from the map",
    ),
    ("Light: Esc", "Drop the drag, or back to Select"),
    ("Terrain: drag", "Paint the chosen texture"),
    ("Terrain: 1-4", "Choose which texture to paint"),
    ("Terrain: [ / ]", "Smaller / bigger brush"),
    ("Terrain: Alt+click", "Pick the texture under the cursor"),
    ("Terrain: Esc", "Take back the stroke, or back to Select"),
    ("Click", "Select"),
    ("Shift+click", "Add to / remove from selection"),
    ("Alt+click", "Select the next thing down"),
    ("Drag empty map", "Box-select (Shift adds)"),
    ("Drag", "Move (Ctrl toggles snapping)"),
    (
        "Drag a door in a wall",
        "Slide it along, or onto another wall",
    ),
    ("Double-click room or wall", "Edit its points"),
    ("Double-click edge", "Add a point (while editing points)"),
    ("Alt+drag", "Move a copy"),
    ("Corner handles", "Scale (Alt: about the center)"),
    ("Round handle", "Rotate (Shift: 15° steps)"),
    ("Esc", "Cancel drag / stop editing points / deselect"),
    ("Arrows", "Nudge ⅛ cell (Shift: 1 cell)"),
    ("R / Shift+R", "Rotate 90° / −90°"),
    ("F", "Flip objects, turn doors around"),
    ("Ctrl+D", "Duplicate"),
    ("Del", "Delete (the picked point, while editing points)"),
    ("Ctrl+A", "Select all"),
    ("Ctrl+Z / Ctrl+Shift+Z", "Undo / redo"),
    ("Middle-drag, Space+drag", "Pan"),
    ("Wheel", "Zoom"),
    ("Home", "Fit map"),
    ("Ctrl+E", "Export the map as an image"),
    ("G", "Toggle grid"),
];

fn load_assets(dd: &Path, pack_dirs: &[PathBuf]) -> (AssetLibrary, Vec<String>) {
    let mut lib = AssetLibrary::new();
    let mut errors = Vec::new();
    if let Err(e) = lib.add_pack(dd) {
        errors.push(format!("Dungeondraft assets ({}): {e}", dd.display()));
    }
    for dir in pack_dirs {
        match lib.add_pack_dir(dir) {
            Ok(failures) => {
                errors.extend(
                    failures
                        .into_iter()
                        .map(|(p, e)| format!("{}: {e}", p.display())),
                );
            }
            Err(e) => errors.push(format!("{}: {e}", dir.display())),
        }
    }
    (lib, errors)
}

fn open_document(path: &Path) -> Result<(Document, Vec<String>)> {
    if path.extension().is_some_and(|e| e == "dungeondraft_map") {
        let dd =
            dd_format::DdMap::open(path).with_context(|| format!("reading {}", path.display()))?;
        let name = path
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        Ok(mappie_doc::import_dungeondraft(&dd, &name))
    } else {
        let doc = Document::open(path).with_context(|| format!("reading {}", path.display()))?;
        Ok((doc, Vec::new()))
    }
}
