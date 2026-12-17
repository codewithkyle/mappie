//! The pattern tool: fill a shape with one of the packs' patterns or floor
//! tiles, as a pattern that can be moved, reshaped and given other art
//! later, apart from any room.
//!
//! Drawing is the room tool's: drag for a rectangle, or click corners and
//! finish on the first one. The tiles are cut along the shape's edges,
//! whatever their angle.

use eframe::egui;
use glam::Vec2;
use mappie_assets::AssetLibrary;
use mappie_doc::edit::{EditBuilder, Element};
use mappie_doc::{AssetPath, Color, Level, Pattern, Transform};

use crate::line;
use crate::objects::{DEFAULT_LAYER, layer_row};
use crate::polygon::Polygon;
use crate::room::{Asset, picker};
use crate::select::{ACCENT, Changed, Target};
use crate::theme;
use crate::thumbs::{Form, Thumbnails};
use crate::tint;
use crate::tools::ToolState;
use crate::viewport::View;

pub struct PatternTool {
    /// The pattern or floor tiles to fill with.
    pub tileset: AssetPath,
    /// Its colour, if it's not to be the one it comes in.
    pub tint: Option<Color>,
    pub layer: i32,
    pub snap: bool,
    /// Picker search text.
    query: String,
    shape: Polygon,
}

impl Default for PatternTool {
    fn default() -> Self {
        Self {
            tileset: AssetPath::new(),
            tint: None,
            layer: DEFAULT_LAYER,
            snap: true,
            query: String::new(),
            shape: Polygon::default(),
        }
    }
}

impl ToolState for PatternTool {
    /// The shape is in the map only once it's finished.
    fn is_changing_map(&self) -> bool {
        false
    }

    fn cancel_drawing(&mut self) {
        self.shape.cancel();
    }

    fn forget_level(&mut self) {}

    fn assets_changed(&mut self, assets: &AssetLibrary) {
        if !assets.contains(&self.tileset) {
            self.tileset.clear();
        }
    }
}

impl PatternTool {
    #[cfg(test)]
    pub fn set_query(&mut self, query: &str) {
        self.query = query.to_owned();
    }

    /// A shape is being drawn.
    pub fn is_busy(&self) -> bool {
        self.shape.is_busy()
    }

    /// Picks art when none is chosen yet: the level's last pattern's, if
    /// it's on offer, or else the first floor tiles there are.
    pub fn choose_defaults(&mut self, level: &Level, offered: &[Asset], tilesets: &[Asset]) {
        if self.tileset.is_empty() {
            let last = level
                .patterns
                .last()
                .filter(|p| offered.iter().any(|a| a.path == p.texture));
            self.tileset = last
                .map(|p| p.texture.clone())
                .or_else(|| tilesets.first().map(|a| a.path.clone()))
                .unwrap_or_default();
        }
    }

    /// Sets the next pattern to be as `p` is.
    pub fn match_to(&mut self, p: &Pattern, assets: &AssetLibrary) {
        self.tileset = p.texture.clone();
        self.tint = tint::chosen(assets, &p.texture, p.color);
        self.layer = p.layer;
    }

    pub fn assets_ui(&mut self, ui: &mut egui::Ui, offered: &[Asset], thumbs: &mut Thumbnails) {
        let height = ui.available_height();
        picker(
            ui,
            "pattern tool",
            &mut self.query,
            offered,
            &mut self.tileset,
            Form::Thumb,
            thumbs,
            height,
        );
    }

    /// How the next pattern will be drawn.
    pub fn options_ui(&mut self, ui: &mut egui::Ui, level: &Level, assets: &AssetLibrary) {
        theme::section(ui, "Drawing");
        theme::form(ui, "pattern options", |ui| {
            tint::surface_row(ui, assets, &self.tileset, None, &mut self.tint);
            layer_row(ui, &mut self.layer, level);
        });
        ui.checkbox(&mut self.snap, "Snap to grid")
            .on_hover_text("Snap corners to half grid cells. Hold Ctrl to invert.");
    }

    /// Handles input over the map and draws the shape being drawn.
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        response: &egui::Response,
        view: &View,
        panning: bool,
        t: &mut Target,
        assets: &AssetLibrary,
    ) -> Changed {
        if self.tileset.is_empty() {
            if response.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::NotAllowed);
            }
            return Changed::default();
        }
        let step = line::step(ui, self.snap, t.doc.grid.cell_size);
        let finished = self.shape.update(ui, response, view, panning, step);
        self.shape.paint(ui, response, view, panning, step, ACCENT);
        finished.map_or_else(Changed::default, |shape| self.build(t, shape, assets))
    }

    /// Adds a pattern filling `shape` and selects it.
    fn build(&self, t: &mut Target, shape: Vec<Vec2>, assets: &AssetLibrary) -> Changed {
        let Some(mut pattern) = pattern(&self.tileset, self.layer, shape) else {
            return Changed::default();
        };
        let own = || tint::own(assets, &self.tileset);
        pattern.color = self.tint.unwrap_or_else(own);
        let mut b = EditBuilder::new(t.doc, t.level, "Add pattern");
        let placed = b.add(Element::Pattern(pattern));
        let edit = b.finish();
        *t.selection = [placed].into_iter().collect();
        t.commit(edit)
    }
}

/// A pattern of `texture` filling `shape` (world space), or `None` if the
/// shape has no area. Its tiles are laid from the world's origin, like a
/// room's floor, so the two line up.
pub fn pattern(texture: &str, layer: i32, shape: Vec<Vec2>) -> Option<Pattern> {
    if mappie_doc::geom::signed_area(&shape).abs() < 1.0 {
        return None;
    }
    Some(Pattern {
        glow: Default::default(),
        id: 0,
        transform: Transform::default(),
        shape_rotation: 0.0,
        points: shape,
        layer,
        color: Color::WHITE,
        outline: false,
        texture: texture.to_owned(),
    })
}

/// Signed area of a polygon (shoelace).
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pattern_needs_an_area() {
        let line = vec![Vec2::ZERO, Vec2::new(256.0, 0.0), Vec2::new(512.0, 0.0)];
        assert!(pattern("stone", 100, line).is_none());
        let triangle = vec![Vec2::ZERO, Vec2::new(256.0, 0.0), Vec2::new(0.0, 256.0)];
        let p = pattern("stone", 100, triangle.clone()).unwrap();
        assert_eq!(p.outline(), triangle);
        assert_eq!(p.texture, "stone");
        assert_eq!(p.transform.position, Vec2::ZERO);
    }
}
