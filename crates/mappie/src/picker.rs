//! Picking a room on the map: which one is under the mouse, and the glow
//! that shows it.

use std::collections::BTreeSet;

use eframe::egui::{self, Color32, ColorImage, Rect, TextureHandle, TextureOptions, pos2};
use glam::Vec2;
use mappie_doc::Document;
use mappie_doc::area::Mask;
use mappie_doc::spaces::Spaces;

use crate::viewport::View;

const GLOW: [u8; 3] = [130, 200, 255];
/// How far the glow reaches in from the walls, in cells.
const REACH: f32 = 0.45;
/// How strong it is at the walls and in the middle.
const AT_EDGE: f32 = 0.85;
const INSIDE: f32 = 0.16;
/// The most samples across a glow's picture. A bigger room's is coarser.
const FINEST: usize = 1024;

/// A room on a level: the points clicked, one in each space it's made of.
#[derive(Debug, Clone, PartialEq)]
pub struct Room {
    pub level: i32,
    pub spots: Vec<Vec2>,
}

/// The spaces of the level that's showing, kept until the map changes.
struct Found {
    level: i32,
    /// The history's state they're from.
    state: u64,
    spaces: Spaces,
}

/// A picture of some spaces glowing.
struct Glow {
    shows: BTreeSet<usize>,
    picture: TextureHandle,
    /// Where it goes, in world space.
    at: [Vec2; 2],
}

#[derive(Default)]
pub struct Picker {
    found: Option<Found>,
    /// The room's, and the one under the mouse's.
    picked: Option<Glow>,
    hovered: Option<Glow>,
}

/// What the mouse did.
#[derive(Debug, PartialEq)]
pub enum Pick {
    Nothing,
    /// Chose the space at this point.
    Room(Vec2),
    /// Added the space there to the room, or took it out again.
    Toggle(Vec2),
}

impl Picker {
    /// Lets go of the map.
    pub fn forget(&mut self) {
        *self = Self::default();
    }

    /// The level's spaces as they are now. `state` is the history's.
    fn look(&mut self, doc: &Document, level: usize, state: u64) {
        let Some(on) = doc.levels.get(level) else {
            return self.forget();
        };
        let current = |f: &Found| f.level == on.id && f.state == state;
        if !self.found.as_ref().is_some_and(current) {
            self.forget();
            self.found = Some(Found {
                level: on.id,
                state,
                spaces: Spaces::find(on, &doc.grid),
            });
        }
    }

    /// Shows the room, and what's under the mouse while there's one to pick:
    /// `picking` a first one, or `adding` to it. The room glows at
    /// `strength`, from 0 to 1.
    #[allow(clippy::too_many_arguments)]
    pub fn ui(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
        view: &View,
        doc: &Document,
        level: usize,
        state: u64,
        room: Option<&Room>,
        mode: Mode,
        strength: f32,
    ) -> Pick {
        self.look(doc, level, state);
        let Some(Found { spaces, .. }) = &self.found else {
            return Pick::Nothing;
        };
        let on_this_level = room.filter(|r| r.level == doc.levels[level].id);
        let picked: BTreeSet<usize> = on_this_level
            .into_iter()
            .flat_map(|r| &r.spots)
            .filter_map(|&p| spaces.at(p))
            .collect();
        let pointer = response.hover_pos().map(|p| view.to_world(p));
        let under = pointer
            .filter(|_| mode != Mode::Showing)
            .and_then(|p| Some((p, spaces.at(p)?)));
        let hovered: BTreeSet<usize> = under.iter().map(|(_, s)| *s).collect();
        let cell = doc.grid.cell_size;
        let remake = |glow: &mut Option<Glow>, shows: BTreeSet<usize>| {
            if glow.as_ref().map(|g| &g.shows) == Some(&shows) {
                return;
            }
            *glow = None;
            if !shows.is_empty() {
                let mask = spaces.mask(&shows.iter().copied().collect::<Vec<_>>());
                *glow = picture(ui.ctx(), &mask, cell, shows);
            }
        };
        remake(&mut self.picked, picked);
        remake(&mut self.hovered, hovered);

        let painter = ui.painter_at(view.rect);
        let paint = |glow: &Glow, strength: f32| {
            let rect = Rect::from_two_pos(view.to_screen(glow.at[0]), view.to_screen(glow.at[1]));
            let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
            let tint = Color32::WHITE.gamma_multiply(strength);
            painter.image(glow.picture.id(), rect, uv, tint);
        };
        if let Some(glow) = &self.picked {
            paint(glow, strength);
        }
        if let Some(glow) = &self.hovered {
            // Only this one moves, so that Mappie can rest once it's picked.
            let time = ui.input(|i| i.time) as f32;
            paint(glow, 0.72 + 0.28 * (time * 3.0).sin());
            ui.ctx().request_repaint();
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        match (mode, under) {
            (Mode::Picking, Some((p, _))) if response.clicked() => Pick::Room(p),
            (Mode::Adding, Some((p, _))) if response.clicked() => Pick::Toggle(p),
            _ => Pick::Nothing,
        }
    }

    /// Whether both points are in one space, as the level was last seen.
    pub fn same_space(&self, a: Vec2, b: Vec2) -> bool {
        let Some(found) = &self.found else {
            return false;
        };
        let a = found.spaces.at(a);
        a.is_some() && a == found.spaces.at(b)
    }
}

/// What the mouse is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Picking,
    Adding,
    /// Nothing: the room only shows.
    Showing,
}

/// A picture of `mask` that glows inwards from its edges.
fn picture(
    ctx: &egui::Context,
    mask: &Mask,
    cell_size: f32,
    shows: BTreeSet<usize>,
) -> Option<Glow> {
    let (width, height) = (mask.width as usize, mask.height as usize);
    let set = |x: usize, y: usize| mask.data[y * width + x] > 0;
    let (mut low, mut high) = ((width, height), (0, 0));
    for y in 0..height {
        for x in (0..width).filter(|&x| set(x, y)) {
            low = (low.0.min(x), low.1.min(y));
            high = (high.0.max(x + 1), high.1.max(y + 1));
        }
    }
    if high.0 <= low.0 {
        return None;
    }
    let size = (high.0 - low.0, high.1 - low.1);
    let step = size.0.max(size.1).div_ceil(FINEST);
    // Empty samples all round, for the edges to fade into.
    let (w, h) = (size.0.div_ceil(step) + 2, size.1.div_ceil(step) + 2);
    let inside: Vec<bool> = (0..w * h)
        .map(|i| {
            let (x, y) = (i % w, i / w);
            let at = (
                low.0 + x.wrapping_sub(1) * step,
                low.1 + y.wrapping_sub(1) * step,
            );
            (1..w - 1).contains(&x)
                && (1..h - 1).contains(&y)
                && at.0 < width
                && at.1 < height
                && set(at.0, at.1)
        })
        .collect();
    let deep = depth(&inside, w);
    let reach = REACH * mask.samples_per_cell as f32 / step as f32;
    let pixels = deep.iter().map(|&d| {
        if d <= 0.0 {
            return Color32::TRANSPARENT;
        }
        let a = INSIDE + (AT_EDGE - INSIDE) * (-(d - 1.0) / reach).exp();
        let [r, g, b] = GLOW;
        Color32::from_rgba_unmultiplied(r, g, b, (a * 255.0) as u8)
    });
    let image = ColorImage::new([w, h], pixels.collect());
    let sample = mask.spacing(cell_size);
    let corner = Vec2::new(low.0 as f32, low.1 as f32) * sample;
    let pixel = sample * step as f32;
    let at = [
        corner - pixel,
        corner + Vec2::new(w as f32 - 1.0, h as f32 - 1.0) * pixel,
    ];
    Some(Glow {
        shows,
        picture: ctx.load_texture("room glow", image, TextureOptions::LINEAR),
        at,
    })
}

/// How far in from the nearest edge each sample is, about: there and back
/// over the picture, stepping straight or aslant. Samples on the outermost
/// rows and columns must be out.
fn depth(inside: &[bool], w: usize) -> Vec<f32> {
    const ASLANT: f32 = std::f32::consts::SQRT_2;
    let far = inside.len() as f32;
    let mut d: Vec<f32> = inside.iter().map(|&i| if i { far } else { 0.0 }).collect();
    for i in 0..d.len() {
        if d[i] > 0.0 {
            let near = [
                (i - 1, 1.0),
                (i - w, 1.0),
                (i - w - 1, ASLANT),
                (i - w + 1, ASLANT),
            ];
            d[i] = near.iter().fold(d[i], |a, &(n, by)| a.min(d[n] + by));
        }
    }
    for i in (0..d.len()).rev() {
        if d[i] > 0.0 {
            let near = [
                (i + 1, 1.0),
                (i + w, 1.0),
                (i + w + 1, ASLANT),
                (i + w - 1, ASLANT),
            ];
            d[i] = near.iter().fold(d[i], |a, &(n, by)| a.min(d[n] + by));
        }
    }
    d
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::vec2;

    #[test]
    fn depth_grows_towards_the_middle() {
        // 5 x 5 samples in a border of empty ones.
        let w = 7;
        let inside: Vec<bool> = (0..w * w)
            .map(|i| (1..6).contains(&(i % w)) && (1..6).contains(&(i / w)))
            .collect();
        let d = depth(&inside, w);
        let at = |x: usize, y: usize| d[y * w + x];
        assert_eq!((at(0, 0), at(1, 1), at(3, 1)), (0.0, 1.0, 1.0));
        assert_eq!((at(2, 2), at(3, 3), at(5, 3)), (2.0, 3.0, 1.0));
    }

    #[test]
    fn a_big_rooms_glow_is_coarser_but_covers_it() {
        let ctx = egui::Context::default();
        let side = 2000;
        let mut mask = Mask {
            samples_per_cell: 2,
            width: side,
            height: side,
            data: vec![0; (side * side) as usize],
        };
        assert!(picture(&ctx, &mask, 256.0, BTreeSet::new()).is_none());
        mask.data.fill(255);
        let glow = picture(&ctx, &mask, 256.0, BTreeSet::new()).unwrap();
        assert!(glow.picture.size_vec2().max_elem() <= FINEST as f32 + 2.0);
        assert!(glow.at[0].max_element() <= 0.0);
        assert!(glow.at[1].min_element() >= 256_000.0);
        assert_eq!(glow.picture.size_vec2(), vec2(1002.0, 1002.0));
    }
}
