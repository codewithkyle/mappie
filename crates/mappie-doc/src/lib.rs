//! The Mappie document model and `.mappie` file format.
//!
//! Modeled on Dungeondraft's map structure so imports are lossless for
//! everything we understand, but owned by us: new features (lighting,
//! shadows...) add fields here rather than living in a sidecar.
//!
//! Asset references stay as Dungeondraft `res://` paths so they resolve
//! against the same asset packs.

pub mod area;
pub mod arrange;
pub mod cave;
pub mod clip;
mod color;
pub mod curve;
pub mod edit;
pub mod geom;
mod import;
pub mod levels;
pub mod look;
pub mod lut;
pub mod mvtt;
pub mod points;
pub mod portals;
pub mod print;
pub mod resize;
pub mod roofs;
pub mod rooms;
pub mod smoke;
pub mod spaces;
pub mod sun;
pub mod terrain;
mod tiles;
pub mod vtt;
pub mod water;

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use glam::Vec2;
use serde::{Deserialize, Serialize};

pub use look::Look;
pub use lut::Lut;
pub use smoke::Smoke;
pub use sun::{Sky, Sun};
pub use water::WaterEffects;

pub use color::Color;
pub use import::import_dungeondraft;

pub const FORMAT_NAME: &str = "mappie";
/// 2: floor tiles became elements (were a cell grid clipped to room outlines).
pub const FORMAT_VERSION: u32 = 2;

/// World units per grid cell, the same as Dungeondraft.
pub const CELL_SIZE: f32 = 256.0;

/// Unique within a document. Imported elements keep Dungeondraft's node id.
pub type ElementId = u64;

/// A `res://` asset path, e.g. `res://packs/FA35OB01/textures/objects/chair.png`.
pub type AssetPath = String;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error("not a mappie file")]
    NotMappie,
    #[error("mappie file version {0} is newer than this build supports ({FORMAT_VERSION})")]
    TooNew(u32),
    #[error(
        "the map is {0} by {1} cells; maps are 1 to {max} cells a side",
        max = Grid::MAX_SIDE
    )]
    BadSize(u32, u32),
    #[error(
        "the map holds something that can't be saved and read back ({0}); undo the last change and save again"
    )]
    Unsavable(serde_json::Error),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Document {
    pub format: String,
    pub version: u32,
    pub grid: Grid,
    /// Asset packs the map uses.
    pub packs: Vec<PackRef>,
    pub uses_default_assets: bool,
    pub next_id: ElementId,
    /// Drop shadow under objects that have `shadow` set.
    #[serde(default)]
    pub object_shadows: DropShadow,
    #[serde(default)]
    pub lighting: Lighting,
    #[serde(default)]
    pub water_effects: WaterEffects,
    /// The LUTs that levels' looks can use, in the order they were added.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub luts: Vec<Lut>,
    pub levels: Vec<Level>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub imported_from: Option<ImportSource>,
}

/// A soft shadow cast by an element's silhouette onto what's beneath it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DropShadow {
    pub enabled: bool,
    /// Alpha is the shadow's opacity.
    pub color: Color,
    /// World units; points away from the light.
    pub offset: Vec2,
    /// Blur radius in world units.
    pub blur: f32,
}

impl Default for DropShadow {
    fn default() -> Self {
        Self {
            enabled: true,
            color: Color::rgba(0, 0, 0, 140),
            offset: Vec2::new(12.0, 18.0),
            blur: 48.0,
        }
    }
}

/// How lights are rendered: soft shadows plus light bouncing off lit
/// surfaces. Each level's ambient light and lights are kept on the level.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Lighting {
    pub enabled: bool,
    /// Radius of each light's glowing core in world units. Bigger lights
    /// cast softer shadows.
    pub light_size: f32,
    /// How much light lit surfaces reflect onto their surroundings.
    pub bounce: f32,
    /// How far reflected light carries, in world units.
    pub bounce_reach: f32,
    /// Multiplies every light's intensity.
    pub brightness: f32,
    /// How high lights hang, in cells, unless a light says otherwise. The
    /// higher a light, the shorter the shadows of what blocks light at less
    /// than full height ([`Height`]).
    pub light_height: f32,
    /// How tall walls, and paths and objects at [`Height::Full`], are in
    /// cells. Only the sun and lights hung above them see over them.
    pub wall_height: f32,
}

impl Lighting {
    /// How high `light` hangs, in cells.
    pub fn height_of(&self, light: &Light) -> f32 {
        light.height.unwrap_or(self.light_height)
    }
}

impl Default for Lighting {
    fn default() -> Self {
        Self {
            enabled: true,
            light_size: 32.0,
            bounce: 2.0,
            bounce_reach: 384.0,
            brightness: 1.0,
            light_height: STANDARD_LIGHT_HEIGHT,
            wall_height: DEFAULT_WALL_HEIGHT,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportSource {
    pub file_name: String,
    pub dungeondraft_build: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Grid {
    /// World units (pixels at 100% zoom) per grid cell.
    pub cell_size: f32,
    /// Map size in cells.
    pub width: u32,
    pub height: u32,
    pub color: Color,
    #[serde(default)]
    pub texture: Option<AssetPath>,
}

impl Grid {
    /// The most cells a map can be across or down. Painted areas keep 8
    /// samples a cell and are drawn from textures, which stop at 8192.
    pub const MAX_SIDE: u32 = 1000;

    pub fn world_size(&self) -> Vec2 {
        Vec2::new(self.width as f32, self.height as f32) * self.cell_size
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PackRef {
    pub id: String,
    pub name: String,
    pub version: String,
    pub author: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Level {
    pub id: i32,
    pub name: String,
    /// How high its floor is above the ground, in cells; below 0 for a
    /// cellar. A level covers and shades only the ones lower than it, and
    /// levels at the same height never affect each other: they're
    /// alternates, like a map by day and by night ([`levels`]).
    #[serde(skip_serializing_if = "levels::on_ground")]
    pub elevation: f32,
    pub ambient_light: Color,
    pub layers: Vec<Layer>,
    pub terrain: Option<Terrain>,
    /// Floor tiles, drawn over the terrain in order.
    pub tiles: Vec<Tiles>,
    pub cave: Option<Cave>,
    /// Drawn over the floors and the "Below Water" layer, under the rest.
    pub water: Option<Water>,
    /// Smoke, fog or haze, drawn over everything.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub smoke: Option<Smoke>,
    pub patterns: Vec<Pattern>,
    pub walls: Vec<Wall>,
    /// All doors/windows, freestanding or attached to a wall.
    pub portals: Vec<Portal>,
    pub paths: Vec<PathElement>,
    pub objects: Vec<Object>,
    pub lights: Vec<Light>,
    /// Roofs and openings drawn by hand. They only change the lighting.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub roofs: Vec<Roof>,
    /// Sunlight on this level.
    #[serde(skip_serializing_if = "Sun::is_default")]
    pub sun: Sun,
    /// Light from the open sky on this level.
    #[serde(skip_serializing_if = "Sky::is_default")]
    pub sky: Sky,
    /// How the lit level is finished: exposure, colour and bloom.
    #[serde(skip_serializing_if = "Look::is_default")]
    pub look: Look,
    /// Its ambient light, sun, sky and look are its own. Every level
    /// without this has the same ones ([`levels::share`]).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub own_settings: bool,
    /// Dungeondraft level data we don't model yet (roofs, text, water...),
    /// carried along so a later version can still use it.
    #[serde(skip_serializing_if = "serde_json::Map::is_empty")]
    pub unmodeled: serde_json::Map<String, serde_json::Value>,
}

/// Elements draw in ascending layer order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Layer {
    pub z: i32,
    pub name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Transform {
    pub position: Vec2,
    /// Radians, clockwise (y points down).
    pub rotation: f32,
    pub scale: Vec2,
}

impl Default for Transform {
    fn default() -> Self {
        Self {
            position: Vec2::ZERO,
            rotation: 0.0,
            scale: Vec2::ONE,
        }
    }
}

/// Splat-blended terrain covering the whole map.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Terrain {
    pub enabled: bool,
    pub smooth_blending: bool,
    /// Texture per slot; weight channel `i` blends `slots[i]`.
    pub slots: Vec<Option<AssetPath>>,
    /// Weight samples per grid cell along each axis.
    pub samples_per_cell: u32,
    /// Row-major `(width * spc) x (height * spc)` samples, `slots.len()`
    /// interleaved bytes each.
    #[serde(with = "base64_bytes")]
    pub weights: Vec<u8>,
    /// How the textures that glow do, by texture, wherever they're painted.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub glow: BTreeMap<AssetPath, Glow>,
}

/// An area of floor tiles: a polygon filled with a tileset. A room's floor
/// is one, owning the wall built around it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Tiles {
    pub id: ElementId,
    /// World-space polygon.
    pub outline: Vec<Vec2>,
    /// World-space polygons cut out of it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub holes: Vec<Vec<Vec2>>,
    pub tileset: AssetPath,
    pub color: Color,
    /// Where the tile pattern starts and how it's turned, so the tiles move
    /// with the area. Tiles keep their size when the area is resized.
    pub origin: Vec2,
    pub rotation: f32,
    /// The wall built around the tiles, which goes where they go.
    pub wall: Option<ElementId>,
}

impl Tiles {
    /// Smart tilesets are edge-aware sheets (borders between tiles); simple
    /// ones are a single seamless texture.
    pub fn is_smart(tileset: &str) -> bool {
        tileset.contains("/tilesets/smart")
    }
}

/// A level's cave: a floor painted anywhere on the map, with a band of
/// rock along its edge that blocks light.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Cave {
    /// Where the cave floor is.
    pub area: area::Mask,
    /// Where the edge is left open, without rock and letting light through.
    pub entrances: area::Mask,
    /// The floor's texture; without one the floor is plain `ground_color`.
    pub texture: Option<AssetPath>,
    /// The rock along the edge; without one, a plain band of `wall_color`.
    pub wall_texture: Option<AssetPath>,
    pub ground_color: Color,
    pub wall_color: Color,
    /// How much the floor darkens towards the walls, 0..1.
    pub shading: f32,
    /// What the band of rock along the edge stops.
    #[serde(alias = "block_light")]
    pub blocks: Blocks,
    /// Outside the cave is solid rock (`wall_color`) instead of whatever's
    /// beneath.
    pub fill_outside: bool,
    /// Dungeondraft's own cave data, kept as it was imported in case our
    /// reading of it ([`cave::from_dungeondraft`]) turns out wrong.
    #[serde(with = "base64_bytes", skip_serializing_if = "Vec::is_empty")]
    pub dd_bitmap: Vec<u8>,
    #[serde(with = "base64_bytes", skip_serializing_if = "Vec::is_empty")]
    pub dd_entrance_bitmap: Vec<u8>,
}

impl Default for Cave {
    fn default() -> Self {
        Self {
            area: area::Mask::default(),
            entrances: area::Mask::default(),
            texture: None,
            wall_texture: None,
            ground_color: cave::DEFAULT_COLOR,
            wall_color: cave::DEFAULT_COLOR,
            shading: 0.5,
            blocks: Blocks::LightAndVision,
            fill_outside: false,
            dd_bitmap: Vec::new(),
            dd_entrance_bitmap: Vec::new(),
        }
    }
}

/// A level's water: painted anywhere on the map and drawn by Mappie's own
/// shader, deep in the middle and shallow towards the shore. Colours are
/// sRGB; their alpha is how much of what's beneath they hide.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Water {
    /// Where the water is.
    pub area: area::Mask,
    /// The colour far from the shore.
    pub deep_color: Color,
    /// The colour at the shore.
    pub shallow_color: Color,
    /// How far from the shore the water reaches its deep colour, in cells.
    pub depth: f32,
    /// Darkens the ground just outside the water, as if wet.
    pub wet_edge: bool,
    pub wet_color: Color,
    /// How far the wet ground reaches, in cells.
    pub wet_width: f32,
    /// A line of foam along the shore.
    pub foam: bool,
    pub foam_color: Color,
    /// How wide the foam is, in cells.
    pub foam_width: f32,
    /// How strong the ripples on the surface are, 0..1, and with them what
    /// they do with light ([`WaterEffects`]).
    pub ripples: f32,
    /// How much light the water throws back onto what's around it, 0..1.
    pub shine: f32,
}

impl Default for Water {
    fn default() -> Self {
        water::Style::POND.apply(Self {
            area: area::Mask::default(),
            deep_color: Color::BLACK,
            shallow_color: Color::BLACK,
            depth: 2.5,
            wet_edge: true,
            wet_color: Color::BLACK,
            wet_width: 0.35,
            foam: true,
            foam_color: Color::WHITE,
            foam_width: 0.12,
            ripples: 0.5,
            shine: 0.5,
        })
    }
}

/// A textured polygon (floors, rugs...).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pattern {
    pub id: ElementId,
    pub transform: Transform,
    pub shape_rotation: f32,
    /// Polygon in local space.
    pub points: Vec<Vec2>,
    pub layer: i32,
    pub color: Color,
    pub outline: bool,
    pub texture: AssetPath,
    /// How it glows, if it does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub glow: Option<Glow>,
}

impl Pattern {
    /// How `points` sit in the world. The texture is laid from
    /// `transform` (its position and turn) and keeps its size, so it moves
    /// and turns with the pattern but isn't scaled.
    pub fn shape(&self) -> Transform {
        Transform {
            rotation: self.shape_rotation,
            ..self.transform
        }
    }

    /// The polygon in world space.
    pub fn outline(&self) -> Vec<Vec2> {
        self.shape().apply_all(&self.points)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Wall {
    pub id: ElementId,
    /// World-space polyline.
    pub points: Vec<Vec2>,
    pub closed: bool,
    pub texture: AssetPath,
    pub color: Color,
    /// Dungeondraft wall type / joint style (meaning TBD).
    pub kind: u32,
    pub joint: u32,
    pub normalize_uv: bool,
    pub shadow: bool,
    /// Dungeondraft walls always block light and vision; ours can be set to
    /// block less.
    #[serde(default = "Blocks::light_and_vision", alias = "block_light")]
    pub blocks: Blocks,
    /// Which side its blocking stops.
    #[serde(default, skip_serializing_if = "BlockedSide::is_both")]
    pub blocked_side: BlockedSide,
}

/// A drawn area that covers what's under it from the sky, or uncovers it.
/// What walls close in and cave floors are covered without one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Roof {
    pub id: ElementId,
    /// World-space polygon.
    pub outline: Vec<Vec2>,
    /// World-space polygons cut out of it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub holes: Vec<Vec<Vec2>>,
    #[serde(default)]
    pub kind: RoofKind,
    /// How high a roof is over the level's floor. Openings go through the
    /// level's roof however high it is.
    #[serde(default, skip_serializing_if = "Height::is_full")]
    pub height: Height,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoofKind {
    /// Covers what's under it: a porch, a carport, a market stall.
    #[default]
    Roof,
    /// Leaves what's under it open to the sky: a skylight, a courtyard, a
    /// stairwell. It wins over everything else that covers its own level.
    Opening,
}

impl RoofKind {
    pub const ALL: [RoofKind; 2] = [RoofKind::Roof, RoofKind::Opening];

    pub fn name(self) -> &'static str {
        match self {
            Self::Roof => "Roof",
            Self::Opening => "Opening",
        }
    }
}

/// What a wall, path, object or cave stops. Mappie's lighting only knows
/// about light; vision is for tabletop apps, which get it in the Universal
/// VTT export.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", from = "BlocksRepr")]
pub enum Blocks {
    #[default]
    None,
    /// Players can't see past it, but light goes through: hedges, curtains,
    /// smoke.
    Vision,
    LightAndVision,
}

impl Blocks {
    pub const ALL: [Blocks; 3] = [Blocks::None, Blocks::Vision, Blocks::LightAndVision];

    fn light_and_vision() -> Self {
        Self::LightAndVision
    }

    /// Whether it casts shadows.
    pub fn light(self) -> bool {
        self == Self::LightAndVision
    }

    /// Whether players can see past it.
    pub fn vision(self) -> bool {
        self != Self::None
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::None => "Nothing",
            Self::Vision => "Vision only",
            Self::LightAndVision => "Light and vision",
        }
    }
}

/// How high lights hang on a new map, in cells.
pub const STANDARD_LIGHT_HEIGHT: f32 = 1.5;

/// How tall walls are on a new map, in cells (about 12 feet).
pub const DEFAULT_WALL_HEIGHT: f32 = 2.5;

/// How tall a path or object that blocks light is. Full is as tall as the
/// walls ([`Lighting::wall_height`]), whatever they're set to, which
/// blocks light completely, as everything does in Dungeondraft, unless
/// it's hung higher or it's the sun. Otherwise it's a height in cells
/// ([`Height::MIN`] to [`Height::MAX`]): lower than the walls, its shadows
/// end, shorter the lower it is and the higher the light, and bounced
/// light passes over it; taller, it stands over the walls, in the sun's
/// way and in the way of lights hung above the walls.
///
/// Saved as a number of cells. Maps saved when there were only four
/// heights say `"three_quarters"`, `"half"` or `"quarter"` (of 1.5 cells),
/// which load as the same heights.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub enum Height {
    #[default]
    Full,
    Cells(f32),
}

impl Height {
    /// The lowest a height can be, in cells.
    pub const MIN: f32 = 0.1;
    /// The tallest a height can be, in cells (75 feet in 5-foot cells).
    pub const MAX: f32 = 15.0;

    /// `cells` tall, kept within [`Height::MIN`] and [`Height::MAX`].
    pub fn cells_tall(cells: f32) -> Self {
        Self::Cells(cells.clamp(Self::MIN, Self::MAX))
    }

    pub fn is_full(&self) -> bool {
        *self == Self::Full
    }

    /// How tall it is in cells; `None` when it's full.
    pub fn cells(self) -> Option<f32> {
        match self {
            Self::Full => None,
            Self::Cells(c) => Some(c),
        }
    }

    /// How tall it is in cells when the walls are `wall_height`.
    pub fn cells_with(self, wall_height: f32) -> f32 {
        self.cells().unwrap_or(wall_height)
    }
}

impl Serialize for Height {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Full => s.serialize_str("full"),
            Self::Cells(c) => s.serialize_f32(*c),
        }
    }
}

impl<'de> Deserialize<'de> for Height {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Saved {
            Cells(f32),
            Named(String),
        }
        Ok(match Saved::deserialize(d)? {
            Saved::Cells(c) => Self::cells_tall(c),
            Saved::Named(name) => {
                let share = match name.as_str() {
                    "full" => return Ok(Self::Full),
                    "three_quarters" => 0.75,
                    "half" => 0.5,
                    "quarter" => 0.25,
                    other => {
                        return Err(serde::de::Error::unknown_variant(
                            other,
                            &["full", "three_quarters", "half", "quarter"],
                        ));
                    }
                };
                Self::Cells(share * STANDARD_LIGHT_HEIGHT)
            }
        })
    }
}

/// Which side of a wall or path its blocking stops, by the order of its
/// points. Walking from its first point to its last, as the map is shown
/// (y down), `Left` stops what's on your left: players there can't see
/// across and lights there don't shine across, while from the right sight
/// and light cross freely, as at the foot and the top of a cliff.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlockedSide {
    #[default]
    Both,
    Left,
    Right,
}

impl BlockedSide {
    pub fn is_both(&self) -> bool {
        *self == Self::Both
    }

    /// Whether it stops only one side.
    pub fn one_way(self) -> bool {
        !self.is_both()
    }

    /// The other side; both sides stay both.
    pub fn flipped(self) -> Self {
        match self {
            Self::Both => Self::Both,
            Self::Left => Self::Right,
            Self::Right => Self::Left,
        }
    }
}

/// How an object, path, pattern or terrain texture glows: lava, embers,
/// crystals, runes. Where its art is near `color` (and at least about as
/// bright), it shows in its own colors however dark it is around it, and
/// lights what's near it the way bounced light does, stopped by what
/// blocks light. Only Mappie draws it; Dungeondraft has nothing like it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Glow {
    /// The art's colour that glows (sRGB): only pixels near it do, and
    /// brighter and paler ones, as the hottest parts of lava are.
    pub color: Color,
    /// How brightly: 1 shows the glowing parts in their own colours, as
    /// they'd look in full light, and more is brighter still.
    pub strength: f32,
    /// How far from `color` the art still glows: 0 only very close
    /// colours, 1 all of it.
    #[serde(rename = "match")]
    pub matching: f32,
}

impl Glow {
    pub const MAX_STRENGTH: f32 = 10.0;
    pub const DEFAULT_MATCH: f32 = 0.5;

    /// A glow of the art's `color` at the usual strength and match.
    pub fn of(color: Color) -> Self {
        Self {
            color,
            strength: 1.0,
            matching: Self::DEFAULT_MATCH,
        }
    }
}

/// Which side of a path its shadow falls on, by the order of its points, as
/// for [`BlockedSide`]: walking along it, `Right` is on your right. A
/// cliff's art has its foot there.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShadowSide {
    #[default]
    Both,
    Left,
    Right,
}

impl ShadowSide {
    /// The other side; both sides stay both.
    pub fn flipped(self) -> Self {
        match self {
            Self::Both => Self::Both,
            Self::Left => Self::Right,
            Self::Right => Self::Left,
        }
    }
}

/// The shade a path throws on what's beneath it, for the look of height:
/// darkest along its art's outline, then fading out. Its own art gets darker
/// towards that outline too, as a cliff does towards its foot. It's the same
/// in any light, unlike the shadows lights and the sun cast, and falls under
/// the path and whatever it's joined to. Only Mappie draws it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PathShadow {
    #[serde(default)]
    pub side: ShadowSide,
    /// How dark it is at the outline, 0 to 1 (black).
    pub strength: f32,
    /// How far from the outline it has faded away, in cells.
    pub reach: f32,
    /// How dark the path's own art is at the outline, 0 to 1 (black). Maps
    /// from before there was any get the usual amount.
    #[serde(default = "PathShadow::default_on_art")]
    pub on_art: f32,
}

impl PathShadow {
    pub const MIN_REACH: f32 = 0.05;
    pub const MAX_REACH: f32 = 4.0;

    fn default_on_art() -> f32 {
        0.6
    }
}

impl Default for PathShadow {
    fn default() -> Self {
        Self {
            side: ShadowSide::Both,
            strength: 0.6,
            reach: 0.5,
            on_art: Self::default_on_art(),
        }
    }
}

/// Dungeondraft's `block_light`, and Mappie files from before vision-only
/// blocking, say "blocks light" as true or false.
impl From<bool> for Blocks {
    fn from(blocks_light: bool) -> Self {
        if blocks_light {
            Self::LightAndVision
        } else {
            Self::None
        }
    }
}

/// How [`Blocks`] is read: as itself, or as the older true/false.
#[derive(Deserialize)]
#[serde(untagged)]
enum BlocksRepr {
    Old(bool),
    New(BlocksName),
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum BlocksName {
    None,
    Vision,
    LightAndVision,
}

impl From<BlocksRepr> for Blocks {
    fn from(r: BlocksRepr) -> Self {
        match r {
            BlocksRepr::Old(b) => b.into(),
            BlocksRepr::New(BlocksName::None) => Self::None,
            BlocksRepr::New(BlocksName::Vision) => Self::Vision,
            BlocksRepr::New(BlocksName::LightAndVision) => Self::LightAndVision,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Portal {
    pub id: ElementId,
    pub transform: Transform,
    pub direction: Option<Vec2>,
    pub texture: AssetPath,
    pub radius: f32,
    pub closed: bool,
    pub wall: Option<WallAttachment>,
    /// What it is, when someone has said; otherwise guessed from its
    /// picture ([`Portal::kind`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<PortalKind>,
}

/// What a portal is, for tabletop apps: a door opens and shuts, a window
/// can be seen through, and an archway is an opening with nothing in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PortalKind {
    Door,
    Window,
    Archway,
}

impl PortalKind {
    pub const ALL: [PortalKind; 3] = [PortalKind::Door, PortalKind::Window, PortalKind::Archway];

    pub fn name(self) -> &'static str {
        match self {
            Self::Door => "Door",
            Self::Window => "Window",
            Self::Archway => "Archway",
        }
    }

    /// A guess from a picture's path, folders included: packs file windows
    /// and arrow slits under "Windows", and empty door frames, arches and
    /// thresholds are archways. Anything else is a door.
    pub fn guess(texture: &str) -> Self {
        let lower = texture.to_lowercase();
        let path = lower
            .split_once("/portals/")
            .map_or(lower.as_str(), |(_, p)| p);
        let words: Vec<&str> = path
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|w| !w.is_empty())
            .collect();
        if words.iter().any(|w| w.starts_with("window")) {
            Self::Window
        } else if words.iter().any(|w| {
            w.starts_with("arch")
                || w.contains("frame")
                || w.starts_with("doorway")
                || w.starts_with("threshold")
        }) {
            Self::Archway
        } else {
            Self::Door
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct WallAttachment {
    pub wall: ElementId,
    /// Index of the wall segment (from `points[segment]` to the next point).
    pub segment: u32,
    /// 0..1 along that segment.
    pub t: f32,
}

/// A textured spline (roads, rivers, fences...).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathElement {
    pub id: ElementId,
    pub transform: Transform,
    /// Control points relative to `transform`.
    pub points: Vec<Vec2>,
    pub closed: bool,
    pub smoothness: f32,
    pub texture: AssetPath,
    pub width: f32,
    pub layer: i32,
    pub fade_in: bool,
    pub fade_out: bool,
    pub grow: bool,
    pub shrink: bool,
    #[serde(alias = "block_light")]
    pub blocks: Blocks,
    /// Which side its blocking stops.
    #[serde(default, skip_serializing_if = "BlockedSide::is_both")]
    pub blocked_side: BlockedSide,
    /// How tall it is, when it blocks light.
    #[serde(default, skip_serializing_if = "Height::is_full")]
    pub height: Height,
    /// How it glows, if it does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub glow: Option<Glow>,
    /// The shade it throws on what's beneath it, if it does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shadow: Option<PathShadow>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Object {
    pub id: ElementId,
    pub transform: Transform,
    pub mirror: bool,
    pub texture: AssetPath,
    pub layer: i32,
    pub shadow: bool,
    #[serde(alias = "block_light")]
    pub blocks: Blocks,
    pub custom_color: Option<Color>,
    /// How tall it is, when it blocks light.
    #[serde(default, skip_serializing_if = "Height::is_full")]
    pub height: Height,
    /// How it glows, if it does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub glow: Option<Glow>,
    /// Whether it stands in the level's water, which then stops at its
    /// outline, rippling and foaming around it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub in_water: bool,
    /// How much its art sways, as if in a breeze, from 0 (still) to
    /// [`Object::MAX_WIGGLE`]. Only while the map is animated.
    #[serde(default, skip_serializing_if = "is_still")]
    pub wiggle: f32,
}

impl Object {
    /// The most an object can wiggle.
    pub const MAX_WIGGLE: f32 = 1.0;
}

fn is_still(wiggle: &f32) -> bool {
    *wiggle <= 0.0
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Light {
    pub id: ElementId,
    pub position: Vec2,
    pub rotation: f32,
    /// Radius in grid cells.
    pub range: f32,
    pub intensity: f32,
    pub color: Color,
    pub texture: AssetPath,
    pub shadows: bool,
    /// How high it hangs, in cells; the map's
    /// [`Lighting::light_height`] when not set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<f32>,
}

/// The layers a new level starts with: the ones Dungeondraft gives its maps.
const STARTING_LAYERS: [(i32, &str); 8] = [
    (-400, "Below Ground"),
    (-100, "Below Water"),
    (100, "User Layer 1"),
    (200, "User Layer 2"),
    (300, "User Layer 3"),
    (400, "User Layer 4"),
    (700, "Above Walls"),
    (900, "Above Roofs"),
];

impl Wall {
    /// How many segments it has: one between each point and the next, and
    /// one back to the first if it's closed. Portals attach by segment.
    pub fn segments(&self) -> usize {
        let n = self.points.len();
        if self.closed && n > 2 {
            n
        } else {
            n.saturating_sub(1)
        }
    }
}

impl Level {
    /// Every mask painted on the level, whatever it's of. They're resized
    /// with the map and checked when a map is opened, all alike, so
    /// something new that's painted only has to be added here. Every field
    /// is named so that adding one doesn't compile until it's been decided
    /// whether it belongs.
    pub(crate) fn masks_mut(&mut self) -> Vec<&mut area::Mask> {
        let Level {
            cave,
            water,
            smoke,
            // Not masks: the ground has weights of its own
            // (`Terrain::resize`), and the rest isn't painted.
            terrain: _,
            id: _,
            name: _,
            elevation: _,
            ambient_light: _,
            layers: _,
            tiles: _,
            patterns: _,
            walls: _,
            portals: _,
            paths: _,
            objects: _,
            lights: _,
            roofs: _,
            sun: _,
            sky: _,
            look: _,
            own_settings: _,
            unmodeled: _,
        } = self;
        let mut masks = Vec::new();
        if let Some(cave) = cave {
            masks.extend([&mut cave.area, &mut cave.entrances]);
        }
        masks.extend(water.as_mut().map(|w| &mut w.area));
        masks.extend(smoke.as_mut().map(|s| &mut s.area));
        masks
    }
}

impl Level {
    /// An empty level called `name`, with the layers Dungeondraft gives its
    /// maps and white ambient light.
    pub fn named(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            layers: STARTING_LAYERS
                .map(|(z, name)| Layer {
                    z,
                    name: name.to_owned(),
                })
                .into(),
            ..Self::default()
        }
    }

    /// Every asset the level draws with. Assets can appear more than once.
    pub fn assets(&self) -> impl Iterator<Item = &str> {
        let terrain = self.terrain.iter().flat_map(|t| t.slots.iter().flatten());
        terrain
            .chain(
                self.cave
                    .iter()
                    .flat_map(|c| c.texture.iter().chain(&c.wall_texture)),
            )
            .chain(self.tiles.iter().map(|t| &t.tileset))
            .chain(self.patterns.iter().map(|p| &p.texture))
            .chain(self.walls.iter().map(|w| &w.texture))
            .chain(self.portals.iter().map(|p| &p.texture))
            .chain(self.paths.iter().map(|p| &p.texture))
            .chain(self.objects.iter().map(|o| &o.texture))
            .chain(self.lights.iter().map(|l| &l.texture))
            .map(String::as_str)
    }
}

impl Document {
    /// An empty map of `width` by `height` cells with one level.
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            format: FORMAT_NAME.into(),
            version: FORMAT_VERSION,
            grid: Grid {
                cell_size: CELL_SIZE,
                width,
                height,
                color: Color::rgba(0, 0, 0, 127),
                texture: None,
            },
            packs: Vec::new(),
            uses_default_assets: true,
            next_id: 1,
            object_shadows: DropShadow::default(),
            lighting: Lighting::default(),
            water_effects: WaterEffects::default(),
            luts: Vec::new(),
            levels: vec![Level::named(FIRST_LEVEL)],
            imported_from: None,
        }
    }

    /// Makes a document that came from outside (a file, an import) safe to
    /// work on: everything else takes it on trust that there's a level to
    /// show, that the map has a size, and that painted data is as big as
    /// the map says. A map too broken to size is an error; the rest is
    /// put right, and what the user would want to know about is returned.
    pub fn repair(&mut self) -> Result<Vec<String>, Error> {
        let mut notes = Vec::new();
        let grid = &mut self.grid;
        let sides = 1..=Grid::MAX_SIDE;
        if !sides.contains(&grid.width) || !sides.contains(&grid.height) {
            return Err(Error::BadSize(grid.width, grid.height));
        }
        // A cell of no size, or of one nothing could be measured in.
        if !(1.0..=65536.0).contains(&grid.cell_size) {
            grid.cell_size = CELL_SIZE;
        }
        if self.levels.is_empty() {
            self.levels.push(Level::named(FIRST_LEVEL));
            notes.push("The map had no levels, so it was given an empty one.".to_owned());
        }
        let grid = &self.grid;
        let mut ids = BTreeSet::new();
        for level in &mut self.levels {
            // What's showing is followed by its id as levels come and go.
            if !ids.insert(level.id) {
                // The lowest that's free: there's always one, and counting
                // on from the highest could go round for ever.
                level.id = (0..).find(|id| !ids.contains(id)).unwrap_or(0);
                ids.insert(level.id);
            }
            level.elevation = levels::within_reach(level.elevation);
            let name = &level.name;
            if let Some(t) = &mut level.terrain {
                // Ground is always at least one layer, and never more than
                // can be drawn.
                t.slots.truncate(terrain::MAX_SLOTS);
                if t.slots.is_empty() {
                    t.slots.push(None);
                }
            }
            if let Some(t) = &mut level.terrain
                && !t.fits(grid)
            {
                let fresh = Terrain::new(grid, std::mem::take(&mut t.slots));
                t.weights = fresh.weights;
                t.slots = fresh.slots;
                t.samples_per_cell = fresh.samples_per_cell;
                notes.push(format!(
                    "The ground painted on {name} didn't match the map's size, so it starts again as its first texture."
                ));
            }
            let mut lost = false;
            for mask in level.masks_mut() {
                lost |= mask.repair();
            }
            if let Some(smoke) = &mut level.smoke {
                // Smoke over the whole map needs no paint, but does need
                // a mask the size of the map to be drawn at all.
                lost |= !smoke.area.fits(grid) && !smoke.area.is_blank();
                smoke.fit(grid);
            }
            if lost {
                let name = &level.name;
                notes.push(format!(
                    "A painted area on {name} was damaged and starts again empty."
                ));
            }
        }
        for name in self.drop_broken_luts() {
            notes.push(format!("The LUT {name} was damaged, so it was left out."));
        }
        // New elements must never share an id with one that's there.
        let luts = self.luts.iter().map(|l| l.id);
        let highest = (self.levels.iter().map(Level::highest_id).chain(luts))
            .max()
            .unwrap_or(0);
        self.next_id = self.next_id.max(highest.saturating_add(1));
        levels::settle(self);
        Ok(notes)
    }

    /// Adds the packs the map has come to use to `packs`, so that if one
    /// goes missing it can still be named. `describe` gives a pack's details
    /// from its id, if it's loaded.
    pub fn note_packs(&mut self, describe: impl Fn(&str) -> Option<PackRef>) {
        let new: Vec<PackRef> = self
            .used_packs()
            .into_iter()
            .filter(|id| !self.packs.iter().any(|p| p.id == *id))
            .filter_map(describe)
            .collect();
        self.packs.extend(new);
    }

    /// The ids of the packs the map's assets come from.
    pub fn used_packs(&self) -> BTreeSet<&str> {
        self.levels
            .iter()
            .flat_map(Level::assets)
            .filter_map(dd_format::map::pack_id)
            .collect()
    }

    pub fn from_json(bytes: &[u8]) -> Result<Self, Error> {
        Ok(Self::load(bytes)?.0)
    }

    /// Reads a `.mappie` file's contents, checked and put right as
    /// [`Document::repair`] does, with what it had to say.
    pub fn load(bytes: &[u8]) -> Result<(Self, Vec<String>), Error> {
        let mut doc = Self::parse(bytes)?;
        let mut notes = Vec::new();
        // A number too big to hold reads as infinity, which shapes can't
        // be worked out with and which can't be saved again. Mappie never
        // writes one, so the file was changed by hand or is damaged.
        if !doc.reads_back() {
            let (mended, count) = Self::parse_within_reach(bytes)?;
            doc = mended;
            notes.push(format!(
                "{count} of the file's numbers were too big to be real, and were read as 0."
            ));
        }
        notes.extend(doc.repair()?);
        Ok((doc, notes))
    }

    /// Whether what would be saved can be opened again: a number that
    /// isn't finite saves as something that can't.
    fn reads_back(&self) -> bool {
        self.to_json().is_ok_and(|b| Self::parse(&b).is_ok())
    }

    /// [`Document::parse`] for a file it has already taken, with every
    /// number past what the map's numbers can hold read as 0. Returns how
    /// many there were.
    fn parse_within_reach(bytes: &[u8]) -> Result<(Self, usize), Error> {
        fn zero(value: &mut serde_json::Value) -> usize {
            use serde_json::Value;
            match value {
                Value::Number(n) => {
                    let real = n.as_f64().is_some_and(|f| f.abs() <= f64::from(f32::MAX));
                    if !real {
                        *value = Value::from(0);
                    }
                    usize::from(!real)
                }
                Value::Array(items) => items.iter_mut().map(zero).sum(),
                Value::Object(fields) => fields.values_mut().map(zero).sum(),
                _ => 0,
            }
        }
        let mut value: serde_json::Value = serde_json::from_slice(bytes)?;
        let count = zero(&mut value);
        let version = value.get("version").and_then(serde_json::Value::as_u64);
        if version.is_some_and(|v| v < 2) {
            tiles::upgrade_v1(&mut value)?;
        }
        Ok((serde_json::from_value(value)?, count))
    }

    fn parse(bytes: &[u8]) -> Result<Self, Error> {
        #[derive(Deserialize)]
        struct Probe {
            format: Option<String>,
            version: Option<u32>,
        }
        let probe: Probe = serde_json::from_slice(bytes)?;
        if probe.format.as_deref() != Some(FORMAT_NAME) {
            return Err(Error::NotMappie);
        }
        match probe.version {
            Some(v) if v > FORMAT_VERSION => Err(Error::TooNew(v)),
            Some(v) if v < 2 => {
                let mut value: serde_json::Value = serde_json::from_slice(bytes)?;
                tiles::upgrade_v1(&mut value)?;
                Ok(serde_json::from_value(value)?)
            }
            _ => Ok(serde_json::from_slice(bytes)?),
        }
    }

    pub fn to_json(&self) -> Result<Vec<u8>, Error> {
        Ok(serde_json::to_vec(self)?)
    }

    pub fn open(path: impl AsRef<Path>) -> Result<Self, Error> {
        Self::from_json(&std::fs::read(path)?)
    }

    /// [`Document::open`], with what [`Document::repair`] had to say.
    pub fn open_with_notes(path: impl AsRef<Path>) -> Result<(Self, Vec<String>), Error> {
        Self::load(&std::fs::read(path)?)
    }

    /// Saves the map, never leaving a damaged file: what's written is
    /// first read back (a number that isn't finite saves as something that
    /// can't be opened again), and it replaces the old file only once it's
    /// whole and on disk ([`write_atomically`]).
    pub fn save(&self, path: impl AsRef<Path>) -> Result<(), Error> {
        let bytes = self.to_json()?;
        if let Err(Error::Json(e)) = Self::parse(&bytes) {
            return Err(Error::Unsavable(e));
        }
        write_atomically(path.as_ref(), &bytes)?;
        Ok(())
    }
}

/// What a map's first level is called.
const FIRST_LEVEL: &str = "Ground";

/// Writes `bytes` to `path` so that a crash, a full disk or a power cut
/// leaves either the old file or the new one, never part of one: they go
/// to a temporary file beside it (named for this process, so two Mappies
/// don't share one), are flushed to disk, and then take the file's place.
/// Makes the folder if it isn't there.
pub fn write_atomically(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(folder) = path.parent().filter(|f| !f.as_os_str().is_empty()) {
        std::fs::create_dir_all(folder)?;
    }
    let mut name = path.file_name().unwrap_or_default().to_owned();
    name.push(format!(".{}.tmp", std::process::id()));
    let tmp = path.with_file_name(name);
    let written = (|| {
        let mut file = std::fs::File::create(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        std::fs::rename(&tmp, path)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

mod base64_bytes {
    use base64::Engine;
    use base64::engine::general_purpose::STANDARD;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(bytes: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&STANDARD.encode(bytes))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        let s = String::deserialize(d)?;
        STANDARD.decode(s).map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::area::Mask;

    fn object(texture: &str) -> Object {
        Object {
            in_water: false,
            wiggle: 0.0,
            glow: Default::default(),
            id: 1,
            transform: Transform::default(),
            mirror: false,
            texture: texture.to_owned(),
            layer: 100,
            shadow: false,
            blocks: Blocks::None,
            custom_color: None,
            height: Default::default(),
        }
    }

    fn loaded(
        change: impl FnOnce(&mut serde_json::Value),
    ) -> Result<(Document, Vec<String>), Error> {
        let mut doc = Document::new(4, 3);
        let level = &mut doc.levels[0];
        level.terrain = Some(Terrain::new(
            &doc.grid,
            vec![Some("res://grass.png".into())],
        ));
        level.cave = Some(Cave {
            area: Mask::new(&doc.grid),
            entrances: Mask::new(&doc.grid),
            ..Cave::default()
        });
        level.objects.push(object("res://chair.png"));
        let mut json: serde_json::Value = serde_json::from_slice(&doc.to_json().unwrap()).unwrap();
        change(&mut json);
        Document::load(json.to_string().as_bytes())
    }

    #[test]
    fn a_sound_map_loads_with_nothing_to_say() {
        let (doc, notes) = loaded(|_| {}).unwrap();
        assert_eq!(notes, Vec::<String>::new());
        let level = &doc.levels[0];
        assert!(level.terrain.as_ref().unwrap().fits(&doc.grid));
        assert!(level.cave.as_ref().unwrap().area.fits(&doc.grid));
    }

    #[test]
    fn standing_in_water_is_saved_only_when_it_is() {
        let (mut doc, _) = loaded(|_| {}).unwrap();
        let saved = |doc: &Document| String::from_utf8(doc.to_json().unwrap()).unwrap();
        assert!(!doc.levels[0].objects[0].in_water);
        assert!(!saved(&doc).contains("in_water"));
        doc.levels[0].objects[0].in_water = true;
        let (back, notes) = Document::load(saved(&doc).as_bytes()).unwrap();
        assert!(back.levels[0].objects[0].in_water && notes.is_empty());
    }

    #[test]
    fn wiggle_is_saved_only_when_it_has_some() {
        let (mut doc, _) = loaded(|_| {}).unwrap();
        let saved = |doc: &Document| String::from_utf8(doc.to_json().unwrap()).unwrap();
        assert_eq!(doc.levels[0].objects[0].wiggle, 0.0);
        assert!(!saved(&doc).contains("wiggle"));
        doc.levels[0].objects[0].wiggle = 0.5;
        let (back, notes) = Document::load(saved(&doc).as_bytes()).unwrap();
        assert!(back.levels[0].objects[0].wiggle == 0.5 && notes.is_empty());
    }

    #[test]
    fn a_paths_shadow_is_saved_only_when_it_has_one() {
        let path = serde_json::json!({
            "id": 1, "transform": Transform::default(), "points": [[0.0, 0.0], [9.0, 0.0]],
            "closed": false, "smoothness": 1.0, "texture": "", "width": 256.0, "layer": 100,
            "fade_in": false, "fade_out": false, "grow": false, "shrink": false, "blocks": "none",
        });
        let mut path: PathElement = serde_json::from_value(path).unwrap();
        assert_eq!(path.shadow, None, "older maps' don't");
        let json = serde_json::to_value(&path).unwrap();
        assert!(json.get("shadow").is_none());
        path.shadow = Some(PathShadow {
            side: ShadowSide::Left,
            ..PathShadow::default()
        });
        let json = serde_json::to_value(&path).unwrap();
        assert_eq!(json["shadow"]["side"], "left");
        let back: PathElement = serde_json::from_value(json).unwrap();
        assert_eq!(back, path);
        // From before it could fall on the path too.
        let old = serde_json::json!({ "side": "right", "strength": 0.6, "reach": 0.5 });
        let old: PathShadow = serde_json::from_value(old).unwrap();
        assert_eq!(old.on_art, PathShadow::default().on_art);
        assert!(old.on_art > 0.0);
        assert_eq!(ShadowSide::Left.flipped(), ShadowSide::Right);
        assert_eq!(ShadowSide::Both.flipped(), ShadowSide::Both);
    }

    #[test]
    fn a_map_with_no_size_isnt_opened() {
        for (key, value) in [("width", 0), ("height", 0), ("width", 100_000)] {
            let got = loaded(|j| j["grid"][key] = value.into());
            assert!(matches!(got, Err(Error::BadSize(..))), "{key} {value}");
        }
    }

    #[test]
    fn a_damaged_map_is_put_right_as_it_loads() {
        // No levels at all: everything shows one.
        let (doc, notes) = loaded(|j| j["levels"] = serde_json::json!([])).unwrap();
        assert_eq!(doc.levels.len(), 1);
        assert_eq!(notes.len(), 1);

        // A map made wider by hand: painted data no longer matches it.
        let (doc, notes) = loaded(|j| j["grid"]["width"] = 5.into()).unwrap();
        let level = &doc.levels[0];
        let terrain = level.terrain.as_ref().unwrap();
        assert!(terrain.fits(&doc.grid));
        assert_eq!(terrain.slots, [Some("res://grass.png".to_owned())]);
        // Masks that don't fit are still whole, and are refitted when used.
        assert!(!level.cave.as_ref().unwrap().area.fits(&doc.grid));
        assert_eq!(notes.len(), 1, "{notes:?}");

        // A mask that says it's bigger than its samples.
        let (doc, notes) =
            loaded(|j| j["levels"][0]["cave"]["area"]["width"] = 4000.into()).unwrap();
        assert_eq!(doc.levels[0].cave.as_ref().unwrap().area, Mask::default());
        assert_eq!(notes.len(), 1, "{notes:?}");

        // Terrain with no resolution, and a cell size that isn't one.
        let (doc, _) = loaded(|j| {
            j["levels"][0]["terrain"]["samples_per_cell"] = 0.into();
            j["grid"]["cell_size"] = 0.into();
        })
        .unwrap();
        assert!(doc.levels[0].terrain.as_ref().unwrap().fits(&doc.grid));
        assert_eq!(doc.grid.cell_size, CELL_SIZE);

        // Ids already handed out are never handed out again.
        let (doc, _) = loaded(|j| {
            j["levels"][0]["objects"][0]["id"] = 900.into();
            j["next_id"] = 1.into();
        })
        .unwrap();
        assert_eq!(doc.next_id, 901);
    }

    #[test]
    fn a_map_damaged_in_ways_that_stopped_the_program_still_opens() {
        // A number too big to hold, in an outline: it used to read as
        // infinity, which working out what's roofed over can't take.
        let (doc, notes) = loaded(|j| {
            j["levels"][0]["objects"][0]["transform"]["position"][0] = serde_json::json!(1e39);
            j["levels"][0]["objects"][0]["transform"]["scale"][1] = serde_json::json!(-1e300);
        })
        .unwrap();
        let t = doc.levels[0].objects[0].transform;
        assert_eq!((t.position.x, t.scale.y), (0.0, 0.0));
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(notes[0].starts_with("2 of"), "{notes:?}");
        assert!(doc.reads_back());
        // Big but real numbers are left as they are.
        let (doc, notes) = loaded(|j| {
            j["levels"][0]["objects"][0]["transform"]["position"][0] = serde_json::json!(1e30);
        })
        .unwrap();
        assert_eq!(doc.levels[0].objects[0].transform.position.x, 1e30);
        assert!(notes.is_empty(), "{notes:?}");

        // Ground with no layers at all, which there's no drawing.
        let (doc, _) =
            loaded(|j| j["levels"][0]["terrain"]["slots"] = serde_json::json!([])).unwrap();
        let terrain = doc.levels[0].terrain.as_ref().unwrap();
        assert_eq!(terrain.slots, [None]);
        assert!(terrain.fits(&doc.grid));

        // Levels that share an id, at both ends of what an id can be:
        // counting on from the highest went round for ever.
        let (doc, _) = loaded(|j| {
            let level = j["levels"][0].clone();
            let levels = j["levels"].as_array_mut().unwrap();
            levels.push(level.clone());
            levels.push(level);
            levels[0]["id"] = i32::MIN.into();
            levels[1]["id"] = i32::MAX.into();
            levels[2]["id"] = i32::MAX.into();
        })
        .unwrap();
        let ids: BTreeSet<i32> = doc.levels.iter().map(|l| l.id).collect();
        assert_eq!(ids.len(), 3);
    }

    #[test]
    fn smoke_over_the_whole_map_survives_a_damaged_mask() {
        let mut doc = Document::new(4, 4);
        let mut smoke = Smoke::new(&doc.grid);
        smoke.everywhere = 0.6;
        smoke.area.data.pop();
        doc.levels[0].smoke = Some(smoke);
        doc.repair().unwrap();
        let smoke = doc.levels[0].smoke.as_ref().unwrap();
        assert!(!smoke.is_empty() && smoke.area.fits(&doc.grid));
    }

    #[test]
    fn a_map_that_couldnt_be_read_back_isnt_saved() {
        let dir = std::env::temp_dir().join(format!("mappie-save-{}", std::process::id()));
        let path = dir.join("map.mappie");
        let mut doc = Document::new(4, 3);
        doc.save(&path).unwrap();
        let good = std::fs::read(&path).unwrap();

        doc.levels[0].objects.push(object("res://chair.png"));
        doc.levels[0].objects[0].transform.position.x = f32::NAN;
        assert!(matches!(doc.save(&path), Err(Error::Unsavable(_))));
        // The file from before is untouched, and nothing is left beside it.
        assert_eq!(std::fs::read(&path).unwrap(), good);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_new_map_is_empty_and_survives_saving() {
        let doc = Document::new(30, 20);
        assert_eq!(doc.grid.world_size(), Vec2::new(7680.0, 5120.0));
        assert_eq!(doc.levels.len(), 1);
        assert_eq!(doc.levels[0].ambient_light, Color::WHITE);
        assert!(doc.levels[0].layers.iter().any(|l| l.z == 100));
        assert_eq!(doc.levels[0].assets().count(), 0);

        let back = Document::from_json(&doc.to_json().unwrap()).unwrap();
        assert_eq!((back.grid.width, back.grid.height), (30, 20));
        assert_eq!(back.levels[0].name, "Ground");
    }

    #[test]
    fn saving_notes_the_packs_in_use() {
        let mut doc = Document::new(4, 4);
        doc.levels[0].objects = vec![
            object("res://packs/AAA/textures/objects/a.png"),
            object("res://packs/AAA/textures/objects/b.png"),
            object("res://packs/NOTLOADED/textures/objects/c.png"),
            object("res://textures/objects/built_in.png"),
        ];
        let describe = |id: &str| {
            (id == "AAA").then(|| PackRef {
                id: id.to_owned(),
                name: "Pack A".to_owned(),
                version: "1".to_owned(),
                author: String::new(),
            })
        };
        doc.note_packs(describe);
        doc.note_packs(describe);
        assert_eq!(doc.packs.len(), 1);
        assert_eq!(doc.packs[0].name, "Pack A");
    }

    #[test]
    fn blocks_reads_the_old_true_or_false() {
        let read = |json: &str| serde_json::from_str::<Blocks>(json).unwrap();
        assert_eq!(read("true"), Blocks::LightAndVision);
        assert_eq!(read("false"), Blocks::None);
        assert_eq!(read("\"vision\""), Blocks::Vision);
        for b in Blocks::ALL {
            assert_eq!(read(&serde_json::to_string(&b).unwrap()), b);
        }
    }

    #[test]
    fn old_files_with_block_light_still_load() {
        let mut o = serde_json::to_value(object("res://a.png")).unwrap();
        let fields = o.as_object_mut().unwrap();
        assert!(fields.remove("blocks").is_some());
        fields.insert("block_light".into(), true.into());
        let back: Object = serde_json::from_value(o).unwrap();
        assert_eq!(back.blocks, Blocks::LightAndVision);
        let wall = serde_json::json!({
            "id": 1, "points": [[0.0, 0.0], [1.0, 0.0]], "closed": false,
            "texture": "", "color": "#ffffffff", "kind": 0, "joint": 1,
            "normalize_uv": true, "shadow": false,
        });
        let wall: Wall = serde_json::from_value(wall).unwrap();
        assert_eq!(
            wall.blocks,
            Blocks::LightAndVision,
            "walls block by default"
        );
        assert_eq!(wall.blocked_side, BlockedSide::Both);
    }

    /// Walls block both ways unless told otherwise, and only a one-way
    /// wall writes which side.
    #[test]
    fn blocked_side_is_written_only_when_one_way() {
        let wall = serde_json::json!({
            "id": 1, "points": [[0.0, 0.0], [1.0, 0.0]], "closed": false,
            "texture": "", "color": "#ffffffff", "kind": 0, "joint": 1,
            "normalize_uv": true, "shadow": false,
        });
        let mut wall: Wall = serde_json::from_value(wall).unwrap();
        let json = serde_json::to_value(&wall).unwrap();
        assert!(json.get("blocked_side").is_none());
        wall.blocked_side = BlockedSide::Left;
        let json = serde_json::to_value(&wall).unwrap();
        assert_eq!(json["blocked_side"], "left");
        let back: Wall = serde_json::from_value(json).unwrap();
        assert_eq!(back.blocked_side, BlockedSide::Left);
        assert_eq!(BlockedSide::Left.flipped(), BlockedSide::Right);
        assert_eq!(BlockedSide::Both.flipped(), BlockedSide::Both);
    }

    /// Heights are full, and lights hang at the map's height, unless told
    /// otherwise; only what's been changed is written.
    #[test]
    fn the_sun_sky_and_wall_height_are_saved_and_older_maps_have_none() {
        let lighting: Lighting = serde_json::from_str(r#"{"enabled": true}"#).unwrap();
        assert_eq!(lighting.wall_height, DEFAULT_WALL_HEIGHT);
        let mut level = Level::default();
        assert!(serde_json::to_value(&level).unwrap().get("sun").is_none());
        level.sun.enabled = true;
        level.sun.direction = 120.0;
        let json = serde_json::to_value(&level).unwrap();
        assert_eq!(json["sun"]["direction"], 120.0);
        let back: Level = serde_json::from_value(json).unwrap();
        assert_eq!(back.sun, level.sun);
        let older: Level = serde_json::from_str(r#"{"id": 1}"#).unwrap();
        assert_eq!(older.sun, Sun::default());
        assert!(!older.sun.enabled);
        assert!(!older.sky.is_on());
        level.sky.intensity = 0.25;
        let json = serde_json::to_value(&level).unwrap();
        assert_eq!(json["sky"]["intensity"], 0.25);
        let back: Level = serde_json::from_value(json).unwrap();
        assert_eq!(back.sky, level.sky);
    }

    #[test]
    fn glows_are_written_only_when_set() {
        let mut o = object("lava");
        let json = serde_json::to_value(&o).unwrap();
        assert!(json.get("glow").is_none());
        let back: Object = serde_json::from_value(json).unwrap();
        assert_eq!(back.glow, None);
        o.glow = Some(Glow {
            strength: 2.0,
            ..Glow::of(Color::rgba(255, 128, 20, 255))
        });
        let json = serde_json::to_value(&o).unwrap();
        assert_eq!(json["glow"]["match"], 0.5);
        let back: Object = serde_json::from_value(json).unwrap();
        assert_eq!(back.glow, o.glow);

        let doc = Document::new(4, 4);
        let mut terrain = Terrain::new(&doc.grid, vec![Some("lava".into())]);
        assert!(
            serde_json::to_value(&terrain)
                .unwrap()
                .get("glow")
                .is_none()
        );
        terrain.glow.insert("lava".into(), Glow::of(Color::WHITE));
        let back: Terrain =
            serde_json::from_value(serde_json::to_value(&terrain).unwrap()).unwrap();
        assert_eq!(back.glow, terrain.glow);
    }

    #[test]
    fn heights_are_written_only_when_changed() {
        let mut o = object("crate");
        let json = serde_json::to_value(&o).unwrap();
        assert!(json.get("height").is_none());
        let back: Object = serde_json::from_value(json).unwrap();
        assert_eq!(back.height, Height::Full);
        o.height = Height::Cells(3.5);
        let json = serde_json::to_value(&o).unwrap();
        assert_eq!(json["height"], 3.5);
        let back: Object = serde_json::from_value(json).unwrap();
        assert_eq!(back.height, Height::Cells(3.5));
        assert_eq!(Height::Full.cells(), None);
        assert_eq!(Height::Full.cells_with(2.5), 2.5);

        // Saved when there were only four heights, as shares of 1.5 cells.
        let mut json = serde_json::to_value(&o).unwrap();
        for (name, cells) in [
            ("three_quarters", 1.125),
            ("half", 0.75),
            ("quarter", 0.375),
        ] {
            json["height"] = name.into();
            let back: Object = serde_json::from_value(json.clone()).unwrap();
            assert_eq!(back.height, Height::Cells(cells), "{name}");
        }
        json["height"] = "full".into();
        let back: Object = serde_json::from_value(json.clone()).unwrap();
        assert_eq!(back.height, Height::Full);
        // Out of range, it's kept in.
        json["height"] = 100.0.into();
        let back: Object = serde_json::from_value(json).unwrap();
        assert_eq!(back.height, Height::Cells(Height::MAX));

        // Lighting saved before light heights.
        let lighting: Lighting = serde_json::from_str(r#"{"enabled": true}"#).unwrap();
        assert_eq!(lighting.light_height, 1.5);
        let mut light = Light {
            id: 1,
            position: Vec2::ZERO,
            rotation: 0.0,
            range: 5.0,
            intensity: 1.0,
            color: Color::WHITE,
            texture: String::new(),
            shadows: true,
            height: None,
        };
        assert!(
            serde_json::to_value(&light)
                .unwrap()
                .get("height")
                .is_none()
        );
        assert_eq!(lighting.height_of(&light), 1.5);
        light.height = Some(3.0);
        assert_eq!(lighting.height_of(&light), 3.0);
    }
}
