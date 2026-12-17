//! The door tool: pick a door or window, then click a wall to set it there.

use eframe::egui::{self, Color32, CursorIcon, Key, Modifiers, PointerButton, Pos2, Rect};
use glam::Vec2;
use mappie_assets::AssetLibrary;
use mappie_doc::edit::{EditBuilder, Element, Kind};
use mappie_doc::portals::{self, Search, Spot};
use mappie_doc::{AssetPath, Level, Portal, Transform};

use crate::objects::{AssetBrowser, Catalog};
use crate::pick::{self, Filter, Sprites};
use crate::select::{ACCENT, Changed, Target};
use crate::thumbs::{Form, Thumbnails};
use crate::tools::ToolState;
use crate::viewport::View;

/// Doors find walls this many cells from the cursor.
pub const REACH: f32 = 1.0;
const BLOCKED: Color32 = Color32::from_rgb(255, 96, 80);

pub struct DoorTool {
    pub browser: AssetBrowser,
    /// What clicking a wall places.
    pub chosen: Option<AssetPath>,
    /// New doors block light and sight. Choosing an asset sets the usual
    /// state for its kind.
    pub closed: bool,
    /// Face against the way the wall was drawn.
    pub flipped: bool,
    /// Snap along the wall to half cells. Ctrl inverts it.
    pub snap: bool,
}

impl Default for DoorTool {
    fn default() -> Self {
        Self {
            browser: AssetBrowser::new("doors", "item").measured(),
            chosen: None,
            closed: true,
            flipped: false,
            snap: true,
        }
    }
}

/// Whether an asset is usually shut: doors are, while windows, frames,
/// portcullises and thresholds let light through.
fn usually_closed(path: &str) -> bool {
    let file = path.rsplit('/').next().unwrap_or(path).to_lowercase();
    file.contains("door") && !file.contains("frame")
}

impl ToolState for DoorTool {
    /// A click sets a door, whole.
    fn is_changing_map(&self) -> bool {
        false
    }

    fn cancel_drawing(&mut self) {}

    fn forget_level(&mut self) {}

    fn assets_changed(&mut self, assets: &AssetLibrary) {
        self.browser.forget_results();
        self.chosen.take_if(|p| !assets.contains(p));
    }
}

impl DoorTool {
    /// The doors and windows to choose from.
    pub fn assets_ui(&mut self, ui: &mut egui::Ui, catalog: &Catalog, thumbs: &mut Thumbnails) {
        let before = self.chosen.clone();
        self.browser.ui(ui, catalog, thumbs, &mut self.chosen);
        if self.chosen != before
            && let Some(path) = &self.chosen
        {
            self.closed = usually_closed(path);
        }
    }

    /// How the next door will be set.
    pub fn options_ui(&mut self, ui: &mut egui::Ui, catalog: &Catalog, thumbs: &mut Thumbnails) {
        catalog.chosen_ui(ui, self.chosen.as_ref(), Form::Thumb, thumbs);
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut self.closed, "Closed")
                .on_hover_text("Closed doors block light; open ones let it through.");
            ui.checkbox(&mut self.flipped, "Flipped");
            ui.checkbox(&mut self.snap, "Snap")
                .on_hover_text("Snap along the wall to half grid cells. Hold Ctrl to invert.");
        });
    }

    /// Handles input over the map and shows where the door would go.
    #[allow(clippy::too_many_arguments)]
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        response: &egui::Response,
        view: &View,
        panning: bool,
        t: &mut Target,
        sprites: &Sprites,
        thumbs: &mut Thumbnails,
    ) -> Changed {
        let mut changed = Changed::default();
        let modifiers = ui.input(|i| i.modifiers);
        if !panning
            && !ui.ctx().egui_wants_keyboard_input()
            && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::F))
        {
            self.flipped ^= true;
        }

        let cell = t.doc.grid.cell_size;
        let picking = modifiers.alt;
        let hovered = response.hovered() && !panning;
        let snap = (self.snap != modifiers.command).then_some(cell * 0.5);
        let world = ui
            .input(|i| i.pointer.latest_pos())
            .map(|p| view.to_world(p));
        // The art decides the opening's width, so wait until it's loaded.
        let preview = self
            .chosen
            .as_deref()
            .and_then(|path| thumbs.preview(path))
            .map(|(texture, size)| (texture.id(), size));
        let spot = world.zip(preview).and_then(|(p, (_, size))| {
            let search = Search {
                reach: cell * REACH,
                radius: Portal::radius_for(size.x, 1.0),
                snap,
                ignore: None,
            };
            portals::find_spot(t.level(), p, search)
        });

        if !panning
            && response.clicked_by(PointerButton::Primary)
            && let Some(p) = response.interact_pointer_pos()
        {
            if picking {
                self.pick_up(t, sprites, view.to_world(p), view.world_per_point());
            } else if let (Some(spot), Some(path), Some((_, size))) =
                (spot.filter(|s| s.fits), self.chosen.clone(), preview)
            {
                changed.merge(self.place(t, path, &spot, size.x));
            }
        }

        if hovered {
            ui.ctx().set_cursor_icon(if picking {
                CursorIcon::PointingHand
            } else if spot.is_some_and(|s| s.fits) {
                CursorIcon::Crosshair
            } else {
                CursorIcon::NotAllowed
            });
        }
        if let (Some(spot), Some((texture, size)), true, false) = (spot, preview, hovered, picking)
        {
            self.paint(ui, view, &spot, texture, size);
        }
        changed
    }

    /// The door as it will land, see-through, or red if it can't go there.
    fn paint(&self, ui: &egui::Ui, view: &View, spot: &Spot, texture: egui::TextureId, size: Vec2) {
        let direction = if self.flipped {
            -spot.along
        } else {
            spot.along
        };
        let half = size * 0.5 / view.world_per_point();
        let center = view.to_screen(spot.position);
        let rect = Rect::from_center_size(center, egui::vec2(half.x, half.y) * 2.0);
        let tint = if spot.fits {
            Color32::from_white_alpha(190)
        } else {
            BLOCKED.gamma_multiply(0.7)
        };
        let mut mesh = egui::Mesh::with_texture(texture);
        mesh.add_rect_with_uv(
            rect,
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            tint,
        );
        mesh.rotate(
            egui::emath::Rot2::from_angle(direction.y.atan2(direction.x)),
            center,
        );
        let painter = ui.painter_at(view.rect);
        painter.add(mesh);
        let color = if spot.fits { ACCENT } else { BLOCKED };
        painter.circle_stroke(center, 3.0, egui::Stroke::new(1.5, color));
    }

    fn place(&self, t: &mut Target, texture: AssetPath, spot: &Spot, width: f32) -> Changed {
        let mut door = Portal {
            id: 0,
            transform: Transform::default(),
            direction: None,
            texture,
            radius: Portal::radius_for(width, 1.0),
            closed: self.closed,
            kind: None,
            wall: None,
        };
        spot.seat(&mut door, self.flipped);
        let mut b = EditBuilder::new(t.doc, t.level, "Place portal");
        let placed = b.add(Element::Portal(door));
        let edit = b.finish();
        *t.selection = [placed].into_iter().collect();
        t.commit(edit)
    }

    /// Makes the topmost door at `p` the one to place, as it is.
    fn pick_up(&mut self, t: &Target, sprites: &Sprites, p: Vec2, slop: f32) {
        let mut doors = Filter::default();
        for k in Kind::ALL {
            doors.set(k, k == Kind::Portal);
        }
        let level = t.level();
        let hit = pick::hits(level, doors, t.doc.grid.cell_size, sprites, p, slop * 4.0);
        if let Some(Element::Portal(door)) = hit.first().and_then(|&r| level.element(r)) {
            self.match_to(level, &door);
        }
    }

    /// Sets the next one to be as `door` on `level` is.
    pub fn match_to(&mut self, level: &Level, door: &Portal) {
        self.flipped = portals::is_flipped(level, door);
        self.closed = door.closed;
        self.chosen = Some(door.texture.clone());
        self.browser.reveal();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn doors_start_shut_and_the_rest_open() {
        let closed = |f: &str| usually_closed(&format!("res://packs/x/textures/portals/{f}.webp"));
        assert!(closed("Doors/Door_Wood_Dark_K1_1x1"));
        assert!(closed("Doors/Large_Doors/Door_Large_Wood_Dark_D_2x1"));
        assert!(!closed("Doors/Door_Frames/Door_Frame_Wood_Dark_A_2x1"));
        assert!(!closed("Windows/Arrowslit_Stone_Sandstone_A1_Light_1x1"));
        assert!(!closed("Doors/Large_Doors/Portcullis_Metal_Rusty_A_2x1"));
    }
}
