//! Saving the map as a picture.

use std::ffi::OsString;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

use eframe::egui;
use glam::UVec2;
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::codecs::webp::WebPEncoder;
use image::{ExtendedColorType, ImageEncoder, RgbaImage};
use mappie_doc::Grid;
use mappie_render::{Camera, ViewOptions};

/// Common sizes, which virtual tabletops tend to expect.
const PRESETS: [u32; 5] = [70, 100, 128, 200, 256];
const MIN_PIXELS_PER_CELL: u32 = 16;
const MAX_PIXELS_PER_CELL: u32 = 512;
/// Beyond this an image takes over 2 GB of memory to put together.
const MAX_PIXELS: u64 = 500_000_000;
/// The longest side WebP can store.
const MAX_WEBP_SIDE: u32 = 16384;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Png,
    WebP,
}

impl Format {
    const ALL: [Format; 2] = [Format::Png, Format::WebP];

    fn name(self) -> &'static str {
        match self {
            Format::Png => "PNG",
            Format::WebP => "WebP",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Format::Png => "png",
            Format::WebP => "webp",
        }
    }

    /// The format a file's name asks for, if it does.
    fn of(path: &Path) -> Option<Self> {
        let extension = path.extension()?.to_str()?;
        Self::ALL
            .into_iter()
            .find(|f| extension.eq_ignore_ascii_case(f.extension()))
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Settings {
    pub pixels_per_cell: u32,
    pub format: Format,
    pub grid: bool,
    pub lighting: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            pixels_per_cell: 128,
            format: Format::Png,
            grid: false,
            lighting: true,
        }
    }
}

impl Settings {
    /// The picture's size, in pixels.
    pub fn size(&self, grid: &Grid) -> UVec2 {
        UVec2::new(grid.width, grid.height) * self.pixels_per_cell
    }

    /// The camera that frames the whole map at this size.
    pub fn camera(&self, grid: &Grid) -> Camera {
        Camera {
            center: grid.world_size() * 0.5,
            zoom: self.pixels_per_cell as f32 / grid.cell_size,
        }
    }

    pub fn view(&self) -> ViewOptions {
        ViewOptions {
            show_grid: self.grid,
            show_lighting: self.lighting,
            // Water holds still in pictures.
            time: 0.0,
        }
    }

    /// Why a map can't be exported like this, if it can't.
    pub fn problem(&self, grid: &Grid) -> Option<String> {
        let size = self.size(grid);
        if size.x as u64 * size.y as u64 > MAX_PIXELS {
            return Some("That's too big to export. Lower the pixels per cell.".to_owned());
        }
        if self.format == Format::WebP && size.max_element() > MAX_WEBP_SIDE {
            return Some(format!(
                "WebP images can't be over {MAX_WEBP_SIDE} pixels across. \
                 Use PNG, or lower the pixels per cell."
            ));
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

    /// The dialog's settings. `lit` is whether the map has lighting at all.
    pub fn ui(&mut self, ui: &mut egui::Ui, grid: &Grid, lit: bool) {
        egui::Grid::new("export").num_columns(2).show(ui, |ui| {
            ui.label("Pixels per cell");
            ui.add(
                egui::Slider::new(
                    &mut self.pixels_per_cell,
                    MIN_PIXELS_PER_CELL..=MAX_PIXELS_PER_CELL,
                )
                .logarithmic(true),
            );
            ui.end_row();
            ui.label("");
            ui.horizontal(|ui| {
                for preset in PRESETS {
                    let on = self.pixels_per_cell == preset;
                    if ui.selectable_label(on, preset.to_string()).clicked() {
                        self.pixels_per_cell = preset;
                    }
                }
            });
            ui.end_row();
            ui.label("Format");
            ui.horizontal(|ui| {
                for format in Format::ALL {
                    ui.selectable_value(&mut self.format, format, format.name());
                }
            });
            ui.end_row();
        });
        ui.checkbox(&mut self.grid, "Grid");
        let mut lighting = self.lighting && lit;
        let lighting_box = ui.add_enabled(lit, egui::Checkbox::new(&mut lighting, "Lighting"));
        if lighting_box.changed() {
            self.lighting = lighting;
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

/// Writes `image` to `path`, leaving nothing half-written there if it fails.
pub fn save(image: &RgbaImage, path: &Path, format: Format) -> Result<(), String> {
    let mut temporary = OsString::from(path);
    temporary.push(".tmp");
    let temporary = PathBuf::from(temporary);
    let written = write(image, &temporary, format)
        .and_then(|()| std::fs::rename(&temporary, path).map_err(|e| e.to_string()));
    if written.is_err() {
        // Nothing more can be done if this fails too.
        let _ = std::fs::remove_file(&temporary);
    }
    written.map_err(|e| format!("Exporting {}: {e}", path.display()))
}

fn write(image: &RgbaImage, path: &Path, format: Format) -> Result<(), String> {
    let file = std::fs::File::create(path).map_err(|e| e.to_string())?;
    let mut out = BufWriter::new(file);
    let (width, height) = image.dimensions();
    let color = ExtendedColorType::Rgba8;
    let encoded = match format {
        Format::Png => {
            PngEncoder::new_with_quality(&mut out, CompressionType::Default, FilterType::Adaptive)
                .write_image(image, width, height, color)
        }
        Format::WebP => {
            WebPEncoder::new_lossless(&mut out).write_image(image, width, height, color)
        }
    };
    encoded.map_err(|e| e.to_string())?;
    out.flush().map_err(|e| e.to_string())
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
    }

    #[test]
    fn saving_makes_a_readable_picture_and_no_leftovers() {
        let dir = std::env::temp_dir().join(format!("mappie-export-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let picture = RgbaImage::from_pixel(3, 2, image::Rgba([10, 20, 30, 255]));
        for format in Format::ALL {
            let path = dir.join(format!("map.{}", format.extension()));
            save(&picture, &path, format).unwrap();
            assert_eq!(image::open(&path).unwrap().to_rgba8(), picture);
        }
        let names = std::fs::read_dir(&dir).unwrap().count();
        assert_eq!(names, Format::ALL.len());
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
