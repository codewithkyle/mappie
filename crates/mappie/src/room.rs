//! The room tool: draw rooms of floor tiles with walls around them.
//!
//! Drag for a rectangle, or click corner by corner and finish on the first
//! corner (or double-click, or Enter). Holding Alt when finishing cuts the
//! shape out instead. Corners snap to half cells; Ctrl inverts snapping.

use eframe::egui::{self, Color32, Sense};
use glam::Vec2;
use mappie_assets::AssetLibrary;
use mappie_doc::AssetPath;
use mappie_doc::edit::EditBuilder;
use mappie_doc::rooms::{self, RoomStyle, WallStyle};
use mappie_doc::{Color, Level, Tiles};

use crate::browser::{self, ROW};
use crate::line;
use crate::polygon::Polygon;
use crate::select::{ACCENT, Changed, Target};
use crate::theme::{self, icon};
use crate::thumbs::{Form, Thumbnails};
use crate::tint;
use crate::tools::ToolState;
use crate::viewport::View;

const FLOOR_TINT: &str = "Floor tint";
const WALL_TINT: &str = "Wall tint";

const CUT: Color32 = Color32::from_rgb(255, 96, 80);

/// A texture offered in a picker.
pub struct Asset {
    pub path: AssetPath,
    /// File name without extension, underscores as spaces.
    pub name: String,
    pub pack: String,
}

/// The textures the loaded packs provide for each tool, by name.
pub struct LineAssets {
    /// The floor tilesets alone: what the tools start with, and cave floors.
    pub tilesets: Vec<Asset>,
    pub walls: Vec<Asset>,
    pub paths: Vec<Asset>,
    /// What a room's floor or a pattern is filled with: the packs' patterns
    /// and the floor tilesets together.
    pub fills: Vec<Asset>,
}

/// The floor tilesets, wall textures, path textures and patterns the loaded
/// packs provide, by name.
pub fn line_assets(lib: &AssetLibrary) -> LineAssets {
    let (mut tilesets, mut walls, mut paths) = (Vec::new(), Vec::new(), Vec::new());
    let mut fills = Vec::new();
    for (path, pack) in lib.textures() {
        let pack = &lib.packs()[pack];
        let file = path.rsplit('/').next().unwrap_or(path);
        let stem = file.rsplit_once('.').map_or(file, |(s, _)| s);
        let asset = || Asset {
            path: path.to_owned(),
            name: stem.replace('_', " "),
            pack: pack.name().to_owned(),
        };
        // Smart tilesets aren't drawn yet, and walls' `_end` files are caps.
        if path.contains("/tilesets/simple/") {
            tilesets.push(asset());
        } else if path.contains("/textures/walls/") && !stem.to_lowercase().ends_with("_end") {
            walls.push(asset());
        } else if path.contains("/textures/paths/") {
            paths.push(asset());
        } else if path.contains("/textures/patterns/") {
            fills.push(asset());
        }
    }
    fills.extend(tilesets.iter().map(|a| Asset {
        path: a.path.clone(),
        name: a.name.clone(),
        pack: a.pack.clone(),
    }));
    for list in [&mut tilesets, &mut walls, &mut paths, &mut fills] {
        list.sort_by(|a, b| (&a.name, &a.pack).cmp(&(&b.name, &b.pack)));
    }
    LineAssets {
        tilesets,
        walls,
        paths,
        fills,
    }
}

pub struct RoomTool {
    pub tileset: AssetPath,
    pub wall: AssetPath,
    /// The floor's colour, if it's not to be the one it comes in.
    pub tint: Option<Color>,
    /// The same for the walls.
    pub wall_tint: Option<Color>,
    /// Build walls too; without them the tool lays floor only.
    pub walls: bool,
    pub snap: bool,
    /// Picker search text.
    tileset_query: String,
    wall_query: String,
    shape: Polygon,
}

impl Default for RoomTool {
    fn default() -> Self {
        Self {
            tileset: AssetPath::new(),
            wall: AssetPath::new(),
            tint: None,
            wall_tint: None,
            walls: true,
            snap: true,
            tileset_query: String::new(),
            wall_query: String::new(),
            shape: Polygon::default(),
        }
    }
}

impl ToolState for RoomTool {
    /// The room is in the map only once it's finished.
    fn is_changing_map(&self) -> bool {
        false
    }

    fn cancel_drawing(&mut self) {
        self.shape.cancel();
    }

    fn forget_level(&mut self) {}

    /// Defaults replace anything that's gone.
    fn assets_changed(&mut self, assets: &AssetLibrary) {
        for path in [&mut self.tileset, &mut self.wall] {
            if !assets.contains(path) {
                path.clear();
            }
        }
    }
}

impl RoomTool {
    #[cfg(test)]
    pub fn set_queries(&mut self, tileset: &str, wall: &str) {
        self.tileset_query = tileset.to_owned();
        self.wall_query = wall.to_owned();
    }

    /// A room is being drawn.
    pub fn is_busy(&self) -> bool {
        self.shape.is_busy()
    }

    /// Picks what to build with when nothing's chosen yet: more of the
    /// level's last room, or else the first floor tiles and the first wall.
    pub fn choose_defaults(&mut self, level: &Level, tilesets: &[Asset], walls: &[Asset]) {
        let last = rooms::last_style(level);
        if self.tileset.is_empty() {
            self.tileset = last
                .as_ref()
                .map(|s| s.tileset.clone())
                .or_else(|| tilesets.first().map(|a| a.path.clone()))
                .unwrap_or_default();
        }
        if self.wall.is_empty() {
            self.wall = last
                .and_then(|s| s.wall)
                .map(|w| w.texture)
                .or_else(|| walls.first().map(|a| a.path.clone()))
                .unwrap_or_default();
        }
    }

    /// Sets the next room to be as the one with the floor `t` on `level`
    /// is: without walls, if it has none.
    pub fn match_to(&mut self, level: &Level, t: &Tiles, assets: &AssetLibrary) {
        self.tileset = t.tileset.clone();
        self.tint = tint::chosen(assets, &t.tileset, t.color);
        let wall = level.walls.iter().find(|w| Some(w.id) == t.wall);
        self.walls = wall.is_some();
        if let Some(wall) = wall {
            self.wall = wall.texture.clone();
            self.wall_tint = tint::chosen(assets, &wall.texture, wall.color);
        }
    }

    fn style(&self, assets: &AssetLibrary) -> RoomStyle {
        let or_own = |color: Option<Color>, path: &str| match color {
            Some(c) => c,
            None => tint::own(assets, path),
        };
        RoomStyle {
            tileset: self.tileset.clone(),
            color: or_own(self.tint, &self.tileset),
            wall: self.walls.then(|| WallStyle {
                texture: self.wall.clone(),
                color: or_own(self.wall_tint, &self.wall),
            }),
        }
    }

    /// The floors and walls to build with, sharing the column.
    pub fn assets_ui(
        &mut self,
        ui: &mut egui::Ui,
        floors: &[Asset],
        walls: &[Asset],
        thumbs: &mut Thumbnails,
    ) {
        let height = ui.available_height();
        ui.strong("Floor");
        picker(
            ui,
            "tilesets",
            &mut self.tileset_query,
            floors,
            &mut self.tileset,
            Form::Thumb,
            thumbs,
            if self.walls { height * 0.55 } else { height },
        );
        if self.walls {
            ui.add_space(6.0);
            ui.strong("Walls");
            let rest = ui.available_height();
            picker(
                ui,
                "walls",
                &mut self.wall_query,
                walls,
                &mut self.wall,
                Form::Strip,
                thumbs,
                rest,
            );
        }
    }

    /// How rooms will be drawn.
    pub fn options_ui(&mut self, ui: &mut egui::Ui, assets: &AssetLibrary) {
        theme::section(ui, "Drawing");
        theme::form(ui, "room options", |ui| {
            let (floor, wall) = (Some(FLOOR_TINT), Some(WALL_TINT));
            tint::surface_row(ui, assets, &self.tileset, floor, &mut self.tint);
            if self.walls {
                tint::surface_row(ui, assets, &self.wall, wall, &mut self.wall_tint);
            }
        });
        ui.checkbox(&mut self.walls, "Build walls").on_hover_text(
            "Build a wall around the room. Off lays floor only and leaves walls alone.",
        );
        ui.checkbox(&mut self.snap, "Snap to grid")
            .on_hover_text("Snap corners to half grid cells. Hold Ctrl to invert.");
    }

    /// Handles input over the map and draws the room being drawn.
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        response: &egui::Response,
        view: &View,
        panning: bool,
        t: &mut Target,
        assets: &AssetLibrary,
    ) -> Changed {
        let cut = ui.input(|i| i.modifiers.alt);
        let step = line::step(ui, self.snap, t.doc.grid.cell_size);
        let finished = self.shape.update(ui, response, view, panning, step);
        let color = if cut { CUT } else { ACCENT };
        self.shape.paint(ui, response, view, panning, step, color);
        finished.map_or_else(Changed::default, |shape| self.build(t, &shape, cut, assets))
    }

    /// Builds the room `shape`, or cuts it out if `cut`, and selects the
    /// floor that's left.
    fn build(&self, t: &mut Target, shape: &[Vec2], cut: bool, assets: &AssetLibrary) -> Changed {
        let label = match (cut, self.walls) {
            (false, true) => "Add room",
            (false, false) => "Add floor",
            (true, true) => "Cut room",
            (true, false) => "Cut floor",
        };
        let mut b = EditBuilder::new(t.doc, t.level, label);
        let floors = if cut {
            rooms::cut(&mut b, shape, self.walls)
        } else {
            rooms::add(&mut b, shape, &self.style(assets))
        };
        let edit = b.finish();
        *t.selection = floors.into_iter().collect();
        t.commit(edit)
    }
}

/// A searchable browser of `assets` shown as `form`, choosing `selected`:
/// a grid of thumbnails, or a list of strips for textures too long for one.
#[allow(clippy::too_many_arguments)]
pub fn picker(
    ui: &mut egui::Ui,
    id: &str,
    query: &mut String,
    assets: &[Asset],
    selected: &mut AssetPath,
    form: Form,
    thumbs: &mut Thumbnails,
    height: f32,
) {
    let top = ui.cursor().top();
    if !selected.is_empty() {
        let current = assets.iter().find(|a| a.path == *selected);
        let name = current.map_or_else(|| file_name(selected), |a| a.name.clone());
        let response = browser::row(ui, selected, &name, form, thumbs, true, Sense::hover());
        let pack = current.map_or(selected.as_str(), |a| a.pack.as_str());
        up_close(ui, &response, selected, &name, pack, form, thumbs);
    }
    ui.add(
        egui::TextEdit::singleline(query)
            .id(search_id(id))
            .hint_text(format!("{} Search", icon::MAGNIFYING_GLASS))
            .desired_width(f32::INFINITY),
    );
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    let matches: Vec<&Asset> = assets
        .iter()
        .filter(|a| {
            // Nothing typed is the usual case, and this runs every frame.
            words.is_empty() || {
                let hay = format!("{} {}", a.name, a.pack).to_lowercase();
                words.iter().all(|w| hay.contains(w))
            }
        })
        .collect();
    let scroll = egui::ScrollArea::vertical()
        .id_salt(id)
        .auto_shrink([false, true])
        .max_height((top + height - ui.cursor().top()).max(ROW));
    let columns = browser::columns(ui);
    let mut chosen = None;
    let add = |ui: &mut egui::Ui, a: &&Asset| {
        let on = a.path == *selected;
        let response = match form {
            Form::Strip => browser::row(ui, &a.path, &a.name, form, thumbs, on, Sense::click()),
            _ => browser::cell(ui, &a.path, &a.name, form, thumbs, on),
        };
        up_close(ui, &response, &a.path, &a.name, &a.pack, form, thumbs);
        if response.clicked() {
            chosen = Some(a.path.clone());
        }
    };
    match form {
        Form::Strip => browser::list(ui, scroll, &matches, add),
        _ => browser::grid(ui, scroll, &matches, columns, add),
    }
    if let Some(chosen) = chosen {
        *selected = chosen;
    }
}

/// Shows the asset at `path` up close while `response` is hovered.
fn up_close(
    ui: &egui::Ui,
    response: &egui::Response,
    path: &str,
    name: &str,
    pack: &str,
    form: Form,
    thumbs: &mut Thumbnails,
) {
    let picture = browser::Picture::Asset {
        path,
        thumbs,
        form,
        measure: false,
    };
    browser::peek(ui, response, picture, |ui| {
        ui.strong(name);
        ui.weak(pack);
    });
}

/// The search box of the picker called `id`.
pub fn search_id(id: &str) -> egui::Id {
    egui::Id::unique(id).with("search")
}

pub fn file_name(path: &str) -> String {
    let file = path.rsplit('/').next().unwrap_or(path);
    file.rsplit_once('.')
        .map_or(file, |(s, _)| s)
        .replace('_', " ")
}
