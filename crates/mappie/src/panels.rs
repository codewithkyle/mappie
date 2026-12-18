//! Everything around the map: the top bar, tool rail, asset column, side
//! panel and status bar.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use eframe::egui::{self, Align, Layout, RichText};
use mappie_doc::arrange::{self, Arrange};
use mappie_doc::edit::{Element, History, Kind};
use mappie_doc::{AssetPath, Color, Document, levels};

use crate::app::{App, Pending, Tool};
use crate::brand;
use crate::browser;
use crate::export;
use crate::inspector;
use crate::place::PasteMode;
use crate::prefabs;
use crate::room::{Asset, file_name, picker, search_id};
use crate::select::Changed;
use crate::theme::{self, icon};
use crate::thumbs::{Form, Thumbnails};
use crate::tint;

/// The tool rail's width and each tile in it, in points.
pub const RAIL_WIDTH: f32 = 62.0;
const RAIL_TILE: egui::Vec2 = egui::vec2(50.0, 50.0);
/// How wide the box to choose a LUT in is, which leaves room for buttons.
const LUT_WIDTH: f32 = 110.0;

/// The ways of changing what's over what: its icon, its keys, and what it
/// does, for the Edit menu and a selection's properties.
const ARRANGE: [(Arrange, &str, &str, &str); 4] = [
    (
        Arrange::ToFront,
        icon::ARROW_LINE_UP,
        "Ctrl+Shift+]",
        "Over everything else of its kind on its layer.",
    ),
    (
        Arrange::Forward,
        icon::ARROW_UP,
        "Ctrl+]",
        "Over the next thing on its layer that covers part of it.",
    ),
    (
        Arrange::Backward,
        icon::ARROW_DOWN,
        "Ctrl+[",
        "Under the next thing on its layer that it covers part of.",
    ),
    (
        Arrange::ToBack,
        icon::ARROW_LINE_DOWN,
        "Ctrl+Shift+[",
        "Under everything else of its kind on its layer.",
    ),
];

/// The highest seed picked at random for clouds and smoke: short enough to read out
/// or write down.
pub(crate) const MAX_SHUFFLED_SEED: u32 = 9999;

/// What a group on the Global page says beside its title.
fn off(on: bool) -> &'static str {
    if on { "" } else { "off" }
}

/// Which page the side panel is showing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SideTab {
    #[default]
    Properties,
    Global,
    Assistant,
}

impl App {
    pub(crate) fn top_bar(&mut self, ui: &mut egui::Ui) {
        // While the assistant works the map can be looked at, not changed.
        let free = !self.assistant.is_working();
        egui::MenuBar::new().ui(ui, |ui| {
            ui.add_enabled_ui(free, |ui| self.menus(ui));
            if self.doc.is_some() {
                ui.separator();
                ui.add_enabled_ui(free, |ui| self.history_buttons(ui));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    self.zoom_controls(ui);
                    ui.separator();
                    ui.add_enabled_ui(free, |ui| {
                        self.view_toggles(ui);
                        self.level_picker(ui);
                    });
                });
            }
        });
    }

    fn menus(&mut self, ui: &mut egui::Ui) {
        let has_doc = self.doc.is_some();
        let item = |ui: &mut egui::Ui, enabled: bool, text: &str, keys: &str| {
            ui.add_enabled(enabled, egui::Button::new(text).shortcut_text(keys))
                .clicked()
        };
        ui.menu_button("File", |ui| {
            if item(ui, true, "New Map…", "Ctrl+N") {
                self.open_new_map();
            }
            if item(ui, true, "Open…", "Ctrl+O") {
                self.request(ui.ctx(), Pending::Open);
            }
            let recent = self.settings.recent.clone();
            ui.add_enabled_ui(!recent.is_empty(), |ui| {
                ui.menu_button("Open Recent", |ui| {
                    for path in recent {
                        let (name, folder) = names(&path);
                        if ui
                            .add(egui::Button::new(name).shortcut_text(folder))
                            .on_hover_text(path.display().to_string())
                            .clicked()
                        {
                            self.request(ui.ctx(), Pending::OpenPath(path));
                        }
                    }
                });
            });
            if item(ui, has_doc, "Save", "Ctrl+S") {
                self.save();
            }
            if item(ui, has_doc, "Save As…", "Ctrl+Shift+S") {
                self.save_as();
            }
            ui.separator();
            let can_export = has_doc && self.export_job.is_none();
            if item(ui, can_export, "Export Image…", "Ctrl+E") {
                self.open_export(export::Kind::Image);
            }
            if item(ui, can_export, "Export for Tabletop…", "Ctrl+Shift+E") {
                self.open_export(export::Kind::Tabletop);
            }
            if item(ui, can_export, "Export for Print…", "Ctrl+P") {
                self.open_export(export::Kind::Print);
            }
            ui.separator();
            if item(ui, true, "Asset Packs…", "") {
                self.open_packs();
            }
            if item(ui, true, "AI Assistant…", "") {
                self.open_assistant_setup();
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
            if item(ui, selected, "Cut", "Ctrl+X") {
                self.copy(ui.ctx(), true);
            }
            if item(ui, selected, "Copy", "Ctrl+C") {
                self.copy(ui.ctx(), false);
            }
            let copied = has_doc && self.clip_text.is_some();
            if item(ui, copied, "Paste", "Ctrl+V")
                && let Some(text) = self.clip_text.clone()
            {
                self.paste_text(&text, PasteMode::Follow);
            }
            if item(ui, copied, "Paste in Place", "Ctrl+Shift+V")
                && let Some(text) = self.clip_text.clone()
            {
                self.paste_text(&text, PasteMode::InPlace);
            }
            ui.separator();
            if item(ui, selected, "Duplicate", "Ctrl+D") {
                self.edit(|t| t.duplicate(t.duplicate_offset()));
            }
            if item(ui, selected, "Delete", "Del") {
                self.edit(|t| t.delete());
            }
            ui.separator();
            for (how, _, keys, _) in ARRANGE {
                if item(ui, selected, how.label(), keys) {
                    self.arrange(how);
                }
            }
            ui.separator();
            if item(ui, selected, "Save Selection as Prefab…", "") {
                self.open_save_prefab();
            }
            ui.separator();
            if item(ui, has_doc, "Resize Map…", "") {
                self.open_resize();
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
        ui.menu_button("View", |ui| {
            if item(ui, has_doc, "Fit Map", "Home") {
                self.viewport.fit_pending = true;
            }
            let levels = self.doc.as_ref().map_or(0, |o| o.doc.levels.len());
            if item(ui, has_doc && self.level > 0, "Next Level Up", "Page Up") {
                self.step_level(true);
            }
            let more = self.level + 1 < levels;
            if item(ui, more, "Next Level Down", "Page Down") {
                self.step_level(false);
            }
            if ui
                .add_enabled(
                    has_doc,
                    egui::Button::selectable(self.view.show_grid, "Grid").shortcut_text("G"),
                )
                .clicked()
            {
                self.view.show_grid ^= true;
            }
            if ui
                .add_enabled(
                    self.has_below(),
                    egui::Button::selectable(
                        !self.settings.hide_below && self.has_below(),
                        "Level Below",
                    ),
                )
                .clicked()
            {
                self.toggle_below();
            }
            if ui
                .add(egui::Button::selectable(
                    self.settings.moving_water,
                    "Animation",
                ))
                .on_hover_text(
                    "Let water's ripples move, smoke and clouds drift and objects wiggle. \
                     The map is then redrawn all the time while any of them move, which \
                     takes more power.",
                )
                .clicked()
            {
                self.settings.moving_water ^= true;
                self.save_settings();
            }
        });
        ui.menu_button("Help", |ui| {
            if item(ui, true, "Keyboard Shortcuts", "F1") {
                self.shortcuts_open = true;
            }
            if ui.button("About Mappie").clicked() {
                self.about_open = true;
            }
        });
    }

    fn history_buttons(&mut self, ui: &mut egui::Ui) {
        let Some(history) = self.doc.as_ref().map(|o| &o.history) else {
            return;
        };
        let undo = history.undo_label().map(str::to_owned);
        let redo = history.redo_label().map(str::to_owned);
        let tip = |verb: &str, what: Option<&str>, keys: &str| match what {
            Some(what) => format!("{verb} {what}  ({keys})"),
            None => format!("Nothing to {}", verb.to_lowercase()),
        };
        let undo_tip = tip("Undo", undo.as_deref(), "Ctrl+Z");
        let redo_tip = tip("Redo", redo.as_deref(), "Ctrl+Shift+Z");
        if theme::icon_button(ui, icon::ARROW_U_UP_LEFT, false, undo.is_some(), "Undo")
            .on_hover_text(undo_tip)
            .on_disabled_hover_text(tip("Undo", None, ""))
            .clicked()
        {
            self.undo(false);
        }
        if theme::icon_button(ui, icon::ARROW_U_UP_RIGHT, false, redo.is_some(), "Redo")
            .on_hover_text(redo_tip)
            .on_disabled_hover_text(tip("Redo", None, ""))
            .clicked()
        {
            self.undo(true);
        }
    }

    /// Zoom buttons, laid out right to left.
    fn zoom_controls(&mut self, ui: &mut egui::Ui) {
        if theme::icon_button(ui, icon::CORNERS_OUT, false, true, "Fit map")
            .on_hover_text("Fit the map  (Home)")
            .clicked()
        {
            self.viewport.fit_pending = true;
        }
        if theme::icon_button(ui, icon::PLUS, false, true, "Zoom in")
            .on_hover_text("Zoom in  (wheel)")
            .clicked()
        {
            self.viewport.zoom_by(ZOOM_STEP);
        }
        ui.add_sized(
            [42.0, 22.0],
            egui::Label::new(format!("{:.0}%", self.viewport.camera.zoom * 100.0)),
        );
        if theme::icon_button(ui, icon::MINUS, false, true, "Zoom out")
            .on_hover_text("Zoom out  (wheel)")
            .clicked()
        {
            self.viewport.zoom_by(1.0 / ZOOM_STEP);
        }
    }

    /// Grid and lighting switches, laid out right to left.
    fn view_toggles(&mut self, ui: &mut egui::Ui) {
        let lit = self.doc.as_ref().is_some_and(|o| o.doc.lighting.enabled);
        if theme::icon_button(ui, icon::SUN, lit, true, "Lighting")
            .on_hover_text("Lighting on this map")
            .clicked()
            && let Some(open) = &mut self.doc
        {
            open.doc.lighting.enabled = !lit;
            open.settings_changed = true;
            self.relight();
        }
        let grid = self.view.show_grid;
        if theme::icon_button(ui, icon::GRID_FOUR, grid, true, "Grid")
            .on_hover_text("Show the grid  (G)")
            .clicked()
        {
            self.view.show_grid = !grid;
        }
    }

    pub(crate) fn tool_rail(&mut self, ui: &mut egui::Ui) {
        // In a short window the last tools are a scroll away, with no bar:
        // there's no room for one beside them.
        let scroll = egui::ScrollArea::vertical()
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden);
        scroll.show(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                ui.add_space(2.0);
                for &tool in Tool::ALL {
                    let info = tool.info();
                    let tip = format!("{}  ({})\n{}", info.name, info.key, info.about);
                    let on = self.tool == tool;
                    if theme::rail_button(ui, RAIL_TILE, info.glyph, info.name, on)
                        .on_hover_text(tip)
                        .clicked()
                    {
                        self.set_tool(tool);
                    }
                }
            });
        });
    }

    /// The assets the current tool places, filling the column.
    pub(crate) fn asset_column(&mut self, ui: &mut egui::Ui) {
        match self.tool {
            Tool::Select | Tool::Roof => {}
            Tool::Room => {
                self.room.assets_ui(
                    ui,
                    &self.fill_textures,
                    &self.wall_textures,
                    &mut self.thumbs,
                );
            }
            Tool::Pattern => {
                self.patterns
                    .assets_ui(ui, &self.fill_textures, &mut self.thumbs);
            }
            Tool::Wall => {
                self.walls
                    .assets_ui(ui, &self.wall_textures, &mut self.thumbs);
            }
            Tool::Path => {
                self.paths
                    .assets_ui(ui, &self.path_textures, &mut self.thumbs);
            }
            Tool::Object => match &self.catalog {
                Some(catalog) => self.objects.assets_ui(ui, catalog, &mut self.thumbs),
                None => gathering(ui),
            },
            Tool::Door => match &self.door_catalog {
                Some(catalog) => self.doors.assets_ui(ui, catalog, &mut self.thumbs),
                None => gathering(ui),
            },
            Tool::Light => match &self.light_catalog {
                Some(catalog) => self.lights.assets_ui(ui, catalog, &mut self.thumbs),
                None => gathering(ui),
            },
            Tool::Terrain => {
                let Some(catalog) = &self.terrain_catalog else {
                    gathering(ui);
                    return;
                };
                let Some(open) = &self.doc else { return };
                let terrain = open.doc.levels[self.level].terrain.as_ref();
                if let Some((terrain, label)) =
                    self.terrain
                        .assets_ui(ui, catalog, &mut self.thumbs, terrain)
                {
                    self.edit(|t| t.set_terrain(terrain, label, false));
                }
            }
            Tool::Cave => {
                let Some(open) = &self.doc else { return };
                let cave = open.doc.levels[self.level].cave.as_ref();
                let edited = self.caves.assets_ui(
                    ui,
                    &self.cave_floors,
                    &self.cave_walls,
                    &mut self.thumbs,
                    cave,
                );
                if let Some((cave, label)) = edited {
                    self.edit(|t| t.set_painted(Some(cave), label, false));
                }
            }
            Tool::Water => {
                let Some(open) = &self.doc else { return };
                let water = open.doc.levels[self.level].water.as_ref();
                if let Some(water) = self.water.assets_ui(ui, water) {
                    self.edit(|t| t.set_painted(Some(water), "Change water look", false));
                }
            }
            Tool::Smoke => {
                let Some(open) = &self.doc else { return };
                let smoke = open.doc.levels[self.level].smoke.as_ref();
                if let Some(smoke) = self.smoke.assets_ui(ui, smoke) {
                    self.edit(|t| t.set_painted(Some(smoke), "Change smoke look", false));
                }
            }
            Tool::Prefab => {
                let loading = self.prefab_job.is_some();
                let library = self.prefab_library.as_mut();
                if let Some(action) = self.prefabs.assets_ui(ui, library, loading) {
                    self.prefab_action(action);
                }
            }
        }
    }

    pub(crate) fn side_panel(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.side_tab, SideTab::Properties, "Properties");
            ui.selectable_value(&mut self.side_tab, SideTab::Global, "Global");
            let was = self.side_tab;
            ui.selectable_value(&mut self.side_tab, SideTab::Assistant, "Assistant");
            if self.side_tab == SideTab::Assistant && was != SideTab::Assistant {
                // Its room picker needs the mouse.
                self.cancel_drawing();
                self.pasting = None;
            }
        });
        ui.separator();
        if self.side_tab == SideTab::Assistant {
            // It scrolls by itself, as its prompt box stays put.
            self.assistant_tab(ui);
            return;
        }
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let free = !self.assistant.is_working();
                ui.add_enabled_ui(free, |ui| match self.side_tab {
                    SideTab::Global => self.global_tab(ui),
                    _ => self.properties_tab(ui),
                });
            });
    }

    /// How the current tool is set up, then what's selected.
    fn properties_tab(&mut self, ui: &mut egui::Ui) {
        if let Some(pasting) = &mut self.pasting {
            theme::section(ui, "Pasting");
            ui.label(prefabs::contents(&pasting.clip));
            let (assets, available) = (&self.assets, &self.packs_available);
            let action = prefabs::packs_ui(ui, &pasting.clip, |id| {
                prefabs::pack_state(assets, available, id)
            });
            prefabs::placer_ui(ui, &mut pasting.placer);
            if let Some(action) = action {
                self.prefab_action(action);
            }
            ui.add_space(4.0);
            ui.weak("Click the map to put it down. Esc cancels.");
            self.selection_section(ui);
            return;
        }
        match self.tool {
            Tool::Select => self.select.options_ui(ui),
            Tool::Room => self.room.options_ui(ui, &self.assets),
            Tool::Pattern => {
                let Some(open) = &self.doc else { return };
                let level = &open.doc.levels[self.level];
                self.patterns.options_ui(ui, level, &self.assets);
            }
            Tool::Wall => self.walls.options_ui(ui, &self.assets),
            Tool::Path => {
                let Some(open) = &self.doc else { return };
                let level = &open.doc.levels[self.level];
                self.paths
                    .options_ui(ui, level, open.doc.grid.cell_size, &mut self.thumbs);
            }
            Tool::Object => match (&self.catalog, &self.doc) {
                (Some(catalog), Some(open)) => {
                    let level = &open.doc.levels[self.level];
                    self.objects
                        .options_ui(ui, catalog, &self.assets, &mut self.thumbs, level);
                }
                _ => gathering(ui),
            },
            Tool::Door => match &self.door_catalog {
                Some(catalog) => self.doors.options_ui(ui, catalog, &mut self.thumbs),
                None => gathering(ui),
            },
            Tool::Light => match &self.light_catalog {
                Some(catalog) => {
                    let lighting_on = self.doc.as_ref().is_none_or(|o| o.doc.lighting.enabled);
                    self.lights
                        .options_ui(ui, catalog, &mut self.thumbs, lighting_on);
                }
                None => gathering(ui),
            },
            Tool::Terrain => {
                let Some(open) = &self.doc else { return };
                let level = &open.doc.levels[self.level];
                let assets = &self.assets;
                let glow_start = |texture: &str| crate::terrain::glow_start(assets, texture);
                let edited = self.terrain.options_ui(
                    ui,
                    level.terrain.as_ref(),
                    &open.doc.grid,
                    &glow_start,
                );
                if let Some((terrain, label, merge)) = edited {
                    self.edit(|t| t.set_terrain(terrain, label, merge));
                }
            }
            Tool::Cave => {
                let Some(open) = &self.doc else { return };
                let cave = open.doc.levels[self.level].cave.as_ref();
                if let Some((cave, label, merge)) = self.caves.options_ui(ui, cave) {
                    self.edit(|t| t.set_painted(cave, label, merge));
                }
            }
            Tool::Water => {
                let Some(open) = &self.doc else { return };
                let water = open.doc.levels[self.level].water.as_ref();
                if let Some((water, label, merge)) = self.water.options_ui(ui, water) {
                    self.edit(|t| t.set_painted(water, label, merge));
                }
            }
            Tool::Roof => {
                let Some(open) = &self.doc else { return };
                let wall_height = open.doc.lighting.wall_height;
                self.roofs
                    .options_ui(ui, wall_height, &open.doc.levels[self.level]);
            }
            Tool::Smoke => {
                let Some(open) = &self.doc else { return };
                let smoke = open.doc.levels[self.level].smoke.as_ref();
                let edited = self.smoke.options_ui(ui, smoke, &open.doc.grid);
                if let Some((smoke, label, merge)) = edited {
                    self.edit(|t| t.set_painted(smoke, label, merge));
                }
            }
            Tool::Prefab => {
                let root = self.settings.prefabs();
                let (assets, available) = (&self.assets, &self.packs_available);
                let action = self.prefabs.options_ui(
                    ui,
                    self.prefab_library.as_ref(),
                    root.as_deref(),
                    |id| prefabs::pack_state(assets, available, id),
                );
                if let Some(action) = action {
                    self.prefab_action(action);
                }
            }
        }
        self.selection_section(ui);
    }

    /// What's selected, with its properties editable.
    fn selection_section(&mut self, ui: &mut egui::Ui) {
        let tool = self.tool;
        let Some(open) = &mut self.doc else { return };
        let level = &open.doc.levels[self.level];
        let selected: Vec<Element> = level
            .elements_where(|r| open.selection.contains(&r))
            .into_iter()
            .map(|(_, e)| e)
            .collect();
        if selected.is_empty() && tool != Tool::Select {
            return;
        }
        match selected.as_slice() {
            [one] => theme::section(ui, &format!("Selected {}", one.kind().name())),
            _ => theme::section(ui, "Selected"),
        }
        // Floors, patterns, walls or paths, all of one kind, can have their art
        // swapped.
        let art_list = match selected.first().map(Element::kind) {
            Some(Kind::Tiles | Kind::Pattern) => Some((&self.fill_textures, Form::Thumb)),
            Some(Kind::Wall) => Some((&self.wall_textures, Form::Strip)),
            Some(Kind::Path) => Some((&self.path_textures, Form::Strip)),
            _ => None,
        }
        .filter(|_| selected.iter().all(|e| e.kind() == selected[0].kind()));
        let new_art = art_list.and_then(|(list, form)| {
            let arts: BTreeSet<&str> = selected.iter().filter_map(inspector::art).collect();
            let current = match arts.iter().collect::<Vec<_>>().as_slice() {
                [only] => **only,
                _ => "",
            };
            let mut open = self.art_was_open;
            let art = art_menu(
                ui,
                list,
                form,
                current,
                &mut self.art_query,
                &mut open,
                &mut self.art_menu_focus,
                &mut self.thumbs,
            );
            self.art_menu_open = open;
            art
        });
        let turned = turn_art_ui(ui, &selected);
        let mut to_points = false;
        let layers = &open.doc.levels[self.level].layers;
        let water = open.doc.levels[self.level].water.is_some();
        let wall_height = open.doc.lighting.wall_height;
        let edited = match selected.as_slice() {
            [] => {
                ui.weak("Nothing yet. Click something on the map.");
                None
            }
            [one] => inspector::ui(ui, one, open.doc.grid.cell_size, layers, water)
                .map(|(e, label, merge)| (vec![e], label, merge))
                .or_else(|| inspector::roof_rows(ui, &selected, wall_height)),
            many => {
                let mut counts = BTreeMap::new();
                for e in many {
                    *counts.entry(e.kind()).or_insert(0) += 1;
                }
                ui.label(crate::resize::counted(&counts));
                inspector::group_ui(ui, many, layers, water)
                    .or_else(|| inspector::roof_rows(ui, many, wall_height))
            }
        };
        let tags_ready = self.catalog.is_some();
        let colored = tint::rows(ui, &selected, &self.assets, tags_ready);
        // What's over what, among the same kind of thing on the same layer.
        let mut arranged = None;
        if selected.iter().any(|e| arrange::has_order(e.kind())) {
            theme::form(ui, "arrange", |ui| {
                ui.label("Order");
                ui.horizontal(|ui| {
                    for (how, glyph, keys, what) in ARRANGE {
                        let name = how.label();
                        if theme::icon_button(ui, glyph, false, true, name)
                            .on_hover_text(format!("{name} ({keys})\n{what}"))
                            .clicked()
                        {
                            arranged = Some(how);
                        }
                    }
                });
                ui.end_row();
            });
        }
        if let [one] = selected.as_slice()
            && mappie_doc::points::editable(one.kind())
        {
            let r = one.reference();
            let mut on = self.select.editing_points() == Some(r);
            let toggle = ui
                .toggle_value(&mut on, format!("{} Edit points", icon::POLYGON))
                .on_hover_text(
                    "Or double-click it. Drag points to move them, double-click an edge \
                     to add one. A room's floor and walls keep their shared corners \
                     together.",
                );
            if toggle.changed() {
                self.select.edit_points(on.then_some(r));
                to_points = on;
            }
        }
        // The settings left alone more often than not, folded away.
        let assets = &self.assets;
        let art_colors = std::cell::RefCell::new(BTreeMap::<String, Option<Color>>::new());
        let art_color = |texture: &str| {
            *art_colors
                .borrow_mut()
                .entry(texture.to_owned())
                .or_insert_with(|| inspector::art_color(assets, texture))
        };
        let recolors = |texture: &str| assets.recolors(texture);
        let glow_start = |e: &Element| inspector::glow_start(&art_color, &recolors, e);
        let more = inspector::more_ui(ui, &selected, &open.doc.lighting, &glow_start);
        let edited = turned.or(more).or(colored).or(edited);
        let edited = match new_art {
            Some(art) => {
                let mut heights = BTreeMap::new();
                let measured = selected.iter().filter(|e| e.kind() == Kind::Path);
                let measured = measured.filter_map(inspector::art);
                for texture in measured.chain([art.as_str()]) {
                    heights.entry(texture.to_owned()).or_insert_with(|| {
                        let image = self.assets.load_image(texture).ok();
                        image.map(|i| i.height() as f32)
                    });
                }
                let height = |texture: &str| heights.get(texture).copied().flatten();
                let swapped = selected
                    .iter()
                    .map(|e| inspector::with_art(e, &art, height, |p| tint::own(assets, p)))
                    .collect();
                Some((swapped, "Change artwork", false))
            }
            None => edited,
        };
        if let Some((es, label, merge)) = edited {
            let mut b = mappie_doc::edit::EditBuilder::new(&mut open.doc, self.level, label);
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
        if let Some(how) = arranged {
            self.arrange(how);
        }
        if !selected.is_empty()
            && ui
                .button(format!("{} Save as Prefab…", icon::PUZZLE_PIECE))
                .on_hover_text("Keep these in the prefab library, to place again on any map")
                .clicked()
        {
            self.open_save_prefab();
        }
        if to_points {
            self.set_tool(Tool::Select);
        }
    }

    /// Settings and facts about the whole map, in groups that fold away
    /// once they're set.
    fn global_tab(&mut self, ui: &mut egui::Ui) {
        self.about_section(ui);
        self.levels_section(ui);
        self.lighting_section(ui);
        self.sun_section(ui);
        self.look_section(ui);
        self.water_section(ui);
        self.shadow_section(ui);
        self.problems_section(ui);
        self.packs_section(ui);
    }

    fn about_section(&mut self, ui: &mut egui::Ui) {
        if ui
            .horizontal(|ui| {
                let Some(open) = &self.doc else { return false };
                let grid = &open.doc.grid;
                ui.vertical(|ui| {
                    ui.strong(open.name());
                    ui.weak(format!("{} × {} cells", grid.width, grid.height));
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.button("Resize…").clicked()
                })
                .inner
            })
            .inner
        {
            self.open_resize();
        }
        let Some(open) = &self.doc else { return };
        let doc = &open.doc;
        let Some(level) = doc.levels.get(self.level) else {
            return;
        };
        ui.add_space(4.0);
        theme::fold(ui, "What's on this level", "", false, |ui| {
            theme::form(ui, "counts", |ui| {
                for (name, n) in [
                    ("Objects", level.objects.len()),
                    ("Walls", level.walls.len()),
                    ("Portals", level.portals.len()),
                    ("Paths", level.paths.len()),
                    ("Patterns", level.patterns.len()),
                    ("Floors", level.tiles.len()),
                    ("Lights", level.lights.len()),
                    ("Roofs", level.roofs.len()),
                ] {
                    ui.label(name);
                    ui.label(n.to_string());
                    ui.end_row();
                }
            });
        });
    }

    /// Map-wide lighting settings, and the ambient light of the current level
    /// and those synced with it; edits re-render live.
    fn lighting_section(&mut self, ui: &mut egui::Ui) {
        let Some(open) = &mut self.doc else { return };
        let Some(level) = open.doc.levels.get_mut(self.level) else {
            return;
        };
        let lighting = &mut open.doc.lighting;
        let before = (*lighting, level.ambient_light);
        theme::fold(ui, "Lighting", off(lighting.enabled), true, |ui| {
            ui.checkbox(&mut lighting.enabled, "Lighting on");
            ui.add_enabled_ui(lighting.enabled, |ui| {
                theme::form(ui, "lighting", |ui| {
                    ui.label("Ambient")
                        .on_hover_text("The light everywhere, before any lamps");
                    theme::color_button(ui, &mut level.ambient_light);
                    ui.end_row();

                    ui.label("Brightness");
                    ui.add(egui::Slider::new(&mut lighting.brightness, 0.0..=3.0));
                    ui.end_row();

                    ui.label("Softness")
                        .on_hover_text("How soft shadow edges are, from the size of each light");
                    ui.add(egui::Slider::new(&mut lighting.light_size, 0.0..=256.0).integer());
                    ui.end_row();
                });
            });
        });
        let bounces = lighting.enabled && lighting.bounce > 0.0;
        theme::fold(ui, "Bounced light", off(bounces), false, |ui| {
            ui.add_enabled_ui(lighting.enabled, |ui| {
                theme::form(ui, "bounce", |ui| {
                    ui.label("Bounce").on_hover_text(
                        "How much light lit surfaces reflect onto their surroundings",
                    );
                    ui.add(egui::Slider::new(&mut lighting.bounce, 0.0..=6.0));
                    ui.end_row();

                    ui.label("Reach")
                        .on_hover_text("How far reflected light carries, in world units");
                    ui.add(egui::Slider::new(&mut lighting.bounce_reach, 32.0..=2048.0).integer());
                    ui.end_row();
                });
            });
        });
        theme::fold(ui, "Heights", "", false, |ui| {
            ui.add_enabled_ui(lighting.enabled, |ui| {
                theme::form(ui, "heights", |ui| {
                    let label = ui.label("Light height").on_hover_text(
                        "How high lights hang, in cells, unless a light has its own. \
                         Higher lights cast shorter shadows from paths and objects \
                         lower than full height.",
                    );
                    ui.add(egui::Slider::new(&mut lighting.light_height, 0.25..=6.0).step_by(0.05))
                        .labelled_by(label.id);
                    ui.end_row();

                    let label = ui.label("Wall height").on_hover_text(
                        "How tall walls are, in cells, and paths and objects at full height. \
                         The sun, and lights hung higher, shine over them.",
                    );
                    ui.add(egui::Slider::new(&mut lighting.wall_height, 0.5..=10.0).step_by(0.05))
                        .labelled_by(label.id);
                    ui.end_row();
                });
            });
        });
        if (*lighting, level.ambient_light) != before {
            open.settings_changed = true;
            levels::share(&mut open.doc, self.level);
            self.relight();
        }
    }

    /// The sun or moon of the current level and those synced with it; edits
    /// relight live.
    fn sun_section(&mut self, ui: &mut egui::Ui) {
        let Some(open) = &mut self.doc else { return };
        let lit = open.doc.lighting.enabled;
        let Some(level) = open.doc.levels.get_mut(self.level) else {
            return;
        };
        let sun = &mut level.sun;
        let before = *sun;
        let sky = &mut level.sky;
        let sky_before = *sky;
        theme::fold(ui, "Sun and moon", off(lit && sun.enabled), false, |ui| {
            ui.add_enabled_ui(lit, |ui| {
                ui.checkbox(&mut sun.enabled, "Sun or moon on")
                    .on_hover_text(
                        "Light from the sky on everything open to it. Inside walls \
                     that close a room off, and in caves, it's covered. For \
                     moonlight, make it faint and blue.",
                    );
                ui.add_enabled_ui(sun.enabled, |ui| {
                    theme::form(ui, "sun", |ui| {
                        let label = ui
                            .label("Direction")
                            .on_hover_text("Where it is: 0° is the top of the map, 90° its right");
                        ui.horizontal(|ui| {
                            theme::dial(ui, &mut sun.direction, "Sun or moon direction");
                            ui.add(
                                egui::DragValue::new(&mut sun.direction)
                                    .range(0.0..=360.0)
                                    .speed(1.0)
                                    .max_decimals(0)
                                    .suffix("°"),
                            )
                            .labelled_by(label.id);
                        });
                        ui.end_row();

                        let label = ui
                            .label("Angle")
                            .on_hover_text("How high it is: lower, and shadows grow longer");
                        ui.add(
                            egui::Slider::new(&mut sun.angle, mappie_doc::sun::MIN_ANGLE..=90.0)
                                .max_decimals(0)
                                .suffix("°"),
                        )
                        .labelled_by(label.id);
                        ui.end_row();

                        let label = ui.label("Intensity");
                        ui.add(egui::Slider::new(&mut sun.intensity, 0.0..=3.0))
                            .labelled_by(label.id);
                        ui.end_row();

                        ui.label("Color");
                        theme::color_button(ui, &mut sun.color);
                        ui.end_row();

                        let label = ui
                            .label("Softness")
                            .on_hover_text("How soft its shadows' edges are");
                        ui.add(egui::Slider::new(&mut sun.softness, 0.0..=10.0).max_decimals(1))
                            .labelled_by(label.id);
                        ui.end_row();
                    });
                });
            });
        });
        let cloudy = lit && sun.enabled && sun.has_clouds();
        theme::fold(ui, "Clouds", off(cloudy), false, |ui| {
            ui.add_enabled_ui(lit && sun.enabled, |ui| {
                theme::form(ui, "clouds", |ui| {
                    let label = ui.label("Clouds").on_hover_text(
                        "How much of the ground lies in the shade of clouds: \
                         0 for a clear sky, 1 for overcast",
                    );
                    ui.add(egui::Slider::new(&mut sun.clouds, 0.0..=1.0).max_decimals(2))
                        .labelled_by(label.id);
                    ui.end_row();

                    let cloudy = sun.has_clouds();
                    let label = ui
                        .label("Cloud size")
                        .on_hover_text("How big clouds are, in cells");
                    ui.add_enabled(
                        cloudy,
                        egui::Slider::new(&mut sun.cloud_size, 2.0..=64.0)
                            .logarithmic(true)
                            .max_decimals(1),
                    )
                    .labelled_by(label.id);
                    ui.end_row();

                    let label = ui.label("Gaps").on_hover_text(
                        "Leaves out some of the clouds: fewer of them, \
                         the rest about as big and where they were",
                    );
                    ui.add_enabled(
                        cloudy,
                        egui::Slider::new(&mut sun.cloud_gaps, 0.0..=0.95).max_decimals(2),
                    )
                    .labelled_by(label.id);
                    ui.end_row();

                    let label = ui.label("Seed").on_hover_text(
                        "Each number scatters the clouds differently, \
                         and always the same way",
                    );
                    ui.horizontal(|ui| {
                        ui.add_enabled(
                            cloudy,
                            egui::DragValue::new(&mut sun.cloud_seed).speed(0.2),
                        )
                        .labelled_by(label.id);
                        let shuffle =
                            theme::icon_button(ui, icon::SHUFFLE, false, cloudy, "New clouds")
                                .on_hover_text("New clouds, from a seed picked at random");
                        if shuffle.clicked() {
                            sun.cloud_seed = fastrand::u32(0..=MAX_SHUFFLED_SEED);
                        }
                    });
                    ui.end_row();

                    let offset = &mut sun.cloud_offset;
                    for (name, value, tip) in [
                        (
                            "Offset X",
                            &mut offset.x,
                            "Moves the clouds right, in cells (below 0, left)",
                        ),
                        (
                            "Offset Y",
                            &mut offset.y,
                            "Moves the clouds down, in cells (below 0, up)",
                        ),
                    ] {
                        let label = ui.label(name).on_hover_text(tip);
                        ui.add_enabled(
                            cloudy,
                            egui::DragValue::new(value)
                                .range(-theme::FAR..=theme::FAR)
                                .speed(0.05)
                                .max_decimals(2),
                        )
                        .labelled_by(label.id);
                        ui.end_row();
                    }

                    let label = ui
                        .label("Blows to")
                        .on_hover_text("Which way the wind moves the clouds: 0° is the top of the map, 90° its right");
                    ui.add_enabled_ui(cloudy, |ui| {
                        ui.horizontal(|ui| {
                            theme::dial(ui, &mut sun.cloud_wind, "Cloud wind direction");
                            ui.add(
                                egui::DragValue::new(&mut sun.cloud_wind)
                                    .range(0.0..=360.0)
                                    .speed(1.0)
                                    .max_decimals(0)
                                    .suffix("°"),
                            )
                            .labelled_by(label.id);
                        });
                    });
                    ui.end_row();

                    let label = ui.label("Drift").on_hover_text(
                        "How fast the clouds move, in cells a second, with View > Animation \
                         on. 0 holds them still. Exports hold still.",
                    );
                    ui.add_enabled(
                        cloudy,
                        egui::Slider::new(&mut sun.cloud_drift, 0.0..=3.0).max_decimals(2),
                    )
                    .labelled_by(label.id);
                    ui.end_row();
                });
            });
        });
        theme::fold(ui, "Sky light", off(lit && sky.is_on()), false, |ui| {
            ui.add_enabled_ui(lit, |ui| {
                theme::form(ui, "sky", |ui| {
                    let label = ui.label("Sky light").on_hover_text(
                        "Light from the open sky: open ground gets all of it, the foot \
                     of a wall and narrow alleys less. Rooms and caves get what \
                     comes in through open doors, windows and cave mouths. \
                     0 for none.",
                    );
                    ui.add(egui::Slider::new(&mut sky.intensity, 0.0..=2.0).max_decimals(2))
                        .labelled_by(label.id);
                    ui.end_row();

                    ui.label("Sky color");
                    theme::color_button(ui, &mut sky.color);
                    ui.end_row();
                });
            });
        });
        if *sun != before || *sky != sky_before {
            sun.direction = sun.direction.rem_euclid(360.0);
            sun.cloud_wind = sun.cloud_wind.rem_euclid(360.0);
            open.settings_changed = true;
            // Object shadows follow the sun.
            let moved = (sun.enabled, sun.direction, sun.angle)
                != (before.enabled, before.direction, before.angle);
            levels::share(&mut open.doc, self.level);
            self.refresh(crate::select::Changed {
                geometry: moved,
                lighting: true,
                ..Default::default()
            });
        }
    }

    /// The look of the current level and those synced with it: exposure,
    /// colour and bloom. Edits show live, without relighting.
    fn look_section(&mut self, ui: &mut egui::Ui) {
        let Some(open) = &mut self.doc else { return };
        let lit = open.doc.lighting.enabled;
        let Some(level) = open.doc.levels.get_mut(self.level) else {
            return;
        };
        let look = &mut level.look;
        let before = *look;
        let luts = &open.doc.luts;
        let (mut add_lut, mut remove_lut) = (false, None);
        theme::fold(ui, "Look", "", false, |ui| {
            ui.add_enabled_ui(lit, |ui| {
                theme::form(ui, "look", |ui| {
                    let label = ui
                        .label("Preset")
                        .on_hover_text("Sets the look and the bloom, to adjust from there");
                    egui::ComboBox::from_id_salt("look preset")
                        .selected_text("Choose…")
                        .show_ui(ui, |ui| {
                            for preset in mappie_doc::look::Preset::ALL {
                                if ui.selectable_label(false, preset.name()).clicked() {
                                    look.start_from(preset);
                                }
                            }
                        })
                        .response
                        .labelled_by(label.id);
                    ui.end_row();

                    let label = ui
                        .label("Exposure")
                        .on_hover_text("Brightness in stops: +1 doubles it, −1 halves it");
                    ui.add(egui::Slider::new(&mut look.exposure, -3.0..=3.0).max_decimals(2))
                        .labelled_by(label.id);
                    ui.end_row();

                    let label = ui
                        .label("Contrast")
                        .on_hover_text("More deepens the dark and brightens the lit");
                    ui.add(egui::Slider::new(&mut look.contrast, 0.5..=2.0).max_decimals(2))
                        .labelled_by(label.id);
                    ui.end_row();

                    let label = ui
                        .label("Saturation")
                        .on_hover_text("How vivid colours are: 0 grey, 1 as lit");
                    ui.add(egui::Slider::new(&mut look.saturation, 0.0..=2.0).max_decimals(2))
                        .labelled_by(label.id);
                    ui.end_row();

                    let label = ui
                        .label("Warmth")
                        .on_hover_text("Cooler (blue) to the left, warmer (orange) to the right");
                    ui.add(egui::Slider::new(&mut look.warmth, -1.0..=1.0).max_decimals(2))
                        .labelled_by(label.id);
                    ui.end_row();

                    ui.label("Shadow tint")
                        .on_hover_text("A colour the dark parts take on; white for none");
                    theme::color_button(ui, &mut look.shadow_tint);
                    ui.end_row();

                    ui.label("Light tint")
                        .on_hover_text("A colour the bright parts take on; white for none");
                    theme::color_button(ui, &mut look.light_tint);
                    ui.end_row();

                    let label = ui.label("LUT").on_hover_text(
                        "A picture that says what each colour becomes, made in a photo or \
                         video editor. It goes over the rest of the look. LUTs are saved \
                         in the map's file.",
                    );
                    let chosen = look.lut.and_then(|id| luts.iter().find(|l| l.id == id));
                    ui.horizontal(|ui| {
                        let name = chosen.map_or("None", |l| &l.name);
                        ui.scope(|ui| {
                            // However long its name is.
                            ui.set_max_width(LUT_WIDTH);
                            egui::ComboBox::from_id_salt("look lut")
                                .selected_text(name)
                                .width(LUT_WIDTH)
                                .truncate()
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(&mut look.lut, None, "None");
                                    for lut in luts {
                                        let id = Some(lut.id);
                                        ui.selectable_value(&mut look.lut, id, &lut.name);
                                    }
                                })
                                .response
                                .on_hover_text(name)
                                .labelled_by(label.id);
                        });
                        add_lut = theme::icon_button(ui, icon::PLUS, false, true, "Add LUT")
                            .on_hover_text("Add a LUT from a picture: a strip, a grid or a HALD")
                            .clicked();
                        let remove = theme::icon_button(
                            ui,
                            icon::TRASH,
                            false,
                            chosen.is_some(),
                            "Remove LUT",
                        )
                        .on_hover_text("Take this LUT out of the map, for every level");
                        if remove.clicked() {
                            remove_lut = look.lut;
                        }
                    });
                    ui.end_row();

                    let label = ui
                        .label("LUT strength")
                        .on_hover_text("How much of what the LUT does shows");
                    ui.add_enabled(
                        chosen.is_some(),
                        egui::Slider::new(&mut look.lut_strength, 0.0..=1.0).max_decimals(2),
                    )
                    .labelled_by(label.id);
                    ui.end_row();
                });
            });
        });
        theme::fold(ui, "Bloom", off(lit && look.has_bloom()), false, |ui| {
            ui.add_enabled_ui(lit, |ui| {
                theme::form(ui, "bloom", |ui| {
                    let label = ui.label("Bloom").on_hover_text(
                        "How much light brighter than the threshold spills around it, \
                     so lamps, fire and glowing things shine. 0 for none.",
                    );
                    ui.add(egui::Slider::new(&mut look.bloom, 0.0..=1.0).max_decimals(2))
                        .labelled_by(label.id);
                    ui.end_row();

                    let blooms = look.has_bloom();
                    let label = ui
                        .label("Bloom size")
                        .on_hover_text("How far it spills, in cells");
                    ui.add_enabled(
                        blooms,
                        egui::Slider::new(&mut look.bloom_size, 0.25..=8.0)
                            .logarithmic(true)
                            .max_decimals(2),
                    )
                    .labelled_by(label.id);
                    ui.end_row();

                    let label = ui.label("Bloom threshold").on_hover_text(
                        "How bright light must be to bloom: 1 is the map's art in \
                     full light; lower, and dimmer light blooms too",
                    );
                    ui.add_enabled(
                        blooms,
                        egui::Slider::new(&mut look.bloom_threshold, 0.0..=2.0).max_decimals(2),
                    )
                    .labelled_by(label.id);
                    ui.end_row();
                });
            });
        });
        let changed = *look != before;
        if let Some(id) = remove_lut {
            open.doc.remove_lut(id);
        }
        if changed || remove_lut.is_some() {
            open.settings_changed = true;
            levels::share(&mut open.doc, self.level);
            self.update_look();
        }
        if add_lut
            && let Some(path) = rfd::FileDialog::new()
                .add_filter("LUT picture", mappie_doc::lut::EXTENSIONS)
                .pick_file()
        {
            self.add_lut(&path);
        }
    }

    /// Puts the LUT in the picture at `path` into the map, and the current
    /// level's colours through it.
    pub(crate) fn add_lut(&mut self, path: &std::path::Path) {
        let Some(open) = &mut self.doc else { return };
        let cube = std::fs::read(path)
            .map_err(|e| e.to_string())
            .and_then(|b| mappie_doc::lut::Cube::from_picture(&b).map_err(|e| e.to_string()));
        let cube = match cube {
            Ok(cube) => cube,
            Err(e) => {
                self.error = Some(format!("Adding the LUT {}: {e}", path.display()));
                return;
            }
        };
        let name = path.file_stem().unwrap_or_default().to_string_lossy();
        let id = open.doc.add_lut(&name, cube);
        if let Some(level) = open.doc.levels.get_mut(self.level) {
            level.look.lut = Some(id);
        }
        open.settings_changed = true;
        levels::share(&mut open.doc, self.level);
        self.update_look();
    }

    /// How water plays with light, on every level. Edits show live, without
    /// relighting.
    fn water_section(&mut self, ui: &mut egui::Ui) {
        let Some(open) = &mut self.doc else { return };
        let effects = &mut open.doc.water_effects;
        let before = *effects;
        theme::fold(ui, "Water effects", off(!effects.is_off()), false, |ui| {
            theme::form(ui, "water effects", |ui| {
                let label = ui.label("Refraction").on_hover_text(
                    "How much ripples bend what's seen through the water. \
                     0 for none. It shows best over rocks, gravel and sunken things.",
                );
                ui.add(egui::Slider::new(&mut effects.refraction, 0.0..=1.0).max_decimals(2))
                    .labelled_by(label.id);
                ui.end_row();

                let label = ui.label("Caustics").on_hover_text(
                    "The bright, shifting net of lines that ripples gather light into \
                     on the bottom. It takes the colour of the lights, sun or moon \
                     that reach the water, and stays out of shadows. 0 for none.",
                );
                ui.add(egui::Slider::new(&mut effects.caustics, 0.0..=1.0).max_decimals(2))
                    .labelled_by(label.id);
                ui.end_row();

                let label = ui
                    .label("Caustic size")
                    .on_hover_text("How wide the net's meshes are, in cells");
                ui.add_enabled(
                    effects.caustics > 0.0,
                    egui::Slider::new(&mut effects.caustic_size, 0.25..=4.0)
                        .logarithmic(true)
                        .max_decimals(2),
                )
                .labelled_by(label.id);
                ui.end_row();

                let label = ui.label("Glints").on_hover_text(
                    "Sparks where the ripples mirror a light, the sun or the moon, \
                     in its colour. 0 for none.",
                );
                ui.add(egui::Slider::new(&mut effects.glints, 0.0..=1.0).max_decimals(2))
                    .labelled_by(label.id);
                ui.end_row();
            });
            ui.weak("For water on every level. Still water, with its Ripples at 0, shows none.");
        });
        if *effects != before {
            open.settings_changed = true;
            self.update_look();
        }
    }

    /// Map-wide object shadow settings; edits re-render live.
    fn shadow_section(&mut self, ui: &mut egui::Ui) {
        let Some(open) = &mut self.doc else { return };
        let sun = open
            .doc
            .levels
            .get(self.level)
            .is_some_and(|l| l.sun.enabled);
        let shadow = &mut open.doc.object_shadows;
        let before = *shadow;
        theme::fold(ui, "Object shadows", off(shadow.enabled), false, |ui| {
            ui.checkbox(&mut shadow.enabled, "Shadows on");
            ui.add_enabled_ui(shadow.enabled, |ui| {
                theme::form(ui, "shadow", |ui| {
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
                    if ui
                        .add(egui::Slider::new(&mut opacity, 0.0..=1.0).max_decimals(2))
                        .changed()
                    {
                        shadow.color.a = (opacity * 255.0).round() as u8;
                    }
                    ui.end_row();

                    ui.label("Softness");
                    ui.add(egui::Slider::new(&mut shadow.blur, 0.0..=128.0).integer());
                    ui.end_row();

                    // Edit the offset as distance + light angle; it's easier to reason about.
                    let mut distance = shadow.offset.length();
                    let mut angle = shadow.offset.y.atan2(shadow.offset.x).to_degrees();
                    // The sliders round what they're given just by showing it,
                    // which mustn't count as changing the shadow.
                    let shown = (distance.round(), angle.round());
                    let label = ui.label("Distance");
                    if sun {
                        label.on_hover_text(
                            "With the sun at 45°; lower, shadows reach further, away from the sun",
                        );
                    }
                    ui.add(egui::Slider::new(&mut distance, 0.0..=128.0).integer());
                    ui.end_row();
                    ui.label("Angle");
                    ui.add_enabled(
                        !sun,
                        egui::Slider::new(&mut angle, -180.0..=180.0)
                            .max_decimals(0)
                            .suffix("°"),
                    )
                    .on_disabled_hover_text("Shadows fall away from the sun or moon on this level");
                    ui.end_row();
                    if (distance.round(), angle.round()) != shown {
                        shadow.offset = glam::Vec2::from_angle(angle.to_radians()) * distance;
                    }
                });
            });
        });
        if *shadow != before {
            open.settings_changed = true;
            // Shadows are part of the level's meshes; the ground and what
            // tools are doing are as they were.
            self.refresh(Changed {
                geometry: true,
                lighting: true,
                ..Changed::default()
            });
        }
    }

    /// Anything that didn't load or import cleanly.
    fn problems_section(&self, ui: &mut egui::Ui) {
        let Some(open) = &self.doc else { return };
        let failed = &open.report.failed;
        if failed.is_empty() && open.import_warnings.is_empty() {
            return;
        }
        theme::section(ui, "Problems");
        if !failed.is_empty() {
            let mut by_pack: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
            for (path, _) in failed {
                by_pack
                    .entry(dd_format::map::pack_id(path).unwrap_or("built-in"))
                    .or_default()
                    .push(path);
            }
            egui::CollapsingHeader::new(format!(
                "{} {} missing textures",
                icon::WARNING,
                failed.len()
            ))
            .id_salt("missing")
            .show(ui, |ui| {
                for (pack, paths) in by_pack {
                    let name = pack_name(&open.doc, pack);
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
    }

    fn packs_section(&mut self, ui: &mut egui::Ui) {
        theme::section(ui, "Assets");
        ui.horizontal(|ui| {
            ui.label(self.packs_loaded());
            if ui.button("Manage…").clicked() {
                self.open_packs();
            }
        });
        self.asset_errors_ui(ui);
    }

    fn packs_loaded(&self) -> String {
        let on = self
            .packs_available
            .iter()
            .filter(|p| self.is_on(p))
            .count();
        match self.packs_available.len() {
            0 => "No packs added yet".to_owned(),
            n => format!("{on} of {n} packs on"),
        }
    }

    pub(crate) fn asset_errors_ui(&self, ui: &mut egui::Ui) {
        for e in &self.asset_errors {
            ui.colored_label(ui.visuals().warn_fg_color, e);
        }
    }

    /// What to do when no map is open.
    pub(crate) fn welcome(&mut self, ui: &mut egui::Ui) {
        let fill = ui.visuals().extreme_bg_color;
        ui.painter().rect_filled(ui.max_rect(), 0.0, fill);
        let recent = self.settings.recent.clone();
        // Everything under the pictures, which get what's left of the height.
        let mut below = 165.0 + self.asset_errors.len() as f32 * 22.0;
        if !recent.is_empty() {
            below += 40.0 + recent.len() as f32 * 31.0;
        }
        let spare = ui.available_height() - below - 12.0;
        let scroll = egui::ScrollArea::vertical().auto_shrink(false);
        scroll.show(ui, |ui| self.welcome_contents(ui, spare, recent));
    }

    fn welcome_contents(&mut self, ui: &mut egui::Ui, spare: f32, recent: Vec<PathBuf>) {
        ui.vertical_centered(|ui| {
            if let Some((mascot, name)) = brand::welcome_sizes(spare) {
                ui.add_space((spare - mascot - name) * 0.5);
                brand::mascot(ui, mascot);
                ui.add_space(6.0);
                brand::wordmark(ui, name);
                ui.add_space(14.0);
            } else {
                ui.add_space((spare * 0.5).max(0.0));
                ui.heading(RichText::new("Mappie").size(30.0));
                ui.add_space(4.0);
            }
            ui.weak("Start a new map, or open a Dungeondraft map or a Mappie file.");
            ui.add_space(14.0);
            ui.horizontal(|ui| {
                let spare = ui.available_width() - WELCOME_WIDTH;
                ui.add_space(spare.max(0.0) * 0.5);
                let size = egui::vec2((WELCOME_WIDTH - ui.spacing().item_spacing.x) * 0.5, 32.0);
                if ui
                    .add(egui::Button::new("New Map…").min_size(size))
                    .on_hover_text("Ctrl+N")
                    .clicked()
                {
                    self.open_new_map();
                }
                if ui
                    .add(egui::Button::new("Open Map…").min_size(size))
                    .on_hover_text("Ctrl+O")
                    .clicked()
                {
                    self.request(ui.ctx(), Pending::Open);
                }
            });
            if !recent.is_empty() {
                ui.add_space(14.0);
                ui.weak("Recent");
                ui.add_space(2.0);
            }
            for path in recent {
                let (name, folder) = names(&path);
                let row = egui::Button::new(name)
                    .shortcut_text(folder)
                    .min_size(egui::vec2(WELCOME_WIDTH, 26.0));
                if ui
                    .add(row)
                    .on_hover_text(path.display().to_string())
                    .clicked()
                {
                    self.request(ui.ctx(), Pending::OpenPath(path));
                }
            }
            ui.add_space(14.0);
            ui.weak(self.packs_loaded());
            if ui.button("Manage Packs…").clicked() {
                self.open_packs();
            }
            self.asset_errors_ui(ui);
        });
    }

    pub(crate) fn status_bar(&mut self, ui: &mut egui::Ui) {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if let (Some(w), Some(open)) = (self.viewport.cursor_world, &self.doc) {
                let cell = w / open.doc.grid.cell_size;
                ui.weak(format!("Cell {:.1}, {:.1}", cell.x, cell.y));
            }
            if let Some(open) = self.doc.as_ref().filter(|o| !o.selection.is_empty()) {
                ui.separator();
                ui.label(format!("{} selected", open.selection.len()));
            }
            let missing = self.doc.as_ref().map_or(0, |o| o.report.failed.len());
            if missing > 0 {
                ui.separator();
                let text = format!("{} {missing} missing textures", icon::WARNING);
                let warn = ui.visuals().warn_fg_color;
                if ui
                    .add(egui::Button::new(RichText::new(text).color(warn)).frame(false))
                    .on_hover_text("Show them")
                    .clicked()
                {
                    self.side_tab = SideTab::Global;
                }
            }
            if self.packs_job.is_some() {
                ui.separator();
                ui.label("Loading packs…");
                ui.spinner();
            }
            if self.export_job.is_some() {
                ui.separator();
                ui.label("Exporting…");
                ui.spinner();
            } else if let Some((path, summary, when)) = &self.exported
                && when.elapsed() < crate::app::EXPORTED_NOTICE
                && let Some(name) = path.file_name()
            {
                ui.separator();
                let name = name.to_string_lossy();
                let text = match summary.is_empty() {
                    true => format!("Exported {name}"),
                    false => format!("Exported {name}: {summary}"),
                };
                ui.label(text).on_hover_text(path.display().to_string());
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                self.message(ui);
            });
        });
    }

    /// An error if there is one, otherwise what the current tool does.
    fn message(&mut self, ui: &mut egui::Ui) {
        if let Some(e) = &self.error {
            let text = RichText::new(e.as_str()).color(ui.visuals().error_fg_color);
            let label = egui::Label::new(text)
                .truncate()
                .sense(egui::Sense::click());
            if ui.add(label).on_hover_text("Click to dismiss").clicked() {
                self.error = None;
            }
        } else if let Some(notice) = &self.notice {
            let text = RichText::new(notice.as_str()).color(ui.visuals().warn_fg_color);
            let label = egui::Label::new(text)
                .truncate()
                .sense(egui::Sense::click());
            if ui.add(label).on_hover_text("Click to dismiss").clicked() {
                self.notice = None;
            }
        } else if self.doc.is_some() {
            ui.add(egui::Label::new(RichText::new(self.hint()).weak()).truncate());
        }
    }

    /// One line on what the current tool can do right now.
    fn hint(&self) -> &'static str {
        if self.assistant.is_working() {
            return "The assistant is working. The map can be changed again once it's done.";
        }
        if self.side_tab == SideTab::Assistant && self.assistant.room.is_none() {
            return "Point at a room and click it to furnish it";
        }
        if self.pasting.is_some() {
            return "Click to put it down  ·  R turn  ·  Ctrl+wheel scale  ·  Alt+wheel turn  ·  \
                    Ctrl+move to place off the grid  ·  Esc cancels";
        }
        match self.tool {
            Tool::Select if self.select.editing_points().is_some() => {
                "Drag a point to move it  ·  Double-click an edge to add one  ·  Del removes  ·  \
                 Esc finishes"
            }
            Tool::Select if self.doc.as_ref().is_some_and(|o| !o.selection.is_empty()) => {
                "Drag to move  ·  R turn  ·  F flip  ·  Ctrl+D duplicate  ·  Del delete  ·  \
                 Esc deselect"
            }
            Tool::Select => {
                "Click to select  ·  Drag empty map to box-select  ·  Alt+click to make more of \
                 something  ·  Double-click a room to edit its points  ·  F1 for all shortcuts"
            }
            Tool::Room if self.room.is_busy() => {
                "Click the next corner  ·  Finish on the first corner, double-click or Enter  ·  \
                 Hold Alt to cut out  ·  Backspace undoes a corner"
            }
            Tool::Room => {
                "Drag for a rectangle  ·  Click corners for any shape  ·  Draw over a room to \
                 join it"
            }
            Tool::Pattern if self.patterns.tileset.is_empty() => "Choose a pattern from the list",
            Tool::Pattern if self.patterns.is_busy() => {
                "Click the next corner  ·  Finish on the first corner, double-click or Enter  ·  \
                 Backspace undoes a corner"
            }
            Tool::Pattern => "Drag for a rectangle  ·  Click corners for any shape",
            Tool::Wall if self.walls.is_drawing() => {
                "Click the next point  ·  Enter or double-click finishes  ·  Click the first \
                 point to close it  ·  Backspace undoes a point"
            }
            Tool::Wall => "Drag for a straight wall  ·  Click points for any shape",
            Tool::Path if self.paths.texture.is_empty() => "Choose a path from the list",
            Tool::Path if self.paths.is_drawing() => {
                "Click the next point  ·  Enter or double-click finishes  ·  Click the first \
                 point to close it  ·  F swap sides  ·  Backspace undoes a point"
            }
            Tool::Path => "Drag for a straight path  ·  Click points for a curve  ·  F swap sides",
            Tool::Object if self.objects.chosen.is_none() => "Choose an object from the list",
            Tool::Object if !self.objects.variation.is_off() => {
                "Click to place  ·  Drag to scatter  ·  Q re-roll  ·  R turn  ·  F flip  ·  \
                 Ctrl+wheel scale  ·  Alt+wheel turn"
            }
            Tool::Object => {
                "Click to place  ·  Drag to scatter  ·  R turn  ·  F flip  ·  Ctrl+wheel scale  ·  \
                 Alt+wheel turn"
            }
            Tool::Door if self.doors.chosen.is_none() => "Choose a door or window from the list",
            Tool::Door => "Click a wall to set it there  ·  F flip  ·  Alt+click to pick one up",
            Tool::Light => {
                "Click to place  ·  Drag out or Ctrl+wheel to set its range  ·  R turn  ·  \
                 Alt+click to pick one up"
            }
            Tool::Terrain => {
                "Drag to paint  ·  1-9 change layer  ·  [ ] brush size  ·  Alt+click picks the \
                 layer under the cursor"
            }
            Tool::Prefab if self.prefabs.chosen(self.prefab_library.as_ref()).is_none() => {
                "Choose a prefab from the list  ·  Save new ones with Edit > Save Selection as \
                 Prefab"
            }
            Tool::Prefab => {
                "Click to place, again for more  ·  R turn  ·  Ctrl+wheel scale  ·  Alt+wheel \
                 turn  ·  Ctrl+move to place off the grid"
            }
            Tool::Cave => match self.caves.mode {
                crate::caves::Mode::Shape => {
                    "Drag for a rectangle  ·  Click corners for any shape  ·  Alt when finishing \
                     cuts it out"
                }
                crate::caves::Mode::Entrance => {
                    "Brush over the cave's edge to open it  ·  Right-drag or Alt closes it  ·  \
                     [ ] brush size"
                }
                crate::caves::Mode::Erase => {
                    "Drag to erase  ·  Right-drag or Alt paints  ·  [ ] brush size"
                }
                crate::caves::Mode::Smooth => {
                    "Drag over the cave's edge to round it off  ·  [ ] brush size"
                }
                crate::caves::Mode::Paint => {
                    "Drag to paint  ·  Right-drag or Alt erases  ·  [ ] brush size"
                }
            },
            Tool::Water => match self.water.mode {
                crate::water::Mode::Shape => {
                    "Drag for a rectangle  ·  Click corners for any shape  ·  Alt when finishing \
                     cuts it out"
                }
                crate::water::Mode::Erase => {
                    "Drag to erase  ·  Right-drag or Alt paints  ·  [ ] brush size"
                }
                crate::water::Mode::Smooth => {
                    "Drag over the shore to round it off  ·  [ ] brush size"
                }
                crate::water::Mode::Paint => {
                    "Drag to paint water  ·  Right-drag or Alt erases  ·  [ ] brush size  ·  \
                     Choose a look on the left"
                }
            },
            Tool::Roof if self.roofs.is_busy() => {
                "Click the next corner  ·  Finish on the first corner, double-click or Enter  ·  \
                 Backspace undoes a corner"
            }
            Tool::Roof => {
                "Drag for a rectangle  ·  Click corners for any shape  ·  Hatched parts are covered"
            }
            Tool::Smoke => match self.smoke.mode {
                crate::smoke::Mode::Shape => {
                    "Drag for a rectangle  ·  Click corners for any shape  ·  Alt when finishing \
                     cuts it out"
                }
                crate::smoke::Mode::Erase => {
                    "Drag to erase  ·  Right-drag or Alt paints  ·  [ ] brush size"
                }
                crate::smoke::Mode::Paint => {
                    "Drag to paint smoke  ·  Right-drag or Alt erases  ·  [ ] brush size  ·  \
                     Choose a look on the left"
                }
            },
        }
    }
}

/// Buttons that turn the art of `selected` without turning its shape, if
/// it's all floors and patterns. Returns them turned, as an edit.
fn turn_art_ui(
    ui: &mut egui::Ui,
    selected: &[Element],
) -> Option<(Vec<Element>, &'static str, bool)> {
    let tiled = |e: &Element| matches!(e.kind(), Kind::Tiles | Kind::Pattern);
    if selected.is_empty() || !selected.iter().all(tiled) {
        return None;
    }
    let mut turn = None;
    theme::form(ui, "turn art", |ui| {
        ui.label("Turn art");
        ui.horizontal(|ui| {
            for (clockwise, glyph, name) in [
                (
                    false,
                    icon::ARROW_COUNTER_CLOCKWISE,
                    "Turn art counterclockwise",
                ),
                (true, icon::ARROW_CLOCKWISE, "Turn art clockwise"),
            ] {
                if theme::icon_button(ui, glyph, false, true, name)
                    .on_hover_text(format!(
                        "{name}\nTurns the art 90° and leaves the shape alone. A roof's \
                         eaves go along the side its art runs down to."
                    ))
                    .clicked()
                {
                    turn = Some(clockwise);
                }
            }
        });
        ui.end_row();
    });
    let clockwise = turn?;
    let out = (selected.iter())
        .filter_map(|e| e.with_art_turned(clockwise))
        .collect();
    Some((out, "Turn artwork", false))
}

/// The size of the menu for changing a selection's art, and how the search
/// box in it is known.
const ART_MENU_WIDTH: f32 = 360.0;
const ART_MENU_HEIGHT: f32 = 480.0;
const ART_MENU: &str = "art menu";

/// A button showing `current` (empty if there's a mix) and the menu it opens
/// to choose from `list`, shown as `form`. Returns what was chosen.
#[allow(clippy::too_many_arguments)]
fn art_menu(
    ui: &mut egui::Ui,
    list: &[Asset],
    form: Form,
    current: &str,
    query: &mut String,
    open: &mut bool,
    focus: &mut bool,
    thumbs: &mut Thumbnails,
) -> Option<AssetPath> {
    let name = match list.iter().find(|a| a.path == current) {
        Some(asset) => asset.name.clone(),
        None if current.is_empty() => "Mixed artwork".to_owned(),
        None => file_name(current),
    };
    let button = browser::choice(ui, current, &name, form, thumbs).on_hover_text("Change artwork");
    if button.clicked() {
        *open = !*open;
        *focus = *open;
        query.clear();
    }
    let mut chosen = current.to_owned();
    egui::Popup::from_response(&button)
        .open_bool(open)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .align(egui::RectAlign::LEFT_START)
        .width(ART_MENU_WIDTH)
        .show(|ui| {
            ui.set_width(ART_MENU_WIDTH);
            // A popup only gets the room it took last frame, so without this
            // a search with few results would leave it too short for more.
            ui.set_max_height(ART_MENU_HEIGHT);
            // Not on the click that opened it: egui takes focus back from
            // anything that wasn't under that click.
            if *focus && !button.clicked() {
                *focus = false;
                ui.memory_mut(|m| m.request_focus(search_id(ART_MENU)));
            }
            picker(
                ui,
                ART_MENU,
                query,
                list,
                &mut chosen,
                form,
                thumbs,
                ART_MENU_HEIGHT,
            );
        });
    let changed = chosen != current;
    if changed {
        *open = false;
    }
    changed.then_some(chosen)
}

/// How wide the welcome screen's buttons and list are.
const WELCOME_WIDTH: f32 = 420.0;

/// A map's file name and the folder it's in.
fn names(path: &Path) -> (String, String) {
    let name = |p: Option<&std::ffi::OsStr>| {
        p.map_or_else(String::new, |n| n.to_string_lossy().into_owned())
    };
    (
        name(path.file_name()),
        name(path.parent().and_then(Path::file_name)),
    )
}

/// How much one press of a zoom button zooms by.
const ZOOM_STEP: f32 = 1.25;

fn pack_name<'a>(doc: &'a Document, id: &'a str) -> &'a str {
    doc.packs
        .iter()
        .find(|p| p.id == id)
        .map_or(id, |p| p.name.as_str())
}

/// Shown while the asset catalogs are still being made.
fn gathering(ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        ui.spinner();
        ui.weak("Gathering assets from the packs…");
    });
}
