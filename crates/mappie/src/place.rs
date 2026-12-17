//! Placing copied elements: a paste or a prefab follows the mouse, see-through,
//! until it's clicked down.

use eframe::egui::{self, Color32, CursorIcon, Key, Modifiers, PointerButton, Pos2, Rect, Stroke};
use glam::Vec2;
use mappie_doc::clip::Clip;
use mappie_doc::edit::{Element, Kind, Similarity};
use mappie_doc::{Color, ElementId};
use mappie_render::mesh::path_centerline;

use crate::objects::Wheel;
use crate::select::{ACCENT, Changed, Target};
use crate::thumbs::Thumbnails;
use crate::viewport::View;

/// How see-through what's about to be placed is.
const SEE_THROUGH: Color32 = Color32::from_rgba_premultiplied(170, 170, 170, 170);

/// A paste following the mouse until it's clicked down.
pub struct Pasting {
    pub clip: Clip,
    pub placer: Placer,
}

/// How a paste is put down.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasteMode {
    /// Follows the mouse if it's over the map, otherwise goes back where
    /// it was copied from.
    AtMouse,
    /// Follows the mouse until clicked.
    Follow,
    /// Goes back where it was copied from at once.
    InPlace,
}

/// Pastes `clip` with `place` as one undo step, selecting what it added,
/// as the select tool would have it: a room's wall and the doors in a
/// wall go along with what owns them, so they're left out.
pub fn paste(t: &mut Target, clip: &Clip, place: &Similarity, label: &str) -> Changed {
    let edit = clip.paste(t.doc, t.level, place, label);
    let added = edit.touched(true);
    let level = &t.doc.levels[t.level];
    let elements: Vec<Element> = added.iter().filter_map(|&r| level.element(r)).collect();
    let owned: Vec<ElementId> = elements
        .iter()
        .filter_map(|e| match e {
            Element::Tiles(f) => f.wall,
            _ => None,
        })
        .collect();
    let walls: Vec<ElementId> = elements
        .iter()
        .filter(|e| e.kind() == Kind::Wall)
        .map(Element::id)
        .collect();
    *t.selection = elements
        .iter()
        .filter(|e| match e {
            Element::Wall(w) => !owned.contains(&w.id),
            Element::Portal(p) => !p.wall.is_some_and(|at| walls.contains(&at.wall)),
            _ => true,
        })
        .map(Element::reference)
        .collect();
    t.commit(edit)
}

/// How a clip will be put down: its turn and size, and whether it snaps.
pub struct Placer {
    /// Radians, clockwise.
    pub rotation: f32,
    pub scale: f32,
    /// Snap to the grid: whole cells if there's floor in it, so its tiles
    /// stay on the grid, otherwise half cells. Moving with Ctrl held inverts it.
    pub snap: bool,
    wheel: Wheel,
}

impl Default for Placer {
    fn default() -> Self {
        Self {
            rotation: 0.0,
            scale: 1.0,
            snap: true,
            wheel: Wheel::default(),
        }
    }
}

impl Placer {
    /// Takes this frame's Ctrl/Alt wheel notches before the map zooms with
    /// them. Returns whether the map must leave the wheel alone.
    pub fn claim_wheel(&mut self, ui: &egui::Ui) -> bool {
        self.wheel.claim(ui, Wheel::takes)
    }

    /// Where `clip`'s anchor goes with the pointer at `p`.
    fn at(&self, clip: &Clip, p: Vec2, cell: f32) -> Vec2 {
        let step = if clip.elements.has_ground() {
            cell
        } else {
            cell * 0.5
        };
        if self.wheel.snaps(self.snap) {
            (p / step).round() * step
        } else {
            p
        }
    }

    /// Handles R and the wheel, shows `clip` under the pointer, and returns
    /// where to put it when the map is clicked.
    #[allow(clippy::too_many_arguments)]
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        response: &egui::Response,
        view: &View,
        panning: bool,
        clip: &Clip,
        cell: f32,
        thumbs: &mut Thumbnails,
    ) -> Option<Similarity> {
        let modifiers = ui.input(|i| i.modifiers);
        let hovered = response.hovered() && !panning;
        if hovered {
            self.wheel.apply(
                modifiers,
                Wheel::takes(modifiers),
                &mut self.scale,
                &mut self.rotation,
            );
        }
        if !panning && !ui.ctx().egui_wants_keyboard_input() {
            let key = |m: Modifiers, k: Key| ui.input_mut(|i| i.consume_key(m, k));
            if key(Modifiers::SHIFT, Key::R) {
                self.turn(-std::f32::consts::FRAC_PI_2);
            } else if key(Modifiers::NONE, Key::R) {
                self.turn(std::f32::consts::FRAC_PI_2);
            }
        }
        let place_at = |p: Pos2| {
            let at = self.at(clip, view.to_world(p), cell);
            clip.placement(cell, at, self.rotation, self.scale)
        };
        let placed = (!panning && response.clicked_by(PointerButton::Primary))
            .then(|| response.interact_pointer_pos())
            .flatten()
            .map(place_at);
        if hovered {
            ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
            if let Some(p) = ui.input(|i| i.pointer.latest_pos()) {
                let elements = clip.placed(cell, &place_at(p));
                paint(&ui.painter_at(view.rect), view, &elements, cell, thumbs);
            }
        }
        placed
    }

    fn turn(&mut self, by: f32) {
        self.rotation = (self.rotation + by).rem_euclid(std::f32::consts::TAU);
    }
}

/// Draws `elements` see-through where they'd land: sprites as their
/// pictures, floors, walls and paths as outlines, lights as their reach.
pub fn paint(
    painter: &egui::Painter,
    view: &View,
    elements: &[Element],
    cell: f32,
    thumbs: &mut Thumbnails,
) {
    let line = Stroke::new(1.5, ACCENT);
    let points = |ps: &[Vec2]| -> Vec<Pos2> { ps.iter().map(|&p| view.to_screen(p)).collect() };
    let ring = |ps: &[Vec2]| {
        if ps.len() > 1 {
            painter.add(egui::Shape::closed_line(points(ps), line));
        }
    };
    let per_point = view.world_per_point();
    for e in elements {
        match e {
            Element::Tiles(t) => {
                ring(&t.outline);
                t.holes.iter().for_each(|h| ring(h));
            }
            Element::Roof(r) => {
                ring(&r.outline);
                r.holes.iter().for_each(|h| ring(h));
            }
            Element::Pattern(p) => ring(&p.outline()),
            Element::Wall(w) => {
                let stroke = Stroke::new(3.0, ACCENT);
                let pts = points(&w.points);
                if w.closed && pts.len() > 2 {
                    painter.add(egui::Shape::closed_line(pts, stroke));
                } else {
                    painter.add(egui::Shape::line(pts, stroke));
                }
            }
            Element::Path(p) => {
                let width = (p.width * p.transform.scale.y / per_point).max(1.5);
                let stroke = Stroke::new(width, ACCENT.gamma_multiply(0.35));
                let pts = points(&path_centerline(p));
                if p.closed && pts.len() > 2 {
                    painter.add(egui::Shape::closed_line(pts, stroke));
                } else {
                    painter.add(egui::Shape::line(pts, stroke));
                }
            }
            Element::Object(o) => sprite(
                painter,
                view,
                thumbs,
                &o.texture,
                o.transform.position,
                o.transform.rotation,
                o.transform.scale,
                o.mirror,
                o.custom_color,
            ),
            Element::Portal(p) => {
                let rotation = p.direction.map_or(p.transform.rotation, |d| d.y.atan2(d.x));
                sprite(
                    painter,
                    view,
                    thumbs,
                    &p.texture,
                    p.transform.position,
                    rotation,
                    p.transform.scale,
                    false,
                    None,
                );
            }
            Element::Light(l) => {
                let center = view.to_screen(l.position);
                let reach = l.range * cell / per_point;
                painter.circle_stroke(center, reach, Stroke::new(1.0, ACCENT.gamma_multiply(0.5)));
                painter.circle_filled(center, 4.0, ACCENT);
            }
        }
    }
}

/// A see-through picture of `path` at its real size, in its custom colour
/// `color`.
#[allow(clippy::too_many_arguments)]
pub fn sprite(
    painter: &egui::Painter,
    view: &View,
    thumbs: &mut Thumbnails,
    path: &str,
    position: Vec2,
    rotation: f32,
    scale: Vec2,
    mirror: bool,
    color: Option<Color>,
) {
    let center = view.to_screen(position);
    let found = match color {
        None => thumbs
            .preview(path)
            .map(|(texture, size)| (vec![(texture.id(), SEE_THROUGH)], size)),
        // The red part is drawn over the rest, adding its light.
        Some(c) => thumbs.recolorable_preview(path).map(|([rest, red], size)| {
            let [r, g, b, _] = (Color32::from_rgb(c.r, c.g, c.b) * SEE_THROUGH).to_array();
            let light = Color32::from_rgba_premultiplied(r, g, b, 0);
            (vec![(rest, SEE_THROUGH), (red, light)], size)
        }),
    };
    let Some((pictures, size)) = found else {
        painter.circle_stroke(center, 4.0, Stroke::new(1.5, ACCENT));
        return;
    };
    let half = size * scale * 0.5 / view.world_per_point();
    let rect = Rect::from_center_size(center, egui::vec2(half.x, half.y) * 2.0);
    let uv = if mirror {
        Rect::from_min_max(Pos2::new(1.0, 0.0), Pos2::new(0.0, 1.0))
    } else {
        Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0))
    };
    for (texture, tint) in pictures {
        let mut mesh = egui::Mesh::with_texture(texture);
        mesh.add_rect_with_uv(rect, uv, tint);
        mesh.rotate(egui::emath::Rot2::from_angle(rotation), center);
        painter.add(mesh);
    }
}
