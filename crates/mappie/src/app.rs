use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use eframe::egui;
use eframe::egui_wgpu::RenderState;
use mappie_assets::AssetLibrary;
use mappie_doc::Document;
use mappie_doc::edit::History;
use mappie_render::{LoadReport, Renderer, ViewOptions};

use crate::Args;
use crate::doors::DoorTool;
use crate::export;
use crate::help;
use crate::lights::LightTool;
use crate::objects::{Catalog, ObjectTool};
use crate::panels::{self, SideTab};
use crate::pick::Sprite;
use crate::room::{Asset, RoomTool, room_assets};
use crate::select::{Changed, SelectTool, Selection, Target};
use crate::terrain::TerrainTool;
use crate::theme::{self, icon};
use crate::thumbs::Thumbnails;
use crate::viewport::Viewport;

pub struct App {
    pub(crate) render_state: RenderState,
    pub(crate) assets: Arc<AssetLibrary>,
    /// Problems loading asset packs at startup.
    pub(crate) asset_errors: Vec<String>,
    pub(crate) doc: Option<OpenDoc>,
    pub(crate) level: usize,
    pub(crate) viewport: Viewport,
    pub(crate) view: ViewOptions,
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
    /// The keyboard shortcuts window is showing.
    pub(crate) shortcuts_open: bool,
    pub(crate) side_tab: SideTab,
    pub(crate) export: export::Settings,
    /// An image being written to disk; gives where it went.
    pub(crate) export_job: Option<JoinHandle<Result<PathBuf, String>>>,
    /// The last image exported and when, to say so for a while.
    pub(crate) exported: Option<(PathBuf, Instant)>,
    /// Unsaved changes were dealt with; let the window close.
    allow_close: bool,
    title: String,
    pub(crate) error: Option<String>,
}

pub(crate) struct OpenDoc {
    pub(crate) doc: Document,
    path: PathBuf,
    pub(crate) import_warnings: Vec<String>,
    pub(crate) report: LoadReport,
    pub(crate) history: History,
    pub(crate) selection: Selection,
    /// `history.state()` when last saved.
    saved_state: u64,
    /// Map-wide settings (lighting, shadows) changed since the last save.
    pub(crate) settings_changed: bool,
}

impl OpenDoc {
    fn is_dirty(&self) -> bool {
        self.settings_changed || self.history.state() != self.saved_state
    }

    pub(crate) fn name(&self) -> String {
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

/// A tool as the rail and shortcuts offer it.
pub(crate) struct ToolInfo {
    pub tool: Tool,
    pub name: &'static str,
    pub key: &'static str,
    pub glyph: &'static str,
    pub about: &'static str,
}

const fn info(
    tool: Tool,
    name: &'static str,
    key: &'static str,
    glyph: &'static str,
    about: &'static str,
) -> ToolInfo {
    ToolInfo {
        tool,
        name,
        key,
        glyph,
        about,
    }
}

pub(crate) const TOOLS: [ToolInfo; 6] = [
    info(
        Tool::Select,
        "Select",
        "V",
        icon::CURSOR,
        "Select, move and change what's on the map",
    ),
    info(
        Tool::Room,
        "Room",
        "B",
        icon::HOUSE_LINE,
        "Draw rooms with floors and walls",
    ),
    info(
        Tool::Object,
        "Object",
        "O",
        icon::ARMCHAIR,
        "Place and scatter objects",
    ),
    info(
        Tool::Door,
        "Door",
        "D",
        icon::DOOR,
        "Set doors and windows into walls",
    ),
    info(Tool::Light, "Light", "L", icon::LIGHTBULB, "Place lights"),
    info(
        Tool::Terrain,
        "Terrain",
        "T",
        icon::PAINT_BRUSH,
        "Paint the ground",
    ),
];

impl Tool {
    /// Whether the tool places things chosen from the asset column.
    fn has_assets(self) -> bool {
        self != Tool::Select
    }
}

/// Something that discards the open document once unsaved changes are
/// saved or dropped.
#[derive(Debug, Clone)]
pub(crate) enum Pending {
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
        theme::apply(&cc.egui_ctx);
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
            shortcuts_open: false,
            side_tab: SideTab::default(),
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

    pub(crate) fn load_level(&mut self, index: usize) {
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
    pub(crate) fn relight(&mut self) {
        self.refresh(Changed {
            lighting: true,
            ..Changed::default()
        });
    }

    /// Brings the renderer up to date after the level's elements change.
    pub(crate) fn refresh(&mut self, changed: Changed) {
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
    pub(crate) fn edit(&mut self, f: impl FnOnce(&mut Target) -> Changed) {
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

    pub(crate) fn undo(&mut self, redo: bool) {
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
        self.confirm.is_some() || self.export_open || self.shortcuts_open
    }

    fn is_dirty(&self) -> bool {
        self.doc.as_ref().is_some_and(OpenDoc::is_dirty)
    }

    /// Saves in place if the map is already a .mappie file. Returns whether it saved.
    pub(crate) fn save(&mut self) -> bool {
        let Some(open) = &self.doc else { return false };
        if open.path.extension().is_none_or(|e| e != "mappie") {
            return self.save_as();
        }
        let path = open.path.clone();
        self.save_to(path)
    }

    /// Returns whether it saved.
    pub(crate) fn save_as(&mut self) -> bool {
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

    pub(crate) fn open_export(&mut self) {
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
    pub(crate) fn request(&mut self, ctx: &egui::Context, action: Pending) {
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

    pub(crate) fn set_tool(&mut self, tool: Tool) {
        if self.is_busy() {
            return;
        }
        self.room.cancel();
        self.lights.cancel();
        self.tool = tool;
        self.side_tab = SideTab::Properties;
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

        self.collect_catalogs();
        egui::Panel::top("menu").show(ui, |ui| self.top_bar(ui));
        egui::Panel::bottom("status").show(ui, |ui| self.status_bar(ui));
        if self.doc.is_some() {
            egui::Panel::left("tools")
                .resizable(false)
                .exact_size(panels::RAIL_WIDTH)
                .show(ui, |ui| self.tool_rail(ui));
            if self.tool.has_assets() {
                egui::Panel::left("assets")
                    .resizable(true)
                    .default_size(292.0)
                    .size_range(164.0..=720.0)
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        self.asset_column(ui);
                    });
            }
            egui::Panel::right("side")
                .resizable(true)
                .default_size(284.0)
                .size_range(240.0..=480.0)
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    self.side_panel(ui);
                });
        }
        let modal = self.is_modal();
        let changed = egui::CentralPanel::no_frame()
            .show(ui, |ui| {
                let Some(open) = &mut self.doc else {
                    self.welcome(ui);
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
        if self.shortcuts_open {
            self.shortcuts_open = help::shortcuts(&ctx);
        }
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
        if key(Modifiers::NONE, Key::F1) {
            self.shortcuts_open = true;
        }
        if key(Modifiers::NONE, Key::Home) {
            self.viewport.fit_pending = true;
        }
        if key(Modifiers::NONE, Key::G) {
            self.view.show_grid ^= true;
        }
        for tool in TOOLS {
            if let Some(k) = Key::from_name(tool.key)
                && key(Modifiers::NONE, k)
            {
                self.set_tool(tool.tool);
            }
        }
    }
}

/// How long the status bar says an export finished.
pub(crate) const EXPORTED_NOTICE: Duration = Duration::from_secs(10);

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
