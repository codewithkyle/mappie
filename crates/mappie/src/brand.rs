//! Mappie's own pictures: the mascot, the name as it's drawn, and the icon.
//! They're made from the images in `assets` by `assets/make-app-art.sh`.

use std::sync::LazyLock;

use eframe::egui::emath::GuiRounding;
use eframe::egui::{self, Color32, ColorImage, Response, Sense, TextureHandle, TextureOptions, Ui};
use image::RgbaImage;
use image::imageops::{self, FilterType};

const ICON: &[u8] = include_bytes!("../art/icon.png");

static MASCOT: LazyLock<RgbaImage> =
    LazyLock::new(|| premultiplied(include_bytes!("../art/mascot.png")));
static WORDMARK: LazyLock<RgbaImage> =
    LazyLock::new(|| premultiplied(include_bytes!("../art/wordmark.png")));

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Picture {
    Mascot,
    Wordmark,
}

impl Picture {
    fn pixels(self) -> &'static RgbaImage {
        match self {
            Self::Mascot => &MASCOT,
            Self::Wordmark => &WORDMARK,
        }
    }
}

/// The icon for the window and the taskbar.
pub fn icon() -> egui::IconData {
    let image = decode(ICON);
    egui::IconData {
        width: image.width(),
        height: image.height(),
        rgba: image.into_raw(),
    }
}

/// Shows the mascot, `height` tall.
pub fn mascot(ui: &mut Ui, height: f32) -> Response {
    show(ui, Picture::Mascot, height)
}

/// Shows the name as it's drawn in the logo, `height` tall.
pub fn wordmark(ui: &mut Ui, height: f32) -> Response {
    show(ui, Picture::Wordmark, height)
}

/// What Mappie is and which version. Returns whether it should stay open.
pub fn about(ctx: &egui::Context) -> bool {
    let mut open = true;
    egui::Modal::new(egui::Id::unique("about")).show(ctx, |ui| {
        ui.set_width(300.0);
        ui.vertical_centered(|ui| {
            ui.add_space(8.0);
            mascot(ui, 190.0);
            ui.add_space(6.0);
            wordmark(ui, 56.0);
            ui.add_space(12.0);
            ui.label("A map editor that gets along with Dungeondraft");
            ui.weak(concat!("Version ", env!("CARGO_PKG_VERSION")));
            ui.add_space(14.0);
            let escape = ui.input(|i| i.key_pressed(egui::Key::Escape));
            if ui.button("Close").clicked() || escape {
                open = false;
            }
        });
    });
    open
}

fn decode(png: &[u8]) -> RgbaImage {
    image::load_from_memory(png)
        .expect("the built-in pictures are good PNGs")
        .into_rgba8()
}

/// A picture with its colours multiplied by how solid they are, so that
/// see-through pixels don't darken its edges when it's made smaller.
fn premultiplied(png: &[u8]) -> RgbaImage {
    let mut image = decode(png);
    for pixel in image.pixels_mut() {
        let [r, g, b, a] = pixel.0;
        pixel.0 = Color32::from_rgba_unmultiplied(r, g, b, a).to_array();
    }
    image
}

/// Shows a picture at exactly the screen's pixels. Drawn from a texture much
/// bigger than it's shown, its outlines would be jagged.
fn show(ui: &mut Ui, picture: Picture, height: f32) -> Response {
    let source = picture.pixels();
    let scale = ui.pixels_per_point();
    let tall = ((height * scale).round() as u32).clamp(1, source.height());
    let wide = (tall as f32 * source.width() as f32 / source.height() as f32).round() as u32;
    let size = [wide.max(1), tall];

    // One for each place it's shown, replaced when its size there changes.
    let id = ui.scope_id().with(picture);
    let cached: Option<([u32; 2], TextureHandle)> = ui.data(|d| d.get_temp(id));
    let texture = match cached {
        Some((made, texture)) if made == size => texture,
        _ => {
            let small = imageops::resize(source, size[0], size[1], FilterType::CatmullRom);
            let image = ColorImage::from_rgba_premultiplied(size.map(|n| n as usize), &small);
            let name = format!("{picture:?}");
            let texture = ui.ctx().load_texture(name, image, TextureOptions::LINEAR);
            ui.data_mut(|d| d.insert_temp(id, (size, texture.clone())));
            texture
        }
    };

    let points = egui::vec2(height * wide as f32 / tall as f32, height);
    let (rect, response) = ui.allocate_exact_size(points, Sense::hover());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, "Mappie"));
    let corner = rect.min.round_to_pixels(scale);
    let rect = egui::Rect::from_min_size(corner, texture.size_vec2() / scale);
    let whole = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
    ui.painter()
        .image(texture.id(), rect, whole, Color32::WHITE);
    response
}

/// How tall the mascot and the name can be on the welcome screen when
/// there's `spare` height for both: no taller than looks right, and neither
/// when they'd be too small to be worth showing.
pub fn welcome_sizes(spare: f32) -> Option<(f32, f32)> {
    let mascot = ((spare * 0.72).min(230.0) / 4.0).floor() * 4.0;
    (mascot >= 80.0).then(|| (mascot, (mascot * 0.3).round()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pictures_load() {
        let icon = icon();
        assert_eq!((icon.width, icon.height), (256, 256));
        assert_eq!(icon.rgba.len(), 256 * 256 * 4);
        for picture in [Picture::Mascot, Picture::Wordmark] {
            let pixels = picture.pixels();
            assert!(pixels.pixels().any(|p| p.0[3] == 0), "{picture:?}");
            assert!(pixels.pixels().any(|p| p.0[3] == 255), "{picture:?}");
        }
    }

    #[test]
    fn the_welcome_pictures_fit_or_go() {
        assert_eq!(welcome_sizes(40.0), None);
        for spare in [120.0, 200.0, 350.0, 2000.0] {
            let (mascot, name) = welcome_sizes(spare).unwrap();
            assert!(mascot + name <= spare, "{spare}");
            assert!(mascot <= 230.0);
        }
    }
}
