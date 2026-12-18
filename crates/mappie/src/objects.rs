//! The object tool: find an asset in the browser, then click the map to
//! place it or drag to scatter it. Search matches names, folders, packs and
//! tags.

use std::collections::{BTreeSet, HashMap};

use eframe::egui::{self, CursorIcon, Key, Modifiers, PointerButton, Pos2};
use glam::Vec2;
use mappie_assets::AssetLibrary;
use mappie_doc::edit::{Edit, EditBuilder, Element, ElementRef};
use mappie_doc::{AssetPath, Color, Layer, Level, Object, Transform};
use mappie_render::mesh::WALL_LAYER;

use crate::browser::{self, GAP};
use crate::inspector::{IN_WATER, IN_WATER_HINT, WIGGLE, WIGGLE_HINT, wiggle_slider};
use crate::place;
use crate::scatter::{self, Look, Roll, Trail, Turn, Variation};
use crate::select::{ACCENT, Changed, Target};
use crate::theme::{self, icon};
use crate::thumbs::{Form, Thumbnails};
use crate::tint;
use crate::tools::ToolState;
use crate::viewport::View;

/// The groups of settings that fold away under the object tool's.
pub const VARIATION: &str = "Variation";
pub const DRAGGING: &str = "When dragging";

/// Where new objects go unless another layer is picked (DD's "User Layer 1").
pub const DEFAULT_LAYER: i32 = 100;
/// Scattered objects stay this many spacings apart, at least.
const MIN_GAP: f32 = 0.7;

/// An asset the browser offers.
pub struct ObjectAsset {
    pub path: AssetPath,
    /// File name without extension, underscores as spaces.
    pub name: String,
    /// Folders under the catalog's own, e.g. "Furniture › Tables".
    pub folder: String,
    pack: usize,
    /// Lowercase name, folder, pack and tags, for searching.
    hay: String,
}

/// Every asset of one sort in the loaded packs, with their tags.
#[derive(Default)]
pub struct Catalog {
    pub assets: Vec<ObjectAsset>,
    pack_names: Vec<String>,
    /// Tag names and the assets (indices) they hold.
    pub tags: Vec<(String, Vec<u32>)>,
}

impl Catalog {
    /// The assets in `/textures/<folder>/` of every pack.
    pub fn new(lib: &AssetLibrary, folder: &str) -> Self {
        let root = format!("/textures/{folder}/");
        let mut found: Vec<(usize, &str)> = lib
            .textures()
            .filter(|(p, _)| p.contains(&root))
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
            .iter()
            .map(|(tag, paths)| {
                let mut held: Vec<u32> = paths
                    .iter()
                    .filter_map(|p| index.get(p.as_str()).copied())
                    .collect();
                held.sort_unstable();
                held.dedup();
                (tag.clone(), held)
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
                let rest = path.split_once(&root).map_or(path, |(_, r)| r);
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

    /// Shows what's about to be placed, heading its settings.
    pub fn chosen_ui(
        &self,
        ui: &mut egui::Ui,
        chosen: Option<&AssetPath>,
        form: Form,
        thumbs: &mut Thumbnails,
    ) {
        theme::section(ui, "Placing");
        match chosen.and_then(|p| self.assets.iter().find(|a| a.path == *p)) {
            Some(a) => {
                browser::row(
                    ui,
                    &a.path,
                    &a.name,
                    form,
                    thumbs,
                    false,
                    egui::Sense::hover(),
                );
                ui.small(if a.folder.is_empty() {
                    self.pack_name(a).to_owned()
                } else {
                    format!("{} · {}", self.pack_name(a), a.folder)
                });
            }
            None => {
                ui.weak("Nothing yet. Choose one from the list.");
            }
        }
    }

    /// Assets with every word of `query`, in any of `tags` if some are
    /// ticked.
    fn search(&self, query: &str, tags: &BTreeSet<usize>) -> Vec<u32> {
        let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
        let mut wanted = vec![tags.is_empty(); self.assets.len()];
        for (_, held) in tags.iter().filter_map(|&t| self.tags.get(t)) {
            for &i in held {
                wanted[i as usize] = true;
            }
        }
        (0..self.assets.len() as u32)
            .filter(|&i| wanted[i as usize])
            .filter(|&i| {
                let hay = &self.assets[i as usize].hay;
                words.iter().all(|w| hay.contains(w.as_str()))
            })
            .collect()
    }
}

/// A search box, tag filter and thumbnail grid over a [`Catalog`].
pub struct AssetBrowser {
    id: &'static str,
    /// What the catalog holds, for the count.
    noun: &'static str,
    form: Form,
    /// Up close, say how many map cells an asset covers.
    measure: bool,
    query: String,
    /// Ticked tags; assets in any of them are shown.
    tags: BTreeSet<usize>,
    /// Narrows the list of tags to tick.
    tag_query: String,
    /// Search results and what they were for.
    matches: Vec<u32>,
    searched: Option<(String, BTreeSet<usize>)>,
    /// The results just changed, so show them from the top.
    fresh: bool,
    /// Scroll to the chosen asset next frame.
    reveal: bool,
}

impl AssetBrowser {
    pub fn new(id: &'static str, noun: &'static str) -> Self {
        Self {
            id,
            noun,
            form: Form::Thumb,
            measure: false,
            query: String::new(),
            tags: BTreeSet::new(),
            tag_query: String::new(),
            matches: Vec::new(),
            searched: None,
            fresh: false,
            reveal: false,
        }
    }

    /// Shows the assets as `form` instead of thumbnails.
    pub fn showing(mut self, form: Form) -> Self {
        self.form = form;
        self
    }

    /// Says, up close, how many map cells each asset covers.
    pub fn measured(mut self) -> Self {
        self.measure = true;
        self
    }

    #[cfg(test)]
    pub fn set_query(&mut self, query: &str) {
        self.query = query.to_owned();
    }

    #[cfg(test)]
    pub fn ticked_tags(&self) -> &BTreeSet<usize> {
        &self.tags
    }

    /// The catalog was replaced, so results and tags don't mean what they did.
    pub fn forget_results(&mut self) {
        self.matches.clear();
        self.searched = None;
        self.tags.clear();
    }

    /// Shows the chosen asset next frame, even if the search hides it.
    pub fn reveal(&mut self) {
        self.reveal = true;
    }

    /// Search results, as indices into the catalog.
    pub fn matches(&mut self, catalog: &Catalog) -> &[u32] {
        if self
            .searched
            .as_ref()
            .is_none_or(|(q, t)| *q != self.query || *t != self.tags)
        {
            let key = (self.query.clone(), self.tags.clone());
            self.matches = catalog.search(&self.query, &self.tags);
            self.searched = Some(key);
            self.fresh = true;
        }
        &self.matches
    }

    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        catalog: &Catalog,
        thumbs: &mut Thumbnails,
        chosen: &mut Option<AssetPath>,
    ) {
        ui.add(
            egui::TextEdit::singleline(&mut self.query)
                .hint_text(format!(
                    "{} Search names, folders, packs, tags",
                    icon::MAGNIFYING_GLASS
                ))
                .desired_width(f32::INFINITY),
        );
        self.tag_picker(ui, catalog);
        // Show what was picked up off the map, even if the search hides it.
        if self.reveal
            && let Some(path) = chosen.clone()
            && !self
                .matches(catalog)
                .iter()
                .any(|&i| catalog.assets[i as usize].path == path)
        {
            self.query.clear();
            self.tags.clear();
        }
        let count = self.matches(catalog).len();
        ui.weak(match count {
            1 => format!("1 {}", self.noun),
            n => format!("{n} {}s", self.noun),
        });
        self.grid(ui, catalog, thumbs, chosen);
    }

    /// A drop-down of tags to tick; assets in any ticked tag are shown.
    fn tag_picker(&mut self, ui: &mut egui::Ui, catalog: &Catalog) {
        let name = |t: usize| catalog.tags.get(t).map_or("", |(name, _)| name.as_str());
        let mut ticked = self.tags.iter().map(|&t| name(t));
        let shown = match (ticked.next(), self.tags.len()) {
            (None, _) => "Any tag".to_owned(),
            (Some(first), 1) => first.to_owned(),
            (Some(first), n) => format!("{first} + {} more", n - 1),
        };
        let response = egui::ComboBox::from_id_salt((self.id, "tag"))
            .width(ui.available_width())
            .truncate()
            .selected_text(shown)
            .height(440.0)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show_ui(ui, |ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.tag_query)
                        .hint_text(format!("{} Find tags", icon::MAGNIFYING_GLASS))
                        .desired_width(f32::INFINITY),
                );
                let words: Vec<String> = self
                    .tag_query
                    .split_whitespace()
                    .map(str::to_lowercase)
                    .collect();
                let listed: Vec<usize> = (0..catalog.tags.len())
                    .filter(|&t| {
                        let name = name(t).to_lowercase();
                        words.iter().all(|w| name.contains(w.as_str()))
                    })
                    .collect();
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(!self.tags.is_empty(), egui::Button::new("Uncheck all"))
                        .clicked()
                    {
                        self.tags.clear();
                    }
                    if !words.is_empty()
                        && ui
                            .add_enabled(!listed.is_empty(), egui::Button::new("Check all shown"))
                            .clicked()
                    {
                        self.tags.extend(&listed);
                    }
                });
                ui.separator();
                egui::ScrollArea::vertical()
                    .id_salt((self.id, "tags"))
                    .max_height(360.0)
                    .show(ui, |ui| {
                        if listed.is_empty() {
                            ui.weak("No tags match.");
                        }
                        for t in listed {
                            let held = catalog.tags[t].1.len();
                            let mut on = self.tags.contains(&t);
                            if ui
                                .checkbox(&mut on, format!("{} ({held})", name(t)))
                                .changed()
                            {
                                if on {
                                    self.tags.insert(t);
                                } else {
                                    self.tags.remove(&t);
                                }
                            }
                        }
                    });
            })
            .response;
        if self.tags.len() > 1 {
            response.on_hover_text(
                self.tags
                    .iter()
                    .map(|&t| name(t))
                    .collect::<Vec<_>>()
                    .join("\n"),
            );
        }
    }

    /// The search results as a grid of thumbnails; clicking one chooses it.
    fn grid(
        &mut self,
        ui: &mut egui::Ui,
        catalog: &Catalog,
        thumbs: &mut Thumbnails,
        chosen: &mut Option<AssetPath>,
    ) {
        let matches = std::mem::take(&mut self.matches);
        let fresh = std::mem::take(&mut self.fresh);
        let columns = browser::columns(ui);
        let mut scroll = egui::ScrollArea::vertical()
            .id_salt(self.id)
            .auto_shrink([false, false]);
        if std::mem::take(&mut self.reveal)
            && let Some(at) = chosen.as_ref().and_then(|p| {
                matches
                    .iter()
                    .position(|&i| catalog.assets[i as usize].path == *p)
            })
        {
            let row = browser::cell_size(ui.ctx()) + GAP;
            scroll = scroll.vertical_scroll_offset((at / columns) as f32 * row);
        } else if fresh {
            scroll = scroll.vertical_scroll_offset(0.0);
        }
        let mut clicked = None;
        let (form, measure) = (self.form, self.measure);
        browser::grid(ui, scroll, &matches, columns, |ui, &i| {
            let asset = &catalog.assets[i as usize];
            let on = chosen.as_ref() == Some(&asset.path);
            let response = browser::cell(ui, &asset.path, &asset.name, form, thumbs, on);
            let picture = browser::Picture::Asset {
                path: &asset.path,
                thumbs: &mut *thumbs,
                form,
                measure,
            };
            browser::peek(ui, &response, picture, |ui| {
                ui.strong(&asset.name);
                if !asset.folder.is_empty() {
                    ui.label(&asset.folder);
                }
                ui.weak(catalog.pack_name(asset));
            });
            if response.clicked() {
                clicked = Some(asset.path.clone());
            }
        });
        self.matches = matches;
        if clicked.is_some() {
            *chosen = clicked;
        }
    }
}

pub struct ObjectTool {
    pub browser: AssetBrowser,
    /// What clicking the map places.
    pub chosen: Option<AssetPath>,
    pub scale: f32,
    /// Radians, clockwise.
    pub rotation: f32,
    pub mirror: bool,
    /// The colour of objects that take one, if it's not to be their art's.
    pub color: Option<Color>,
    pub layer: i32,
    pub shadow: bool,
    /// Whether it stands in the water, on levels that have some.
    pub in_water: bool,
    /// How much it sways while the map is animated ([`Object::wiggle`]).
    pub wiggle: f32,
    /// Snap to half cells. Ctrl inverts it.
    pub snap: bool,
    pub variation: Variation,
    /// How far apart a drag scatters objects, in cells.
    pub spacing: f32,
    /// How far from the drag they can land, in cells.
    pub spread: f32,
    /// The next object's dice.
    pub(crate) roll: Roll,
    stroke: Option<Stroke>,
    wheel: Wheel,
}

/// A drag scattering objects.
struct Stroke {
    trail: Trail,
    placed: Vec<(ElementRef, Vec2)>,
    /// Everything it has added, as one undo step.
    edit: Option<Edit>,
}

impl Default for ObjectTool {
    fn default() -> Self {
        Self {
            browser: AssetBrowser::new("objects", "object").measured(),
            chosen: None,
            scale: 1.0,
            rotation: 0.0,
            mirror: false,
            color: None,
            layer: DEFAULT_LAYER,
            shadow: true,
            in_water: false,
            wiggle: 0.0,
            snap: false,
            variation: Variation::default(),
            spacing: 1.0,
            spread: 0.5,
            roll: Roll::new(),
            stroke: None,
            wheel: Wheel::default(),
        }
    }
}

impl ToolState for ObjectTool {
    /// A drag scattering objects puts them in the map as it goes.
    fn is_changing_map(&self) -> bool {
        self.is_busy()
    }

    fn cancel_drawing(&mut self) {}

    fn forget_level(&mut self) {
        self.stroke = None;
    }

    fn assets_changed(&mut self, assets: &AssetLibrary) {
        self.browser.forget_results();
        self.chosen.take_if(|p| !assets.contains(p));
    }
}

impl ObjectTool {
    /// Whether a drag is scattering objects.
    pub fn is_busy(&self) -> bool {
        self.stroke.is_some()
    }

    /// Sets the next object to be as `o` is, before any random variation.
    pub fn match_to(&mut self, o: &Object) {
        self.chosen = Some(o.texture.clone());
        self.scale = o.transform.scale.x.abs();
        self.rotation = o.transform.rotation.rem_euclid(std::f32::consts::TAU);
        self.mirror = o.mirror;
        self.color = o.custom_color;
        self.layer = o.layer;
        self.shadow = o.shadow;
        self.in_water = o.in_water;
        self.wiggle = o.wiggle;
        self.browser.reveal();
    }

    /// The objects to choose from.
    pub fn assets_ui(&mut self, ui: &mut egui::Ui, catalog: &Catalog, thumbs: &mut Thumbnails) {
        self.browser.ui(ui, catalog, thumbs, &mut self.chosen);
    }

    /// How the next object will be placed.
    pub fn options_ui(
        &mut self,
        ui: &mut egui::Ui,
        catalog: &Catalog,
        assets: &AssetLibrary,
        thumbs: &mut Thumbnails,
        level: &Level,
    ) {
        catalog.chosen_ui(ui, self.chosen.as_ref(), Form::Thumb, thumbs);
        theme::form(ui, "object options", |ui| {
            ui.label("Scale");
            ui.add(
                egui::Slider::new(&mut self.scale, 0.1..=8.0)
                    // One picked up from the map can be past the ends.
                    .clamping(egui::SliderClamping::Edits)
                    .logarithmic(true)
                    .max_decimals(2),
            );
            ui.end_row();
            ui.label("Rotation");
            let mut degrees = self.rotation.to_degrees();
            if ui
                .add(
                    egui::DragValue::new(&mut degrees)
                        .range(-theme::FAR..=theme::FAR)
                        .suffix("°")
                        .speed(1.0),
                )
                .changed()
            {
                self.rotation = degrees.rem_euclid(360.0).to_radians();
            }
            ui.end_row();
            layer_row(ui, &mut self.layer, level);
            if self.chosen.as_ref().is_some_and(|p| assets.is_colorable(p)) {
                tint::object_row(ui, &mut self.color);
            }
            let label = ui.label(WIGGLE).on_hover_text(WIGGLE_HINT);
            ui.add(wiggle_slider(&mut self.wiggle))
                .labelled_by(label.id)
                .on_hover_text(WIGGLE_HINT);
            ui.end_row();
        });
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut self.shadow, "Shadow");
            ui.checkbox(&mut self.mirror, "Flipped");
            if level.water.is_some() {
                ui.checkbox(&mut self.in_water, IN_WATER)
                    .on_hover_text(IN_WATER_HINT);
            }
            ui.checkbox(&mut self.snap, "Snap")
                .on_hover_text("Snap to half grid cells. Hold Ctrl while moving to invert.");
        });
        self.scatter_ui(ui);
    }

    /// What's used now and then, folded away: how each object differs from
    /// the last, and what a drag drops.
    fn scatter_ui(&mut self, ui: &mut egui::Ui) {
        let note = if self.variation.is_off() { "off" } else { "on" };
        theme::fold(ui, VARIATION, note, false, |ui| {
            let v = &mut self.variation;
            theme::form(ui, "object variation", |ui| {
                ui.label("Turn");
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut v.turn, Turn::Off, "Off");
                    ui.selectable_value(&mut v.turn, Turn::Steps, "90°");
                    ui.selectable_value(&mut v.turn, Turn::Any, "Any");
                });
                ui.end_row();
                ui.label("Size")
                    .on_hover_text("How much bigger or smaller than Scale each object can be");
                ui.add(
                    egui::Slider::new(&mut v.size, 0.0..=90.0)
                        .integer()
                        .prefix("±")
                        .suffix("%"),
                );
                ui.end_row();
                ui.label("Flip");
                ui.checkbox(&mut v.flip, "Random");
                ui.end_row();
            });
            let reroll = ui
                .add_enabled(!v.is_off(), egui::Button::new("Re-roll"))
                .on_hover_text("New random turn, size and flip for the next object (Q)")
                .on_disabled_hover_text("Turn on some variation first")
                .clicked();
            if reroll {
                self.reroll();
            }
        });
        theme::fold(ui, DRAGGING, "", false, |ui| {
            theme::form(ui, "object scatter", |ui| {
                ui.label("Spacing")
                    .on_hover_text("How far apart a drag drops objects, in cells");
                ui.add(
                    egui::Slider::new(&mut self.spacing, 0.1..=20.0)
                        .logarithmic(true)
                        .max_decimals(2),
                );
                ui.end_row();
                ui.label("Spread")
                    .on_hover_text("How far from the drag objects can land, in cells");
                ui.add(
                    egui::Slider::new(&mut self.spread, 0.0..=20.0)
                        .logarithmic(true)
                        .smallest_positive(0.1)
                        .max_decimals(2),
                );
                ui.end_row();
            });
        });
    }

    /// Whether the mouse wheel changes the object about to be placed, rather
    /// than zooming the map: with Ctrl/Cmd (scale) or Alt (rotation) held.
    fn takes_wheel(&self, modifiers: Modifiers) -> bool {
        self.chosen.is_some() && Wheel::takes(modifiers)
    }

    /// Takes this frame's Ctrl/Alt wheel notches, before the map sees them.
    /// Returns whether the map must leave the wheel alone.
    pub fn claim_wheel(&mut self, ui: &egui::Ui) -> bool {
        let chosen = self.chosen.is_some();
        self.wheel.claim(ui, |m| chosen && Wheel::takes(m))
    }

    /// Ctrl/Cmd + wheel scales the next object, Alt + wheel turns it.
    fn wheel_ui(&mut self, ui: &egui::Ui) {
        let modifiers = ui.input(|i| i.modifiers);
        let takes = self.takes_wheel(modifiers);
        self.wheel
            .apply(modifiers, takes, &mut self.scale, &mut self.rotation);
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
        assets: &AssetLibrary,
        thumbs: &mut Thumbnails,
    ) -> Changed {
        let mut changed = Changed::default();
        if !panning && response.hovered() {
            self.wheel_ui(ui);
        }
        if !panning && !ui.ctx().egui_wants_keyboard_input() {
            let key = |m: Modifiers, k: Key| ui.input_mut(|i| i.consume_key(m, k));
            if key(Modifiers::SHIFT, Key::R) {
                self.turn(-std::f32::consts::FRAC_PI_2);
            } else if key(Modifiers::NONE, Key::R) {
                self.turn(std::f32::consts::FRAC_PI_2);
            }
            if key(Modifiers::NONE, Key::F) {
                self.mirror ^= true;
            }
            if !self.is_busy() && key(Modifiers::NONE, Key::Q) {
                self.reroll();
            }
            if self.is_busy() && key(Modifiers::NONE, Key::Escape) {
                changed.merge(self.abandon(t));
            }
        }

        // The one set doesn't count for objects that don't take one.
        let color = self.color.filter(|_| {
            let chosen = self.chosen.as_ref();
            chosen.is_some_and(|p| assets.is_colorable(p))
        });
        let cell = t.doc.grid.cell_size;
        let step = cell * 0.5;
        let snapping = self.wheel.snaps(self.snap);
        let snap = |p: Vec2| {
            if snapping {
                (p / step).round() * step
            } else {
                p
            }
        };
        let world = ui
            .input(|i| i.pointer.latest_pos())
            .map(|p| view.to_world(p));
        let at = world.map(snap);
        if !panning
            && self.chosen.is_some()
            && response.drag_started_by(PointerButton::Primary)
            && let Some(origin) = ui.input(|i| i.pointer.press_origin())
        {
            let origin = view.to_world(origin);
            self.stroke = Some(Stroke {
                trail: Trail::new(origin, self.spacing * cell),
                placed: Vec::new(),
                edit: None,
            });
        }
        if let Some(p) = world.filter(|_| self.is_busy()) {
            changed.merge(self.spray(t, p, color, &snap));
        }
        if self.is_busy() && !response.dragged_by(PointerButton::Primary) {
            changed.merge(self.finish(t));
        }

        if !panning
            && response.clicked_by(PointerButton::Primary)
            && let Some(p) = response.interact_pointer_pos()
            && let Some(texture) = self.chosen.clone()
        {
            changed.merge(self.place(t, texture, color, snap(view.to_world(p))));
        }

        let hovered = response.hovered() && !panning;
        if hovered {
            ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
        }
        let look = self.look();
        let previewing = hovered && !self.is_busy();
        if let (Some(at), Some(path), true) = (at, &self.chosen, previewing) {
            // The object as it will land, see-through.
            place::sprite(
                &ui.painter_at(view.rect),
                view,
                thumbs,
                path,
                at,
                look.rotation,
                Vec2::splat(look.scale),
                look.mirror,
                color,
            );
        }
        if let (Some(at), true) = (at, hovered) {
            let painter = ui.painter_at(view.rect);
            let stroke = egui::Stroke::new(1.5, ACCENT);
            painter.circle_stroke(view.to_screen(at), 3.0, stroke);
            if self.is_busy() {
                let radius = self.spread * cell / view.world_per_point();
                painter.circle_stroke(view.to_screen(at), radius, stroke);
            }
        }
        changed
    }

    /// How the next object will look.
    fn look(&self) -> Look {
        let base = Look {
            rotation: self.rotation,
            scale: self.scale,
            mirror: self.mirror,
        };
        self.variation.apply(base, self.roll)
    }

    /// The next object, at `position` on `level`.
    fn object(
        &self,
        level: &Level,
        texture: AssetPath,
        color: Option<Color>,
        position: Vec2,
    ) -> Object {
        let look = self.look();
        Object {
            // Without water the choice isn't shown, so it doesn't count.
            in_water: self.in_water && level.water.is_some(),
            wiggle: self.wiggle,
            glow: Default::default(),
            id: 0,
            transform: Transform {
                position,
                rotation: look.rotation,
                scale: Vec2::splat(look.scale),
            },
            mirror: look.mirror,
            texture,
            layer: self.layer,
            shadow: self.shadow,
            blocks: mappie_doc::Blocks::None,
            custom_color: color,
            height: Default::default(),
        }
    }

    /// Carries the scattering drag on to `to`.
    fn spray(
        &mut self,
        t: &mut Target,
        to: Vec2,
        color: Option<Color>,
        snap: &impl Fn(Vec2) -> Vec2,
    ) -> Changed {
        let (Some(mut stroke), Some(texture)) = (self.stroke.take(), self.chosen.clone()) else {
            return Changed::default();
        };
        let cell = t.doc.grid.cell_size;
        let map = t.doc.grid.world_size();
        let gap = self.spacing * cell * MIN_GAP;
        let spread = self.spread * cell;
        let mut b = EditBuilder::new(t.doc, t.level, "Scatter objects");
        for step in stroke.trail.walk(to) {
            let p = snap(step + scatter::offset_within(spread));
            let on_map = p.cmpge(Vec2::ZERO).all() && p.cmple(map).all();
            let crowded = stroke.placed.iter().any(|(_, q)| q.distance(p) < gap);
            if on_map && !crowded {
                let object = self.object(b.level(), texture.clone(), color, p);
                let r = b.add(Element::Object(object));
                stroke.placed.push((r, p));
                self.roll = Roll::new();
            }
        }
        let edit = b.finish();
        let changed = Changed {
            geometry: !edit.is_empty(),
            ..Changed::default()
        };
        match &mut stroke.edit {
            Some(so_far) => so_far.extend(edit),
            None => stroke.edit = Some(edit),
        }
        self.stroke = Some(stroke);
        changed
    }

    /// Ends the drag as one undo step, selecting what it scattered.
    fn finish(&mut self, t: &mut Target) -> Changed {
        let Some(stroke) = self.stroke.take() else {
            return Changed::default();
        };
        let Some(edit) = stroke.edit.filter(|e| !e.is_empty()) else {
            return Changed::default();
        };
        *t.selection = stroke.placed.iter().map(|&(r, _)| r).collect();
        t.commit(edit)
    }

    /// Takes back everything the drag has scattered.
    fn abandon(&mut self, t: &mut Target) -> Changed {
        let Some(mut edit) = self.stroke.take().and_then(|s| s.edit) else {
            return Changed::default();
        };
        edit.undo(t.doc);
        Changed {
            geometry: true,
            ..Changed::default()
        }
    }

    /// New dice for the next object, when the preview isn't what's wanted.
    fn reroll(&mut self) {
        self.roll = Roll::new();
    }

    fn turn(&mut self, by: f32) {
        self.rotation = (self.rotation + by).rem_euclid(std::f32::consts::TAU);
    }

    fn place(
        &mut self,
        t: &mut Target,
        texture: AssetPath,
        color: Option<Color>,
        position: Vec2,
    ) -> Changed {
        let mut b = EditBuilder::new(t.doc, t.level, "Place object");
        let object = self.object(b.level(), texture, color, position);
        let placed = b.add(Element::Object(object));
        let edit = b.finish();
        self.roll = Roll::new();
        *t.selection = [placed].into_iter().collect();
        t.commit(edit)
    }
}

/// Ctrl/Cmd + wheel and Alt + wheel over the map, for changing the scale
/// and turn of what's about to be placed instead of zooming.
#[derive(Default)]
pub struct Wheel {
    /// Wheel movement, in notches, not yet turned into a change of scale or
    /// rotation.
    wheel: f32,
    /// Notches taken this frame, signed, by `claim`.
    notches: f32,
    /// The wheel is ours until the scroll it started dies down, so egui's
    /// smoothing doesn't zoom the map after Ctrl or Alt is let go.
    held: bool,
    ctrl: Ctrl,
}

/// What holding Ctrl/Cmd is for, as it both scales with the wheel and
/// inverts Snap. Inverting moves the preview by up to half a step, far from
/// the cursor when zoomed in, so it waits until it's clearly what's wanted.
#[derive(Clone, Copy, Default, PartialEq)]
enum Ctrl {
    #[default]
    Up,
    /// Held since the pointer was here, and not used for anything yet.
    Held(Option<Pos2>),
    /// The pointer moved with it held, so it inverts Snap.
    Snap,
    /// The wheel turned with it held, so it only scales until it's let go.
    Scale,
}

/// How far the pointer moves, in points, with Ctrl held before that inverts
/// Snap: more than a hand drifts while turning the wheel.
const CTRL_MOVE: f32 = 6.0;

impl Wheel {
    /// Whether these keys make the wheel scale or turn.
    pub fn takes(modifiers: Modifiers) -> bool {
        modifiers.command || modifiers.alt
    }

    /// Takes this frame's notches that `takes` wants, before the map sees
    /// them. Returns whether the map must leave the wheel alone: from a
    /// notch this takes until the scroll settles or a plain notch comes.
    /// Reads the raw events because egui spreads a notch over frames.
    pub fn claim(&mut self, ui: &egui::Ui, takes: impl Fn(Modifiers) -> bool) -> bool {
        let (events, scrolling) = ui.input(|i| {
            let events: Vec<(bool, f32)> = i
                .raw
                .events
                .iter()
                .filter_map(|e| match e {
                    egui::Event::MouseWheel {
                        unit,
                        delta,
                        modifiers,
                        ..
                    } => {
                        // Shift, or a sideways trackpad swipe, can put it on x.
                        let d = if delta.y != 0.0 { delta.y } else { delta.x };
                        let notches = match unit {
                            egui::MouseWheelUnit::Line => d,
                            egui::MouseWheelUnit::Point => d / WHEEL_POINTS,
                            egui::MouseWheelUnit::Page => d * 3.0,
                        };
                        Some((takes(*modifiers), notches))
                    }
                    _ => None,
                })
                .collect();
            (events, i.is_scrolling())
        });
        self.notches = 0.0;
        if !scrolling {
            self.held = false;
        }
        for (taken, notches) in events {
            self.held = taken;
            if taken {
                self.notches += notches;
            }
        }
        self.follow_ctrl(ui);
        self.held
    }

    /// Works out what Ctrl is being held for, after this frame's notches.
    fn follow_ctrl(&mut self, ui: &egui::Ui) {
        let (command, pointer, dragging) = ui.input(|i| {
            let p = &i.pointer;
            (
                i.modifiers.command,
                p.latest_pos(),
                p.is_decidedly_dragging(),
            )
        });
        if !command {
            self.ctrl = Ctrl::Up;
            return;
        }
        if self.ctrl == Ctrl::Up {
            self.ctrl = Ctrl::Held(pointer);
        }
        if self.notches != 0.0 {
            self.ctrl = Ctrl::Scale;
        } else if let Ctrl::Held(from) = self.ctrl {
            let moved = from
                .zip(pointer)
                .is_some_and(|(a, b)| a.distance(b) > CTRL_MOVE);
            if moved || dragging {
                self.ctrl = Ctrl::Snap;
            }
        }
    }

    /// Whether Ctrl is held and the wheel has turned with it.
    pub fn is_scaling(&self) -> bool {
        self.ctrl == Ctrl::Scale
    }

    /// Whether what's about to be placed snaps, given its Snap setting.
    pub fn snaps(&self, setting: bool) -> bool {
        setting != (self.ctrl == Ctrl::Snap)
    }

    /// Turns the notches claimed into changes: Ctrl/Cmd scales by 0.1 a
    /// notch, Alt turns 5° a notch. Up is bigger and clockwise. `takes` is
    /// whether the wheel is wanted now at all.
    pub fn apply(
        &mut self,
        modifiers: Modifiers,
        takes: bool,
        scale: &mut f32,
        rotation: &mut f32,
    ) {
        let steps = self.steps(takes);
        if steps == 0.0 {
            return;
        }
        if modifiers.command {
            *scale = wheel_scale(*scale, steps);
        } else {
            *rotation = wheel_rotation(*rotation, steps);
        }
    }

    /// The whole notches claimed, up above zero, keeping what's left of one
    /// for the next. `takes` is whether the wheel is wanted now at all.
    pub fn steps(&mut self, takes: bool) -> f32 {
        if !takes {
            self.wheel = 0.0;
            return 0.0;
        }
        self.wheel += std::mem::take(&mut self.notches);
        let steps = self.wheel.trunc();
        self.wheel -= steps;
        steps
    }
}

/// How far a trackpad moves for one wheel notch, in points.
const WHEEL_POINTS: f32 = 50.0;

/// `scale` after `steps` wheel notches of 0.1, kept to whole hundredths and
/// within the scale slider's range.
fn wheel_scale(scale: f32, steps: f32) -> f32 {
    ((scale + 0.1 * steps) * 100.0).round().clamp(10.0, 800.0) / 100.0
}

/// `rotation` (radians) after `steps` wheel notches of 5°.
fn wheel_rotation(rotation: f32, steps: f32) -> f32 {
    let degrees = rotation.to_degrees() + 5.0 * steps;
    ((degrees * 1000.0).round() / 1000.0)
        .rem_euclid(360.0)
        .to_radians()
}

/// Picks the layer something draws on: one of the level's by name, or any
/// number typed beside it, for a place between the named ones. `current`
/// is `None` for a group on different layers. Returns the new layer when
/// it's changed, and whether it's a drag going on (to fold into one undo
/// step). `label` names it for screen readers.
pub fn layer_ui(
    ui: &mut egui::Ui,
    id: &str,
    current: Option<i32>,
    layers: &[Layer],
    label: egui::Id,
) -> Option<(i32, bool)> {
    let mut chosen = None;
    ui.horizontal(|ui| {
        if !layers.is_empty() {
            let named = |z: i32| layers.iter().find(|l| l.z == z);
            let text = match current {
                None => "Mixed",
                Some(z) => named(z).map_or("Custom", |l| l.name.as_str()),
            };
            let mut picked = current;
            egui::ComboBox::from_id_salt(id)
                .selected_text(text)
                // Room for every layer a map starts with, without scrolling.
                .height(320.0)
                .show_ui(ui, |ui| {
                    // Topmost first, as they're stacked on the map.
                    let mut above_walls = true;
                    for l in layers.iter().rev() {
                        if above_walls && l.z < WALL_LAYER {
                            above_walls = false;
                            ui.weak("Walls and doors");
                        }
                        ui.selectable_value(&mut picked, Some(l.z), &l.name);
                    }
                })
                .response
                .labelled_by(label);
            if picked != current
                && let Some(z) = picked
            {
                chosen = Some((z, false));
            }
        }
        // A group on different layers has no one number to show.
        if let Some(mut z) = current {
            let r = ui
                .add(egui::DragValue::new(&mut z).speed(1.0))
                .on_hover_text(format!(
                    "Higher layers draw over lower ones; walls and doors are at \
                     {WALL_LAYER}. On one layer, patterns are under paths and paths \
                     under objects."
                ))
                .labelled_by(label);
            if r.changed() {
                chosen = Some((z, r.dragged() && !r.drag_started()));
            }
        }
    });
    chosen
}

/// The "Layer" row of a tool's options: where what it makes next will go.
pub fn layer_row(ui: &mut egui::Ui, layer: &mut i32, level: &Level) {
    let label = ui.label("Layer");
    if let Some((z, _)) = layer_ui(ui, "tool layer", Some(*layer), &level.layers, label.id) {
        *layer = z;
    }
    ui.end_row();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wheel_steps_stay_round_and_in_range() {
        let mut scale = 1.0;
        for _ in 0..7 {
            scale = wheel_scale(scale, 1.0);
        }
        assert_eq!(scale, 1.7);
        assert_eq!(wheel_scale(0.15, -1.0), 0.1, "never below the slider");
        assert_eq!(wheel_scale(7.95, 2.0), 8.0, "nor above it");

        let mut turned = 0.0;
        for _ in 0..72 {
            turned = wheel_rotation(turned, 1.0);
        }
        assert!(
            turned.to_degrees() < 1e-3,
            "a full turn: {}",
            turned.to_degrees()
        );
        assert!((wheel_rotation(0.0, -1.0).to_degrees() - 355.0).abs() < 1e-3);
    }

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
        let any = BTreeSet::new();
        let barrel = BTreeSet::from([0]);
        assert_eq!(catalog.search("wood", &any), [0, 2]);
        assert_eq!(catalog.search("WOOD barrel", &any), [0]);
        assert_eq!(catalog.search("", &barrel), [0, 1]);
        assert_eq!(catalog.search("furniture", &barrel), [] as [u32; 0]);
        assert_eq!(catalog.search("built-in barrel", &any), [0, 1]);
    }

    #[test]
    fn ticking_several_tags_shows_whats_in_any_of_them() {
        let catalog = Catalog {
            assets: vec![
                asset("Pot", "Kitchen", "Kitchen Cookware"),
                asset("Knife", "Kitchen", "Kitchen Utensils"),
                asset("Bed", "Bedroom", "Bedroom"),
                asset("Spoon", "Kitchen", "Kitchen Utensils Kitchen Cookware"),
            ],
            pack_names: vec!["Built-in".into()],
            tags: vec![
                ("Bedroom".into(), vec![2]),
                ("Kitchen Cookware".into(), vec![0, 3]),
                ("Kitchen Utensils".into(), vec![1, 3]),
            ],
        };
        let kitchen = BTreeSet::from([1, 2]);
        assert_eq!(catalog.search("", &kitchen), [0, 1, 3]);
        assert_eq!(catalog.search("o", &kitchen), [0, 3]);
        assert_eq!(catalog.search("", &BTreeSet::from([0, 2])), [1, 2, 3]);
    }
}
