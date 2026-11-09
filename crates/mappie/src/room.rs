//! The room tool: draw rooms of floor tiles with walls around them.
//!
//! Drag for a rectangle, or click corner by corner and finish on the first
//! corner (or double-click, or Enter). Holding Alt when finishing cuts the
//! shape out instead. Corners snap to half cells; Ctrl inverts snapping.

use eframe::egui::{self, Color32, CursorIcon, Key, Modifiers, PointerButton, Pos2, Sense, Stroke};
use glam::Vec2;
use mappie_assets::AssetLibrary;
use mappie_doc::AssetPath;
use mappie_doc::edit::EditBuilder;
use mappie_doc::rooms::{self, RoomStyle, WallStyle};
use mappie_doc::{Color, Level};

use crate::browser::{self, ROW};
use crate::select::{ACCENT, Changed, HANDLE_GRAB, HANDLE_RADIUS, Target};
use crate::theme::{self, icon};
use crate::thumbs::{Form, Thumbnails};
use crate::viewport::View;

const CUT: Color32 = Color32::from_rgb(255, 96, 80);

/// A texture offered in a picker.
pub struct Asset {
    pub path: AssetPath,
    /// File name without extension, underscores as spaces.
    pub name: String,
    pub pack: String,
}

/// The floor tilesets, wall textures and path textures the loaded packs
/// provide, by name.
pub fn line_assets(lib: &AssetLibrary) -> (Vec<Asset>, Vec<Asset>, Vec<Asset>) {
    let (mut tilesets, mut walls, mut paths) = (Vec::new(), Vec::new(), Vec::new());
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
        }
    }
    for list in [&mut tilesets, &mut walls, &mut paths] {
        list.sort_by(|a, b| (&a.name, &a.pack).cmp(&(&b.name, &b.pack)));
    }
    (tilesets, walls, paths)
}

pub struct RoomTool {
    pub tileset: AssetPath,
    pub wall: AssetPath,
    /// Build walls too; without them the tool lays floor only.
    pub walls: bool,
    pub snap: bool,
    /// Picker search text.
    tileset_query: String,
    wall_query: String,
    /// Corners placed so far.
    corners: Vec<Vec2>,
    /// Where a rectangle drag started.
    drag: Option<Vec2>,
}

impl Default for RoomTool {
    fn default() -> Self {
        Self {
            tileset: AssetPath::new(),
            wall: AssetPath::new(),
            walls: true,
            snap: true,
            tileset_query: String::new(),
            wall_query: String::new(),
            corners: Vec::new(),
            drag: None,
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
        self.drag.is_some() || !self.corners.is_empty()
    }

    pub fn cancel(&mut self) {
        self.drag = None;
        self.corners.clear();
    }

    /// Picks what to build with when nothing's chosen yet: more of the
    /// level's last room, or else the first of each.
    /// The asset packs changed; defaults replace anything that's gone.
    pub fn assets_changed(&mut self, assets: &AssetLibrary) {
        for path in [&mut self.tileset, &mut self.wall] {
            if !assets.contains(path) {
                path.clear();
            }
        }
    }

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

    fn style(&self) -> RoomStyle {
        RoomStyle {
            tileset: self.tileset.clone(),
            color: Color::WHITE,
            wall: self.walls.then(|| WallStyle {
                texture: self.wall.clone(),
                color: Color::WHITE,
            }),
        }
    }

    /// The floors and walls to build with, sharing the column.
    pub fn assets_ui(
        &mut self,
        ui: &mut egui::Ui,
        tilesets: &[Asset],
        walls: &[Asset],
        thumbs: &mut Thumbnails,
    ) {
        let height = ui.available_height();
        ui.strong("Floor");
        picker(
            ui,
            "tilesets",
            &mut self.tileset_query,
            tilesets,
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
    pub fn options_ui(&mut self, ui: &mut egui::Ui) {
        theme::section(ui, "Drawing");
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
    ) -> Changed {
        let mut changed = Changed::default();
        let modifiers = ui.input(|i| i.modifiers);
        let step = t.doc.grid.cell_size * 0.5;
        let snapping = self.snap != modifiers.command;
        let snap = |p: Vec2| {
            if snapping {
                (p / step).round() * step
            } else {
                p
            }
        };
        let pointer = ui.input(|i| i.pointer.latest_pos());
        let at = pointer.map(|p| snap(view.to_world(p)));
        // Close enough to the first corner to finish there.
        let closing = |corners: &[Vec2], p: Option<Pos2>| {
            corners.len() >= 3
                && p.is_some_and(|p| view.to_screen(corners[0]).distance(p) <= HANDLE_GRAB)
        };

        if !panning && !ui.ctx().egui_wants_keyboard_input() {
            let key = |k: Key| ui.input_mut(|i| i.consume_key(Modifiers::NONE, k));
            if self.is_busy() && key(Key::Escape) {
                self.cancel();
            }
            if key(Key::Backspace) {
                self.corners.pop();
            }
            if self.corners.len() >= 3 && ui.input(|i| i.key_pressed(Key::Enter)) {
                let corners = std::mem::take(&mut self.corners);
                changed.merge(self.build(t, &corners, modifiers.alt));
            }
        }

        if let Some(start) = self.drag {
            if !response.dragged_by(PointerButton::Primary) {
                self.drag = None;
                if let Some(end) = at {
                    let (lo, hi) = (start.min(end), start.max(end));
                    if (hi - lo).min_element() > 0.0 {
                        let rect = [lo, Vec2::new(hi.x, lo.y), hi, Vec2::new(lo.x, hi.y)];
                        changed.merge(self.build(t, &rect, modifiers.alt));
                    }
                }
            }
        } else if !panning
            && self.corners.is_empty()
            && response.drag_started_by(PointerButton::Primary)
        {
            let origin = ui.input(|i| i.pointer.press_origin()).or(pointer);
            self.drag = origin.map(|p| snap(view.to_world(p)));
        } else if !panning
            && response.clicked_by(PointerButton::Primary)
            && let Some(p) = response.interact_pointer_pos()
        {
            // egui counts any two quick clicks as a double-click, so only
            // one on the corner just placed finishes.
            let on_last = self
                .corners
                .last()
                .is_some_and(|&c| view.to_screen(c).distance(p) <= HANDLE_GRAB);
            let finish = closing(&self.corners, Some(p))
                || (response.double_clicked() && on_last && self.corners.len() >= 3);
            if finish {
                let corners = std::mem::take(&mut self.corners);
                changed.merge(self.build(t, &corners, modifiers.alt));
            } else {
                let corner = snap(view.to_world(p));
                if self.corners.last() != Some(&corner) {
                    self.corners.push(corner);
                }
            }
        }

        if response.hovered() && !panning {
            ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
        }

        // Overlay.
        let painter = ui.painter_at(view.rect);
        let color = if modifiers.alt { CUT } else { ACCENT };
        let stroke = Stroke::new(1.5, color);
        let screen = |p: Vec2| view.to_screen(p);
        if let (Some(start), Some(end)) = (self.drag, at) {
            let rect = egui::Rect::from_two_pos(screen(start), screen(end));
            painter.rect(
                rect,
                0.0,
                color.gamma_multiply(0.2),
                stroke,
                egui::StrokeKind::Middle,
            );
        } else if !self.corners.is_empty() {
            let mut line: Vec<Pos2> = self.corners.iter().map(|&p| screen(p)).collect();
            let finishing = closing(&self.corners, pointer);
            if let Some(p) = at.filter(|_| !finishing) {
                line.push(screen(p));
            }
            if line.len() >= 3 {
                // Where the room will close.
                let back = [*line.last().unwrap(), line[0]];
                painter.line_segment(back, Stroke::new(1.0, color.gamma_multiply(0.5)));
            }
            painter.add(egui::Shape::line(line, stroke));
            for (i, &c) in self.corners.iter().enumerate() {
                let fill = if i == 0 && finishing {
                    color
                } else {
                    Color32::WHITE
                };
                painter.circle(screen(c), HANDLE_RADIUS, fill, Stroke::new(1.0, color));
            }
        }
        if let Some(p) = at.filter(|_| response.hovered() && !panning) {
            painter.circle_stroke(screen(p), 3.0, stroke);
        }
        changed
    }

    /// Builds the room `shape`, or cuts it out if `cut`, and selects the
    /// floor that's left.
    fn build(&self, t: &mut Target, shape: &[Vec2], cut: bool) -> Changed {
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
            rooms::add(&mut b, shape, &self.style())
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
        browser::row(ui, selected, &name, form, thumbs, true, Sense::hover())
            .on_hover_text(current.map_or(selected.as_str(), |a| a.pack.as_str()));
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
            let hay = format!("{} {}", a.name, a.pack).to_lowercase();
            words.iter().all(|w| hay.contains(w))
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
        if response
            .on_hover_ui(|ui| {
                ui.strong(&a.name);
                ui.weak(&a.pack);
            })
            .clicked()
        {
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
