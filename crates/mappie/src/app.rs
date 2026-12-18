use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use eframe::egui;
use eframe::egui_wgpu::RenderState;
use mappie_assets::AssetLibrary;
use mappie_doc::arrange::{self, Arrange};
use mappie_doc::edit::{History, Kind};
use mappie_doc::resize::Margins;
use mappie_doc::{Document, PackRef, levels, roofs};
use mappie_render::backdrop::Picture;
use mappie_render::{LoadReport, Renderer, ViewOptions};

use crate::Args;
use crate::assistant::AssistantTab;
use crate::brand;
use crate::browser;
use crate::caves::CaveTool;
use crate::doors::DoorTool;
use crate::export;
use crate::help;
use crate::levels::Renaming;
use crate::lights::LightTool;
use crate::new_map::NewMap;
use crate::objects::{Catalog, ObjectTool};
use crate::packs::{self, Available, Catalogs, Library, Wanted};
use crate::panels::{self, SideTab};
use crate::paths::PathTool;
use crate::patterns::PatternTool;
use crate::pick::Sprite;
use crate::place::{self, PasteMode, Pasting};
use crate::prefabs::{self, PrefabTool, SaveDialog};
use crate::roofs::RoofTool;
use crate::room::{Asset, RoomTool};
use crate::select::{Changed, SelectTool, Selection, Target};
use crate::settings::{self, Settings};
use crate::smoke::SmokeTool;
use crate::terrain::TerrainTool;
use crate::theme;
use crate::thumbs::Thumbnails;
pub(crate) use crate::tools::Tool;
use crate::viewport::Viewport;
use crate::walls::WallTool;
use crate::water::WaterTool;

pub struct App {
    pub(crate) render_state: RenderState,
    pub(crate) assets: Arc<AssetLibrary>,
    /// Problems loading asset packs.
    pub(crate) asset_errors: Vec<String>,
    pub(crate) settings: Settings,
    /// Where settings are kept, if they can be.
    settings_path: Option<PathBuf>,
    /// Pack folders and files named when starting the app, used for this run
    /// only.
    pub(crate) command_line_packs: Vec<PathBuf>,
    /// How many packs each folder or file held.
    pub(crate) packs_found: HashMap<PathBuf, usize>,
    /// Every pack that can be turned on, by name.
    pub(crate) packs_available: Vec<Available>,
    /// The packs being read again after a change.
    pub(crate) packs_job: Option<JoinHandle<(Library, Catalogs)>>,
    /// Something changed while `packs_job` was running, so it's out of date.
    pub(crate) packs_stale: bool,
    /// The asset packs window is showing.
    pub(crate) packs_open: bool,
    /// What's typed into the asset packs window's search box.
    pub(crate) packs_search: String,
    /// The ids of packs that are off and the map just opened needs.
    pub(crate) map_packs: Vec<String>,
    /// What needs `map_packs` if it isn't the map, e.g. "The prefab Bed".
    pub(crate) packs_question: Option<String>,
    /// Packs the user chose to leave off when asked, not to ask about again.
    pub(crate) declined_packs: BTreeSet<String>,
    pub(crate) doc: Option<OpenDoc>,
    pub(crate) level: usize,
    pub(crate) viewport: Viewport,
    pub(crate) view: ViewOptions,
    pub(crate) tool: Tool,
    pub(crate) select: SelectTool,
    pub(crate) room: RoomTool,
    pub(crate) walls: WallTool,
    pub(crate) paths: PathTool,
    pub(crate) patterns: PatternTool,
    pub(crate) objects: ObjectTool,
    pub(crate) doors: DoorTool,
    pub(crate) lights: LightTool,
    pub(crate) terrain: TerrainTool,
    pub(crate) caves: CaveTool,
    pub(crate) water: WaterTool,
    pub(crate) smoke: SmokeTool,
    pub(crate) roofs: RoofTool,
    pub(crate) prefabs: PrefabTool,
    /// The prefabs in the library folder, once read.
    pub(crate) prefab_library: Option<prefabs::Library>,
    /// The library being read.
    pub(crate) prefab_job: Option<JoinHandle<prefabs::Library>>,
    /// The library changed while it was being read, so read it again.
    pub(crate) prefab_rescan: bool,
    /// What the Save as Prefab window says, while it's showing.
    pub(crate) save_prefab: Option<SaveDialog>,
    /// Draws prefab pictures, apart from the map.
    pub(crate) thumb_renderer: Option<Renderer>,
    /// A paste following the mouse.
    pub(crate) pasting: Option<Pasting>,
    /// What was last copied, for the Edit menu's Paste (egui can't read the
    /// system clipboard when asked).
    pub(crate) clip_text: Option<String>,
    /// The floor tilesets alone, which the room and pattern tools start
    /// with.
    pub(crate) tilesets: Vec<Asset>,
    /// Wall and path textures the tools offer.
    pub(crate) wall_textures: Vec<Asset>,
    pub(crate) path_textures: Vec<Asset>,
    /// What floors and patterns are filled with: the packs' patterns and
    /// the floor tilesets, in one list.
    pub(crate) fill_textures: Vec<Asset>,
    /// Cave floors and walls the cave tool offers.
    pub(crate) cave_floors: Vec<Asset>,
    pub(crate) cave_walls: Vec<Asset>,
    /// Search text for changing the selection's art.
    pub(crate) art_query: String,
    /// The menu for changing the selection's art was showing last frame, and
    /// still is this frame. Only showing it keeps it open.
    pub(crate) art_was_open: bool,
    /// Something was being typed into a box when the last frame ended.
    was_typing: bool,
    /// A menu or a colour picker was open then.
    had_popup: bool,
    pub(crate) art_menu_open: bool,
    /// The menu's search box is yet to be given the keyboard.
    pub(crate) art_menu_focus: bool,
    /// Object, door, light and terrain assets, gathered in the background at startup.
    pub(crate) catalog: Option<Catalog>,
    pub(crate) door_catalog: Option<Catalog>,
    pub(crate) light_catalog: Option<Catalog>,
    pub(crate) terrain_catalog: Option<Catalog>,
    catalog_job: Option<JoinHandle<Catalogs>>,
    pub(crate) thumbs: Thumbnails,
    /// Waiting on the unsaved-changes prompt before doing this.
    confirm: Option<Pending>,
    /// The new map dialog is showing, and what it last said.
    pub(crate) new_map_open: bool,
    pub(crate) new_map: NewMap,
    /// What the resize dialog says, while it's showing.
    pub(crate) resize: Option<Margins>,
    /// A level is being named in the list of them.
    pub(crate) renaming: Option<Renaming>,
    /// Asking whether to delete the level that's showing.
    pub(crate) deleting_level: bool,
    /// The export dialog is showing.
    export_open: bool,
    /// The keyboard shortcuts window is showing.
    pub(crate) shortcuts_open: bool,
    /// The About window is showing.
    pub(crate) about_open: bool,
    pub(crate) side_tab: SideTab,
    pub(crate) assistant: AssistantTab,
    pub(crate) export: export::Settings,
    /// What the tabletop file will have to say, while its dialog is open.
    pub(crate) tabletop_check: Option<export::Check>,
    /// An export being written to disk; gives where it went and anything
    /// more to say about it.
    pub(crate) export_job: Option<JoinHandle<Result<(PathBuf, String), String>>>,
    /// The last export, what's in it if there's more to say than its name,
    /// and when, to say so for a while.
    pub(crate) exported: Option<(PathBuf, String, Instant)>,
    /// Unsaved changes were dealt with; let the window close.
    allow_close: bool,
    title: String,
    /// Takes the pointer across the window when a number is dragged past its edge.
    endless: crate::endless::EndlessDrag,
    pub(crate) error: Option<String>,
    /// Something worth knowing that isn't an error, until dismissed.
    pub(crate) notice: Option<String>,
}

pub(crate) struct OpenDoc {
    pub(crate) doc: Document,
    /// Where it's kept; a new map isn't anywhere until it's saved.
    pub(crate) path: Option<PathBuf>,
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
            .as_deref()
            .and_then(Path::file_name)
            .map_or_else(|| UNTITLED.to_owned(), |n| n.to_string_lossy().into_owned())
    }

    /// What to suggest calling files made from this map.
    fn stem(&self) -> String {
        self.path
            .as_deref()
            .and_then(Path::file_stem)
            .map_or_else(|| UNTITLED.to_owned(), |s| s.to_string_lossy().into_owned())
    }
}

/// Something that discards the open document once unsaved changes are
/// saved or dropped.
#[derive(Debug, Clone)]
pub(crate) enum Pending {
    /// Ask for a map and open it.
    Open,
    OpenPath(PathBuf),
    Create(NewMap),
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

        let mut settings_path = args.settings.clone().or_else(Settings::default_path);
        let (mut settings, settings_error) = match settings_path.as_deref().map(Settings::load) {
            Some(Ok(settings)) => (settings, None),
            Some(Err(e)) => {
                // Leave a file we can't read alone rather than replace it.
                settings_path = None;
                let e = format!("Couldn't read settings, so changes won't be kept. {e}");
                (Settings::default(), Some(e))
            }
            None => (Settings::default(), None),
        };
        let export_settings = settings.export;
        if let Some(size) = settings.cell_size {
            browser::set_cell_size(&cc.egui_ctx, size);
        }
        for (group, open) in &settings.groups {
            theme::set_fold(&cc.egui_ctx, group, *open);
        }
        let moved = settings.move_dungeondraft_to_packs();
        // When run from the repository, its Dungeondraft install and samples.
        let found = |p: &str| Path::new(p).exists().then(|| PathBuf::from(p));
        let dungeondraft = args.dd.clone().or_else(|| found("dd/Dungeondraft.pck"));
        // Dungeondraft's own assets are a pack like any other, on for this
        // run when named on the command line.
        let command_line_packs: Vec<PathBuf> = dungeondraft
            .into_iter()
            .chain(args.packs.iter().cloned())
            .collect();
        if args.packs.is_empty()
            && let Some(samples) = found("samples").map(|p| settings::absolute(&p))
            && !settings.packs.contains(&samples)
        {
            settings.packs.push(samples);
        }
        let wanted = Wanted {
            always: command_line_packs.clone(),
            offered: settings.packs.clone(),
            turned_on: settings.turned_on.clone(),
        };
        let Library {
            assets,
            errors: asset_errors,
            found: packs_found,
            available: packs_available,
            tilesets,
            walls: wall_textures,
            paths: path_textures,
            fills: fill_textures,
            cave_floors,
            cave_walls,
        } = packs::load(&wanted);
        let thumbs = Thumbnails::new(assets.clone(), cc.egui_ctx.clone());
        let catalog_job = {
            let assets = assets.clone();
            std::thread::spawn(move || packs::catalogs(&assets))
        };
        let mut app = Self {
            render_state,
            assets,
            asset_errors,
            settings,
            settings_path,
            command_line_packs,
            packs_found,
            packs_available,
            packs_job: None,
            packs_stale: false,
            packs_open: false,
            packs_search: String::new(),
            map_packs: Vec::new(),
            packs_question: None,
            declined_packs: BTreeSet::new(),
            doc: None,
            level: 0,
            viewport: Viewport::default(),
            view: ViewOptions::default(),
            tool: Tool::Select,
            select: SelectTool::default(),
            room: RoomTool::default(),
            walls: WallTool::default(),
            paths: PathTool::default(),
            patterns: PatternTool::default(),
            objects: ObjectTool::default(),
            doors: DoorTool::default(),
            lights: LightTool::default(),
            terrain: TerrainTool::default(),
            caves: CaveTool::default(),
            water: WaterTool::default(),
            smoke: SmokeTool::default(),
            roofs: RoofTool::default(),
            prefabs: PrefabTool::default(),
            prefab_library: None,
            prefab_job: None,
            prefab_rescan: false,
            save_prefab: None,
            thumb_renderer: None,
            pasting: None,
            clip_text: None,
            tilesets,
            wall_textures,
            path_textures,
            fill_textures,
            cave_floors,
            cave_walls,
            art_query: String::new(),
            art_was_open: false,
            was_typing: false,
            had_popup: false,
            art_menu_open: false,
            art_menu_focus: false,
            catalog: None,
            door_catalog: None,
            light_catalog: None,
            terrain_catalog: None,
            catalog_job: Some(catalog_job),
            thumbs,
            confirm: None,
            new_map_open: false,
            new_map: NewMap::default(),
            resize: None,
            renaming: None,
            deleting_level: false,
            export_open: false,
            shortcuts_open: false,
            about_open: false,
            side_tab: SideTab::default(),
            assistant: AssistantTab::default(),
            export: export_settings,
            tabletop_check: None,
            export_job: None,
            exported: None,
            allow_close: false,
            title: String::new(),
            endless: Default::default(),
            error: None,
            notice: None,
        };
        app.scan_prefabs();
        if moved {
            app.save_settings();
        }
        if let Some(map) = &args.map {
            app.open(map);
        }
        if app.error.is_none() {
            app.error = settings_error;
        }
        app
    }

    pub(crate) fn open(&mut self, path: &Path) {
        match open_document(path) {
            Ok((doc, import_warnings)) => {
                self.show_document(doc, Some(path.to_owned()), import_warnings);
                self.settings.add_recent(path);
                self.save_settings();
            }
            Err(e) => {
                self.error = Some(format!("{e:#}"));
                if !path.exists() {
                    self.settings.forget_recent(path);
                    self.save_settings();
                }
            }
        }
    }

    /// Makes `doc` the map being edited, replacing any other.
    pub(crate) fn show_document(
        &mut self,
        doc: Document,
        path: Option<PathBuf>,
        import_warnings: Vec<String>,
    ) {
        self.doc = Some(OpenDoc {
            doc,
            path,
            import_warnings,
            report: LoadReport::default(),
            history: History::default(),
            selection: Selection::new(),
            saved_state: 0,
            settings_changed: false,
        });
        self.assistant.forget_map();
        self.pasting = None;
        {
            // The last map's textures would otherwise stay loaded for as
            // long as Mappie's open, every map adding its own.
            let mut renderer = self.render_state.renderer.write();
            let r = renderer.callback_resources.get_mut::<Renderer>().unwrap();
            r.forget_textures();
        }
        let first = self.doc.as_ref().map_or(0, |o| levels::first_shown(&o.doc));
        self.load_level(first);
        self.viewport.fit_pending = true;
        self.error = None;
        self.ask_about_map_packs();
    }

    /// Keeps the browsers' cell size for next time, once Ctrl+scroll has
    /// finished changing it.
    pub(crate) fn keep_cell_size(&mut self, ctx: &egui::Context) {
        let size = browser::cell_size(ctx);
        let kept = self.settings.cell_size.unwrap_or(browser::CELL);
        let resizing = ctx.input(|i| i.modifiers.command || i.zoom_delta() != 1.0);
        if size != kept && !resizing {
            self.settings.cell_size = Some(size);
            self.save_settings();
        }
    }

    /// Keeps which groups of settings are open for next time.
    pub(crate) fn keep_groups(&mut self, ctx: &egui::Context) {
        let changes = theme::take_fold_changes(ctx);
        if changes.is_empty() {
            return;
        }
        self.settings.groups.extend(changes);
        self.save_settings();
    }

    /// Keeps the settings for next time, if there's somewhere to.
    pub(crate) fn save_settings(&mut self) {
        let Some(path) = &self.settings_path else {
            return;
        };
        if let Err(e) = self.settings.save(path) {
            self.error = Some(format!("Saving settings to {}: {e}", path.display()));
        }
    }

    pub(crate) fn load_level(&mut self, index: usize) {
        // Their drags and strokes hold places in the level that was showing.
        self.forget_level();
        self.renaming = None;
        let Some(open) = &mut self.doc else { return };
        if index != self.level {
            open.selection.clear();
        }
        self.level = index;
        let rs = &self.render_state;
        let mut renderer = rs.renderer.write();
        let r = renderer.callback_resources.get_mut::<Renderer>().unwrap();
        open.report = r.load_level(&rs.device, &rs.queue, &open.doc, index, &self.assets);
        drop(renderer);
        self.load_below();
    }

    /// Recomputes lighting after lights or lighting settings change.
    pub(crate) fn relight(&mut self) {
        self.refresh(Changed {
            lighting: true,
            ..Changed::default()
        });
    }

    /// Shows the current level's look (exposure, colour, bloom) and the
    /// map's water effects as they are now, without relighting.
    pub(crate) fn update_look(&mut self) {
        let Some(doc) = self.doc.as_ref().map(|o| &o.doc) else {
            return;
        };
        let Some(level) = doc.levels.get(self.level) else {
            return;
        };
        let rs = &self.render_state;
        let mut renderer = rs.renderer.write();
        let r = renderer.callback_resources.get_mut::<Renderer>().unwrap();
        r.set_luts(&rs.device, &rs.queue, &doc.luts);
        r.set_look(&level.look);
        r.set_water_effects(&doc.water_effects);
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
        drop(renderer);
        if changed.terrain {
            // Ground hides the level below, so that comes and goes with it.
            self.load_below();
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

    /// Moves the selection in the drawing order, or says that it's already
    /// there.
    pub(crate) fn arrange(&mut self, how: Arrange) {
        if self.is_busy() {
            return;
        }
        let Some(open) = &mut self.doc else { return };
        let level = &open.doc.levels[self.level];
        let kinds: BTreeSet<Kind> = open
            .selection
            .iter()
            .filter(|&&r| arrange::has_order(r.kind) && level.index_of(r).is_some())
            .map(|r| r.kind)
            .collect();
        if kinds.is_empty() {
            return;
        }
        let rs = self.render_state.clone();
        let changed = {
            // Let go of the renderer before the redraw, which changes it.
            let guard = rs.renderer.read();
            let Some(r) = guard.callback_resources.get::<Renderer>() else {
                return;
            };
            let sprites = |p: &str| {
                r.sprite(p).map(|t| Sprite {
                    size: t.size.as_vec2(),
                    alpha: None,
                })
            };
            let mut target = Target {
                doc: &mut open.doc,
                level: self.level,
                history: &mut open.history,
                selection: &mut open.selection,
            };
            target.arrange(how, &sprites)
        };
        let ours = |n: &mut String| n.starts_with(IN_FRONT) || n.starts_with(AT_BACK);
        if changed.geometry {
            self.notice.take_if(ours);
            self.refresh(changed);
            return;
        }
        let up = matches!(how, Arrange::ToFront | Arrange::Forward);
        let layered = [Kind::Pattern, Kind::Path, Kind::Object];
        self.notice = Some(match (up, layered.iter().any(|k| kinds.contains(k))) {
            (true, true) => format!("{IN_FRONT} on its layer. To go over more, change Layer."),
            (false, true) => format!("{AT_BACK} on its layer. To go under more, change Layer."),
            (true, false) => format!("{IN_FRONT}."),
            (false, false) => format!("{AT_BACK}."),
        });
    }

    pub(crate) fn undo(&mut self, redo: bool) {
        if self.is_busy() {
            return;
        }
        let Some(open) = &mut self.doc else { return };
        let was = open.doc.levels[self.level].id;
        let edit = if redo {
            open.history.redo(&mut open.doc)
        } else {
            open.history.undo(&mut open.doc)
        };
        let Some(edit) = edit else { return };
        // Select what the step touched, so it's visible what changed.
        let (level, touched, terrain) = (edit.level, edit.touched(redo), edit.changes_terrain());
        if edit.changes_levels() {
            let brought = edit.brought_level();
            self.after_levels_change(was, level, brought);
            return;
        }
        if edit.resizes_map() {
            self.load_level(self.level);
            self.viewport.fit_pending = true;
        } else if level == self.level {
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

    /// A dialog is waiting for an answer, so the map shouldn't react.
    fn is_modal(&self) -> bool {
        self.confirm.is_some()
            || self.art_was_open
            || self.new_map_open
            || self.resize.is_some()
            || self.deleting_level
            || self.export_open
            || self.packs_open
            || self.assistant.setup.open
            || !self.map_packs.is_empty()
            || self.shortcuts_open
            || self.about_open
            || self.save_prefab.is_some()
            || self.prefabs.is_asking()
    }

    pub(crate) fn is_dirty(&self) -> bool {
        self.doc.as_ref().is_some_and(OpenDoc::is_dirty)
    }

    #[cfg(test)]
    pub(crate) fn title_for_tests(&self) -> &str {
        &self.title
    }

    /// Saves in place if the map is already a .mappie file. Returns whether it saved.
    pub(crate) fn save(&mut self) -> bool {
        // Partway through a drag the map holds a preview that Esc would
        // take back; the file shouldn't keep it.
        if self.is_busy() {
            return false;
        }
        let Some(open) = &self.doc else { return false };
        match open
            .path
            .clone()
            .filter(|p| p.extension().is_some_and(|e| e == "mappie"))
        {
            Some(path) => self.save_to(path),
            None => self.save_as(),
        }
    }

    /// Returns whether it saved.
    pub(crate) fn save_as(&mut self) -> bool {
        if self.is_busy() {
            return false;
        }
        let Some(open) = &self.doc else { return false };
        let Some(path) = rfd::FileDialog::new()
            .add_filter("Mappie map", &["mappie"])
            .set_file_name(format!("{}.mappie", open.stem()))
            .save_file()
        else {
            return false;
        };
        self.save_to(as_mappie_file(path))
    }

    pub(crate) fn save_to(&mut self, path: PathBuf) -> bool {
        let Some(open) = &mut self.doc else {
            return false;
        };
        let assets = &self.assets;
        open.doc.note_packs(|id| describe_pack(assets, id));
        match open.doc.save(&path) {
            Ok(()) => {
                open.saved_state = open.history.state();
                open.settings_changed = false;
                self.settings.add_recent(&path);
                open.path = Some(path);
                self.save_settings();
                true
            }
            Err(e) => {
                self.error = Some(format!("Saving {}: {e}", path.display()));
                false
            }
        }
    }

    /// Opens the export dialog, for a picture, a tabletop file or a print.
    pub(crate) fn open_export(&mut self, kind: export::Kind) {
        if self.doc.is_some() && self.export_job.is_none() && !self.is_busy() {
            self.export.open_as(kind);
            self.export_open = true;
            self.tabletop_check = None;
        }
    }

    /// Makes the tabletop file's check again if the dialog's settings have
    /// changed since. The map can't change while the dialog is open.
    /// Returns whether it was made again.
    fn check_tabletop(&mut self) -> bool {
        let Some(open) = &self.doc else { return false };
        if !self.export.format.is_tabletop() {
            return self.tabletop_check.take().is_some();
        }
        let options = self.export.check_options();
        if self
            .tabletop_check
            .as_ref()
            .is_some_and(|c| c.options == options && c.level == self.level)
        {
            return false;
        }
        let renderer = self.render_state.renderer.read();
        let Some(r) = renderer.callback_resources.get::<Renderer>() else {
            return false;
        };
        let Some(level) = roofs::as_lit(&open.doc, self.level) else {
            return false;
        };
        let out =
            mappie_render::vtt::build(&level, &open.doc.grid, &open.doc.lighting, &options, |p| {
                r.vtt_sprite(p)
            });
        self.tabletop_check = Some(export::Check {
            options,
            level: self.level,
            sealed: out.sealed,
            gaps: out.gaps,
        });
        true
    }

    /// What to draw the map with: as usual, or while the export dialog is
    /// open, with the lower levels as an export shows them, so their blur
    /// can be chosen by eye.
    fn map_options(&mut self) -> ViewOptions {
        let Some(open) = self.doc.as_ref().filter(|_| self.export_open) else {
            return self.view;
        };
        let lower_blur = self.export.below();
        if lower_blur.is_some() {
            let rs = &self.render_state;
            let mut renderer = rs.renderer.write();
            let r = renderer.callback_resources.get_mut::<Renderer>().unwrap();
            r.load_lower(&rs.device, &rs.queue, &open.doc, self.level, &self.assets);
        }
        ViewOptions {
            // Without them it's plain there.
            show_below: false,
            lower_blur,
            ..self.view
        }
    }

    fn close_export(&mut self) {
        self.export_open = false;
        let mut renderer = self.render_state.renderer.write();
        let r = renderer.callback_resources.get_mut::<Renderer>().unwrap();
        r.unload_lower();
    }

    fn export_dialog(&mut self, ctx: &egui::Context) {
        if !self.export_open {
            return;
        }
        // The map behind the dialog shows the gaps it finds.
        if self.check_tabletop() {
            ctx.request_repaint();
        }
        let Some(open) = &self.doc else {
            self.close_export();
            return;
        };
        let doc = &open.doc;
        let mut choice = None;
        // To the side, with only what's around the map dimmed: the map shows
        // what the settings do.
        let map = (self.viewport.last_view).map_or(ctx.content_rect(), |v| v.rect);
        let id = egui::Id::unique("export");
        let mut modal = egui::Modal::new(id);
        dim_around(ctx, id, map, modal.backdrop_color);
        modal.backdrop_color = egui::Color32::TRANSPARENT;
        modal.area = modal
            .area
            .anchor(egui::Align2::RIGHT_TOP, [-8.0, map.top() + 8.0]);
        let shown = modal.show(ctx, |ui| {
            ui.set_width(360.0);
            ui.heading(match self.export.format.kind() {
                export::Kind::Image => "Export Image",
                export::Kind::Tabletop => "Export for Tabletop",
                export::Kind::Print => "Export for Print",
            });
            if doc.levels.len() > 1 {
                ui.label(format!("Level: {}", doc.levels[self.level].name));
            }
            ui.add_space(4.0);
            let below =
                (doc.levels.len() > 1).then(|| !levels::seen_below(doc, self.level).is_empty());
            self.export.ui(ui, &doc.grid, doc.lighting.enabled, below);
            if let Some(check) = &self.tabletop_check {
                check.ui(ui);
            }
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
        self.viewport.behind_dialog(&shown.backdrop_response);
        if let Some(export) = choice {
            self.close_export();
            if export {
                self.export_as();
            }
        }
    }

    /// Asks where to put the image, then exports it.
    fn export_as(&mut self) {
        let Some(open) = &self.doc else { return };
        let stem = open.stem();
        let name = match open.doc.levels.len() {
            0 | 1 => stem,
            _ => format!("{stem} - {}", open.doc.levels[self.level].name),
        };
        let format = self.export.format;
        let extension = format.extension();
        let kind = match format {
            export::Format::Vtt => "Universal VTT",
            export::Format::Mvtt => "Mappie VTT",
            export::Format::Pdf => "PDF",
            export::Format::Png | export::Format::WebP => "Image",
        };
        if let Some(path) = rfd::FileDialog::new()
            .add_filter(kind, format.extensions())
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
        if format == export::Format::Mvtt {
            self.export_mvtt(path, &settings);
            return;
        }
        if format == export::Format::Pdf {
            self.export_print(path, &settings);
            return;
        }
        let rs = &self.render_state;
        let mut renderer = rs.renderer.write();
        let r = renderer.callback_resources.get_mut::<Renderer>().unwrap();
        // The walls, doors and lights, traced from what's loaded.
        let tabletop = (format == export::Format::Vtt).then(|| {
            let options = settings.vtt_options();
            let level = roofs::as_lit(&open.doc, self.level)
                .unwrap_or(std::borrow::Cow::Borrowed(&open.doc.levels[self.level]));
            let file = mappie_render::vtt::build(&level, grid, &open.doc.lighting, &options, |p| {
                r.vtt_sprite(p)
            })
            .file;
            let summary = export::summary(&file);
            (file, summary)
        });
        let options = settings.vtt_options();
        let picture = settings.tabletop_picture();
        let drawn = r.picture(
            &rs.device,
            &rs.queue,
            &Picture {
                doc: &open.doc,
                level: self.level,
                assets: &self.assets,
                camera: settings.camera(grid),
                size: settings.size(grid),
                options: settings.view(),
                tabletop: (format == export::Format::Vtt).then_some(&options),
                below: settings.below(),
            },
        );
        drop(renderer);
        // Drawing the lower levels lets go of it.
        self.load_below();
        match drawn {
            Ok(image) => {
                self.error = None;
                self.exported = None;
                self.export_job = Some(std::thread::spawn(move || match tabletop {
                    Some((file, summary)) => {
                        export::save_vtt(file, &image, picture, &path).map(|()| (path, summary))
                    }
                    None => export::save(&image, &path, format).map(|()| (path, String::new())),
                }));
                self.settings.export = self.export;
                self.save_settings();
            }
            Err(e) => self.error = Some(format!("Exporting: {e}")),
        }
    }

    /// Makes the current level's Mappie VTT file, then writes it to `path`
    /// in the background.
    fn export_mvtt(&mut self, path: PathBuf, settings: &export::Settings) {
        let Some(open) = &self.doc else { return };
        let rs = &self.render_state;
        let mut renderer = rs.renderer.write();
        let r = renderer.callback_resources.get_mut::<Renderer>().unwrap();
        let made = r.save_mvtt(
            &rs.device,
            &rs.queue,
            &open.doc,
            self.level,
            &self.assets,
            &settings.mvtt_options(),
        );
        drop(renderer);
        // It loads the level again, which lets go of the one below.
        self.load_below();
        match made {
            Ok(file) => {
                self.error = None;
                self.exported = None;
                self.export_job = Some(std::thread::spawn(move || {
                    let summary = export::mvtt_summary(&file);
                    export::save_mvtt(&file, &path).map(|()| (path, summary))
                }));
                self.settings.export = self.export;
                self.save_settings();
            }
            Err(e) => self.error = Some(format!("Exporting: {e}")),
        }
    }

    /// Draws the current level for printing, then makes it grey and writes
    /// its PDF to `path` in the background.
    fn export_print(&mut self, path: PathBuf, settings: &export::Settings) {
        let Some(open) = &self.doc else { return };
        let rs = &self.render_state;
        let mut renderer = rs.renderer.write();
        let r = renderer.callback_resources.get_mut::<Renderer>().unwrap();
        let drawn = r.print(
            &rs.device,
            &rs.queue,
            &open.doc,
            self.level,
            &self.assets,
            &settings.print_options(),
        );
        let layout = settings.print.layout(&open.doc.grid);
        drop(renderer);
        // It loads the level again, which lets go of the one below.
        self.load_below();
        match drawn {
            Ok(picture) => {
                self.error = None;
                self.exported = None;
                self.export_job = Some(std::thread::spawn(move || {
                    export::save_print(&picture, &layout, &path)
                        .map(|()| (path, export::print_summary(&layout)))
                }));
                self.settings.export = self.export;
                self.save_settings();
            }
            Err(e) => self.error = Some(format!("Exporting: {e}")),
        }
    }

    fn finish_export(&mut self) {
        let Some(job) = self.export_job.take_if(|j| j.is_finished()) else {
            return;
        };
        match job.join() {
            Ok(Ok((path, summary))) => self.exported = Some((path, summary, Instant::now())),
            Ok(Err(e)) => self.error = Some(e),
            Err(_) => self.error = Some("Exporting failed unexpectedly.".to_owned()),
        }
    }

    /// Does `action`, first asking about unsaved changes if there are any.
    pub(crate) fn request(&mut self, ctx: &egui::Context, action: Pending) {
        // Partway through a drag the map holds a preview, not a state to
        // save or to leave.
        if self.is_busy() {
            return;
        }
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
            Pending::OpenPath(path) => self.open(&path),
            Pending::Create(new) => self.create(new),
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
        let Some(job) = self.catalog_job.take_if(|j| j.is_finished()) else {
            return;
        };
        match job.join() {
            Ok(catalogs) => self.set_catalogs(catalogs),
            // Empty lists rather than a wait that never ends.
            Err(_) => {
                self.set_catalogs(Catalogs::default());
                self.error = Some("Listing the packs' assets failed unexpectedly.".to_owned());
            }
        }
    }

    fn set_catalogs(&mut self, (objects, doors, lights, terrain): Catalogs) {
        self.catalog = Some(objects);
        self.door_catalog = Some(doors);
        self.light_catalog = Some(lights);
        self.terrain_catalog = Some(terrain);
    }

    /// Takes in the packs once they've been read again, unless a drag on the
    /// map is partway through; reloading the level would disturb it.
    fn collect_packs(&mut self, ctx: &egui::Context) {
        if self.is_busy() {
            return;
        }
        let Some(job) = self.packs_job.take_if(|j| j.is_finished()) else {
            return;
        };
        let result = job.join();
        if std::mem::take(&mut self.packs_stale) {
            self.reload_packs();
            return;
        }
        match result {
            Ok((library, catalogs)) => self.use_library(ctx, library, catalogs),
            Err(_) => self.error = Some("Loading the asset packs failed unexpectedly.".to_owned()),
        }
    }

    /// Switches everything over to a newly read set of packs.
    fn use_library(&mut self, ctx: &egui::Context, library: Library, catalogs: Catalogs) {
        self.assets = library.assets;
        self.asset_errors = library.errors;
        self.packs_found = library.found;
        self.packs_available = library.available;
        self.tilesets = library.tilesets;
        self.wall_textures = library.walls;
        self.path_textures = library.paths;
        self.fill_textures = library.fills;
        self.cave_floors = library.cave_floors;
        self.cave_walls = library.cave_walls;
        self.thumbs = Thumbnails::new(self.assets.clone(), ctx.clone());
        // Still working from the old packs, if it's not done.
        self.catalog_job = None;
        self.set_catalogs(catalogs);
        self.tools_assets_changed();
        self.assistant.assets_changed();
        self.thumb_renderer = None;
        {
            let mut renderer = self.render_state.renderer.write();
            let r = renderer.callback_resources.get_mut::<Renderer>().unwrap();
            r.forget_textures();
        }
        self.load_level(self.level);
    }

    pub(crate) fn set_tool(&mut self, tool: Tool) {
        if self.is_busy() {
            return;
        }
        self.cancel_drawing();
        self.pasting = None;
        if tool == Tool::Prefab && self.tool != Tool::Prefab {
            self.scan_prefabs();
        }
        self.tool = tool;
        self.side_tab = SideTab::Properties;
    }
}

impl eframe::App for App {
    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        self.endless.input(raw_input);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.endless.update(&ctx);
        let closing = ctx.input(|i| i.viewport().close_requested()) && !self.allow_close;
        if closing {
            self.cancel_request("Mappie was closing");
        }
        if closing && self.is_dirty() {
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

        self.art_was_open = std::mem::take(&mut self.art_menu_open);
        self.collect_packs(&ctx);
        self.thumbs.begin_frame();
        browser::begin_frame(&ctx);
        self.finish_export();
        self.collect_assistant(&ctx);
        if !self.is_modal() {
            self.shortcuts(&ctx);
        }

        self.collect_catalogs();
        self.collect_prefabs();
        egui::Panel::top("menu").show(ui, |ui| self.top_bar(ui));
        egui::Panel::bottom("status").show(ui, |ui| self.status_bar(ui));
        if self.doc.is_some() {
            egui::Panel::left("tools")
                .resizable(false)
                .exact_size(panels::RAIL_WIDTH)
                .show(ui, |ui| {
                    let free = !self.assistant.is_working();
                    ui.add_enabled_ui(free, |ui| self.tool_rail(ui));
                });
            if self.tool.info().assets {
                egui::Panel::left("assets")
                    .resizable(true)
                    .default_size(292.0)
                    .size_range(164.0..=720.0)
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        let free = !self.assistant.is_working();
                        ui.add_enabled_ui(free, |ui| self.asset_column(ui));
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
        // However it came about: a click on a tab, a tool, or a notice.
        (self.assistant).tab_is_open(self.side_tab == panels::SideTab::Assistant);
        let modal = self.is_modal();
        let for_assistant = self.assistant_has_map(&ctx);
        // Enter or Esc that ends typing in a box is the box's alone. Left
        // in, it reaches the map in the same frame, where the box no longer
        // has the keyboard: Enter then finishes a shape that's half drawn,
        // and Esc drops it, deselects, or puts the tool away. (Dialogs read
        // their own keys, and keep the map from reading any.)
        let stopped_typing = self.was_typing && !ctx.egui_wants_keyboard_input();
        // The same goes for Esc closing a menu or a colour picker.
        let closed_popup = self.had_popup && !egui::Popup::is_any_open(&ctx);
        if !modal && (stopped_typing || closed_popup) {
            ctx.input_mut(|i| {
                i.consume_key(egui::Modifiers::NONE, egui::Key::Enter);
                i.consume_key(egui::Modifiers::NONE, egui::Key::Escape);
            });
        }
        let mut options = self.map_options();
        let changed = egui::CentralPanel::no_frame()
            .show(ui, |ui| {
                let Some(open) = &mut self.doc else {
                    self.welcome(ui);
                    return Changed::default();
                };
                let wheel_taken = !modal
                    && match (&mut self.pasting, self.tool) {
                        (Some(p), _) => p.placer.claim_wheel(ui),
                        (None, Tool::Object) => self.objects.claim_wheel(ui),
                        (None, Tool::Light) => self.lights.claim_wheel(ui),
                        (None, Tool::Prefab) => {
                            self.prefabs.claim_wheel(ui, self.prefab_library.as_ref())
                        }
                        _ => false,
                    };
                let wheel_zooms = !wheel_taken;
                let level = &open.doc.levels[self.level];
                let ripples = |w: &mappie_doc::Water| w.ripples > 0.0 && !w.is_empty();
                let drifts = |s: &mappie_doc::Smoke| s.drift > 0.0 && !s.is_empty();
                let lit = open.doc.lighting.enabled && options.show_lighting;
                let moving = self.settings.moving_water
                    && (level.water.as_ref().is_some_and(ripples)
                        || level.smoke.as_ref().is_some_and(drifts)
                        || (lit && level.sun.clouds_drift())
                        || level.objects.iter().any(|o| o.wiggle > 0.0));
                self.view.time = if moving {
                    ui.ctx().request_repaint();
                    // Wrapped so it stays precise; the jump comes once an hour.
                    (ui.input(|i| i.time) % 3600.0) as f32
                } else {
                    0.0
                };
                options.time = self.view.time;
                let (response, view) =
                    self.viewport
                        .ui(ui, open.doc.grid.world_size(), options, wheel_zooms);
                if self.tool == Tool::Room {
                    let level = &open.doc.levels[self.level];
                    self.room
                        .choose_defaults(level, &self.tilesets, &self.wall_textures);
                }
                if self.tool == Tool::Pattern {
                    let level = &open.doc.levels[self.level];
                    self.patterns
                        .choose_defaults(level, &self.fill_textures, &self.tilesets);
                }
                if self.tool == Tool::Cave {
                    self.caves
                        .choose_defaults(&self.cave_floors, &self.cave_walls);
                }
                if self.tool == Tool::Wall {
                    let level = &open.doc.levels[self.level];
                    self.walls.choose_defaults(level, &self.wall_textures);
                }
                let guard = self.render_state.renderer.read();
                let r = guard.callback_resources.get::<Renderer>().unwrap();
                let sprites = |p: &str| {
                    r.sprite(p).map(|t| Sprite {
                        size: t.size.as_vec2(),
                        alpha: t.alpha.as_ref(),
                    })
                };
                let mut panning = self.viewport.panning || modal || self.assistant.is_working();
                if for_assistant && self.pasting.is_none() {
                    panning |= self
                        .assistant
                        .on_map(ui, &response, &view, open, self.level, panning);
                }
                let mut target = Target {
                    doc: &mut open.doc,
                    level: self.level,
                    history: &mut open.history,
                    selection: &mut open.selection,
                };
                if let Some(p) = &mut self.pasting {
                    let cell = target.doc.grid.cell_size;
                    let place = p.placer.ui(
                        ui,
                        &response,
                        &view,
                        panning,
                        &p.clip,
                        cell,
                        &mut self.thumbs,
                    );
                    return match place {
                        Some(place) => {
                            let changed = place::paste(&mut target, &p.clip, &place, "Paste");
                            self.pasting = None;
                            changed
                        }
                        None => Changed::default(),
                    };
                }
                let changed = match self.tool {
                    Tool::Select => {
                        self.select
                            .ui(ui, &response, &view, panning, &mut target, &sprites)
                    }
                    Tool::Room => {
                        self.room
                            .ui(ui, &response, &view, panning, &mut target, &self.assets)
                    }
                    Tool::Pattern => {
                        self.patterns
                            .ui(ui, &response, &view, panning, &mut target, &self.assets)
                    }
                    Tool::Wall => {
                        self.walls
                            .ui(ui, &response, &view, panning, &mut target, &self.assets)
                    }
                    Tool::Path => {
                        self.paths
                            .ui(ui, &response, &view, panning, &mut target, &mut self.thumbs)
                    }
                    Tool::Object => self.objects.ui(
                        ui,
                        &response,
                        &view,
                        panning,
                        &mut target,
                        &self.assets,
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
                    Tool::Cave => self.caves.ui(ui, &response, &view, panning, &mut target),
                    Tool::Water => self.water.ui(ui, &response, &view, panning, &mut target),
                    Tool::Roof => self.roofs.ui(ui, &response, &view, panning, &mut target),
                    Tool::Smoke => self.smoke.ui(ui, &response, &view, panning, &mut target),
                    Tool::Prefab => self.prefabs.ui(
                        ui,
                        &response,
                        &view,
                        panning,
                        &mut target,
                        self.prefab_library.as_ref(),
                        &mut self.thumbs,
                    ),
                };
                // What blocks only vision: everything while exporting for a
                // tabletop, otherwise what's selected or under the pointer.
                let everything = self.export_open && self.export.format.is_tabletop();
                let hovered = (self.tool == Tool::Select)
                    .then_some(self.select.hovered)
                    .flatten();
                let selection = &open.selection;
                let picked =
                    |e: mappie_doc::edit::ElementRef| selection.contains(&e) || hovered == Some(e);
                let show =
                    |e: Option<mappie_doc::edit::ElementRef>| everything || e.is_some_and(picked);
                let level = &open.doc.levels[self.level];
                let lines = mappie_render::vtt::vision_only_lines(
                    level,
                    open.doc.grid.cell_size,
                    show,
                    |p| r.vtt_sprite(p),
                );
                crate::select::paint_vision_only(&ui.painter_at(view.rect), &view, &lines);
                // A tabletop file has them block both ways, so they aren't
                // all shown for one.
                let one_way = mappie_render::vtt::one_way_lines(level, picked);
                crate::select::paint_one_way(&ui.painter_at(view.rect), &view, &one_way);
                if everything && let Some(check) = &self.tabletop_check {
                    crate::select::paint_gaps(&ui.painter_at(view.rect), &view, &check.gaps);
                }
                changed
            })
            .inner;
        // Esc drops a paste following the mouse.
        if self.pasting.is_some()
            && !modal
            && !ctx.egui_wants_keyboard_input()
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            self.pasting = None;
        }
        // Esc with nothing left to cancel goes back to selecting.
        if self.tool != Tool::Select
            && !modal
            && !ctx.egui_wants_keyboard_input()
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            self.set_tool(Tool::Select);
        }
        self.refresh(changed);
        if let Some(of) = self.select.more_of.take() {
            self.make_more(of);
        }
        self.confirm_dialog(&ctx);
        self.new_map_dialog(&ctx);
        self.resize_dialog(&ctx);
        self.delete_level_dialog(&ctx);
        self.export_dialog(&ctx);
        self.packs_dialog(&ctx);
        self.assistant_setup_dialog(&ctx);
        self.map_packs_dialog(&ctx);
        self.save_prefab_dialog(&ctx);
        if self.shortcuts_open {
            self.shortcuts_open = help::shortcuts(&ctx);
        }
        if self.about_open {
            self.about_open = brand::about(&ctx);
        }
        self.thumbs.end_frame();
        self.keep_cell_size(&ctx);
        self.keep_groups(&ctx);
        self.was_typing = ctx.egui_wants_keyboard_input();
        self.had_popup = egui::Popup::is_any_open(&ctx);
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
        if key(Modifiers::COMMAND, Key::N) {
            self.open_new_map();
        }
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
        if key(Modifiers::COMMAND | Modifiers::SHIFT, Key::E) {
            self.open_export(export::Kind::Tabletop);
        } else if key(Modifiers::COMMAND, Key::E) {
            self.open_export(export::Kind::Image);
        }
        if key(Modifiers::COMMAND, Key::P) {
            self.open_export(export::Kind::Print);
        }
        self.clipboard_shortcuts(ctx);
        // The longer ones first: Ctrl+] would match Ctrl+Shift+] too. With
        // Shift the key comes as a curly bracket on most keyboards.
        let shift = Modifiers::COMMAND | Modifiers::SHIFT;
        for (m, k, how) in [
            (shift, Key::CloseBracket, Arrange::ToFront),
            (shift, Key::CloseCurlyBracket, Arrange::ToFront),
            (shift, Key::OpenBracket, Arrange::ToBack),
            (shift, Key::OpenCurlyBracket, Arrange::ToBack),
            (Modifiers::COMMAND, Key::CloseBracket, Arrange::Forward),
            (Modifiers::COMMAND, Key::OpenBracket, Arrange::Backward),
        ] {
            if key(m, k) {
                self.arrange(how);
            }
        }
        if key(Modifiers::NONE, Key::F1) {
            self.shortcuts_open = true;
        }
        if key(Modifiers::NONE, Key::Home) {
            self.viewport.fit_pending = true;
        }
        // Not with a button held: a slider being dragged in a panel would
        // go on to change the level switched to.
        let held = ctx.input(|i| i.pointer.any_down());
        for (k, up) in [(Key::PageUp, true), (Key::PageDown, false)] {
            if key(Modifiers::NONE, k) && !held {
                self.step_level(up);
            }
        }
        if key(Modifiers::NONE, Key::G) {
            self.view.show_grid ^= true;
        }
        for &tool in Tool::ALL {
            if let Some(k) = Key::from_name(tool.info().key)
                && key(Modifiers::NONE, k)
            {
                self.set_tool(tool);
            }
        }
    }
}

impl App {
    /// Cut, copy and paste. The platform turns Ctrl+C, Ctrl+X and Ctrl+V
    /// into events, a paste carrying the clipboard's text; where keys come
    /// instead, Ctrl+V pastes what was last copied here.
    fn clipboard_shortcuts(&mut self, ctx: &egui::Context) {
        use egui::{Event, Key, Modifiers};
        if self.doc.is_none() {
            return;
        }
        let (events, shift) = ctx.input(|i| (i.events.clone(), i.modifiers.shift));
        let paste_mode = |shift: bool| {
            if shift {
                PasteMode::InPlace
            } else {
                PasteMode::AtMouse
            }
        };
        for event in events {
            match event {
                Event::Copy => self.copy(ctx, false),
                Event::Cut => self.copy(ctx, true),
                Event::Paste(text) => self.paste_text(&text, paste_mode(shift)),
                _ => {}
            }
        }
        let key = |m: Modifiers, k: Key| ctx.input_mut(|i| i.consume_key(m, k));
        if key(Modifiers::COMMAND, Key::C) {
            self.copy(ctx, false);
        }
        if key(Modifiers::COMMAND, Key::X) {
            self.copy(ctx, true);
        }
        for in_place in [true, false] {
            let m = if in_place {
                Modifiers::COMMAND | Modifiers::SHIFT
            } else {
                Modifiers::COMMAND
            };
            if key(m, Key::V)
                && let Some(text) = self.clip_text.clone()
            {
                self.paste_text(&text, paste_mode(in_place));
            }
        }
    }
}

/// A loaded pack's details from its id, to note on a map or clip.
pub(crate) fn describe_pack(assets: &AssetLibrary, id: &str) -> Option<PackRef> {
    let meta = assets
        .packs()
        .iter()
        .find_map(|p| p.meta.as_ref().filter(|m| m.id == id))?;
    Some(PackRef {
        id: meta.id.clone(),
        name: meta.name.clone(),
        version: meta.version.clone(),
        author: meta.author.clone(),
    })
}

/// `path` with `.mappie` on the end if it isn't there: a name typed into
/// the save dialog without it would be a map that Open doesn't list and
/// that Save asks where to put every time.
fn as_mappie_file(path: PathBuf) -> PathBuf {
    if path.extension().is_some_and(|e| e == "mappie") {
        return path;
    }
    let mut name = path.into_os_string();
    name.push(".mappie");
    name.into()
}

/// What a map is called until it's saved.
const UNTITLED: &str = "Untitled";

/// Dims everything behind dialog `id` except `clear`, for one that leaves
/// part of the window in view.
fn dim_around(ctx: &egui::Context, id: egui::Id, clear: egui::Rect, color: egui::Color32) {
    let layer = egui::LayerId::new(egui::Order::Middle, id.with("dim"));
    let painter = ctx.layer_painter(layer);
    let all = ctx.content_rect();
    let (left, top, right, bottom) = (clear.left(), clear.top(), clear.right(), clear.bottom());
    for (min, max) in [
        (all.min, egui::pos2(all.right(), top)),
        (egui::pos2(all.left(), bottom), all.max),
        (egui::pos2(all.left(), top), egui::pos2(left, bottom)),
        (egui::pos2(right, top), egui::pos2(all.right(), bottom)),
    ] {
        painter.rect_filled(egui::Rect { min, max }, 0.0, color);
    }
}

/// How long the status bar says an export finished.
pub(crate) const EXPORTED_NOTICE: Duration = Duration::from_secs(10);

/// How the notices start that say there was nothing to arrange.
const IN_FRONT: &str = "Already in front";
const AT_BACK: &str = "Already at the back";

fn open_document(path: &Path) -> Result<(Document, Vec<String>)> {
    if path.extension().is_some_and(|e| e == "dungeondraft_map") {
        let dd =
            dd_format::DdMap::open(path).with_context(|| format!("reading {}", path.display()))?;
        let name = path
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        mappie_doc::import_dungeondraft(&dd, &name)
            .with_context(|| format!("reading {}", path.display()))
    } else {
        Document::open_with_notes(path).with_context(|| format!("reading {}", path.display()))
    }
}
