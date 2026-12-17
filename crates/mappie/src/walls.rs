//! The wall tool: draw walls that aren't part of a room.

use eframe::egui::{self, CursorIcon};
use glam::Vec2;
use mappie_assets::AssetLibrary;
use mappie_doc::edit::{EditBuilder, Element};
use mappie_doc::{AssetPath, Blocks, Color, Level, Wall};

use crate::inspector::blocks_ui;
use crate::line::{self, Finished, Line};
use crate::room::{Asset, picker};
use crate::select::{Changed, Target};
use crate::theme;
use crate::thumbs::{Form, Thumbnails};
use crate::tint;
use crate::tools::ToolState;
use crate::viewport::View;

pub struct WallTool {
    pub texture: AssetPath,
    /// Its colour, if it's not to be the one it comes in.
    pub tint: Option<Color>,
    /// What the next wall blocks: glass walls block nothing.
    pub blocks: Blocks,
    pub snap: bool,
    /// Picker search text.
    query: String,
    line: Line,
}

impl Default for WallTool {
    fn default() -> Self {
        Self {
            texture: AssetPath::new(),
            tint: None,
            blocks: Blocks::LightAndVision,
            snap: true,
            query: String::new(),
            line: Line::default(),
        }
    }
}

impl ToolState for WallTool {
    /// The wall is in the map only once it's finished.
    fn is_changing_map(&self) -> bool {
        false
    }

    fn cancel_drawing(&mut self) {
        self.line.cancel();
    }

    fn forget_level(&mut self) {}

    /// A default replaces anything that's gone.
    fn assets_changed(&mut self, assets: &AssetLibrary) {
        if !assets.contains(&self.texture) {
            self.texture.clear();
        }
    }
}

impl WallTool {
    #[cfg(test)]
    pub fn set_query(&mut self, query: &str) {
        self.query = query.to_owned();
    }

    pub fn is_drawing(&self) -> bool {
        self.line.is_drawing()
    }

    /// Picks what to build with when nothing's chosen yet: more of the
    /// level's last wall, or else the first there is.
    pub fn choose_defaults(&mut self, level: &Level, walls: &[Asset]) {
        if self.texture.is_empty() {
            self.texture = level
                .walls
                .last()
                .map(|w| w.texture.clone())
                .or_else(|| walls.first().map(|a| a.path.clone()))
                .unwrap_or_default();
        }
    }

    /// Sets the next wall to be as `w` is.
    pub fn match_to(&mut self, w: &Wall, assets: &AssetLibrary) {
        self.texture = w.texture.clone();
        self.tint = tint::chosen(assets, &w.texture, w.color);
        self.blocks = w.blocks;
    }

    pub fn assets_ui(&mut self, ui: &mut egui::Ui, walls: &[Asset], thumbs: &mut Thumbnails) {
        let height = ui.available_height();
        picker(
            ui,
            "wall tool",
            &mut self.query,
            walls,
            &mut self.texture,
            Form::Strip,
            thumbs,
            height,
        );
    }

    pub fn options_ui(&mut self, ui: &mut egui::Ui, assets: &AssetLibrary) {
        theme::section(ui, "Drawing");
        theme::form(ui, "wall options", |ui| {
            tint::surface_row(ui, assets, &self.texture, None, &mut self.tint);
            let label = ui.label("Blocks");
            if let Some(b) = blocks_ui(ui, "wall tool blocks", Some(self.blocks), label.id) {
                self.blocks = b;
            }
            ui.end_row();
        });
        ui.checkbox(&mut self.snap, "Snap to grid")
            .on_hover_text("Snap points to half grid cells. Hold Ctrl to invert.");
    }

    /// Handles input over the map and draws the wall being drawn.
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        response: &egui::Response,
        view: &View,
        panning: bool,
        t: &mut Target,
        assets: &AssetLibrary,
    ) -> Changed {
        if self.texture.is_empty() {
            if response.hovered() {
                ui.ctx().set_cursor_icon(CursorIcon::NotAllowed);
            }
            return Changed::default();
        }
        let step = line::step(ui, self.snap, t.doc.grid.cell_size);
        let finished = self.line.update(ui, response, view, panning, step);
        self.line.paint(ui, response, view, panning, step);
        finished.map_or_else(Changed::default, |f| self.build(t, f, assets))
    }

    fn build(&self, t: &mut Target, line: Finished, assets: &AssetLibrary) -> Changed {
        let color = self
            .tint
            .unwrap_or_else(|| tint::own(assets, &self.texture));
        let mut wall = wall(&self.texture, color, line.points, line.closed);
        wall.blocks = self.blocks;
        let mut b = EditBuilder::new(t.doc, t.level, "Draw wall");
        let placed = b.add(Element::Wall(wall));
        let edit = b.finish();
        *t.selection = [placed].into_iter().collect();
        t.commit(edit)
    }
}

fn wall(texture: &str, color: Color, points: Vec<Vec2>, closed: bool) -> Wall {
    Wall {
        id: 0,
        points,
        closed,
        texture: texture.to_owned(),
        color,
        kind: 0,
        joint: 1,
        normalize_uv: true,
        shadow: false,
        blocks: mappie_doc::Blocks::LightAndVision,
        blocked_side: Default::default(),
    }
}
