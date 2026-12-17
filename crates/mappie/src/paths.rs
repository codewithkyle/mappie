//! The path tool: draw roads, fences, cliff edges and anything else that
//! runs along a line.

use eframe::egui::{self, Color32, CursorIcon, Key, Modifiers, Pos2};
use glam::Vec2;
use mappie_assets::AssetLibrary;
use mappie_doc::edit::{EditBuilder, Element};
use mappie_doc::{AssetPath, Level, PathElement, PathShadow, Transform};
use mappie_render::mesh::path_centerline;

use crate::inspector::path_shadow_rows;
use crate::line::{self, Finished, Line};
use crate::objects::{DEFAULT_LAYER, layer_row};
use crate::room::{Asset, picker};
use crate::select::{Changed, Target};
use crate::theme;
use crate::thumbs::{Form, Thumbnails};
use crate::tools::ToolState;
use crate::viewport::View;

/// The curve Dungeondraft's own paths use.
const SMOOTH: f32 = 1.0;

pub struct PathTool {
    /// What's drawn. Empty until one is chosen.
    pub texture: AssetPath,
    /// How wide to draw, or `None` for the art's own height.
    pub width: Option<f32>,
    pub layer: i32,
    /// Curve through the points instead of joining them straight.
    pub smooth: bool,
    /// Swap which side of the art faces which way.
    pub flipped: bool,
    /// The shade it throws on what's beneath it.
    pub shadow: Option<PathShadow>,
    pub snap: bool,
    /// Picker search text.
    query: String,
    line: Line,
}

impl Default for PathTool {
    fn default() -> Self {
        Self {
            texture: AssetPath::new(),
            width: None,
            layer: DEFAULT_LAYER,
            smooth: true,
            flipped: false,
            shadow: None,
            snap: false,
            query: String::new(),
            line: Line::default(),
        }
    }
}

impl ToolState for PathTool {
    /// The path is in the map only once it's finished.
    fn is_changing_map(&self) -> bool {
        false
    }

    fn cancel_drawing(&mut self) {
        self.line.cancel();
    }

    fn forget_level(&mut self) {}

    fn assets_changed(&mut self, assets: &AssetLibrary) {
        if !assets.contains(&self.texture) {
            self.texture.clear();
        }
    }
}

impl PathTool {
    #[cfg(test)]
    pub fn set_query(&mut self, query: &str) {
        self.query = query.to_owned();
    }

    pub fn is_drawing(&self) -> bool {
        self.line.is_drawing()
    }

    /// Sets the next path to be as `p` is. Its points run the way it was
    /// drawn already, so there's nothing to say whether it was flipped.
    pub fn match_to(&mut self, p: &PathElement) {
        self.texture = p.texture.clone();
        self.width = Some(p.width);
        self.layer = p.layer;
        self.smooth = p.smoothness > 0.0;
        self.shadow = p.shadow;
    }

    pub fn assets_ui(&mut self, ui: &mut egui::Ui, paths: &[Asset], thumbs: &mut Thumbnails) {
        let before = self.texture.clone();
        let height = ui.available_height();
        picker(
            ui,
            "path tool",
            &mut self.query,
            paths,
            &mut self.texture,
            Form::Strip,
            thumbs,
            height,
        );
        if self.texture != before {
            self.width = None;
        }
    }

    /// How the next path will be drawn.
    pub fn options_ui(
        &mut self,
        ui: &mut egui::Ui,
        level: &Level,
        cell: f32,
        thumbs: &mut Thumbnails,
    ) {
        theme::section(ui, "Drawing");
        let mut width = self.width_for(cell, thumbs);
        theme::form(ui, "path options", |ui| {
            ui.label("Width");
            let edit = egui::DragValue::new(&mut width)
                .speed(1.0)
                .range(1.0..=4096.0);
            if ui
                .add(edit)
                .on_hover_text("Starts at the art's own height.")
                .changed()
            {
                self.width = Some(width);
            }
            ui.end_row();
            layer_row(ui, &mut self.layer, level);
            path_shadow_rows(ui, std::slice::from_mut(&mut self.shadow));
        });
        ui.checkbox(&mut self.smooth, "Smooth")
            .on_hover_text("Curve through the points. Off joins them with straight lines.");
        ui.checkbox(&mut self.flipped, "Flipped")
            .on_hover_text("Swap which side of the art faces which way, like a cliff's top.");
        ui.checkbox(&mut self.snap, "Snap to grid")
            .on_hover_text("Snap points to half grid cells. Hold Ctrl to invert.");
    }

    fn width_for(&self, cell: f32, thumbs: &mut Thumbnails) -> f32 {
        let art = thumbs.preview(&self.texture).map(|(_, size)| size.y);
        self.width.or(art).unwrap_or(cell)
    }

    /// Handles input over the map and shows the path as it will land.
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        response: &egui::Response,
        view: &View,
        panning: bool,
        t: &mut Target,
        thumbs: &mut Thumbnails,
    ) -> Changed {
        if self.texture.is_empty() {
            if response.hovered() {
                ui.ctx().set_cursor_icon(CursorIcon::NotAllowed);
            }
            return Changed::default();
        }
        if !panning
            && !ui.ctx().egui_wants_keyboard_input()
            && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::F))
        {
            self.flipped ^= true;
        }
        let cell = t.doc.grid.cell_size;
        let step = line::step(ui, self.snap, cell);
        let width = self.width_for(cell, thumbs);
        let finished = self.line.update(ui, response, view, panning, step);
        let (points, closing) = self.line.preview(ui, view, step);
        if points.len() >= 2
            && let Some((texture, size)) = thumbs.preview(&self.texture)
        {
            let path = self.element(points, closing, width);
            let repeat = size.x * width / size.y;
            ribbon(ui, view, texture.id(), &path, repeat);
        }
        self.line.paint(ui, response, view, panning, step);
        finished.map_or_else(Changed::default, |f| self.build(t, f, width))
    }

    /// The path through `points`, which are in world space.
    fn element(&self, mut points: Vec<Vec2>, closed: bool, width: f32) -> PathElement {
        if self.flipped {
            points.reverse();
        }
        let position = points.first().copied().unwrap_or_default();
        for p in &mut points {
            *p -= position;
        }
        PathElement {
            shadow: self.shadow,
            glow: Default::default(),
            id: 0,
            transform: Transform {
                position,
                ..Transform::default()
            },
            points,
            closed,
            smoothness: if self.smooth { SMOOTH } else { 0.0 },
            texture: self.texture.clone(),
            width,
            layer: self.layer,
            fade_in: false,
            fade_out: false,
            grow: false,
            shrink: false,
            blocks: mappie_doc::Blocks::None,
            blocked_side: Default::default(),
            height: Default::default(),
        }
    }

    fn build(&self, t: &mut Target, line: Finished, width: f32) -> Changed {
        let path = self.element(line.points, line.closed, width);
        let mut b = EditBuilder::new(t.doc, t.level, "Draw path");
        let placed = b.add(Element::Path(path));
        let edit = b.finish();
        *t.selection = [placed].into_iter().collect();
        t.commit(edit)
    }
}

/// Part of a segment, from `from` to `to` (0..1 along it), and how far
/// through one repeat of the art it starts and ends.
struct Piece {
    from: f32,
    to: f32,
    u: f32,
    u_end: f32,
}

/// Cuts a segment of `length`, starting `along` the path, at each repeat of
/// the art: previews don't wrap on their own.
fn pieces(along: f32, length: f32, repeat: f32) -> Vec<Piece> {
    let mut pieces = Vec::new();
    let mut from = 0.0_f32;
    while from < 1.0 {
        let s = along + from * length;
        let boundary = ((s / repeat).floor() + 1.0) * repeat;
        let to = ((boundary - along) / length).max(from + 1e-3).min(1.0);
        let u = (s / repeat).fract();
        let u_end = (u + (to - from) * length / repeat).min(1.0);
        pieces.push(Piece { from, to, u, u_end });
        from = to;
    }
    pieces
}

/// The path, see-through, with its art running along it. `repeat` is how far
/// along the path the art takes to repeat.
fn ribbon(ui: &egui::Ui, view: &View, texture: egui::TextureId, path: &PathElement, repeat: f32) {
    let mut pts = path_centerline(path);
    if path.closed {
        pts.extend(pts.first().copied());
    }
    pts.dedup_by(|a, b| a.distance_squared(*b) < 1e-6);
    let n = pts.len();
    if n < 2 {
        return;
    }
    let half = path.width * 0.5;
    let side = |i: usize| (pts[(i + 1).min(n - 1)] - pts[i.saturating_sub(1)]).normalize_or_zero();
    let side = |i: usize| side(i).perp() * half;
    let tint = Color32::from_white_alpha(190);
    let mut mesh = egui::Mesh::with_texture(texture);
    let mut vertex = |p: Vec2, u: f32, v: f32| {
        let at = view.to_screen(p);
        mesh.vertices.push(egui::epaint::Vertex {
            pos: at,
            uv: Pos2::new(u, v),
            color: tint,
        });
    };
    let mut quads = 0;
    let mut along = 0.0;
    for i in 0..n - 1 {
        let (a, b) = (pts[i], pts[i + 1]);
        let (sa, sb) = (side(i), side(i + 1));
        let length = a.distance(b);
        for piece in pieces(along, length, repeat) {
            for (t, u) in [(piece.from, piece.u), (piece.to, piece.u_end)] {
                let center = a.lerp(b, t);
                let offset = sa.lerp(sb, t);
                vertex(center - offset, u, 0.0);
                vertex(center + offset, u, 1.0);
            }
            quads += 1;
        }
        along += length;
    }
    for q in 0..quads {
        let base = q * 4;
        mesh.add_triangle(base, base + 1, base + 2);
        mesh.add_triangle(base + 1, base + 3, base + 2);
    }
    ui.painter_at(view.rect).add(mesh);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_segment_is_cut_at_each_repeat() {
        let cut = pieces(0.0, 250.0, 100.0);
        let ends: Vec<f32> = cut.iter().map(|p| p.to).collect();
        assert_eq!(ends, [0.4, 0.8, 1.0]);
        assert!(cut.iter().all(|p| (0.0..=1.0).contains(&p.u_end)));
    }

    /// A repeat ending just short of the segment's end leaves almost
    /// nothing after it.
    #[test]
    fn a_repeat_ending_right_at_a_segments_end_is_fine() {
        let cut = pieces(0.0, 1000.0, 999.5);
        assert_eq!(cut.last().unwrap().to, 1.0);
    }

    #[test]
    fn every_segment_is_covered_end_to_end() {
        for along in [0.0, 0.3, 511.7, 3839.99, 100_000.0] {
            for length in [0.002, 0.5, 13.0, 512.0, 3840.0, 20_000.0] {
                for repeat in [1.0, 97.3, 512.0, 3840.0] {
                    let cut = pieces(along, length, repeat);
                    assert_eq!(cut[0].from, 0.0);
                    assert_eq!(cut.last().unwrap().to, 1.0);
                    assert!(cut.windows(2).all(|w| w[0].to == w[1].from));
                }
            }
        }
    }
}
