use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use eframe::egui;
use eframe::egui_wgpu::RenderState;
use mappie_assets::AssetLibrary;
use mappie_doc::{Color, Document};
use mappie_render::{LoadReport, Renderer, ViewOptions};

use crate::Args;
use crate::viewport::Viewport;

pub struct App {
    render_state: RenderState,
    assets: AssetLibrary,
    /// Problems loading asset packs at startup.
    asset_errors: Vec<String>,
    doc: Option<OpenDoc>,
    level: usize,
    viewport: Viewport,
    view: ViewOptions,
    error: Option<String>,
}

struct OpenDoc {
    doc: Document,
    path: PathBuf,
    import_warnings: Vec<String>,
    report: LoadReport,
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
        let mut app = Self {
            render_state,
            assets,
            asset_errors,
            doc: None,
            level: 0,
            viewport: Viewport::default(),
            view: ViewOptions::default(),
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
                });
                self.load_level(0);
                self.viewport.fit_pending = true;
                self.error = None;
            }
            Err(e) => self.error = Some(format!("{e:#}")),
        }
    }

    fn load_level(&mut self, index: usize) {
        let Some(open) = &mut self.doc else { return };
        self.level = index;
        let rs = &self.render_state;
        let mut renderer = rs.renderer.write();
        let r = renderer.callback_resources.get_mut::<Renderer>().unwrap();
        open.report = r.load_level(&rs.device, &rs.queue, &open.doc, index, &self.assets);
    }

    /// Recomputes lighting after lights or lighting settings change.
    fn relight(&mut self) {
        let Some(open) = &self.doc else { return };
        let rs = &self.render_state;
        let mut renderer = rs.renderer.write();
        let r = renderer.callback_resources.get_mut::<Renderer>().unwrap();
        r.relight(&rs.device, &rs.queue, &open.doc, self.level, &self.assets);
    }

    fn save_as(&mut self) {
        let Some(open) = &mut self.doc else { return };
        let stem = open
            .path
            .file_stem()
            .map_or("map".into(), |s| s.to_string_lossy().into_owned());
        let Some(path) = rfd::FileDialog::new()
            .add_filter("Mappie map", &["mappie"])
            .set_file_name(format!("{stem}.mappie"))
            .save_file()
        else {
            return;
        };
        match open.doc.save(&path) {
            Ok(()) => open.path = path,
            Err(e) => self.error = Some(format!("Saving {}: {e}", path.display())),
        }
    }

    fn pick_and_open(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("Maps", &["mappie", "dungeondraft_map"])
            .pick_file()
        {
            self.open(&path);
        }
    }

    fn menu_bar(&mut self, ui: &mut egui::Ui) {
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("File", |ui| {
                if ui.button("Open…").clicked() {
                    self.pick_and_open();
                }
                if ui
                    .add_enabled(self.doc.is_some(), egui::Button::new("Save As…"))
                    .clicked()
                {
                    self.save_as();
                }
                ui.separator();
                if ui.button("Quit").clicked() {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                }
            });
            ui.menu_button("View", |ui| {
                if ui.button("Fit map (Home)").clicked() {
                    self.viewport.fit_pending = true;
                }
                ui.checkbox(&mut self.view.show_grid, "Grid (G)");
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
        self.lighting_section(ui);
        self.shadow_section(ui);
        self.packs_section(ui);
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
            let level = self.level;
            self.load_level(level);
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
            if let (Some(w), Some(open)) = (self.viewport.cursor_world, &self.doc) {
                let cell = w / open.doc.grid.cell_size;
                ui.separator();
                ui.label(format!(
                    "{:.0}, {:.0}  (cell {:.1}, {:.1})",
                    w.x, w.y, cell.x, cell.y
                ));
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
        let (open, fit, grid) = ui.input_mut(|i| {
            (
                i.consume_key(egui::Modifiers::COMMAND, egui::Key::O),
                i.key_pressed(egui::Key::Home),
                i.key_pressed(egui::Key::G),
            )
        });
        if open {
            self.pick_and_open();
        }
        self.viewport.fit_pending |= fit;
        if grid && !ui.ctx().egui_wants_keyboard_input() {
            self.view.show_grid ^= true;
        }

        egui::Panel::top("menu").show(ui, |ui| self.menu_bar(ui));
        egui::Panel::bottom("status").show(ui, |ui| self.status_bar(ui));
        egui::Panel::left("info")
            .resizable(true)
            .default_size(260.0)
            .show(ui, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| self.side_panel(ui));
            });
        egui::CentralPanel::no_frame().show(ui, |ui| match &self.doc {
            Some(open) => self.viewport.ui(ui, open.doc.grid.world_size(), self.view),
            None => {
                ui.centered_and_justified(|ui| ui.label("Open a map to get started (Ctrl+O)"));
            }
        });
    }
}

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
