//! The roof tool: cover that has no walls of its own, like a porch's, and
//! openings in what's covered, like a skylight or a courtyard.
//!
//! Drawing is the room tool's. Roofs aren't seen on the map, only what they
//! do to its light, so while the tool is out everything the sky can't reach
//! is hatched.

use eframe::egui::{self, Color32, Pos2, Stroke};
use glam::Vec2;
use mappie_doc::edit::{EditBuilder, Element};
use mappie_doc::{Document, Height, Level, Roof, RoofKind, roofs};

use crate::inspector;
use crate::line;
use crate::polygon::Polygon;
use crate::select::{Changed, Target};
use crate::theme;
use crate::tools::ToolState;
use crate::viewport::View;
use mappie_assets::AssetLibrary;

/// What's drawn for a roof and for an opening.
const ROOF: Color32 = Color32::from_rgb(255, 176, 72);
const OPENING: Color32 = Color32::from_rgb(120, 210, 255);
/// How far apart the hatching's lines are, in points along each axis.
const HATCH: f32 = 14.0;

pub(crate) const UNDO_KIND: &str = "Change roof kind";
pub(crate) const UNDO_HEIGHT: &str = "Edit roof height";

pub struct RoofTool {
    pub kind: RoofKind,
    pub height: Height,
    pub snap: bool,
    shape: Polygon,
    covered: Option<Covered>,
}

/// Where the sky can't reach, as it was worked out last.
struct Covered {
    /// `History::state` at the time.
    state: u64,
    /// Outlines and the edges of holes in them, in world space.
    rings: Vec<Vec<Vec2>>,
    /// Triangles filling them.
    points: Vec<Vec2>,
    indices: Vec<u32>,
}

impl Covered {
    fn of(doc: &Document, level: usize, state: u64) -> Self {
        let mut out = Self {
            state,
            rings: Vec::new(),
            points: Vec::new(),
            indices: Vec::new(),
        };
        for (outline, holes) in roofs::covered_areas(doc, level) {
            let holes_in: Vec<&[Vec2]> = holes.iter().map(Vec::as_slice).collect();
            let (points, indices) = mappie_render::mesh::triangles(&outline, &holes_in);
            let base = out.points.len() as u32;
            out.points.extend(points);
            out.indices.extend(indices.iter().map(|i| base + i));
            out.rings.push(outline);
            out.rings.extend(holes);
        }
        out
    }

    fn paint(&self, painter: &egui::Painter, view: &View) {
        let mut tint = egui::Mesh::default();
        for &p in &self.points {
            tint.colored_vertex(view.to_screen(p), ROOF.gamma_multiply(0.14));
        }
        tint.indices.clone_from(&self.indices);
        painter.add(tint);
        let line = Stroke::new(1.0, ROOF.gamma_multiply(0.55));
        // From the world's origin, so the lines stay put as the map's moved.
        let rings: Vec<Vec<Pos2>> = self
            .rings
            .iter()
            .map(|r| r.iter().map(|&p| view.to_screen(p)).collect())
            .collect();
        for ends in hatching(&rings, view.to_screen(Vec2::ZERO), view.rect) {
            painter.line_segment(ends, line);
        }
        for ring in rings {
            painter.add(egui::Shape::closed_line(ring, line));
        }
    }
}

/// Slanting lines across what's inside `rings` (even-odd), all a multiple
/// of [`HATCH`] from `origin`, leaving out any wholly outside `rect`.
fn hatching(rings: &[Vec<Pos2>], origin: Pos2, rect: egui::Rect) -> Vec<[Pos2; 2]> {
    // Each line is where x + y, from the origin, is the same all along.
    let sum = |p: Pos2| ((p.x - origin.x) + (p.y - origin.y)) / HATCH;
    let first = sum(rect.min).floor();
    let count = (sum(rect.max).ceil() - first).max(0.0) as usize + 1;
    // Where each crosses the rings, by x.
    let mut crossings: Vec<Vec<Pos2>> = vec![Vec::new(); count];
    for ring in rings {
        for (i, &a) in ring.iter().enumerate() {
            let b = ring[(i + 1) % ring.len()];
            let (from, to) = (sum(a) - first, sum(b) - first);
            let (low, high) = (from.min(to), from.max(to));
            let start = low.max(0.0).ceil();
            let end = high.min(count as f32);
            let mut k = start;
            while k < end {
                crossings[k as usize].push(a + (b - a) * ((k - from) / (to - from)));
                k += 1.0;
            }
        }
    }
    let mut out = Vec::new();
    for mut at in crossings {
        at.sort_by(|a, b| a.x.total_cmp(&b.x));
        out.extend(at.chunks_exact(2).map(|ends| [ends[0], ends[1]]));
    }
    out
}

impl Default for RoofTool {
    fn default() -> Self {
        Self {
            kind: RoofKind::Roof,
            height: Height::Full,
            snap: true,
            shape: Polygon::default(),
            covered: None,
        }
    }
}

/// What an opening or a roof is for.
pub(crate) fn about(kind: RoofKind) -> &'static str {
    match kind {
        RoofKind::Roof => {
            "Keeps the sun and sky off what's under it: a porch, a carport, a market \
             stall. Rooms closed in by walls have one already."
        }
        RoofKind::Opening => {
            "Lets the sun and sky in through this level's roofs, a room's own too: a \
             skylight, a courtyard, a ruin with its roof fallen in. Floors on the levels \
             above still cover what's under them."
        }
    }
}

/// Chooses what a roof is. `None` shows neither as chosen. Gives the choice
/// if it changed.
pub(crate) fn kind_ui(ui: &mut egui::Ui, current: Option<RoofKind>) -> Option<RoofKind> {
    let mut chosen = None;
    ui.horizontal(|ui| {
        for kind in RoofKind::ALL {
            let on = current == Some(kind);
            let r = ui.selectable_label(on, kind.name());
            let r = r.on_hover_text(about(kind));
            if r.clicked() && !on {
                chosen = Some(kind);
            }
        }
    });
    chosen
}

/// Chooses how high a roof is, as [`inspector::height_ui`] does.
pub(crate) fn height_ui(
    ui: &mut egui::Ui,
    id: &str,
    current: Option<Height>,
    usable: bool,
    wall_height: f32,
    label: egui::Id,
) -> Option<(Height, bool)> {
    let about = format!(
        "How high the roof is. Full is as high as the walls ({wall_height} cells, Global › \
         Lighting). The lower it is, the less sun and sky get in under its edges."
    );
    let off = "An opening goes through roofs of any height.";
    inspector::height_row(ui, id, current, usable, wall_height, label, &about, off)
}

impl ToolState for RoofTool {
    /// The roof is in the map only once it's finished.
    fn is_changing_map(&self) -> bool {
        false
    }

    fn cancel_drawing(&mut self) {
        self.shape.cancel();
    }

    /// What's covered was worked out for the level that was showing.
    fn forget_level(&mut self) {
        self.covered = None;
    }

    /// Roofs have no art.
    fn assets_changed(&mut self, _: &AssetLibrary) {}
}

impl RoofTool {
    /// A shape is being drawn.
    pub fn is_busy(&self) -> bool {
        self.shape.is_busy()
    }

    /// Sets the next roof or opening to be as `r` is.
    pub fn match_to(&mut self, r: &Roof) {
        self.kind = r.kind;
        self.height = r.height;
    }

    pub fn options_ui(&mut self, ui: &mut egui::Ui, wall_height: f32, level: &Level) {
        theme::section(ui, "Drawing");
        theme::form(ui, "roof options", |ui| {
            ui.label("Kind");
            if let Some(kind) = kind_ui(ui, Some(self.kind)) {
                self.kind = kind;
            }
            ui.end_row();
            if self.kind == RoofKind::Roof {
                let label = ui.label("Height");
                let height = Some(self.height);
                let chosen = height_ui(ui, "roof height", height, true, wall_height, label.id);
                if let Some((h, _)) = chosen {
                    self.height = h;
                }
                ui.end_row();
            }
        });
        ui.checkbox(&mut self.snap, "Snap to grid")
            .on_hover_text("Snap corners to half grid cells. Hold Ctrl to invert.");
        ui.add_space(4.0);
        ui.weak(about(self.kind));
        ui.add_space(4.0);
        ui.weak(
            "Roofs aren't drawn on the map, they only change its light. What's hatched is \
             covered: no sun or sky gets to it from straight above.",
        );
        if !mappie_doc::sun::needs_covered(level) {
            ui.add_space(4.0);
            ui.weak("This level has no sun or sky yet, so roofs make no difference: Global › Sun and moon.");
        }
    }

    /// Handles input over the map and draws what's covered and the shape
    /// being drawn.
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        response: &egui::Response,
        view: &View,
        panning: bool,
        t: &mut Target,
    ) -> Changed {
        let state = t.history.state();
        if self.covered.as_ref().is_none_or(|c| c.state != state) {
            self.covered = Some(Covered::of(t.doc, t.level, state));
        }
        let painter = ui.painter_at(view.rect);
        if let Some(covered) = &self.covered {
            covered.paint(&painter, view);
        }
        paint_outlines(&painter, view, t.doc.levels.get(t.level));
        let step = line::step(ui, self.snap, t.doc.grid.cell_size);
        let finished = self.shape.update(ui, response, view, panning, step);
        let color = color(self.kind);
        self.shape.paint(ui, response, view, panning, step, color);
        finished.map_or_else(Changed::default, |shape| self.build(t, shape))
    }

    /// Adds a roof or opening filling `outline` and selects it.
    fn build(&self, t: &mut Target, outline: Vec<Vec2>) -> Changed {
        if mappie_doc::geom::signed_area(&outline).abs() < 1.0 {
            return Changed::default();
        }
        let label = match self.kind {
            RoofKind::Roof => "Add roof",
            RoofKind::Opening => "Add opening",
        };
        let mut b = EditBuilder::new(t.doc, t.level, label);
        let placed = b.add(Element::Roof(Roof {
            id: 0,
            outline,
            holes: Vec::new(),
            kind: self.kind,
            height: self.height,
        }));
        let edit = b.finish();
        *t.selection = [placed].into_iter().collect();
        t.commit(edit)
    }
}

fn color(kind: RoofKind) -> Color32 {
    match kind {
        RoofKind::Roof => ROOF,
        RoofKind::Opening => OPENING,
    }
}

/// Dashed lines round the roofs and openings drawn on `level`, which can't
/// be seen otherwise.
pub(crate) fn paint_outlines(painter: &egui::Painter, view: &View, level: Option<&Level>) {
    let under = Stroke::new(3.0, Color32::from_black_alpha(120));
    for r in level.map_or(&[][..], |l| l.roofs.as_slice()) {
        let over = Stroke::new(1.5, color(r.kind));
        for ring in std::iter::once(&r.outline).chain(&r.holes) {
            let mut pts: Vec<Pos2> = ring.iter().map(|&p| view.to_screen(p)).collect();
            pts.extend(pts.first().copied());
            painter.add(egui::Shape::line(pts.clone(), under));
            painter.add(egui::Shape::dashed_line(&pts, over, 7.0, 5.0));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hatching_stays_inside_and_out_of_holes() {
        let square = |lo: f32, hi: f32| {
            [(lo, lo), (hi, lo), (hi, hi), (lo, hi)]
                .map(|(x, y)| Pos2::new(x, y))
                .to_vec()
        };
        let rings = [square(10.0, 210.0), square(60.0, 160.0)];
        let all = egui::Rect::from_min_max(Pos2::ZERO, Pos2::new(300.0, 300.0));
        let lines = hatching(&rings, Pos2::new(3.0, -7.0), all);
        assert!(lines.len() > 20, "{}", lines.len());
        let ring = |p: Pos2, lo: f32, hi: f32| {
            p.x > lo + 0.1 && p.x < hi - 0.1 && p.y > lo + 0.1 && p.y < hi - 0.1
        };
        for [a, b] in lines {
            let middle = a + (b - a) * 0.5;
            assert!(ring(middle, 10.0, 210.0), "{middle:?}");
            assert!(!ring(middle, 60.0, 160.0), "{middle:?}");
        }
        // Only what's on screen is worked out.
        let part = egui::Rect::from_min_max(Pos2::ZERO, Pos2::new(30.0, 30.0));
        assert!(hatching(&rings, Pos2::ZERO, part).len() < 8);
    }
}
