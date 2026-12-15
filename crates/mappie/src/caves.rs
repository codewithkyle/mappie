//! The cave tool: paint a cave's floor anywhere, and rock walls follow its
//! edge.
//!
//! Brush modes paint, erase or smooth the floor, or mark where the edge is
//! left open as an entrance. The shape mode fills a drawn shape (the room
//! tool's drawing) and cuts it out with Alt. Right-dragging, or Alt, does
//! the opposite of the brush.

use eframe::egui::{self, Color32};
use mappie_assets::AssetLibrary;
use mappie_doc::area::{Mask, StrokeMode};
use mappie_doc::cave::{CaveChange, Part};
use mappie_doc::{AssetPath, Cave, Grid, Level};

use crate::brush::{self, AreaBrush, Change, Job, Painted};
use crate::room::{Asset, picker};
use crate::select::{Changed, Target};
use crate::theme::{self, icon};
use crate::thumbs::{Form, Thumbnails};
use crate::viewport::View;

/// What an entrance brush looks like.
const ENTRANCE: Color32 = Color32::from_rgb(120, 200, 255);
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

impl Painted for Cave {
    type Part = Part;
    const AREA: Part = Part::Area;

    fn on(level: &mut Level) -> &mut Option<Self> {
        &mut level.cave
    }

    fn mask(&self, part: Part) -> &Mask {
        Cave::mask(self, part)
    }

    fn mask_mut(&mut self, part: Part) -> &mut Mask {
        Cave::mask_mut(self, part)
    }

    fn fits(&self, grid: &Grid) -> bool {
        self.area.fits(grid) && self.entrances.fits(grid)
    }

    fn fit(&mut self, grid: &Grid) {
        Cave::fit(self, grid);
    }

    fn commit(t: &mut Target, label: &str, change: Change<Self>) -> Changed {
        let change = match change {
            Change::Replaced { before, after } => CaveChange::Replaced { before, after },
            Change::Painted { part, change } => CaveChange::Painted { part, change },
        };
        t.commit_cave(label, change)
    }
}

pub struct CaveTool {
    pub mode: Mode,
    /// The floor and walls for a new cave.
    pub floor: AssetPath,
    pub wall: AssetPath,
    floor_query: String,
    wall_query: String,
    brush: AreaBrush<Cave>,
}

impl Default for CaveTool {
    fn default() -> Self {
        Self {
            mode: Mode::Paint,
            floor: AssetPath::new(),
            wall: AssetPath::new(),
            floor_query: String::new(),
            wall_query: String::new(),
            brush: AreaBrush::default(),
        }
    }
}

impl CaveTool {
    /// A stroke is being painted.
    pub fn is_busy(&self) -> bool {
        self.brush.is_busy()
    }

    /// Forgets what's in progress, because the map it was on has gone.
    pub fn cancel(&mut self) {
        self.brush.cancel();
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
        if brush::mode_buttons(ui, &MODES, &mut self.mode) {
            self.brush.cancel_shape();
        }
        self.brush
            .options_ui(ui, "cave brush", self.mode == Mode::Shape);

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
            if theme::color_button(ui, &mut c.ground_color).changed() {
                label = Some("Change cave floor colour");
            }
            ui.end_row();
            ui.label("Wall colour");
            if theme::color_button(ui, &mut c.wall_color).changed() {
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
        let mode = self.mode;
        let some = |p: &AssetPath| (!p.is_empty()).then(|| p.clone());
        let (floor, wall) = (some(&self.floor), some(&self.wall));
        let paint_or_erase = |erase: bool| {
            if erase {
                StrokeMode::Erase
            } else {
                StrokeMode::Paint
            }
        };
        let job = Job {
            shape: mode == Mode::Shape,
            start: &|opposite| match mode {
                Mode::Entrance => (Part::Entrances, paint_or_erase(opposite)),
                Mode::Smooth if !opposite => (Part::Area, StrokeMode::Smooth),
                _ => (
                    Part::Area,
                    paint_or_erase((mode == Mode::Erase) != opposite),
                ),
            },
            // A new cave over the map, with the chosen floor and walls.
            make: &|grid| Cave {
                texture: floor.clone(),
                wall_texture: wall.clone(),
                ..Cave::new(grid)
            },
            stroke: &|part, stroke| match (part, stroke) {
                (Part::Entrances, _) => "Paint cave entrance",
                (_, StrokeMode::Smooth) => "Smooth cave",
                _ => "Paint cave",
            },
            fill: ["Fill cave", "Cut cave"],
            ring: (mode == Mode::Entrance).then_some(ENTRANCE),
        };
        self.brush.ui(ui, response, view, panning, t, &job)
    }
}
