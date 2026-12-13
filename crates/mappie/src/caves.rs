//! The cave tool: paint a cave's floor anywhere, and rock walls follow its
//! edge.
//!
//! Brush modes paint, erase or smooth the floor, or mark where the edge is
//! left open as an entrance. The shape mode fills a drawn shape (the room
//! tool's drawing) and cuts it out with Alt. Right-dragging, or Alt, does
//! the opposite of the brush.

use eframe::egui::{self, Color32, CursorIcon, Key, Modifiers};
use glam::Vec2;
use mappie_assets::AssetLibrary;
use mappie_doc::area::{MaskChange, Stroke, StrokeMode};
use mappie_doc::cave::{CaveChange, Part};
use mappie_doc::terrain::Brush;
use mappie_doc::{AssetPath, Cave, Color};

use crate::line;
use crate::polygon::Polygon;
use crate::room::{Asset, picker};
use crate::select::{ACCENT, Changed, Target};
use crate::theme::{self, icon};
use crate::thumbs::{Form, Thumbnails};
use crate::viewport::View;

const CUT: Color32 = Color32::from_rgb(255, 96, 80);
/// What an entrance brush looks like.
const ENTRANCE: Color32 = Color32::from_rgb(120, 200, 255);
/// Radius limits, in cells.
const MIN_RADIUS: f32 = 0.25;
const MAX_RADIUS: f32 = 20.0;
/// What one press of [ or ] changes the radius by.
const RADIUS_STEP: f32 = 1.25;
/// The floor and walls a new cave gets, if they're there.
const DEFAULT_FLOOR: &str = "res://textures/caves/rocky/floor.png";
const DEFAULT_WALL: &str = "res://textures/caves/rocky/wall.png";

/// What the tool does on the map.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Paint,
    Erase,
    Smooth,
    /// Fill a drawn shape.
    Shape,
    /// Mark where the edge is open.
    Entrance,
}

const MODES: [(Mode, &str, &str, &str); 5] = [
    (
        Mode::Paint,
        icon::PAINT_BRUSH,
        "Paint",
        "Paint cave floor. Right-drag or hold Alt to erase.",
    ),
    (Mode::Erase, icon::ERASER, "Erase", "Erase cave floor"),
    (
        Mode::Smooth,
        icon::DROP,
        "Smooth",
        "Round off the cave's edge where you brush",
    ),
    (
        Mode::Shape,
        icon::POLYGON,
        "Shape",
        "Fill a shape: drag a rectangle or click corners. Hold Alt when finishing to cut it out.",
    ),
    (
        Mode::Entrance,
        icon::DOOR_OPEN,
        "Entrance",
        "Brush over the edge to open it: no rock, and light gets through. Right-drag or Alt closes it.",
    ),
];

/// The cave floors and walls the loaded packs provide: Dungeondraft's own
/// cave textures, and any floor tileset for floors.
pub fn cave_assets(lib: &AssetLibrary, tilesets: &[Asset]) -> (Vec<Asset>, Vec<Asset>) {
    let (mut floors, mut walls) = (Vec::new(), Vec::new());
    for (path, pack) in lib.textures() {
        let Some(rest) = path.split_once("/textures/caves/").map(|(_, r)| r) else {
            continue;
        };
        let file = rest.rsplit('/').next().unwrap_or(rest);
        let stem = file.rsplit_once('.').map_or(file, |(s, _)| s);
        let folder = rest.split('/').next().filter(|f| *f != file).unwrap_or("");
        let is_wall = stem.to_lowercase().contains("wall");
        let name = match folder {
            "" => stem.replace('_', " "),
            f => {
                let mut f = f.replace('_', " ");
                if let Some(c) = f.get_mut(0..1) {
                    c.make_ascii_uppercase();
                }
                format!("{f} cave {}", stem.replace('_', " "))
            }
        };
        let asset = Asset {
            path: path.to_owned(),
            name,
            pack: lib.packs()[pack].name().to_owned(),
        };
        if is_wall {
            walls.push(asset);
        } else {
            floors.push(asset);
        }
    }
    for list in [&mut floors, &mut walls] {
        list.sort_by(|a, b| (&a.name, &a.pack).cmp(&(&b.name, &b.pack)));
    }
    floors.extend(tilesets.iter().map(|a| Asset {
        path: a.path.clone(),
        name: a.name.clone(),
        pack: a.pack.clone(),
    }));
    (floors, walls)
}

/// A brush stroke in progress.
struct Painting {
    stroke: Stroke,
    part: Part,
    /// Where the brush last was.
    last: Vec2,
    /// The cave as it was, if the stroke had to make it (or make it fit the
    /// map) first; undo then puts all of it back.
    before: Option<Option<Cave>>,
}

pub struct CaveTool {
    pub mode: Mode,
    /// In cells.
    pub radius: f32,
    pub softness: f32,
    /// Snap shape corners to half cells.
    pub snap: bool,
    /// The floor and walls for a new cave.
    pub floor: AssetPath,
    pub wall: AssetPath,
    floor_query: String,
    wall_query: String,
    painting: Option<Painting>,
    shape: Polygon,
}

impl Default for CaveTool {
    fn default() -> Self {
        Self {
            mode: Mode::Paint,
            radius: 1.5,
            softness: 0.3,
            snap: true,
            floor: AssetPath::new(),
            wall: AssetPath::new(),
            floor_query: String::new(),
            wall_query: String::new(),
            painting: None,
            shape: Polygon::default(),
        }
    }
}

impl CaveTool {
    /// A stroke is being painted.
    pub fn is_busy(&self) -> bool {
        self.painting.is_some()
    }

    /// Forgets what's in progress, because the map it was on has gone.
    pub fn cancel(&mut self) {
        self.painting = None;
        self.shape.cancel();
    }

    /// The asset packs changed; what was chosen may be gone.
    pub fn assets_changed(&mut self, assets: &AssetLibrary) {
        for path in [&mut self.floor, &mut self.wall] {
            if !assets.contains(path) {
                path.clear();
            }
        }
    }

    /// Picks Dungeondraft's rocky cave for new caves, if it's there and
    /// nothing else is chosen.
    pub fn choose_defaults(&mut self, floors: &[Asset], walls: &[Asset]) {
        let pick = |list: &[Asset], want: &str| {
            list.iter()
                .find(|a| a.path == want)
                .or(list.first())
                .map(|a| a.path.clone())
                .unwrap_or_default()
        };
        if self.floor.is_empty() {
            self.floor = pick(floors, DEFAULT_FLOOR);
        }
        if self.wall.is_empty() {
            self.wall = pick(walls, DEFAULT_WALL);
        }
    }

    /// A new cave over the map, with the chosen floor and walls.
    fn new_cave(&self, t: &Target) -> Cave {
        let some = |p: &AssetPath| (!p.is_empty()).then(|| p.clone());
        Cave {
            texture: some(&self.floor),
            wall_texture: some(&self.wall),
            ..Cave::new(&t.doc.grid)
        }
    }

    /// The floor and walls to paint with. Choosing one changes the level's
    /// cave, if it has one; returns it changed, and what to call that.
    pub fn assets_ui(
        &mut self,
        ui: &mut egui::Ui,
        floors: &[Asset],
        walls: &[Asset],
        thumbs: &mut Thumbnails,
        cave: Option<&Cave>,
    ) -> Option<(Cave, &'static str)> {
        let height = ui.available_height();
        let current = |p: &Option<AssetPath>| p.clone().unwrap_or_default();
        let mut floor = cave.map_or_else(|| self.floor.clone(), |c| current(&c.texture));
        let mut wall = cave.map_or_else(|| self.wall.clone(), |c| current(&c.wall_texture));
        let (old_floor, old_wall) = (floor.clone(), wall.clone());

        ui.strong("Floor");
        picker(
            ui,
            "cave floors",
            &mut self.floor_query,
            floors,
            &mut floor,
            Form::Thumb,
            thumbs,
            height * 0.6,
        );
        ui.add_space(6.0);
        ui.strong("Walls");
        let rest = ui.available_height();
        picker(
            ui,
            "cave walls",
            &mut self.wall_query,
            walls,
            &mut wall,
            Form::Strip,
            thumbs,
            rest,
        );
        if floors.is_empty() && walls.is_empty() {
            ui.weak("No cave textures found, so caves are plain colours. Dungeondraft's own assets have some.");
        }

        let some = |p: AssetPath| (!p.is_empty()).then_some(p);
        if floor != old_floor {
            self.floor = floor.clone();
            if let Some(c) = cave {
                let mut c = c.clone();
                c.texture = some(floor);
                return Some((c, "Change cave floor"));
            }
        }
        if wall != old_wall {
            self.wall = wall.clone();
            if let Some(c) = cave {
                let mut c = c.clone();
                c.wall_texture = some(wall);
                return Some((c, "Change cave walls"));
            }
        }
        None
    }

    /// The brush, then the level's cave's settings. Returns the cave
    /// changed (or gone), what to call that, and whether it continues the
    /// last change (a slider or colour being dragged).
    pub fn options_ui(
        &mut self,
        ui: &mut egui::Ui,
        cave: Option<&Cave>,
    ) -> Option<(Option<Cave>, &'static str, bool)> {
        theme::section(ui, "Brush");
        ui.horizontal_wrapped(|ui| {
            for (mode, glyph, name, about) in MODES {
                let on = self.mode == mode;
                let button = egui::Button::selectable(on, format!("{glyph} {name}"));
                if ui.add(button).on_hover_text(about).clicked() {
                    self.mode = mode;
                    self.shape.cancel();
                }
            }
        });
        if self.mode == Mode::Shape {
            ui.checkbox(&mut self.snap, "Snap to grid")
                .on_hover_text("Snap corners to half grid cells. Hold Ctrl to invert.");
        } else {
            theme::form(ui, "cave brush", |ui| {
                ui.label("Radius");
                ui.add(
                    egui::Slider::new(&mut self.radius, MIN_RADIUS..=MAX_RADIUS)
                        .logarithmic(true)
                        .max_decimals(2),
                );
                ui.end_row();
                ui.label("Softness")
                    .on_hover_text("How much of the brush fades out towards its edge");
                ui.add(egui::Slider::new(&mut self.softness, 0.0..=1.0).max_decimals(2));
                ui.end_row();
            });
        }

        theme::section(ui, "Cave");
        let Some(cave) = cave.filter(|c| !c.is_empty()) else {
            ui.weak("This level has no cave yet. Paint one on the map.");
            return None;
        };
        let mut c = cave.clone();
        let mut label = None;
        let mut merge = true;
        theme::form(ui, "cave settings", |ui| {
            ui.label("Floor colour");
            if color_ui(ui, &mut c.ground_color) {
                label = Some("Change cave floor colour");
            }
            ui.end_row();
            ui.label("Wall colour");
            if color_ui(ui, &mut c.wall_color) {
                label = Some("Change cave wall colour");
            }
            ui.end_row();
            ui.label("Shading")
                .on_hover_text("How much the floor darkens towards the walls");
            if ui
                .add(egui::Slider::new(&mut c.shading, 0.0..=1.0).max_decimals(2))
                .changed()
            {
                label = Some("Change cave shading");
            }
            ui.end_row();
        });
        let blocks = ui.horizontal(|ui| {
            let label = ui.label("Rock blocks");
            crate::inspector::blocks_ui(ui, "cave blocks", Some(c.blocks), label.id)
        });
        if let Some(b) = blocks.inner {
            c.blocks = b;
            label = Some("Change cave blocking");
            merge = false;
        }
        if ui
            .checkbox(&mut c.fill_outside, "Solid rock outside")
            .on_hover_text("Fill everything outside the cave with the wall colour")
            .changed()
        {
            label = Some("Change cave fill");
            merge = false;
        }
        if ui.button(format!("{} Remove cave", icon::TRASH)).clicked() {
            return Some((None, "Remove cave", false));
        }
        label.map(|l| (Some(c), l, merge))
    }

    /// Handles painting and shows the brush.
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        response: &egui::Response,
        view: &View,
        panning: bool,
        t: &mut Target,
    ) -> Changed {
        let mut changed = Changed::default();
        if !panning && !ui.ctx().egui_wants_keyboard_input() {
            changed.merge(self.keyboard(ui, t));
        }
        if self.mode == Mode::Shape {
            let cut = ui.input(|i| i.modifiers.alt);
            let step = line::step(ui, self.snap, t.doc.grid.cell_size);
            let finished = self.shape.update(ui, response, view, panning, step);
            self.shape.paint(
                ui,
                response,
                view,
                panning,
                step,
                if cut { CUT } else { ACCENT },
            );
            if let Some(shape) = finished {
                changed.merge(self.fill(t, &shape, !cut));
            }
            return changed;
        }

        let (alt, pressed, secondary, down) = ui.input(|i| {
            (
                i.modifiers.alt,
                i.pointer.primary_pressed(),
                i.pointer.secondary_pressed(),
                i.pointer.primary_down() || i.pointer.secondary_down(),
            )
        });
        let pointer = ui
            .input(|i| i.pointer.latest_pos())
            .map(|p| view.to_world(p));
        let hovered = response.hovered() && !panning;
        let opposite = alt || secondary;
        if (pressed || secondary)
            && hovered
            && self.painting.is_none()
            && let Some(p) = pointer
        {
            self.begin(t, p, opposite);
        }
        let cell = t.doc.grid.cell_size;
        let brush = Brush {
            radius: self.radius * cell,
            strength: 1.0,
            softness: self.softness,
        };
        let level = t.level;
        if let Some(painting) = &mut self.painting
            && let Some(cave) = &mut t.doc.levels[level].cave
            && let Some(p) = pointer
        {
            let mask = cave.mask_mut(painting.part);
            if painting
                .stroke
                .paint(mask, painting.last, p, &brush)
                .is_some()
            {
                changed.geometry = true;
            }
            painting.last = p;
        }
        if !down {
            changed.merge(self.finish(t));
        }

        if hovered {
            ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
        }
        if let Some(p) = pointer.filter(|_| hovered || self.is_busy()) {
            let erasing = self
                .painting
                .as_ref()
                .map_or(opposite, |_| self.erasing_now(opposite));
            self.paint_brush(ui, view, p, &brush, erasing);
        }
        changed
    }

    /// Whether the brush takes away, given whether its opposite is held.
    fn erasing_now(&self, opposite: bool) -> bool {
        (self.mode == Mode::Erase) != opposite
    }

    fn keyboard(&mut self, ui: &egui::Ui, t: &mut Target) -> Changed {
        let key = |k: Key| ui.input_mut(|i| i.consume_key(Modifiers::NONE, k));
        if key(Key::OpenBracket) {
            self.radius = (self.radius / RADIUS_STEP).max(MIN_RADIUS);
        }
        if key(Key::CloseBracket) {
            self.radius = (self.radius * RADIUS_STEP).min(MAX_RADIUS);
        }
        if self.is_busy() && key(Key::Escape) {
            return self.abandon(t);
        }
        Changed::default()
    }

    /// Starts a stroke at `p`, making the cave first if there isn't one.
    fn begin(&mut self, t: &mut Target, p: Vec2, opposite: bool) {
        let (part, mode) = match self.mode {
            Mode::Entrance => (
                Part::Entrances,
                if opposite {
                    StrokeMode::Erase
                } else {
                    StrokeMode::Paint
                },
            ),
            Mode::Smooth if !opposite => (Part::Area, StrokeMode::Smooth),
            _ => (
                Part::Area,
                if self.erasing_now(opposite) {
                    StrokeMode::Erase
                } else {
                    StrokeMode::Paint
                },
            ),
        };
        let before = self.prepare(t);
        let cell = t.doc.grid.cell_size;
        let Some(cave) = &t.doc.levels[t.level].cave else {
            return;
        };
        self.painting = Some(Painting {
            stroke: Stroke::begin(cave.mask(part), cell, mode),
            part,
            last: p,
            before,
        });
    }

    /// Makes sure the level has a cave that fits the map. Returns the cave
    /// as it was if it had to change it.
    fn prepare(&self, t: &mut Target) -> Option<Option<Cave>> {
        let grid = t.doc.grid.clone();
        let new = self.new_cave(t);
        let level = &mut t.doc.levels[t.level];
        match &mut level.cave {
            Some(c) if c.area.fits(&grid) && c.entrances.fits(&grid) => None,
            Some(c) => {
                let old = c.clone();
                c.fit(&grid);
                Some(Some(old))
            }
            None => {
                level.cave = Some(new);
                Some(None)
            }
        }
    }

    /// Ends the stroke as one undo step.
    fn finish(&mut self, t: &mut Target) -> Changed {
        let Some(painting) = self.painting.take() else {
            return Changed::default();
        };
        let label = match (painting.part, self.mode) {
            (Part::Entrances, _) => "Paint cave entrance",
            (_, Mode::Smooth) => "Smooth cave",
            _ => "Paint cave",
        };
        let level = t.level;
        let Some(cave) = &t.doc.levels[level].cave else {
            return Changed::default();
        };
        let painted = painting.stroke.finish(cave.mask(painting.part));
        let change = match painting.before {
            Some(before) if painted.is_some() => CaveChange::Replaced {
                before,
                after: Some(cave.clone()),
            },
            Some(before) => {
                // Nothing was painted, so take back making the cave.
                t.doc.levels[level].cave = before;
                return Changed::default();
            }
            None => match painted {
                Some(change) => CaveChange::Painted {
                    part: painting.part,
                    change,
                },
                None => return Changed::default(),
            },
        };
        t.commit_cave(label, change)
    }

    /// Takes back the stroke being painted.
    fn abandon(&mut self, t: &mut Target) -> Changed {
        let Some(painting) = self.painting.take() else {
            return Changed::default();
        };
        let level = &mut t.doc.levels[t.level];
        match painting.before {
            Some(before) => level.cave = before,
            None => {
                if let Some(cave) = &mut level.cave {
                    painting.stroke.cancel(cave.mask_mut(painting.part));
                }
            }
        }
        Changed {
            geometry: true,
            ..Changed::default()
        }
    }

    /// Fills `shape` with cave floor, or cuts it out if `inside` is false.
    fn fill(&mut self, t: &mut Target, shape: &[Vec2], inside: bool) -> Changed {
        let before = self.prepare(t);
        let cell = t.doc.grid.cell_size;
        let level = t.level;
        let Some(cave) = &mut t.doc.levels[level].cave else {
            return Changed::default();
        };
        let old = cave.area.clone();
        let region = cave.area.fill(&[shape.to_vec()], inside, cell);
        let label = if inside { "Fill cave" } else { "Cut cave" };
        let change = match (before, region) {
            (Some(before), Some(_)) => CaveChange::Replaced {
                before,
                after: Some(cave.clone()),
            },
            (Some(before), None) => {
                t.doc.levels[level].cave = before;
                return Changed::default();
            }
            (None, Some(region)) => match MaskChange::between(&old, &cave.area, region) {
                Some(change) => CaveChange::Painted {
                    part: Part::Area,
                    change,
                },
                None => return Changed::default(),
            },
            (None, None) => return Changed::default(),
        };
        t.commit_cave(label, change)
    }

    /// A ring at the brush's edge, and one where it starts to fade.
    fn paint_brush(&self, ui: &egui::Ui, view: &View, p: Vec2, brush: &Brush, erasing: bool) {
        let color = if self.mode == Mode::Entrance {
            ENTRANCE
        } else if erasing {
            CUT
        } else {
            ACCENT
        };
        let painter = ui.painter_at(view.rect);
        let at = view.to_screen(p);
        let radius = brush.radius / view.world_per_point();
        painter.circle_stroke(at, radius, egui::Stroke::new(1.5, color));
        if brush.softness > 0.0 {
            let inner = radius * (1.0 - brush.softness);
            painter.circle_stroke(at, inner, egui::Stroke::new(1.0, color.gamma_multiply(0.5)));
        }
    }
}

/// A colour button. Returns whether it changed.
fn color_ui(ui: &mut egui::Ui, color: &mut Color) -> bool {
    let mut rgb = [color.r, color.g, color.b];
    let changed = ui.color_edit_button_srgb(&mut rgb).changed();
    if changed {
        *color = Color::rgba(rgb[0], rgb[1], rgb[2], color.a);
    }
    changed
}
