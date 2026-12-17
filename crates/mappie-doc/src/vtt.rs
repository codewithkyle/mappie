//! The Universal VTT file (`.uvtt`, or `.dd2vtt` from Dungeondraft) that
//! tabletop apps import: a picture of the map plus its walls, doors and
//! lights, as one JSON file.
//!
//! This is the format as everyone knows it, with nothing of our own added:
//! what Dungeondraft 1.2 writes, what
//! <https://arkenforge.com/universal-vtt-files/> describes, and what Foundry's
//! and Roll20's importers read. Positions are in grid cells from the map's
//! top-left, colours are `aarrggbb` and angles are radians. The picture is
//! base64 inside the file, PNG or WebP.

use std::io::Write;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use glam::Vec2;
use serde::{Deserialize, Serialize};

use crate::Color;

/// The format version Dungeondraft writes. Some importers check it.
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
    /// The one thing the format says about what it is. Importers make a
    /// closed one a door, shut until it's opened, and any other a window:
    /// it stops movement but not sight.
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
    /// What blocks sight and light.
    pub line_of_sight: Vec<Line>,
    /// Outlines of objects in the way. Roll20 stops movement at them but
    /// not sight, and Foundry's importer leaves them out, so an object that
    /// should block sight belongs in `line_of_sight`.
    pub objects_line_of_sight: Vec<Line>,
    pub portals: Vec<Portal>,
    pub environment: Environment,
    pub lights: Vec<Light>,
    /// The picture, a PNG or WebP file in base64.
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

    /// Every key of `value`, by path, in the order they're written.
    fn keys(value: &serde_json::Value, at: &str, out: &mut Vec<String>) {
        match value {
            serde_json::Value::Object(o) => {
                for (k, v) in o {
                    let path = format!("{at}{k}");
                    keys(v, &format!("{path}."), out);
                    out.push(path);
                }
            }
            serde_json::Value::Array(a) => a.iter().for_each(|v| keys(v, at, out)),
            _ => {}
        }
    }

    /// One of everything, so every key there is gets written.
    fn full() -> Uvtt {
        let mut file = Uvtt::new(Vec2::new(40.0, 20.0), 140);
        let p = |x, y| Point { x, y };
        file.line_of_sight = vec![vec![p(0.0, 0.0), p(1.0, 0.0)]];
        file.objects_line_of_sight = file.line_of_sight.clone();
        file.portals = vec![Portal {
            position: p(1.5, 0.0),
            bounds: [p(1.0, 0.0), p(2.0, 0.0)],
            rotation: 0.0,
            closed: true,
            freestanding: false,
        }];
        file.lights = vec![Light {
            position: p(5.0, 5.0),
            range: 4.0,
            intensity: 1.0,
            color: hex(Color::WHITE),
            shadows: true,
        }];
        file.set_picture(b"picture");
        file
    }

    #[test]
    fn writes_dungeondrafts_keys_in_its_order_and_reads_back() {
        let file = full();
        let mut out = Vec::new();
        file.write(&mut out).unwrap();
        let text = String::from_utf8(out).unwrap();
        let order = [
            "format",
            "resolution",
            "line_of_sight",
            "objects_line_of_sight",
            "portals",
            "environment",
            "lights",
            "image",
        ];
        let at: Vec<usize> = order
            .iter()
            .map(|k| text.find(&format!("\"{k}\"")).unwrap())
            .collect();
        assert!(at.is_sorted(), "{text}");
        let back = Uvtt::read(&text).unwrap();
        assert_eq!(back, file);
        assert_eq!(back.picture().unwrap(), b"picture");
    }

    /// Anything of our own belongs in a format of our own.
    #[test]
    fn nothing_is_written_that_the_format_doesnt_have() {
        let mut ours = Vec::new();
        keys(&serde_json::to_value(full()).unwrap(), "", &mut ours);
        ours.sort();
        ours.dedup();
        // Every key in Dungeondraft 1.2's own exports.
        let mut theirs = vec![
            "format",
            "resolution",
            "resolution.map_origin",
            "resolution.map_origin.x",
            "resolution.map_origin.y",
            "resolution.map_size",
            "resolution.map_size.x",
            "resolution.map_size.y",
            "resolution.pixels_per_grid",
            "line_of_sight",
            "line_of_sight.x",
            "line_of_sight.y",
            "objects_line_of_sight",
            "objects_line_of_sight.x",
            "objects_line_of_sight.y",
            "portals",
            "portals.position",
            "portals.position.x",
            "portals.position.y",
            "portals.bounds",
            "portals.bounds.x",
            "portals.bounds.y",
            "portals.rotation",
            "portals.closed",
            "portals.freestanding",
            "environment",
            "environment.baked_lighting",
            "environment.ambient_light",
            "lights",
            "lights.position",
            "lights.position.x",
            "lights.position.y",
            "lights.range",
            "lights.intensity",
            "lights.color",
            "lights.shadows",
            "image",
        ];
        theirs.sort();
        assert_eq!(ours, theirs);
    }
}
