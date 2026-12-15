//! The Universal VTT file (`.uvtt`, or `.dd2vtt` from Dungeondraft) that
//! tabletop apps import: a picture of the map plus its walls, doors and
//! lights, as one JSON file.
//!
//! Checked against Dungeondraft 1.2's exports. Positions are in grid cells
//! from the map's top-left, colours are `aarrggbb` and angles are radians.
//! The picture is base64 inside the file. Mappie adds keys of its own,
//! which other apps ignore: [`Uvtt::vision_only_line_of_sight`],
//! [`Uvtt::vision_only_objects_line_of_sight`] and
//! [`Uvtt::one_way_line_of_sight`] and [`Uvtt::low_line_of_sight`], who
//! wrote the file ([`Uvtt::software`]), how the map is lit and its objects
//! shadowed ([`Environment::lighting`], [`Environment::object_shadows`]),
//! how high each light hangs, and each door's and light's id and each
//! door's kind.

use std::io::Write;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use glam::Vec2;
use serde::{Deserialize, Serialize};

use crate::{Color, ElementId, PortalKind};

/// The format version Dungeondraft writes. Kept as it is even though we add
/// a key, since some importers check it.
pub const FORMAT: f64 = 0.3;

/// What Mappie writes as [`Uvtt::software`].
pub const SOFTWARE: &str = "Mappie";

/// A position in grid cells.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

impl Point {
    /// `world` in cells, rounded to six decimal places as Dungeondraft
    /// writes them. Everything goes through here, so the same spot is
    /// written the same way wherever it appears.
    pub fn cells(world: Vec2, cell_size: f32) -> Self {
        Self {
            x: round(world.x as f64 / cell_size as f64),
            y: round(world.y as f64 / cell_size as f64),
        }
    }
}

/// Six decimal places.
pub fn round(v: f64) -> f64 {
    let r = (v * 1e6).round() / 1e6;
    // No "-0" in the file.
    if r == 0.0 { 0.0 } else { r }
}

/// A run of points that blocks sight. Loops end on their first point.
pub type Line = Vec<Point>;

/// Something that blocks light at a height of its own, lower or taller
/// than the walls: see [`Uvtt::low_line_of_sight`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LowLine {
    /// How tall it is, in cells.
    pub height: f64,
    /// Exactly as it is in `line_of_sight` or `objects_line_of_sight`.
    pub line: Line,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Resolution {
    pub map_origin: Point,
    /// The map's size in cells.
    pub map_size: Point,
    /// How many pixels of the picture make one cell.
    pub pixels_per_grid: u32,
}

/// A door or window: a stretch of wall that opens.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Portal {
    /// Its middle.
    pub position: Point,
    /// Its two ends. In a wall, these are exactly where the wall's lines on
    /// either side stop.
    pub bounds: [Point; 2],
    /// Radians, the direction from the first end to the second.
    pub rotation: f64,
    pub closed: bool,
    /// Standing on its own rather than in a wall.
    pub freestanding: bool,
    /// Mappie's own: what it is. A window or archway that can be seen
    /// through is written with `closed` false, as Dungeondraft does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<PortalKind>,
    /// Mappie's own: the same door keeps the same id in every export of the
    /// map, so an app can remember which doors were open.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<ElementId>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Environment {
    /// Whether the picture is already lit.
    pub baked_lighting: bool,
    /// `aarrggbb`.
    pub ambient_light: String,
    /// Mappie's own: how Mappie lights the map, for an app that lights it
    /// itself to match. Written whenever the map has lighting on, baked or
    /// not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lighting: Option<LightingSettings>,
    /// Mappie's own: the drop shadow under objects. It's already in the
    /// picture; this is for shadowing what an app adds on top, such as
    /// tokens, to match. Written when the map's objects have one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object_shadows: Option<ShadowSettings>,
}

/// How Mappie lights a map.
///
/// Light adds up in sRGB-encoded terms, as in Dungeondraft: the ambient
/// light plus each light's `color` times `intensity` times its falloff,
/// with that sum then decoded (as gamma 2.2) to linear light that
/// multiplies the picture's (linear) colours. Each light is a disk
/// `light_size` cells in radius, and a spot it lights sees the fraction of
/// that disk not hidden by what blocks light, which softens shadow edges.
/// The light's overall brightness setting is already in each light's
/// `intensity`.
///
/// What blocks light is a wall `wall_height` cells tall, except what's in
/// [`Uvtt::low_line_of_sight`]: that stands `height` cells tall. A spot on
/// the floor sees a light (`height` cells up, its disk's centre) past
/// either only over its top. So its shadow ends, after
/// `d × height / (light height − height)` for a light `d` cells away, and
/// a light hanging lower than it can't be seen past it at all. Lights hung
/// above the walls see over them the same way, but not over what's taller.
///
/// Sunlight ([`SunSettings`]) is always in the picture already.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LightingSettings {
    /// Radius of each light's glowing core, in cells. Bigger lights cast
    /// softer shadows.
    pub light_size: f64,
    /// Bounced light: each lit spot of floor glows with its (linear) colour
    /// times the (linear) light from the lights reaching it times this.
    /// 0 turns bouncing off.
    pub bounce: f64,
    /// How far bounced light carries, in cells: it fades as
    /// `exp(-distance / bounce_reach)` and is stopped by what blocks light
    /// at full height or taller, passing over what's in
    /// [`Uvtt::low_line_of_sight`] lower than `wall_height`.
    pub bounce_reach: f64,
    /// How high lights hang, in cells, unless they say otherwise
    /// ([`Light::height`]).
    #[serde(default = "default_light_height")]
    pub light_height: f64,
    /// How tall walls, and what blocks light at full height, are in cells.
    #[serde(default = "default_wall_height")]
    pub wall_height: f64,
    /// The sun lighting the map, if any. It's already in the picture.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sun: Option<SunSettings>,
    /// Light from the open sky, if any. It's already in the picture.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sky: Option<SkySettings>,
}

fn default_wall_height() -> f64 {
    crate::DEFAULT_WALL_HEIGHT as f64
}

/// The sun, which is already in the picture, for an app that adds to the
/// map (tokens, its own shadows) to match it.
///
/// It lights what's open to the sky, not the inside of rooms and caves,
/// like a light infinitely far away: something `h` cells tall casts a
/// shadow `h / tan(angle)` cells long, pointing away from `direction`.
/// With lighting not baked ([`Environment::baked_lighting`] false), the
/// picture shows sunlit ground at its own colours and everything else
/// darker, and [`Environment::ambient_light`] is how bright sunlit ground
/// is, so an app's own lights add to that.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SunSettings {
    /// Where the sun is, in degrees clockwise from the top of the map.
    pub direction: f64,
    /// How high it is, in degrees above the horizon.
    pub angle: f64,
    /// `aarrggbb`.
    pub color: String,
    /// What `color` is multiplied by, as a light's intensity is.
    pub intensity: f64,
}

/// Light from the open sky, which is already in the picture: each spot
/// gets as much as it sees open sky, so open ground gets all of it, the
/// foot of a wall less, and the inside of rooms and caves what comes in
/// through their openings (made much of, as eyes do indoors, and never
/// more than the ground outside an opening gets). Like
/// [`SunSettings`], it's part of how bright [`Environment::ambient_light`]
/// says open ground is when lighting isn't baked.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SkySettings {
    /// `aarrggbb`.
    pub color: String,
    /// What `color` is multiplied by where the sky is wide open.
    pub intensity: f64,
}

fn default_light_height() -> f64 {
    crate::STANDARD_LIGHT_HEIGHT as f64
}

/// A soft shadow cast by an object's silhouette onto what's beneath it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShadowSettings {
    /// `aarrggbb`; the alpha is the shadow's opacity.
    pub color: String,
    /// How far the shadow is moved from the silhouette, in cells. With
    /// the sun on ([`SunSettings`]), it points away from the sun and the
    /// silhouette is smeared all the way there from under the object.
    pub offset: Point,
    /// The silhouette is blurred (Gaussian) so its edge fades out over
    /// about this many cells.
    pub blur: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Light {
    pub position: Point,
    /// In cells.
    pub range: f64,
    pub intensity: f64,
    /// `aarrggbb`.
    pub color: String,
    pub shadows: bool,
    /// Mappie's own: how high it hangs, in cells (see
    /// [`LightingSettings`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<f64>,
    /// Mappie's own: the same light keeps the same id in every export.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<ElementId>,
}

/// The whole file, its keys in the order Dungeondraft writes them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Uvtt {
    pub format: f64,
    /// Mappie's own: what wrote the file, so an app knows which of these
    /// extra keys to expect.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub software: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub software_version: Option<String>,
    pub resolution: Resolution,
    /// What blocks sight: walls and paths.
    pub line_of_sight: Vec<Line>,
    /// Outlines of objects that block sight.
    pub objects_line_of_sight: Vec<Line>,
    /// Mappie's own: walls and paths that block sight but let light
    /// through. Always written, empty when there's none, so a reader can
    /// tell "none" from a file that doesn't know the key. When an export
    /// also puts these in `line_of_sight`, for apps that don't know this
    /// key, they're written with exactly the same points: a line there that
    /// equals one here is the same blocker, and only blocks vision.
    #[serde(default)]
    pub vision_only_line_of_sight: Vec<Line>,
    /// Mappie's own: outlines of objects that block sight but let light
    /// through, kept apart from the walls as `objects_line_of_sight` is.
    /// Written and copied into `objects_line_of_sight` the same way.
    #[serde(default)]
    pub vision_only_objects_line_of_sight: Vec<Line>,
    /// Mappie's own: walls and paths that block only one way, as a cliff
    /// stops sight up it but not down. Each is also in `line_of_sight` or
    /// `vision_only_line_of_sight`, with exactly the same points in the
    /// same order, so apps that don't know this key block both ways. Its
    /// points run so that walking from the first to the last, with y down
    /// as the map is shown, what's on the right is stopped: viewers there
    /// can't see across and lights there don't shine across, while from
    /// the left both cross freely. Always written, empty when there's none.
    #[serde(default)]
    pub one_way_line_of_sight: Vec<Line>,
    /// Mappie's own: what blocks light at a height of its own, and how tall
    /// it is: lower than the walls, as a couch or a low wall, or taller, as
    /// a tower (despite the key's name, from when only lower ones could
    /// be). Each line is also in
    /// `line_of_sight` or `objects_line_of_sight`, with exactly the same
    /// points, so apps that don't know this key treat it as a full wall.
    /// Lighting with heights is described at [`LightingSettings`]. Always
    /// written, empty when there's none.
    #[serde(default)]
    pub low_line_of_sight: Vec<LowLine>,
    pub portals: Vec<Portal>,
    pub environment: Environment,
    pub lights: Vec<Light>,
    /// The picture, base64.
    pub image: String,
}

impl Uvtt {
    /// An empty file for a map `size` cells big, drawn at `pixels_per_grid`,
    /// with no picture yet.
    pub fn new(size: Vec2, pixels_per_grid: u32) -> Self {
        Self {
            format: FORMAT,
            software: Some(SOFTWARE.to_owned()),
            software_version: Some(env!("CARGO_PKG_VERSION").to_owned()),
            resolution: Resolution {
                map_origin: Point { x: 0.0, y: 0.0 },
                map_size: Point {
                    x: size.x as f64,
                    y: size.y as f64,
                },
                pixels_per_grid,
            },
            line_of_sight: Vec::new(),
            objects_line_of_sight: Vec::new(),
            vision_only_line_of_sight: Vec::new(),
            vision_only_objects_line_of_sight: Vec::new(),
            one_way_line_of_sight: Vec::new(),
            low_line_of_sight: Vec::new(),
            portals: Vec::new(),
            environment: Environment {
                baked_lighting: false,
                ambient_light: hex(Color::WHITE),
                lighting: None,
                object_shadows: None,
            },
            lights: Vec::new(),
            image: String::new(),
        }
    }

    /// Puts the picture (an encoded image file) in.
    pub fn set_picture(&mut self, picture: &[u8]) {
        self.image = STANDARD.encode(picture);
    }

    pub fn write(&self, mut to: impl Write) -> serde_json::Result<()> {
        serde_json::to_writer(&mut to, self)?;
        to.flush().map_err(serde_json::Error::io)
    }

    pub fn read(json: &str) -> serde_json::Result<Self> {
        serde_json::from_str(json)
    }

    /// The picture's bytes.
    pub fn picture(&self) -> Result<Vec<u8>, base64::DecodeError> {
        STANDARD.decode(&self.image)
    }
}

/// `c` as `aarrggbb`, the way Dungeondraft writes colours.
pub fn hex(c: Color) -> String {
    format!("{:02x}{:02x}{:02x}{:02x}", c.a, c.r, c.g, c.b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_are_alpha_first() {
        assert_eq!(hex(Color::rgba(0xff, 0xad, 0x58, 0xff)), "ffffad58");
    }

    #[test]
    fn positions_are_cells_to_six_places() {
        // 15.7890625 cells. (Dungeondraft writes 15.789062; either is
        // well under a pixel.)
        let p = Point::cells(Vec2::new(4042.0, -0.0), 256.0);
        assert_eq!(
            p,
            Point {
                x: 15.789063,
                y: 0.0
            }
        );
        assert_eq!(
            serde_json::to_string(&p).unwrap(),
            r#"{"x":15.789063,"y":0.0}"#
        );
    }

    #[test]
    fn writes_the_keys_in_dungeondrafts_order_and_reads_back() {
        let mut file = Uvtt::new(Vec2::new(40.0, 20.0), 140);
        file.set_picture(b"picture");
        let mut out = Vec::new();
        file.write(&mut out).unwrap();
        let text = String::from_utf8(out).unwrap();
        let keys = [
            "format",
            "software",
            "software_version",
            "resolution",
            "line_of_sight",
            "objects_line_of_sight",
            "vision_only_line_of_sight",
            "vision_only_objects_line_of_sight",
            "one_way_line_of_sight",
            "low_line_of_sight",
            "portals",
            "environment",
            "lights",
            "image",
        ];
        let at: Vec<usize> = keys
            .iter()
            .map(|k| text.find(&format!("\"{k}\"")).unwrap())
            .collect();
        assert!(at.is_sorted(), "{text}");
        assert!(text.starts_with(r#"{"format":0.3,"software":"Mappie","#));
        let back = Uvtt::read(&text).unwrap();
        assert_eq!(back, file);
        assert_eq!(back.picture().unwrap(), b"picture");
    }

    #[test]
    fn reads_files_without_our_key() {
        let json = r#"{"format":0.3,"resolution":{"map_origin":{"x":0,"y":0},
            "map_size":{"x":2,"y":1},"pixels_per_grid":128},"line_of_sight":[],
            "objects_line_of_sight":[],"portals":[],"environment":
            {"baked_lighting":true,"ambient_light":"ffffffff"},"lights":[],"image":""}"#;
        let file = Uvtt::read(json).unwrap();
        assert!(file.vision_only_line_of_sight.is_empty());
        assert!(file.vision_only_objects_line_of_sight.is_empty());
        assert!(file.one_way_line_of_sight.is_empty());
        assert!(file.low_line_of_sight.is_empty());
        assert_eq!(file.software, None);
        assert_eq!(file.environment.lighting, None);
        assert_eq!(file.environment.object_shadows, None);
        assert_eq!(file.resolution.map_size, Point { x: 2.0, y: 1.0 });
    }

    #[test]
    fn doors_say_what_they_are_and_keep_their_ids() {
        let door = Portal {
            position: Point { x: 1.0, y: 0.0 },
            bounds: [Point { x: 0.5, y: 0.0 }, Point { x: 1.5, y: 0.0 }],
            rotation: 0.0,
            closed: false,
            freestanding: false,
            kind: Some(PortalKind::Archway),
            id: Some(42),
        };
        let text = serde_json::to_string(&door).unwrap();
        assert!(
            text.ends_with(r#""closed":false,"freestanding":false,"kind":"archway","id":42}"#),
            "{text}"
        );
        // Dungeondraft's doors have neither.
        let theirs: Portal = serde_json::from_str(
            r#"{"position":{"x":1,"y":0},"bounds":[{"x":0.5,"y":0},{"x":1.5,"y":0}],
                "rotation":0,"closed":true,"freestanding":false}"#,
        )
        .unwrap();
        assert_eq!((theirs.kind, theirs.id), (None, None));
    }
}
