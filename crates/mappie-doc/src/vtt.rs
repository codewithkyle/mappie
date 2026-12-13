//! The Universal VTT file (`.uvtt`, or `.dd2vtt` from Dungeondraft) that
//! tabletop apps import: a picture of the map plus its walls, doors and
//! lights, as one JSON file.
//!
//! Checked against Dungeondraft 1.2's exports. Positions are in grid cells
//! from the map's top-left, colours are `aarrggbb` and angles are radians.
//! The picture is base64 inside the file. Mappie adds one key of its own,
//! [`Uvtt::vision_only_line_of_sight`], which other apps ignore.

use std::io::Write;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use glam::Vec2;
use serde::{Deserialize, Serialize};

use crate::Color;

/// The format version Dungeondraft writes. Kept as it is even though we add
/// a key, since some importers check it.
pub const FORMAT: f64 = 0.3;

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
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Environment {
    /// Whether the picture is already lit.
    pub baked_lighting: bool,
    /// `aarrggbb`.
    pub ambient_light: String,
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
}

/// The whole file, its keys in the order Dungeondraft writes them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Uvtt {
    pub format: f64,
    pub resolution: Resolution,
    /// What blocks sight: walls and paths.
    pub line_of_sight: Vec<Line>,
    /// Outlines of objects that block sight.
    pub objects_line_of_sight: Vec<Line>,
    /// Mappie's own: what blocks sight but lets light through. Always
    /// written, empty when there's none, so a reader can tell "none" from a
    /// file that doesn't know the key. When an export also puts these in
    /// the lists above, for apps that don't know this key, they're written
    /// with exactly the same points: a line there that equals one here is
    /// the same blocker, and only blocks vision.
    #[serde(default)]
    pub vision_only_line_of_sight: Vec<Line>,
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
            portals: Vec::new(),
            environment: Environment {
                baked_lighting: false,
                ambient_light: hex(Color::WHITE),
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
            "resolution",
            "line_of_sight",
            "objects_line_of_sight",
            "vision_only_line_of_sight",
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
        assert!(text.starts_with(r#"{"format":0.3,"#));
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
        assert_eq!(file.resolution.map_size, Point { x: 2.0, y: 1.0 });
    }
}
