//! Saving the map as a picture, as a file for tabletop apps: Universal
//! VTT (a picture plus what blocks sight, the doors and the lights), or
//! Mappie VTT, which holds all the lighting needs to light the map live,
//! or as a black-and-white PDF to print at the map's real size.

use std::ffi::OsString;
use std::io::BufWriter;
use std::path::{Path, PathBuf};

use eframe::egui;
use glam::{UVec2, Vec2};
use image::RgbaImage;
use mappie_doc::Grid;
use mappie_doc::mvtt;
use mappie_doc::print::{self, Layout, MM_PER_INCH, POINTS_PER_INCH, Paper};
use mappie_doc::vtt::Uvtt;
use mappie_render::backdrop::MAX_BLUR;
use mappie_render::vtt::{self, MAX_WEBP_SIDE, PictureFormat};
use mappie_render::{Camera, ViewOptions};
use serde::{Deserialize, Serialize};

/// Common sizes, which virtual tabletops tend to expect.
const PRESETS: [u32; 6] = [70, 100, 128, 140, 200, 256];
const MIN_PIXELS_PER_CELL: u32 = 16;
const MAX_PIXELS_PER_CELL: u32 = 512;
/// Beyond this an image takes over 2 GB of memory to put together.
const MAX_PIXELS: u64 = 500_000_000;
/// How finely maps can be printed, in pixels an inch: draft, good and fine.
const DPIS: [u32; 3] = [150, 200, 300];
/// How big printed cells can be, in millimetres.
const MIN_CELL_MM: f32 = 5.0;
const MAX_CELL_MM: f32 = 100.0;

/// What an export is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Image,
    Tabletop,
    Print,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Format {
    Png,
    WebP,
    /// A Universal VTT file, with a picture inside.
    Vtt,
    /// Mappie's own tabletop file, for apps that light the map themselves.
    Mvtt,
    /// A PDF to print, in black and white.
    Pdf,
}

impl Format {
    const ALL: [Format; 5] = [
        Format::Png,
        Format::WebP,
        Format::Vtt,
        Format::Mvtt,
        Format::Pdf,
    ];

    pub fn kind(self) -> Kind {
        match self {
            Format::Png | Format::WebP => Kind::Image,
            Format::Vtt | Format::Mvtt => Kind::Tabletop,
            Format::Pdf => Kind::Print,
        }
    }

    /// It's for tabletop apps rather than a picture.
    pub fn is_tabletop(self) -> bool {
        self.kind() == Kind::Tabletop
    }

    fn name(self) -> &'static str {
        match self {
            Format::Png => "PNG",
            Format::WebP => "WebP",
            Format::Vtt => "Universal VTT",
            Format::Mvtt => "Mappie VTT",
            Format::Pdf => "Print PDF",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Format::Png => "png",
            Format::WebP => "webp",
            Format::Vtt => "uvtt",
            Format::Mvtt => "mvtt",
            Format::Pdf => "pdf",
        }
    }

    /// Every extension files of this format may have.
    pub fn extensions(self) -> &'static [&'static str] {
        match self {
            Format::Png => &["png"],
            Format::WebP => &["webp"],
            Format::Vtt => &["uvtt", "dd2vtt"],
            Format::Mvtt => &["mvtt"],
            Format::Pdf => &["pdf"],
        }
    }

    /// The format a file's name asks for, if it does.
    fn of(path: &Path) -> Option<Self> {
        let extension = path.extension()?.to_str()?;
        Self::ALL.into_iter().find(|f| {
            f.extensions()
                .iter()
                .any(|e| extension.eq_ignore_ascii_case(e))
        })
    }
}

/// What goes in a tabletop file, besides the picture.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tabletop {
    /// Kept apart from pictures', as tabletop apps tend to want 140.
    pub pixels_per_cell: u32,
    /// Light the picture. Off, the tabletop app lights it from the lights
    /// in the file instead of lighting it twice.
    pub bake_lighting: bool,
    /// The picture inside is WebP rather than PNG.
    pub webp: bool,
    pub walls: bool,
    pub doors: bool,
    pub lights: bool,
    /// Paths and objects set to block.
    pub blockers: bool,
    /// What blocks only vision goes in as walls, rather than not at all.
    pub vision_only_as_walls: bool,
    /// Blocking objects go in as walls, rather than as the format's objects.
    pub objects_as_walls: bool,
}

impl Default for Tabletop {
    fn default() -> Self {
        let o = vtt::Options::default();
        Self {
            pixels_per_cell: o.pixels_per_grid,
            bake_lighting: o.baked_lighting,
            webp: false,
            walls: o.walls,
            doors: o.portals,
            lights: o.lights,
            blockers: o.paths_and_objects,
            vision_only_as_walls: o.vision_only,
            objects_as_walls: o.objects_as_walls,
        }
    }
}

/// How a map is printed.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Print {
    /// How big a cell is on paper, in millimetres.
    pub cell_mm: f32,
    /// How finely it's printed, in pixels an inch.
    pub dpi: u32,
    /// Split onto sheets of paper, rather than one page as big as the map
    /// for a print shop.
    pub split: bool,
    pub paper: Paper,
    pub grid: bool,
    /// Lit as the map is, rather than flat.
    pub lighting: bool,
    /// Prints the ground light, keeping what stands on it and the grid
    /// dark, to save ink.
    pub ink_saver: bool,
}

impl Default for Print {
    fn default() -> Self {
        Self {
            // An inch, as miniatures expect.
            cell_mm: MM_PER_INCH,
            dpi: 200,
            split: true,
            paper: Paper::Letter,
            grid: true,
            lighting: false,
            ink_saver: true,
        }
    }
}

impl Print {
    pub fn pixels_per_cell(&self) -> u32 {
        ((self.cell_mm / MM_PER_INCH * self.dpi as f32).round() as u32).max(1)
    }

    /// How the pages are laid out.
    pub fn layout(&self, grid: &Grid) -> Layout {
        Layout::new(
            UVec2::new(grid.width, grid.height),
            &print::Options {
                cell: self.cell_mm / MM_PER_INCH * POINTS_PER_INCH,
                pixels_per_cell: self.pixels_per_cell(),
                paper: self.split.then_some(self.paper),
            },
        )
    }

    /// A size of `mm` millimetres, in the paper's units.
    fn size(&self, mm: Vec2) -> String {
        match self.paper.in_inches() {
            true => {
                let inches = mm / MM_PER_INCH;
                format!("{} × {} in", trimmed(inches.x, 2), trimmed(inches.y, 2))
            }
            false => format!("{} × {} mm", trimmed(mm.x, 0), trimmed(mm.y, 0)),
        }
    }
}

/// `n` to at most `places` decimal places, without the zeros at the end.
fn trimmed(n: f32, places: usize) -> String {
    let s = format!("{n:.places$}");
    match s.contains('.') {
        true => s.trim_end_matches('0').trim_end_matches('.').to_owned(),
        false => s,
    }
}

/// The export dialog's choices, remembered between runs.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// For pictures.
    pub pixels_per_cell: u32,
    pub format: Format,
    /// The picture format last chosen, to go back to from a tabletop file.
    pub image_format: Format,
    /// And the tabletop format last chosen, to go back to from a picture.
    pub tabletop_format: Format,
    pub grid: bool,
    /// Light pictures.
    pub lighting: bool,
    /// Show the levels under the one exported where it's empty.
    pub lower_levels: bool,
    /// How far out of focus they are, in cells.
    pub lower_blur: f32,
    pub tabletop: Tabletop,
    pub print: Print,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            pixels_per_cell: 128,
            format: Format::Png,
            image_format: Format::Png,
            tabletop_format: Format::Vtt,
            grid: false,
            lighting: true,
            lower_levels: true,
            lower_blur: 0.05,
            tabletop: Tabletop::default(),
            print: Print::default(),
        }
    }
}

impl Settings {
    /// Set for exporting this kind of file, in the format last chosen for
    /// it.
    pub fn open_as(&mut self, kind: Kind) {
        if self.format.kind() != kind {
            self.format = match kind {
                Kind::Image => self.image_format,
                Kind::Tabletop => self.tabletop_format,
                Kind::Print => Format::Pdf,
            };
        }
    }

    pub fn pixels_per_cell(&self) -> u32 {
        match self.format.kind() {
            Kind::Image => self.pixels_per_cell,
            Kind::Tabletop => self.tabletop.pixels_per_cell,
            Kind::Print => self.print.pixels_per_cell(),
        }
    }

    /// The slider's, which prints don't have: they have a size on paper.
    fn pixels_per_cell_mut(&mut self) -> &mut u32 {
        match self.format.is_tabletop() {
            true => &mut self.tabletop.pixels_per_cell,
            false => &mut self.pixels_per_cell,
        }
    }

    /// The picture's size, in pixels.
    pub fn size(&self, grid: &Grid) -> UVec2 {
        UVec2::new(grid.width, grid.height) * self.pixels_per_cell()
    }

    /// The camera that frames the whole map at this size.
    pub fn camera(&self, grid: &Grid) -> Camera {
        Camera {
            center: grid.world_size() * 0.5,
            zoom: self.pixels_per_cell() as f32 / grid.cell_size,
        }
    }

    pub fn view(&self) -> ViewOptions {
        ViewOptions {
            // Mappie VTT files have no grid drawn, and are never lit.
            show_grid: match self.format {
                Format::Mvtt => false,
                Format::Pdf => self.print.grid,
                Format::Png | Format::WebP | Format::Vtt => self.grid,
            },
            show_lighting: match self.format {
                Format::Vtt => self.tabletop.bake_lighting,
                Format::Mvtt => false,
                Format::Png | Format::WebP => self.lighting,
                Format::Pdf => self.print.lighting,
            },
            // Water and smoke hold still in pictures.
            time: 0.0,
            // That's the editor's faint one.
            show_below: false,
            // And that's the dialog's quick one.
            lower_blur: None,
        }
    }

    /// How much to blur the lower levels, if they're to be shown.
    pub fn below(&self) -> Option<f32> {
        self.lower_levels.then_some(self.lower_blur)
    }

    /// What a tabletop file holds.
    pub fn vtt_options(&self) -> vtt::Options {
        let t = &self.tabletop;
        vtt::Options {
            pixels_per_grid: t.pixels_per_cell,
            baked_lighting: t.bake_lighting,
            walls: t.walls,
            portals: t.doors,
            lights: t.lights,
            paths_and_objects: t.blockers,
            vision_only: t.vision_only_as_walls,
            objects_as_walls: t.objects_as_walls,
        }
    }

    /// What a Universal VTT file would hold of what blocks sight, to find
    /// gaps in it with. A Mappie VTT file holds all of it.
    pub fn check_options(&self) -> vtt::Options {
        match self.format {
            Format::Mvtt => vtt::Options {
                pixels_per_grid: self.tabletop.pixels_per_cell,
                walls: true,
                portals: true,
                paths_and_objects: true,
                vision_only: true,
                ..vtt::Options::default()
            },
            _ => self.vtt_options(),
        }
    }

    /// What a Mappie VTT file holds.
    pub fn mvtt_options(&self) -> mappie_render::mvtt::Options {
        mappie_render::mvtt::Options {
            pixels_per_cell: self.tabletop.pixels_per_cell,
            below: self.below(),
        }
    }

    /// What a print shows.
    pub fn print_options(&self) -> mappie_render::print::Options {
        mappie_render::print::Options {
            pixels_per_cell: self.print.pixels_per_cell(),
            grid: self.print.grid,
            lighting: self.print.lighting,
            below: self.below(),
            ink_saver: self.print.ink_saver,
        }
    }

    /// What kind of picture goes in a tabletop file.
    pub fn tabletop_picture(&self) -> PictureFormat {
        match self.tabletop.webp {
            true => PictureFormat::WebP,
            false => PictureFormat::Png,
        }
    }

    /// Why a map can't be exported like this, if it can't.
    pub fn problem(&self, grid: &Grid) -> Option<String> {
        let size = self.size(grid);
        if size.x as u64 * size.y as u64 > MAX_PIXELS {
            return Some(
                match self.format {
                    Format::Pdf => {
                        "That's too big to print. Choose a lower quality or smaller cells."
                    }
                    _ => "That's too big to export. Lower the pixels per cell.",
                }
                .to_owned(),
            );
        }
        if size.max_element() > MAX_WEBP_SIDE {
            match self.format {
                Format::WebP => {
                    return Some(format!(
                        "WebP images can't be over {MAX_WEBP_SIDE} pixels across. \
                         Use PNG, or lower the pixels per cell."
                    ));
                }
                Format::Vtt if self.tabletop.webp => {
                    return Some(format!(
                        "A WebP picture can't be over {MAX_WEBP_SIDE} pixels across. \
                         Use PNG, or lower the pixels per cell."
                    ));
                }
                // Its pictures are PNG when they're too big for WebP.
                Format::Png | Format::Vtt | Format::Mvtt | Format::Pdf => {}
            }
        }
        None
    }

    /// Where to save, and in what format, given what the file dialog
    /// returned. An extension typed there wins; without one, it's added.
    pub fn destination(&self, path: PathBuf) -> (PathBuf, Format) {
        if let Some(format) = Format::of(&path) {
            return (path, format);
        }
        let mut name = OsString::from(path);
        name.push(".");
        name.push(self.format.extension());
        (name.into(), self.format)
    }

    /// The dialog's settings. `lit` is whether the map has lighting at all,
    /// and `below` whether anything is under the level to be seen, if the
    /// map has more than one.
    pub fn ui(&mut self, ui: &mut egui::Ui, grid: &Grid, lit: bool, below: Option<bool>) {
        let printing = self.format == Format::Pdf;
        egui::Grid::new("export").num_columns(2).show(ui, |ui| {
            if printing {
                self.print_size_ui(ui);
            } else {
                ui.label("Pixels per cell");
                ui.add(
                    egui::Slider::new(
                        self.pixels_per_cell_mut(),
                        MIN_PIXELS_PER_CELL..=MAX_PIXELS_PER_CELL,
                    )
                    .logarithmic(true),
                );
                ui.end_row();
                ui.label("");
                ui.horizontal(|ui| {
                    for preset in PRESETS {
                        let ppc = self.pixels_per_cell_mut();
                        if ui
                            .selectable_label(*ppc == preset, preset.to_string())
                            .clicked()
                        {
                            *ppc = preset;
                        }
                    }
                });
                ui.end_row();
            }
            ui.label("Format");
            ui.horizontal_wrapped(|ui| {
                for format in Format::ALL {
                    let r = ui.selectable_value(&mut self.format, format, format.name());
                    match format {
                        Format::Vtt => {
                            r.on_hover_text(
                                "For Foundry, Roll20 and other tabletop apps: the \
                                 picture with its walls, doors and lights",
                            );
                        }
                        Format::Mvtt => {
                            r.on_hover_text(
                                "For Tabletopper, which lights the map live as \
                                 Mappie does",
                            );
                        }
                        Format::Pdf => {
                            r.on_hover_text(
                                "Black and white, at the map's real size: on sheets \
                                 of paper, or one big page for a print shop",
                            );
                        }
                        Format::Png | Format::WebP => {}
                    }
                }
            });
            ui.end_row();
        });
        match self.format.kind() {
            Kind::Image => self.image_format = self.format,
            Kind::Tabletop => self.tabletop_format = self.format,
            Kind::Print => {}
        }
        if printing {
            self.print_ui(ui, grid, lit, below);
            return;
        }
        if self.format != Format::Mvtt {
            ui.checkbox(&mut self.grid, "Grid");
        }
        if let Some(below) = below {
            self.lower_levels_ui(ui, below);
        }
        if self.format == Format::Vtt {
            self.tabletop_ui(ui, lit);
        } else if self.format == Format::Mvtt {
            ui.add_space(4.0);
            ui.weak(
                "The art, what blocks light and sight, the doors and windows, the \
                 lights, water, smoke, sun and look. Tabletopper lights it live, \
                 so open doors let light through.",
            );
        } else {
            let mut lighting = self.lighting && lit;
            let lighting_box = ui.add_enabled(lit, egui::Checkbox::new(&mut lighting, "Lighting"));
            if lighting_box.changed() {
                self.lighting = lighting;
            }
        }
        let size = self.size(grid);
        ui.add_space(4.0);
        ui.label(format!(
            "{} × {} cells makes {} × {} pixels",
            grid.width, grid.height, size.x, size.y
        ));
        if let Some(problem) = self.problem(grid) {
            ui.colored_label(ui.visuals().warn_fg_color, problem);
        }
    }
}

impl Settings {
    /// How big a print's cells are and how fine it is, as rows of the
    /// dialog's grid.
    fn print_size_ui(&mut self, ui: &mut egui::Ui) {
        let p = &mut self.print;
        let label = ui.label("Cell size");
        ui.horizontal(|ui| {
            let inches = p.paper.in_inches();
            let (scale, suffix, speed) = match inches {
                true => (1.0 / MM_PER_INCH, " in", 0.01),
                false => (1.0, " mm", 0.5),
            };
            let mut shown = p.cell_mm * scale;
            let range = MIN_CELL_MM * scale..=MAX_CELL_MM * scale;
            let r = ui
                .add(
                    egui::DragValue::new(&mut shown)
                        .range(range)
                        .speed(speed)
                        .max_decimals(if inches { 2 } else { 1 })
                        .suffix(suffix),
                )
                .labelled_by(label.id)
                .on_hover_text("How big each cell is on paper. Miniatures expect an inch.");
            if r.changed() {
                p.cell_mm = shown / scale;
            }
            for (name, mm) in [("1 in", MM_PER_INCH), ("25 mm", 25.0)] {
                if ui
                    .selectable_label((p.cell_mm - mm).abs() < 0.01, name)
                    .clicked()
                {
                    p.cell_mm = mm;
                }
            }
        });
        ui.end_row();
        let label = ui.label("Quality");
        ui.horizontal(|ui| {
            for (dpi, name) in DPIS.into_iter().zip(["Draft", "Good", "Fine"]) {
                ui.selectable_value(&mut p.dpi, dpi, name)
                    .on_hover_text(format!("{dpi} pixels an inch"));
            }
        })
        .response
        .labelled_by(label.id);
        ui.end_row();
    }

    /// The rest of a print's settings, and what it makes.
    fn print_ui(&mut self, ui: &mut egui::Ui, grid: &Grid, lit: bool, below: Option<bool>) {
        let p = &mut self.print;
        ui.add_space(4.0);
        ui.radio_value(&mut p.split, true, "Split onto sheets of paper")
            .on_hover_text(
                "For a home printer: each sheet has marks to trim it along and \
                 says where it goes.",
            );
        ui.indent("paper", |ui| {
            ui.add_enabled_ui(p.split, |ui| {
                ui.horizontal(|ui| {
                    for paper in Paper::ALL {
                        ui.radio_value(&mut p.paper, paper, paper.name());
                    }
                });
            });
        });
        ui.radio_value(&mut p.split, false, "One page, the map's size")
            .on_hover_text("For a print shop to print large.");
        ui.add_space(4.0);
        ui.checkbox(&mut p.grid, "Grid");
        let mut lighting = p.lighting && lit;
        let lighting_box = ui
            .add_enabled(lit, egui::Checkbox::new(&mut lighting, "Lighting"))
            .on_hover_text(
                "Shadows from the sun and the lights. Off, it's printed evenly \
                 lit, as dark places take a lot of ink.",
            );
        if lighting_box.changed() {
            p.lighting = lighting;
        }
        ui.checkbox(&mut p.ink_saver, "Ink saver").on_hover_text(
            "Prints the floors, ground and water light, and keeps the walls, \
             doors, objects and grid dark, so they still stand out. Off, it's \
             all in full grey, which takes a lot of ink.",
        );
        if let Some(below) = below {
            self.lower_levels_ui(ui, below);
        }
        let p = &self.print;
        let layout = p.layout(grid);
        let mm = layout.printed() / POINTS_PER_INCH * MM_PER_INCH;
        ui.add_space(4.0);
        ui.label(format!(
            "{} × {} cells makes {}",
            grid.width,
            grid.height,
            p.size(mm)
        ));
        if p.split {
            ui.label(format!(
                "on {}, {} across and {} down.",
                plural(
                    layout.pages.len(),
                    &format!("1 {} sheet", p.paper.name()),
                    &format!("{} sheets", p.paper.name())
                ),
                layout.columns,
                layout.rows
            ));
        }
        if let Some(problem) = self.problem(grid) {
            ui.colored_label(ui.visuals().warn_fg_color, problem);
        }
        ui.add_space(4.0);
        ui.weak(
            "In black and white, without smoke, fog, clouds or the look. Print it \
             at actual size (100%), not fit to the page, so the cells come out \
             as big as set.",
        );
    }

    /// Whether and how the levels under this one show, if `any` can.
    fn lower_levels_ui(&mut self, ui: &mut egui::Ui, any: bool) {
        ui.add_enabled_ui(any, |ui| {
            let mut on = self.lower_levels && any;
            let shown = ui
                .checkbox(&mut on, "Show lower levels")
                .on_hover_text("Where this level is empty. Off, it's plain grey there.")
                .on_disabled_hover_text(
                    "Nothing shows under this level: it's the lowest, or its ground \
                     covers the map.",
                );
            if shown.changed() {
                self.lower_levels = on;
            }
            ui.indent("lower levels", |ui| {
                ui.add_enabled_ui(on, |ui| {
                    ui.horizontal(|ui| {
                        let label = ui.label("Blur");
                        ui.add(
                            egui::Slider::new(&mut self.lower_blur, 0.0..=MAX_BLUR)
                                .step_by(0.01)
                                .fixed_decimals(2)
                                .suffix(" cells"),
                        )
                        .labelled_by(label.id)
                        .on_hover_text(
                            "How far out of focus they are. Each level further down \
                             is blurred again.",
                        );
                    });
                    ui.weak(
                        "The map shows the blur as it will look. Scroll over it to \
                         zoom in, and drag to move it.",
                    );
                });
            });
        });
    }

    /// The tabletop file's own settings.
    fn tabletop_ui(&mut self, ui: &mut egui::Ui, lit: bool) {
        let t = &mut self.tabletop;
        let mut bake = t.bake_lighting && lit;
        let bake_box = ui
            .add_enabled(
                lit,
                egui::Checkbox::new(&mut bake, "Bake lighting into the picture"),
            )
            .on_hover_text(
                "Off, the tabletop app lights the map from the lights in the file. \
                 Turn it on for tables without dynamic lighting.",
            );
        if bake_box.changed() {
            t.bake_lighting = bake;
        }
        ui.add_space(4.0);
        ui.label("Include");
        ui.indent("include", |ui| {
            ui.checkbox(&mut t.walls, "Walls and cave rock");
            ui.checkbox(&mut t.doors, "Doors and windows");
            let mut lights = t.lights && lit;
            let lights_box = ui
                .add_enabled(lit, egui::Checkbox::new(&mut lights, "Lights"))
                .on_disabled_hover_text(
                    "This map's lighting is off, so it's shown fully lit: the file \
                     gets white ambient light and no lights.",
                );
            if lights_box.changed() {
                t.lights = lights;
            }
            ui.checkbox(&mut t.blockers, "Blocking paths and objects");
        });
        ui.add_space(4.0);
        ui.label("Blocking objects").on_hover_text(
            "As objects, Roll20 stops movement at them but players see past, and \
             Foundry's importer leaves them out.",
        );
        ui.add_enabled_ui(t.blockers, |ui| {
            ui.horizontal(|ui| {
                ui.radio_value(&mut t.objects_as_walls, true, "As walls");
                ui.radio_value(&mut t.objects_as_walls, false, "As objects");
            });
        });
        ui.label("What blocks only vision").on_hover_text(
            "The format has nothing that blocks vision but not light. As walls it \
             stops light too; left out, players see past it.",
        );
        ui.horizontal(|ui| {
            ui.radio_value(&mut t.vision_only_as_walls, true, "As full walls");
            ui.radio_value(&mut t.vision_only_as_walls, false, "Leave out");
        });
        ui.label("Picture").on_hover_text(
            "Every app reads PNG. WebP is quicker to save and works in Foundry, \
             but Roll20 doesn't list it among the pictures it takes. Both keep \
             full quality.",
        );
        ui.horizontal(|ui| {
            ui.radio_value(&mut t.webp, false, "PNG");
            ui.radio_value(&mut t.webp, true, "WebP");
        });
        ui.add_space(4.0);
        ui.weak(
            "One-way walls block both ways and low ones block fully: it's all \
             the format can say.",
        );
    }
}

/// What making a level's tabletop file finds, for the dialog: kept while
/// it's open, and made again when the settings change.
pub struct Check {
    pub options: vtt::Options,
    pub level: usize,
    /// Loose ends that will be moved onto the line they nearly meet.
    pub sealed: usize,
    pub gaps: Vec<vtt::Gap>,
}

impl Check {
    /// Says what was found, under the dialog's settings.
    pub fn ui(&self, ui: &mut egui::Ui) {
        if self.sealed > 0 {
            ui.label(format!(
                "{} where a line stops just short of another will be closed.",
                plural(self.sealed, "1 slit", "slits")
            ))
            .on_hover_text(format!(
                "Line ends under {} cells from another line are moved onto it, \
                 so sight can't slip through.",
                vtt::SNAP
            ));
        }
        if !self.gaps.is_empty() {
            ui.colored_label(
                crate::select::GAP,
                format!(
                    "{} where a line stops short of another, ringed on the map. \
                     Sight gets through; close them if that's not meant.",
                    plural(self.gaps.len(), "1 gap", "gaps")
                ),
            )
            .on_hover_text(format!(
                "Line ends between {} and {} cells from another line.",
                vtt::SNAP,
                vtt::NEAR
            ));
        }
    }
}

/// "1 thing" or "n things": `one` is the whole phrase for one.
fn plural(n: usize, one: &str, many: &str) -> String {
    match n {
        1 => one.to_owned(),
        n => format!("{n} {many}"),
    }
}

/// Writes `image` to `path`, leaving nothing half-written there if it fails.
pub fn save(image: &RgbaImage, path: &Path, format: Format) -> Result<(), String> {
    save_with(path, |to| write(image, to, format))
}

/// Puts `image` into `file` and writes it to `path`, leaving nothing
/// half-written there if it fails.
pub fn save_vtt(
    mut file: Uvtt,
    image: &RgbaImage,
    picture: PictureFormat,
    path: &Path,
) -> Result<(), String> {
    save_with(path, |to| {
        file.set_picture(&vtt::encode_picture(image, picture)?);
        let out = std::fs::File::create(to).map_err(|e| e.to_string())?;
        file.write(BufWriter::new(out)).map_err(|e| e.to_string())
    })
}

/// Writes `file` to `path`, leaving nothing half-written there if it fails.
pub fn save_mvtt(file: &mvtt::File, path: &Path) -> Result<(), String> {
    save_with(path, |to| {
        let out = std::fs::File::create(to).map_err(|e| e.to_string())?;
        file.write(BufWriter::new(out)).map_err(|e| e.to_string())
    })
}

/// Makes `picture` grey and lays it out as `layout` in a PDF at `path`,
/// leaving nothing half-written there if it fails.
pub fn save_print(picture: &RgbaImage, layout: &Layout, path: &Path) -> Result<(), String> {
    save_with(path, |to| {
        let grey = print::grey(picture);
        let out = std::fs::File::create(to).map_err(|e| e.to_string())?;
        print::write_pdf(&grey, layout, out).map_err(|e| e.to_string())
    })
}

/// What a print is on, for saying so.
pub fn print_summary(layout: &Layout) -> String {
    match layout.paper {
        Some(paper) => plural(
            layout.pages.len(),
            &format!("1 {} sheet", paper.name()),
            &format!("{} sheets", paper.name()),
        ),
        None => {
            let inches = layout.printed() / POINTS_PER_INCH;
            format!(
                "one page, {} × {} in ({} × {} mm)",
                trimmed(inches.x, 2),
                trimmed(inches.y, 2),
                trimmed(inches.x * MM_PER_INCH, 0),
                trimmed(inches.y * MM_PER_INCH, 0)
            )
        }
    }
}

/// What's in a Mappie VTT file, for saying so.
pub fn mvtt_summary(file: &mvtt::File) -> String {
    let map = &file.map;
    let doors = map.openings.len();
    let parts = [
        plural(map.lines.len(), "1 wall line", "wall lines"),
        plural(doors, "1 door or window", "doors and windows"),
        plural(map.lights.len(), "1 light", "lights"),
    ];
    parts.join(", ")
}

/// What's in a tabletop file, for saying so.
pub fn summary(file: &Uvtt) -> String {
    let objects = file.objects_line_of_sight.len();
    let mut parts = vec![plural(
        file.line_of_sight.len(),
        "1 wall line",
        "wall lines",
    )];
    if objects > 0 {
        parts.push(plural(objects, "1 object", "objects"));
    }
    let doors = file.portals.iter().filter(|p| p.closed).count();
    parts.push(plural(doors, "1 door", "doors"));
    let windows = file.portals.len() - doors;
    if windows > 0 {
        parts.push(plural(windows, "1 window", "windows"));
    }
    parts.push(plural(file.lights.len(), "1 light", "lights"));
    parts.join(", ")
}

/// Writes to a file beside `path` with `write`, then puts it in place.
fn save_with(path: &Path, write: impl FnOnce(&Path) -> Result<(), String>) -> Result<(), String> {
    let mut temporary = OsString::from(path);
    temporary.push(".tmp");
    let temporary = PathBuf::from(temporary);
    let written = write(&temporary)
        .and_then(|()| std::fs::rename(&temporary, path).map_err(|e| e.to_string()));
    if written.is_err() {
        // Nothing more can be done if this fails too.
        let _ = std::fs::remove_file(&temporary);
    }
    written.map_err(|e| format!("Exporting {}: {e}", path.display()))
}

fn write(image: &RgbaImage, path: &Path, format: Format) -> Result<(), String> {
    let format = match format {
        Format::Png => PictureFormat::Png,
        Format::WebP => PictureFormat::WebP,
        Format::Vtt | Format::Mvtt | Format::Pdf => {
            unreachable!("tabletop files and prints have their own saving")
        }
    };
    let picture = vtt::encode_picture(image, format)?;
    std::fs::write(path, picture).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Vec2;
    use mappie_doc::Color;

    fn grid(width: u32, height: u32) -> Grid {
        Grid {
            cell_size: 256.0,
            width,
            height,
            color: Color::default(),
            texture: None,
        }
    }

    #[test]
    fn size_follows_the_cells() {
        let s = Settings::default();
        assert_eq!(s.size(&grid(40, 20)), UVec2::new(5120, 2560));
    }

    #[test]
    fn the_camera_frames_the_map() {
        let s = Settings::default();
        let g = grid(40, 20);
        let camera = s.camera(&g);
        let size = s.size(&g).as_vec2();
        assert_eq!(camera.world_to_screen(Vec2::ZERO, size), Vec2::ZERO);
        assert_eq!(camera.world_to_screen(g.world_size(), size), size);
    }

    #[test]
    fn huge_pictures_are_refused() {
        let s = Settings {
            pixels_per_cell: 512,
            ..Default::default()
        };
        assert!(s.problem(&grid(40, 20)).is_none());
        assert!(s.problem(&grid(100, 100)).is_some());
    }

    #[test]
    fn webp_has_a_shorter_limit_than_png() {
        let png = Settings {
            pixels_per_cell: 200,
            ..Default::default()
        };
        let webp = Settings {
            format: Format::WebP,
            ..png
        };
        let long = grid(100, 5);
        assert!(png.problem(&long).is_none());
        assert!(webp.problem(&long).is_some());
    }

    #[test]
    fn typed_extensions_win_and_missing_ones_are_added() {
        let s = Settings::default();
        let dest = |p: &str| s.destination(PathBuf::from(p));
        assert_eq!(dest("a/map.png"), ("a/map.png".into(), Format::Png));
        assert_eq!(dest("a/map.WEBP"), ("a/map.WEBP".into(), Format::WebP));
        assert_eq!(dest("a/map"), ("a/map.png".into(), Format::Png));
        // Dots in a name aren't a format.
        assert_eq!(dest("a/map v1.2"), ("a/map v1.2.png".into(), Format::Png));
        assert_eq!(dest("a/map.uvtt"), ("a/map.uvtt".into(), Format::Vtt));
        assert_eq!(dest("a/map.dd2vtt"), ("a/map.dd2vtt".into(), Format::Vtt));
        assert_eq!(dest("a/map.MVTT"), ("a/map.MVTT".into(), Format::Mvtt));
        // Tabletop files are .uvtt unless another name is typed.
        let mut s = Settings::default();
        s.open_as(Kind::Tabletop);
        let dest = |p: &str| s.destination(PathBuf::from(p));
        assert_eq!(dest("a/map"), ("a/map.uvtt".into(), Format::Vtt));
    }

    #[test]
    fn tabletop_files_have_their_own_size_and_go_back_to_pictures() {
        let mut s = Settings {
            format: Format::WebP,
            image_format: Format::WebP,
            ..Default::default()
        };
        s.open_as(Kind::Tabletop);
        assert_eq!(s.format, Format::Vtt);
        assert_eq!(s.size(&grid(40, 20)), UVec2::new(5600, 2800));
        assert!(!s.view().show_lighting, "not lit twice by default");
        s.open_as(Kind::Image);
        assert_eq!(s.format, Format::WebP);
        assert_eq!(s.size(&grid(40, 20)), UVec2::new(5120, 2560));
    }

    #[test]
    fn the_tabletop_format_last_chosen_comes_back() {
        let mut s = Settings {
            format: Format::Mvtt,
            tabletop_format: Format::Mvtt,
            grid: true,
            ..Default::default()
        };
        // The same size as Universal VTT files.
        assert_eq!(s.size(&grid(40, 20)), UVec2::new(5600, 2800));
        let view = s.view();
        assert!(!view.show_lighting && !view.show_grid, "{view:?}");
        s.open_as(Kind::Image);
        assert_eq!(s.format, Format::Png);
        s.open_as(Kind::Tabletop);
        assert_eq!(s.format, Format::Mvtt);
        // And opening it again leaves the format alone.
        s.format = Format::Vtt;
        s.open_as(Kind::Tabletop);
        assert_eq!(s.format, Format::Vtt);
        assert_eq!(s.mvtt_options().pixels_per_cell, 140);
    }

    #[test]
    fn mappie_vtt_files_are_too_big_only_as_pictures_are() {
        let s = Settings {
            format: Format::Mvtt,
            ..Default::default()
        };
        // Past WebP's limit its pictures are PNG.
        assert!(s.problem(&grid(200, 10)).is_none());
        assert!(s.problem(&grid(2000, 2000)).is_some());
    }

    #[test]
    fn tabletop_pictures_have_webps_limit_only_as_webp() {
        let mut s = Settings::default();
        s.open_as(Kind::Tabletop);
        assert!(s.problem(&grid(118, 10)).is_none(), "PNG unless asked");
        s.tabletop.webp = true;
        assert!(s.problem(&grid(117, 10)).is_none());
        let problem = s.problem(&grid(118, 10)).unwrap();
        assert!(problem.contains("lower the pixels per cell"), "{problem}");
    }

    #[test]
    fn says_what_a_tabletop_file_holds() {
        let mut file = Uvtt::new(glam::Vec2::ONE, 1);
        assert_eq!(summary(&file), "0 wall lines, 0 doors, 0 lights");
        file.line_of_sight = vec![vec![]; 3];
        file.objects_line_of_sight = vec![vec![]];
        let origin = mappie_doc::vtt::Point { x: 0.0, y: 0.0 };
        file.portals = [true, false, false]
            .map(|closed| mappie_doc::vtt::Portal {
                position: origin,
                bounds: [origin; 2],
                rotation: 0.0,
                closed,
                freestanding: false,
            })
            .into();
        assert_eq!(
            summary(&file),
            "3 wall lines, 1 object, 1 door, 2 windows, 0 lights"
        );
    }

    #[test]
    fn saving_makes_a_readable_picture_and_no_leftovers() {
        let dir = std::env::temp_dir().join(format!("mappie-export-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let picture = RgbaImage::from_pixel(3, 2, image::Rgba([10, 20, 30, 255]));
        let images = [Format::Png, Format::WebP];
        let inside = [PictureFormat::Png, PictureFormat::WebP];
        for format in images {
            let path = dir.join(format!("map.{}", format.extension()));
            save(&picture, &path, format).unwrap();
            assert_eq!(image::open(&path).unwrap().to_rgba8(), picture);
        }
        for format in inside {
            let file = Uvtt::new(glam::Vec2::new(3.0, 2.0), 1);
            let path = dir.join("map.uvtt");
            save_vtt(file, &picture, format, &path).unwrap();
            let back = Uvtt::read(&std::fs::read_to_string(&path).unwrap()).unwrap();
            let inside = image::load_from_memory(&back.picture().unwrap()).unwrap();
            assert_eq!(inside.to_rgba8(), picture);
        }
        let names = std::fs::read_dir(&dir).unwrap().count();
        assert_eq!(names, images.len() + 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn prints_are_their_own_kind_sized_on_paper() {
        let mut s = Settings::default();
        s.open_as(Kind::Print);
        assert_eq!(s.format, Format::Pdf);
        // An inch at 200 pixels an inch.
        assert_eq!(s.pixels_per_cell(), 200);
        assert_eq!(s.size(&grid(40, 20)), UVec2::new(8000, 4000));
        let view = s.view();
        assert!(view.show_grid && !view.show_lighting, "{view:?}");
        let dest = s.destination(PathBuf::from("a/map"));
        assert_eq!(dest, ("a/map.pdf".into(), Format::Pdf));
        s.open_as(Kind::Image);
        assert_eq!(s.format, Format::Png);
        s.open_as(Kind::Tabletop);
        assert_eq!(s.format, Format::Vtt);
        s.open_as(Kind::Print);
        s.print.cell_mm = 25.0;
        s.print.dpi = 300;
        assert_eq!(s.pixels_per_cell(), 295);
        // Prints don't change what pictures and tabletop files are.
        assert_eq!((s.pixels_per_cell, s.tabletop.pixels_per_cell), (128, 140));
    }

    #[test]
    fn says_what_a_print_is_on() {
        let p = Print::default();
        assert_eq!(print_summary(&p.layout(&grid(30, 20))), "9 Letter sheets");
        let small = Print {
            paper: Paper::A4,
            ..p
        };
        assert_eq!(print_summary(&small.layout(&grid(3, 3))), "1 A4 sheet");
        let whole = Print { split: false, ..p };
        assert_eq!(
            print_summary(&whole.layout(&grid(40, 20))),
            "one page, 40 × 20 in (1016 × 508 mm)"
        );
        assert_eq!(p.size(Vec2::new(254.0, 127.0)), "10 × 5 in");
        assert_eq!(small.size(Vec2::new(250.0, 127.4)), "250 × 127 mm");
    }

    #[test]
    fn huge_prints_are_refused() {
        let mut s = Settings::default();
        s.open_as(Kind::Print);
        assert!(s.problem(&grid(100, 100)).is_none());
        s.print.dpi = 300;
        let problem = s.problem(&grid(100, 100)).unwrap();
        assert!(problem.contains("too big to print"), "{problem}");
    }

    #[test]
    fn saving_a_print_makes_a_pdf_and_no_leftovers() {
        let dir = std::env::temp_dir().join(format!("mappie-print-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = Print {
            dpi: 20,
            ..Print::default()
        };
        let layout = p.layout(&grid(10, 10));
        let picture = RgbaImage::from_pixel(200, 200, image::Rgba([200, 30, 30, 255]));
        let path = dir.join("map.pdf");
        save_print(&picture, &layout, &path).unwrap();
        let pdf = std::fs::read(&path).unwrap();
        assert!(pdf.starts_with(b"%PDF-") && pdf.ends_with(b"%%EOF\n"));
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_failed_save_says_where() {
        let picture = RgbaImage::new(1, 1);
        let path = Path::new("/nonexistent-folder/map.png");
        let error = save(&picture, path, Format::Png).unwrap_err();
        assert!(error.contains("/nonexistent-folder/map.png"), "{error}");
    }
}
