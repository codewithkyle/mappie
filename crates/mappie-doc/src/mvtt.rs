//! Mappie's own tabletop file (`.mvtt`): one level of a map for a tabletop
//! app that lights it itself, the way Mappie does.
//!
//! It's a zip of `map.json` ([`Map`]) with pictures and measurements beside
//! it ([`File::parts`]). It holds what the lighting reads, never what it
//! works out, so nothing in it is wrong once a door opens or the sun moves:
//! the art is unlit, doors are apart from it, and what blocks light is there
//! with every door open ([`Map::blockers`]).
//!
//! Positions and lengths are in grid cells from the map's top-left, y down,
//! and angles in degrees. Pictures are WebP or PNG, sRGB, their alpha
//! straight. Measurements are raw texels, row by row ([`Texels`]), since
//! browsers change pixels when they decode pictures. Each kind of
//! measurement is always laid out the same way ([`layout`]), so the file
//! doesn't say how.

use std::collections::BTreeMap;
use std::io::{Read, Seek, Write};

use glam::Vec2;
use serde::{Deserialize, Serialize};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::{Color, ElementId, PortalKind};

/// What [`Map::format`] says.
pub const FORMAT: &str = "mvtt";
/// The newest version there is. New keys an app can do without don't change
/// it.
pub const VERSION: u32 = 1;
const MAP: &str = "map.json";
/// The most a file can unpack to, so a broken or hostile one can't fill the
/// memory.
const MAX_SIZE: u64 = 1 << 30;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("not a zip that can be read ({0})")]
    Zip(#[from] zip::result::ZipError),
    #[error("{MAP}: {0}")]
    Json(#[from] serde_json::Error),
    #[error("it isn't a Mappie VTT file")]
    NotMvtt,
    #[error("it's version {0}, and this knows up to {VERSION}")]
    TooNew(u32),
    #[error("it unpacks to more than any map does")]
    TooBig,
    #[error("{0} isn't in the file")]
    Missing(String),
    #[error("{0} isn't a picture that can be read ({1})")]
    Picture(String, String),
    #[error("{0} isn't as long as its size and format say")]
    Length(String),
}

/// A point in cells.
pub type Point = [f64; 2];

/// `world` in cells, to six places.
pub fn cells(world: Vec2, cell_size: f32) -> Point {
    let p = crate::vtt::Point::cells(world, cell_size);
    [p.x, p.y]
}

/// A number as it was meant, not as its nearest `f32` is spelled out.
pub fn round(v: f32) -> f64 {
    crate::vtt::round(f64::from(v))
}

/// `map.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Map {
    pub format: String,
    pub version: u32,
    pub made_with: String,
    pub level: LevelInfo,
    /// Cells across and down.
    pub size: [u32; 2],
    /// Pixels a cell in the pictures of [`Map::art`].
    pub pixels_per_cell: u32,
    /// What's behind the art where there's nothing at all.
    pub background: Color,
    pub grid: Grid,
    pub art: Art,
    pub lighting: Lighting,
    /// Light everywhere.
    pub ambient: Color,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sun: Option<Sun>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sky: Option<Sky>,
    pub blockers: Blockers,
    /// What's over the level, if that's more than rooms' own roofs, which
    /// are as high as the walls wherever [`Map::blockers`] say it's covered.
    /// How high its underside and its top are, in cells over this level's
    /// floor; both 0 where there's nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overhead: Option<Texels>,
    pub lines: Vec<Line>,
    pub openings: Vec<Opening>,
    pub lights: Vec<Light>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub water: Option<Water>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub smoke: Option<Smoke>,
    pub look: Look,
}

/// Which of its map's levels a file is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LevelInfo {
    pub id: i32,
    pub name: String,
    /// How high its floor is over the ground, in cells.
    pub elevation: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Grid {
    pub color: Color,
}

/// The level as it's drawn, unlit, without doors, water and smoke. Pictures
/// are laid over each other in sRGB terms, not as light.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Art {
    /// What's under the water, or everything if there is none.
    pub ground: Picture,
    /// What's over the water.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub over: Option<Picture>,
    /// The lower levels, to show where this one is empty. They're lit
    /// already, and show as they are. Of any size, over the whole map.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub below: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Picture {
    pub picture: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub glow: Option<Glow>,
}

/// What glows: it shows however dark it is there, and lights what's near.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Glow {
    /// The light given off, sRGB-encoded, as much as `scale` says; black
    /// where nothing glows.
    pub picture: String,
    /// What the picture's colours, as linear light, are multiplied by.
    pub scale: f64,
}

/// How the level is lit: [`crate::Lighting`], in cells.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Lighting {
    /// Off, the level shows as it's drawn.
    pub enabled: bool,
    /// Radius of every light's glowing core.
    pub light_size: f64,
    pub wall_height: f64,
    pub bounce: f64,
    pub bounce_reach: f64,
}

/// [`crate::Sun`], when it shines.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Sun {
    /// A compass bearing: 0 is towards the top of the map, 90 its right.
    pub direction: f64,
    pub angle: f64,
    pub intensity: f64,
    pub color: Color,
    pub softness: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clouds: Option<Clouds>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Clouds {
    /// The share of the map in their shade.
    pub cover: f64,
    pub size: f64,
    pub seed: u32,
    pub offset: Point,
    pub gaps: f64,
    /// The bearing the wind blows them towards.
    #[serde(default)]
    pub wind: f64,
    /// How fast they drift with it, in cells a second.
    #[serde(default)]
    pub drift: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Sky {
    pub intensity: f64,
    pub color: Color,
}

/// What a texel is, named as WebGPU does. Numbers are little-endian.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TexelFormat {
    /// A byte, 0 to 255 for 0 to 1.
    R8Unorm,
    /// Four bytes.
    Rgba8Unorm,
    /// A 32-bit float.
    R32Float,
    /// Two 32-bit floats.
    Rg32Float,
}

impl TexelFormat {
    pub fn bytes(self) -> usize {
        match self {
            Self::R8Unorm => 1,
            Self::Rgba8Unorm | Self::R32Float => 4,
            Self::Rg32Float => 8,
        }
    }
}

/// How each kind of measurement's texels are laid out.
pub mod layout {
    use super::TexelFormat;

    pub const BLOCKERS: TexelFormat = TexelFormat::Rgba8Unorm;
    pub const OVERHEAD: TexelFormat = TexelFormat::Rg32Float;
    pub const SHORE: TexelFormat = TexelFormat::R32Float;
    pub const STANDING: TexelFormat = TexelFormat::R32Float;
    pub const SMOKE: TexelFormat = TexelFormat::R32Float;
    /// A door's [`super::Patch`].
    pub const PATCH: TexelFormat = TexelFormat::R8Unorm;
    /// A [`super::Light`]'s shape, which is [`super::LIGHT_SHAPE`] texels
    /// each way.
    pub const LIGHT: TexelFormat = TexelFormat::R8Unorm;
}

/// How many texels a light's shape is across and down.
pub const LIGHT_SHAPE: u32 = 256;

/// Measurements over the map, texel (0, 0) at its top-left, laid out as
/// [`layout`] says for what they are.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Texels {
    pub data: String,
    pub size: [u32; 2],
    pub texels_per_cell: f64,
}

/// What blocks light, with every one of [`Map::openings`] open. Red is full
/// where something as tall as the walls stands, or taller than that and
/// counted as a wall; blue is how tall anything else is, in 1/16 cells;
/// green is full where the sky is covered.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Blockers {
    #[serde(flatten)]
    pub texels: Texels,
    /// The heights in blue, in cells, that the lighting tells apart.
    pub heights: Vec<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LineKind {
    Wall,
    Cave,
    Path,
    /// An object's outline.
    Object,
}

/// What something stops.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stops {
    Nothing,
    Sight,
    LightAndSight,
}

impl From<crate::Blocks> for Stops {
    fn from(b: crate::Blocks) -> Self {
        match b {
            crate::Blocks::None => Self::Nothing,
            crate::Blocks::Vision => Self::Sight,
            crate::Blocks::LightAndVision => Self::LightAndSight,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    Both,
    /// Only what's on the right, going from the first point to the last
    /// with y down.
    Right,
}

/// Something that stops sight. Light is stopped by [`Map::blockers`], except
/// by a line that stops only one side: that isn't in them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Line {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<ElementId>,
    pub kind: LineKind,
    pub blocks: Stops,
    pub side: Side,
    pub height: f64,
    /// A closed line ends on its first point.
    pub points: Vec<Point>,
}

/// A door or window. Open, it stops nothing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Opening {
    pub id: ElementId,
    pub kind: PortalKind,
    pub closed: bool,
    /// Players aren't to know of it until it's shown to them.
    #[serde(default)]
    pub secret: bool,
    /// What it stops while it's closed.
    pub blocks: Stops,
    /// Which side of the line from its first end to its second.
    pub side: Side,
    pub ends: [Point; 2],
    /// What closing it adds to [`Map::blockers`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shape: Option<Patch>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub art: Option<OpeningArt>,
}

/// Part of [`Map::blockers`]: full where there's more to block light.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Patch {
    /// One byte a texel.
    pub data: String,
    /// Its first texel in the blockers, and how many it is across and down.
    pub at: [u32; 2],
    pub size: [u32; 2],
}

/// A door's picture, upright on the map as it's drawn closed, over all the
/// art.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OpeningArt {
    pub picture: String,
    /// Its top-left corner.
    pub at: Point,
    pub size: Point,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Light {
    pub id: ElementId,
    pub position: Point,
    pub height: f64,
    pub range: f64,
    pub intensity: f64,
    pub color: Color,
    pub shadows: bool,
    pub rotation: f64,
    /// How bright it is across, a square of one byte a texel `range` from
    /// its middle to each side.
    pub shape: String,
}

/// [`crate::Water`], with [`crate::WaterEffects`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Water {
    pub deep_color: Color,
    pub shallow_color: Color,
    pub depth: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wet_edge: Option<Edge>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub foam: Option<Edge>,
    pub ripples: f64,
    pub shine: f64,
    pub refraction: f64,
    pub caustics: f64,
    pub caustic_size: f64,
    pub glints: f64,
    /// How far the shore is, in cells, positive in the water.
    pub shore: Texels,
    /// How far the nearest object standing in the water is, in cells,
    /// negative inside it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub standing: Option<Texels>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Edge {
    pub color: Color,
    pub width: f64,
}

/// [`crate::Smoke`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Smoke {
    pub color: Color,
    pub thickness: f64,
    pub everywhere: f64,
    pub patchiness: f64,
    pub size: f64,
    pub streaks: f64,
    pub wind: f64,
    pub drift: f64,
    pub seed: u32,
    pub offset: Point,
    /// How much is where, 0 to 1, its edges already faded.
    pub painted: Texels,
}

/// [`crate::Look`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Look {
    pub exposure: f64,
    pub contrast: f64,
    pub saturation: f64,
    pub warmth: f64,
    pub shadow_tint: Color,
    pub light_tint: Color,
    pub bloom: f64,
    pub bloom_size: f64,
    pub bloom_threshold: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lut: Option<Lut>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Lut {
    /// A cube of [`TexelFormat::Rgba8Unorm`] texels, the step of red
    /// changing fastest, then green's.
    pub data: String,
    pub side: u32,
    pub strength: f64,
}

impl Lighting {
    pub fn of(l: &crate::Lighting, cell_size: f32) -> Self {
        Self {
            enabled: l.enabled,
            light_size: round(l.light_size / cell_size),
            wall_height: round(l.wall_height),
            bounce: round(l.bounce),
            bounce_reach: round(l.bounce_reach / cell_size),
        }
    }

    /// As Mappie has it. Lights' heights and the brightness are in each
    /// [`Light`] already.
    pub fn settings(&self, cell_size: f32) -> crate::Lighting {
        crate::Lighting {
            enabled: self.enabled,
            light_size: self.light_size as f32 * cell_size,
            wall_height: self.wall_height as f32,
            bounce: self.bounce as f32,
            bounce_reach: self.bounce_reach as f32 * cell_size,
            brightness: 1.0,
            ..Default::default()
        }
    }
}

impl Sun {
    pub fn of(s: &crate::Sun) -> Option<Self> {
        s.enabled.then(|| Self {
            direction: round(s.direction),
            angle: round(s.angle),
            intensity: round(s.intensity),
            color: s.color,
            softness: round(s.softness),
            clouds: s.has_clouds().then(|| Clouds {
                cover: round(s.clouds),
                size: round(s.cloud_size),
                seed: s.cloud_seed,
                offset: s.cloud_offset.to_array().map(round),
                gaps: round(s.cloud_gaps),
                wind: round(s.cloud_wind),
                drift: round(s.cloud_drift),
            }),
        })
    }

    pub fn settings(&self) -> crate::Sun {
        let sun = crate::Sun {
            enabled: true,
            direction: self.direction as f32,
            angle: self.angle as f32,
            intensity: self.intensity as f32,
            color: self.color,
            softness: self.softness as f32,
            ..Default::default()
        };
        match &self.clouds {
            None => sun,
            Some(c) => crate::Sun {
                clouds: c.cover as f32,
                cloud_size: c.size as f32,
                cloud_seed: c.seed,
                cloud_offset: Vec2::from(c.offset.map(|v| v as f32)),
                cloud_gaps: c.gaps as f32,
                cloud_wind: c.wind as f32,
                cloud_drift: c.drift as f32,
                ..sun
            },
        }
    }
}

impl Sky {
    pub fn of(s: &crate::Sky) -> Option<Self> {
        s.is_on().then(|| Self {
            intensity: round(s.intensity),
            color: s.color,
        })
    }

    pub fn settings(&self) -> crate::Sky {
        crate::Sky {
            intensity: self.intensity as f32,
            color: self.color,
        }
    }
}

impl Light {
    /// `l` on a map lit as `settings` say, its shape in the part `shape`.
    pub fn of(l: &crate::Light, settings: &crate::Lighting, cell_size: f32, shape: String) -> Self {
        Self {
            id: l.id,
            position: cells(l.position, cell_size),
            height: round(settings.height_of(l)),
            range: round(l.range),
            intensity: round(l.intensity * settings.brightness),
            color: l.color,
            shadows: l.shadows,
            rotation: round(l.rotation.to_degrees()),
            shape,
        }
    }

    /// As Mappie has it, its shape's name for its texture's.
    pub fn settings(&self, cell_size: f32) -> crate::Light {
        crate::Light {
            id: self.id,
            position: Vec2::from(self.position.map(|v| v as f32)) * cell_size,
            rotation: (self.rotation as f32).to_radians(),
            range: self.range as f32,
            intensity: self.intensity as f32,
            color: self.color,
            texture: self.shape.clone(),
            shadows: self.shadows,
            height: Some(self.height as f32),
        }
    }
}

impl Water {
    pub fn of(
        w: &crate::Water,
        effects: &crate::WaterEffects,
        shore: Texels,
        standing: Option<Texels>,
    ) -> Self {
        let edge = |on: bool, color, width| {
            on.then(|| Edge {
                color,
                width: round(width),
            })
        };
        Self {
            deep_color: w.deep_color,
            shallow_color: w.shallow_color,
            depth: round(w.depth),
            wet_edge: edge(w.wet_edge, w.wet_color, w.wet_width),
            foam: edge(w.foam, w.foam_color, w.foam_width),
            ripples: round(w.ripples),
            shine: round(w.shine),
            refraction: round(effects.refraction),
            caustics: round(effects.caustics),
            caustic_size: round(effects.caustic_size),
            glints: round(effects.glints),
            shore,
            standing,
        }
    }

    /// As Mappie has it, but for where it is.
    pub fn settings(&self) -> (crate::Water, crate::WaterEffects) {
        let edge = |e: &Option<Edge>| match e {
            None => (false, Color::WHITE, 0.0),
            Some(e) => (true, e.color, e.width as f32),
        };
        let (wet_edge, wet_color, wet_width) = edge(&self.wet_edge);
        let (foam, foam_color, foam_width) = edge(&self.foam);
        let water = crate::Water {
            area: Default::default(),
            deep_color: self.deep_color,
            shallow_color: self.shallow_color,
            depth: self.depth as f32,
            wet_edge,
            wet_color,
            wet_width,
            foam,
            foam_color,
            foam_width,
            ripples: self.ripples as f32,
            shine: self.shine as f32,
        };
        let effects = crate::WaterEffects {
            refraction: self.refraction as f32,
            caustics: self.caustics as f32,
            caustic_size: self.caustic_size as f32,
            glints: self.glints as f32,
        };
        (water, effects)
    }
}

impl Smoke {
    pub fn of(s: &crate::Smoke, painted: Texels) -> Self {
        Self {
            color: s.color,
            thickness: round(s.thickness),
            everywhere: round(s.everywhere),
            patchiness: round(s.patchiness),
            size: round(s.size),
            streaks: round(s.streaks),
            wind: round(s.wind),
            drift: round(s.drift),
            seed: s.seed,
            offset: s.offset.to_array().map(round),
            painted,
        }
    }

    /// As Mappie has it, but for where it is.
    pub fn settings(&self) -> crate::Smoke {
        crate::Smoke {
            area: Default::default(),
            everywhere: self.everywhere as f32,
            color: self.color,
            thickness: self.thickness as f32,
            patchiness: self.patchiness as f32,
            size: self.size as f32,
            streaks: self.streaks as f32,
            wind: self.wind as f32,
            drift: self.drift as f32,
            edge: 0.0,
            seed: self.seed,
            offset: Vec2::from(self.offset.map(|v| v as f32)),
        }
    }
}

impl Look {
    pub fn of(l: &crate::Look, lut: Option<Lut>) -> Self {
        Self {
            exposure: round(l.exposure),
            contrast: round(l.contrast),
            saturation: round(l.saturation),
            warmth: round(l.warmth),
            shadow_tint: l.shadow_tint,
            light_tint: l.light_tint,
            bloom: round(l.bloom),
            bloom_size: round(l.bloom_size),
            bloom_threshold: round(l.bloom_threshold),
            lut,
        }
    }

    /// As Mappie has it, its LUT the map's one with the id `lut`.
    pub fn settings(&self, lut: ElementId) -> crate::Look {
        crate::Look {
            exposure: self.exposure as f32,
            contrast: self.contrast as f32,
            saturation: self.saturation as f32,
            warmth: self.warmth as f32,
            shadow_tint: self.shadow_tint,
            light_tint: self.light_tint,
            bloom: self.bloom as f32,
            bloom_size: self.bloom_size as f32,
            bloom_threshold: self.bloom_threshold as f32,
            lut: self.lut.as_ref().map(|_| lut),
            lut_strength: self.lut.as_ref().map_or(0.0, |l| l.strength as f32),
        }
    }
}

/// A whole file.
#[derive(Debug, Clone, PartialEq)]
pub struct File {
    pub map: Map,
    /// Everything beside `map.json`, by its path in the zip.
    pub parts: BTreeMap<String, Vec<u8>>,
}

impl File {
    /// The part called `name`.
    pub fn part(&self, name: &str) -> Result<&[u8], Error> {
        let part = self.parts.get(name);
        part.map(Vec::as_slice)
            .ok_or_else(|| Error::Missing(name.to_owned()))
    }

    /// The part called `name`, which has to be `length` bytes long.
    pub fn exactly(&self, name: &str, length: usize) -> Result<&[u8], Error> {
        let part = self.part(name)?;
        (part.len() == length)
            .then_some(part)
            .ok_or_else(|| Error::Length(name.to_owned()))
    }

    /// What `texels` describes, laid out as `format`.
    pub fn texels(&self, texels: &Texels, format: TexelFormat) -> Result<&[u8], Error> {
        let [w, h] = texels.size.map(|v| v as usize);
        self.exactly(
            &texels.data,
            w.saturating_mul(h).saturating_mul(format.bytes()),
        )
    }

    /// Adds a part, or finds one that's the same, and returns its name:
    /// `name`, unless another was there first.
    pub fn add(parts: &mut BTreeMap<String, Vec<u8>>, name: String, data: Vec<u8>) -> String {
        // Only in the same folder: alike or not, the rest mean other things.
        let folder = |n: &str| n.rsplit_once('/').map(|(f, _)| f.to_owned());
        let home = folder(&name);
        if home.is_some() {
            let same = |(n, d): &(&String, &Vec<u8>)| folder(n) == home && **d == data;
            if let Some((name, _)) = parts.iter().find(same) {
                return name.clone();
            }
        }
        parts.insert(name.clone(), data);
        name
    }

    pub fn write(&self, to: impl Write + Seek) -> Result<(), Error> {
        let mut zip = ZipWriter::new(to);
        let packed = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Deflated)
            .large_file(false);
        // Pictures are packed already.
        let stored = packed.compression_method(CompressionMethod::Stored);
        zip.start_file(MAP, packed)?;
        serde_json::to_writer_pretty(&mut zip, &self.map)?;
        for (name, data) in &self.parts {
            let picture = name.ends_with(".webp") || name.ends_with(".png");
            zip.start_file(name.as_str(), if picture { stored } else { packed })?;
            zip.write_all(data)?;
        }
        zip.finish()?.flush()?;
        Ok(())
    }

    pub fn read(from: impl Read + Seek) -> Result<Self, Error> {
        /// Read before the rest, which an unknown version may have
        /// changed.
        #[derive(Deserialize)]
        struct Head {
            format: String,
            version: u32,
        }
        let mut zip = ZipArchive::new(from)?;
        let mut parts = BTreeMap::new();
        let mut left = MAX_SIZE;
        for i in 0..zip.len() {
            let entry = zip.by_index(i)?;
            if entry.is_dir() {
                continue;
            }
            let name = entry.name()?.into_owned();
            // What it says it unpacks to needn't be so.
            let mut data = Vec::new();
            entry.take(left + 1).read_to_end(&mut data)?;
            left = (left.checked_sub(data.len() as u64)).ok_or(Error::TooBig)?;
            parts.insert(name, data);
        }
        let json = parts.remove(MAP).ok_or(Error::NotMvtt)?;
        let head: Head = serde_json::from_slice(&json).map_err(|_| Error::NotMvtt)?;
        if head.format != FORMAT {
            return Err(Error::NotMvtt);
        }
        if head.version > VERSION {
            return Err(Error::TooNew(head.version));
        }
        Ok(Self {
            map: serde_json::from_slice(&json)?,
            parts,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    fn file() -> File {
        let mut parts = BTreeMap::new();
        let mut part = |name: &str, data: &[u8]| {
            parts.insert(name.to_owned(), data.to_vec());
            name.to_owned()
        };
        let sun = crate::Sun {
            enabled: true,
            clouds: 0.5,
            ..Default::default()
        };
        let cell = 256.0;
        let map = Map {
            format: FORMAT.to_owned(),
            version: VERSION,
            made_with: "a test".to_owned(),
            level: LevelInfo {
                id: 0,
                name: "Ground".to_owned(),
                elevation: 0.0,
            },
            size: [2, 1],
            pixels_per_cell: 140,
            background: Color::WHITE,
            grid: Grid {
                color: Color::WHITE,
            },
            art: Art {
                ground: Picture {
                    picture: part("ground.webp", b"a picture"),
                    glow: None,
                },
                over: None,
                below: None,
            },
            lighting: Lighting::of(&crate::Lighting::default(), cell),
            ambient: Color::WHITE,
            sun: Sun::of(&sun),
            sky: None,
            blockers: Blockers {
                texels: Texels {
                    data: part("blockers.bin", &[0; 2 * 4]),
                    size: [2, 1],
                    texels_per_cell: 1.0,
                },
                heights: vec![0.5],
            },
            overhead: None,
            lines: vec![Line {
                id: None,
                kind: LineKind::Cave,
                blocks: Stops::LightAndSight,
                side: Side::Both,
                height: 2.5,
                points: vec![[0.0, 0.5], [2.0, 0.5]],
            }],
            openings: vec![Opening {
                id: 3,
                kind: PortalKind::Door,
                closed: true,
                secret: false,
                blocks: Stops::LightAndSight,
                side: Side::Right,
                ends: [[0.5, 0.5], [1.0, 0.5]],
                shape: None,
                art: None,
            }],
            lights: Vec::new(),
            water: None,
            smoke: None,
            look: Look::of(&crate::Look::default(), None),
        };
        File { map, parts }
    }

    fn written(file: &File) -> Vec<u8> {
        let mut out = Cursor::new(Vec::new());
        file.write(&mut out).unwrap();
        out.into_inner()
    }

    fn read(data: &[u8]) -> Result<File, Error> {
        File::read(Cursor::new(data))
    }

    #[test]
    fn a_file_comes_back_as_it_was() {
        let file = file();
        assert_eq!(read(&written(&file)).unwrap(), file);
    }

    #[test]
    fn settings_come_back_as_they_were() {
        let cell = 256.0;
        let lighting = crate::Lighting {
            light_size: 40.0,
            bounce: 1.5,
            bounce_reach: 300.0,
            wall_height: 3.0,
            ..Default::default()
        };
        let back = Lighting::of(&lighting, cell).settings(cell);
        assert_eq!((back.light_size, back.bounce), (40.0, 1.5));
        assert_eq!((back.bounce_reach, back.wall_height), (300.0, 3.0));

        let sun = crate::Sun {
            enabled: true,
            direction: 200.0,
            clouds: 0.3,
            cloud_seed: 9,
            cloud_wind: 45.0,
            cloud_drift: 0.75,
            ..Default::default()
        };
        assert_eq!(Sun::of(&sun).unwrap().settings(), sun);
        let set = crate::Sun {
            enabled: false,
            ..sun
        };
        assert_eq!(Sun::of(&set), None);
    }

    #[test]
    fn other_files_and_newer_ones_are_refused() {
        assert!(matches!(read(b"not a zip"), Err(Error::Zip(_))));
        let mut other = file();
        other.map.format = "other".to_owned();
        assert!(matches!(read(&written(&other)), Err(Error::NotMvtt)));
        let mut newer = file();
        newer.map.version = VERSION + 1;
        let error = read(&written(&newer));
        assert!(matches!(error, Err(Error::TooNew(v)) if v == VERSION + 1));
    }

    #[test]
    fn a_damaged_file_is_refused() {
        let whole = written(&file());
        for end in [whole.len() / 2, whole.len() - 4] {
            assert!(read(&whole[..end]).is_err());
        }
    }

    #[test]
    fn texels_have_to_be_there_and_fit() {
        let mut file = file();
        let mut texels = file.map.blockers.texels.clone();
        let format = layout::BLOCKERS;
        assert_eq!(file.texels(&texels, format).unwrap().len(), 8);
        let wrong = file.texels(&texels, TexelFormat::Rg32Float);
        assert!(matches!(wrong, Err(Error::Length(_))));
        texels.size = [u32::MAX; 2];
        assert!(matches!(
            file.texels(&texels, format),
            Err(Error::Length(_))
        ));
        file.parts.clear();
        assert!(matches!(
            file.texels(&texels, format),
            Err(Error::Missing(_))
        ));
    }

    #[test]
    fn the_same_part_is_kept_once_in_a_folder() {
        let mut parts = BTreeMap::new();
        let mut add = |name: &str| File::add(&mut parts, name.to_owned(), vec![1, 2]);
        assert_eq!(add("lights/0.bin"), "lights/0.bin");
        assert_eq!(add("lights/1.bin"), "lights/0.bin");
        assert_eq!(add("shapes/1.bin"), "shapes/1.bin");
        assert_eq!(add("over.webp"), "over.webp");
        assert_eq!(add("ground.webp"), "ground.webp");
        assert_eq!(parts.len(), 4);
    }
}
