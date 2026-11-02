//! The object tool: find an asset in the browser, then click the map to
//! place it. Search matches names, folders, packs and tags.

use std::collections::HashMap;

use eframe::egui::{self, Color32, CursorIcon, Key, Modifiers, PointerButton, Pos2, Rect, Sense};
use glam::Vec2;
use mappie_assets::AssetLibrary;
use mappie_doc::edit::{EditBuilder, Element, Kind};
use mappie_doc::{AssetPath, Level, Object, Transform};

use crate::pick::{self, Filter, Sprites};
use crate::select::{ACCENT, Changed, Target};
use crate::thumbs::Thumbnails;
use crate::viewport::View;

/// Thumbnail cells in the browser, in points.
const CELL: f32 = 64.0;
const GAP: f32 = 4.0;
/// Where new objects go unless another layer is picked (DD's "User Layer 1").
const DEFAULT_LAYER: i32 = 100;

/// An object asset the browser offers.
pub struct ObjectAsset {
    pub path: AssetPath,
    /// File name without extension, underscores as spaces.
    pub name: String,
    /// Folders under `textures/objects`, e.g. "Furniture › Tables".
    pub folder: String,
    pack: usize,
    /// Lowercase name, folder, pack and tags, for searching.
    hay: String,
}

/// Every object asset in the loaded packs, with their tags.
pub struct Catalog {
    pub assets: Vec<ObjectAsset>,
    pack_names: Vec<String>,
    /// Tag names and the assets (indices) they hold.
    tags: Vec<(String, Vec<u32>)>,
}

impl Catalog {
    pub fn new(lib: &AssetLibrary) -> Self {
        let mut found: Vec<(usize, &str)> = lib
            .textures()
            .filter(|(p, _)| p.contains("/textures/objects/"))
            .map(|(p, pack)| (pack, p))
            .collect();
        found.sort_unstable();
        let index: HashMap<&str, u32> = found
            .iter()
            .enumerate()
            .map(|(i, &(_, p))| (p, i as u32))
            .collect();
        let mut tags: Vec<(String, Vec<u32>)> = lib
            .tags()
            .into_iter()
            .map(|(tag, paths)| {
                let mut held: Vec<u32> = paths
                    .iter()
                    .filter_map(|p| index.get(p.as_str()).copied())
                    .collect();
                held.sort_unstable();
                held.dedup();
                (tag, held)
            })
            .filter(|(_, held)| !held.is_empty())
            .collect();
        tags.sort_by_cached_key(|(tag, _)| tag.to_lowercase());
        let mut tag_names: Vec<Vec<&str>> = vec![Vec::new(); found.len()];
        for (tag, held) in &tags {
            for &i in held {
                tag_names[i as usize].push(tag);
            }
        }
        let pack_names: Vec<String> = lib.packs().iter().map(|p| p.name().to_owned()).collect();
        let assets = found
            .iter()
            .zip(&tag_names)
            .map(|(&(pack, path), tags)| {
                let rest = path
                    .split_once("/textures/objects/")
                    .map_or(path, |(_, r)| r);
                let (folder, file) = rest.rsplit_once('/').unwrap_or(("", rest));
                let name = file
                    .rsplit_once('.')
                    .map_or(file, |(s, _)| s)
                    .replace('_', " ");
                let folder = folder.replace('/', " › ").replace('_', " ");
                let hay = format!("{name} {folder} {} {}", pack_names[pack], tags.join(" "))
                    .to_lowercase();
                ObjectAsset {
                    path: path.to_owned(),
                    name,
                    folder,
                    pack,
                    hay,
                }
            })
            .collect();
        Self {
            assets,
            pack_names,
            tags,
        }
    }

    pub fn pack_name(&self, asset: &ObjectAsset) -> &str {
        &self.pack_names[asset.pack]
    }

    /// Assets with every word of `query`, in tag `tag` if given.
    fn search(&self, query: &str, tag: Option<usize>) -> Vec<u32> {
        let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
        let matches = |&i: &u32| {
            let hay = &self.assets[i as usize].hay;
            words.iter().all(|w| hay.contains(w.as_str()))
        };
        match tag.and_then(|t| self.tags.get(t)) {
            Some((_, held)) => held.iter().copied().filter(matches).collect(),
            None => (0..self.assets.len() as u32).filter(matches).collect(),
        }
    }
}

pub struct ObjectTool {
    /// What clicking the map places.
    pub chosen: Option<AssetPath>,
    pub scale: f32,
    /// Radians, clockwise.
    pub rotation: f32,
    pub mirror: bool,
    pub layer: i32,
    pub shadow: bool,
    /// Snap to half cells. Ctrl inverts it.
    pub snap: bool,
    query: String,
    tag: Option<usize>,
    /// Search results and what they were for.
    matches: Vec<u32>,
    searched: Option<(String, Option<usize>)>,
    /// Scroll the browser to the chosen asset next frame.
    reveal: bool,
}

impl Default for ObjectTool {
    fn default() -> Self {
        Self {
            chosen: None,
            scale: 1.0,
            rotation: 0.0,
            mirror: false,
            layer: DEFAULT_LAYER,
            shadow: true,
            snap: false,
            query: String::new(),
            tag: None,
            matches: Vec::new(),
            searched: None,
            reveal: false,
        }
    }
}

impl ObjectTool {
    #[cfg(test)]
    pub fn set_query(&mut self, query: &str) {
        self.query = query.to_owned();
    }

    /// Search results, as indices into the catalog.
    pub fn matches(&mut self, catalog: &Catalog) -> &[u32] {
        let key = (self.query.clone(), self.tag);
        if self.searched.as_ref() != Some(&key) {
            self.matches = catalog.search(&self.query, self.tag);
            self.searched = Some(key);
        }
        &self.matches
    }

    pub fn options_ui(
        &mut self,
        ui: &mut egui::Ui,
        catalog: &Catalog,
        thumbs: &mut Thumbnails,
        level: &Level,
    ) {
        ui.weak(
            "Pick an object, then click the map to place it. R / Shift+R turn it, \
             F flips it, Alt+click an object on the map to pick it up.",
        );
        ui.add(
            egui::TextEdit::singleline(&mut self.query)
                .hint_text("Search names, folders, packs, tags")
                .desired_width(f32::INFINITY),
        );
        let tag_name = |t: Option<usize>| {
            t.and_then(|t| catalog.tags.get(t))
                .map_or("Any tag".to_owned(), |(name, held)| {
                    format!("{name} ({})", held.len())
                })
        };
        egui::ComboBox::from_id_salt("object tag")
            .width(ui.available_width())
            .selected_text(tag_name(self.tag))
            .height(400.0)
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut self.tag, None, "Any tag");
                for t in 0..catalog.tags.len() {
                    ui.selectable_value(&mut self.tag, Some(t), tag_name(Some(t)));
                }
            });
        // Show what was picked up off the map, even if the search hides it.
        if self.reveal
            && let Some(chosen) = self.chosen.clone()
            && !self
                .matches(catalog)
                .iter()
                .any(|&i| catalog.assets[i as usize].path == chosen)
        {
            self.query.clear();
            self.tag = None;
        }
        let count = self.matches(catalog).len();
        ui.weak(match count {
            1 => "1 object".to_owned(),
            n => format!("{n} objects"),
        });
        self.browser(ui, catalog, thumbs);

        ui.separator();
        match self
            .chosen
            .as_ref()
            .and_then(|p| catalog.assets.iter().find(|a| a.path == *p))
        {
            Some(a) => {
                ui.strong(&a.name);
                ui.weak(format!("{} · {}", catalog.pack_name(a), a.folder));
            }
            None => {
                ui.weak("Nothing chosen.");
            }
        }
        egui::Grid::new("object options")
            .num_columns(2)
            .show(ui, |ui| {
                ui.label("Scale");
                ui.add(
                    egui::Slider::new(&mut self.scale, 0.1..=8.0)
                        .logarithmic(true)
                        .max_decimals(2),
                );
                ui.end_row();
                ui.label("Rotation");
                let mut degrees = self.rotation.to_degrees();
                if ui
                    .add(egui::DragValue::new(&mut degrees).suffix("°").speed(1.0))
                    .changed()
                {
                    self.rotation = degrees.rem_euclid(360.0).to_radians();
                }
                ui.end_row();
                ui.label("Layer");
                layer_ui(ui, &mut self.layer, level);
                ui.end_row();
            });
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut self.shadow, "Shadow");
            ui.checkbox(&mut self.mirror, "Flipped");
            ui.checkbox(&mut self.snap, "Snap")
                .on_hover_text("Snap to half grid cells. Hold Ctrl to invert.");
        });
    }

    /// The search results as a grid of thumbnails; clicking one chooses it.
    fn browser(&mut self, ui: &mut egui::Ui, catalog: &Catalog, thumbs: &mut Thumbnails) {
        let matches = std::mem::take(&mut self.matches);
        let width = ui.available_width();
        let columns = ((width + GAP) / (CELL + GAP)).floor().max(1.0) as usize;
        let rows = matches.len().div_ceil(columns);
        let mut scroll = egui::ScrollArea::vertical()
            .id_salt("objects")
            .max_height(6.0 * (CELL + GAP))
            .auto_shrink([false, true]);
        if std::mem::take(&mut self.reveal)
            && let Some(at) = self.chosen.as_ref().and_then(|p| {
                matches
                    .iter()
                    .position(|&i| catalog.assets[i as usize].path == *p)
            })
        {
            scroll = scroll.vertical_scroll_offset((at / columns) as f32 * (CELL + GAP));
        }
        let mut chosen = None;
        scroll.show_rows(ui, CELL, rows, |ui, range| {
            ui.spacing_mut().item_spacing = egui::vec2(GAP, GAP);
            for row in range {
                ui.horizontal(|ui| {
                    for &i in matches.iter().skip(row * columns).take(columns) {
                        let asset = &catalog.assets[i as usize];
                        let on = self.chosen.as_ref() == Some(&asset.path);
                        if cell(ui, asset, catalog, thumbs, on).clicked() {
                            chosen = Some(asset.path.clone());
                        }
                    }
                });
            }
        });
        if matches.is_empty() {
            ui.weak("Nothing matches.");
        }
        self.matches = matches;
        if chosen.is_some() {
            self.chosen = chosen;
        }
    }

    /// Handles input over the map and shows what's about to be placed.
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
        if !ui.ctx().egui_wants_keyboard_input() {
            let key = |m: Modifiers, k: Key| ui.input_mut(|i| i.consume_key(m, k));
            if key(Modifiers::SHIFT, Key::R) {
                self.turn(-std::f32::consts::FRAC_PI_2);
            } else if key(Modifiers::NONE, Key::R) {
                self.turn(std::f32::consts::FRAC_PI_2);
            }
            if key(Modifiers::NONE, Key::F) {
                self.mirror ^= true;
            }
        }

        let step = t.doc.grid.cell_size * 0.5;
        let snapping = self.snap != modifiers.command;
        let snap = |p: Vec2| {
            if snapping {
                (p / step).round() * step
            } else {
                p
            }
        };
        let at = ui
            .input(|i| i.pointer.latest_pos())
            .map(|p| snap(view.to_world(p)));
        let picking = modifiers.alt;

        if !panning
            && response.clicked_by(PointerButton::Primary)
            && let Some(p) = response.interact_pointer_pos()
        {
            if picking {
                self.pick_up(t, sprites, view.to_world(p), view.world_per_point());
            } else if let Some(texture) = self.chosen.clone() {
                changed.merge(self.place(t, texture, snap(view.to_world(p))));
            }
        }

        let hovered = response.hovered() && !panning;
        if hovered {
            ui.ctx().set_cursor_icon(if picking {
                CursorIcon::PointingHand
            } else {
                CursorIcon::Crosshair
            });
        }
        if let (Some(at), Some(path), true, false) = (at, &self.chosen, hovered, picking)
            && let Some((texture, size)) = thumbs.preview(path)
        {
            // The object as it will land, see-through.
            let half = size * self.scale * 0.5 / view.world_per_point();
            let center = view.to_screen(at);
            let rect = Rect::from_center_size(center, egui::vec2(half.x, half.y) * 2.0);
            let uv = if self.mirror {
                Rect::from_min_max(Pos2::new(1.0, 0.0), Pos2::new(0.0, 1.0))
            } else {
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0))
            };
            let mut mesh = egui::Mesh::with_texture(texture.id());
            mesh.add_rect_with_uv(rect, uv, Color32::from_white_alpha(170));
            mesh.rotate(egui::emath::Rot2::from_angle(self.rotation), center);
            ui.painter_at(view.rect).add(mesh);
        }
        if let (Some(at), true) = (at, hovered) {
            ui.painter_at(view.rect).circle_stroke(
                view.to_screen(at),
                3.0,
                egui::Stroke::new(1.5, ACCENT),
            );
        }
        changed
    }

    fn turn(&mut self, by: f32) {
        self.rotation = (self.rotation + by).rem_euclid(std::f32::consts::TAU);
    }

    fn place(&self, t: &mut Target, texture: AssetPath, position: Vec2) -> Changed {
        let mut b = EditBuilder::new(t.doc, t.level, "Place object");
        let placed = b.add(Element::Object(Object {
            id: 0,
            transform: Transform {
                position,
                rotation: self.rotation,
                scale: Vec2::splat(self.scale),
            },
            mirror: self.mirror,
            texture,
            layer: self.layer,
            shadow: self.shadow,
            block_light: false,
            custom_color: None,
        }));
        let edit = b.finish();
        *t.selection = [placed].into_iter().collect();
        t.commit(edit)
    }

    /// Makes the topmost object at `p` the one to place, as it is.
    fn pick_up(&mut self, t: &Target, sprites: &Sprites, p: Vec2, slop: f32) {
        let mut objects = Filter::default();
        for k in Kind::ALL {
            objects.set(k, k == Kind::Object);
        }
        let level = t.level();
        let hit = pick::hits(level, objects, t.doc.grid.cell_size, sprites, p, slop * 4.0);
        let Some(Element::Object(o)) = hit.first().and_then(|&r| level.element(r)) else {
            return;
        };
        self.chosen = Some(o.texture.clone());
        self.scale = o.transform.scale.x;
        self.rotation = o.transform.rotation.rem_euclid(std::f32::consts::TAU);
        self.mirror = o.mirror;
        self.layer = o.layer;
        self.shadow = o.shadow;
        self.reveal = true;
    }
}

/// One thumbnail in the browser.
fn cell(
    ui: &mut egui::Ui,
    asset: &ObjectAsset,
    catalog: &Catalog,
    thumbs: &mut Thumbnails,
    on: bool,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(CELL, CELL), Sense::click());
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, &asset.name));
    let visuals = ui.visuals();
    let fill = if on {
        visuals.selection.bg_fill
    } else if response.hovered() {
        visuals.widgets.hovered.weak_bg_fill
    } else {
        visuals.extreme_bg_color
    };
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 3.0, fill);
    let inner = rect.shrink(4.0);
    if let Some(texture) = thumbs.thumbnail(&asset.path) {
        let size = texture.size_vec2();
        let fit = (inner.width() / size.x).min(inner.height() / size.y);
        let shown = Rect::from_center_size(inner.center(), size * fit);
        painter.image(
            texture.id(),
            shown,
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            Color32::WHITE,
        );
    } else if thumbs.failed(&asset.path) {
        painter.text(
            inner.center(),
            egui::Align2::CENTER_CENTER,
            "?",
            egui::FontId::proportional(18.0),
            visuals.weak_text_color(),
        );
    }
    response.on_hover_ui(|ui| {
        ui.strong(&asset.name);
        ui.label(&asset.folder);
        ui.weak(catalog.pack_name(asset));
    })
}

/// Picks one of the level's layers by name, or edits the number if the
/// level doesn't name any.
pub fn layer_ui(ui: &mut egui::Ui, layer: &mut i32, level: &Level) {
    if level.layers.is_empty() {
        ui.add(egui::DragValue::new(layer).speed(1.0));
        return;
    }
    let name = |z: i32| {
        level
            .layers
            .iter()
            .find(|l| l.z == z)
            .map_or_else(|| z.to_string(), |l| l.name.clone())
    };
    egui::ComboBox::from_id_salt("object layer")
        .selected_text(name(*layer))
        .show_ui(ui, |ui| {
            for l in &level.layers {
                ui.selectable_value(layer, l.z, &l.name);
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asset(name: &str, folder: &str, tags: &str) -> ObjectAsset {
        ObjectAsset {
            path: format!("res://textures/objects/{folder}/{name}.png"),
            name: name.to_owned(),
            folder: folder.to_owned(),
            pack: 0,
            hay: format!("{name} {folder} built-in {tags}").to_lowercase(),
        }
    }

    #[test]
    fn search_needs_every_word_and_the_tag() {
        let catalog = Catalog {
            assets: vec![
                asset("Barrel Wood", "Storage", "Barrel"),
                asset("Barrel Metal", "Storage", "Barrel"),
                asset("Table Wood", "Furniture", ""),
            ],
            pack_names: vec!["Built-in".into()],
            tags: vec![("Barrel".into(), vec![0, 1])],
        };
        assert_eq!(catalog.search("wood", None), [0, 2]);
        assert_eq!(catalog.search("WOOD barrel", None), [0]);
        assert_eq!(catalog.search("", Some(0)), [0, 1]);
        assert_eq!(catalog.search("furniture", Some(0)), [] as [u32; 0]);
        assert_eq!(catalog.search("built-in barrel", None), [0, 1]);
    }
}
