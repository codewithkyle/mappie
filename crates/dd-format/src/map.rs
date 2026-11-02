//! `.dungeondraft_map` files (map format 3, Dungeondraft 1.x).
//!
//! Only reading is supported; Mappie imports these and saves its own format.
//! Every struct keeps fields it doesn't model in `extra`, so the importer can
//! see (and report) anything we haven't handled yet instead of dropping it.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde::Deserialize;
use serde_json::{Map, Value};

use crate::Error;
use crate::variant::{self, Color, Vec2};

pub type Extra = Map<String, Value>;

fn one() -> Vec2 {
    Vec2::ONE
}

fn yes() -> bool {
    true
}

#[derive(Debug, Deserialize)]
pub struct DdMap {
    pub header: Header,
    pub world: World,
    /// Per-mod saved data, keyed by mod name.
    #[serde(rename = "mod", default)]
    pub mod_data: Extra,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Deserialize)]
pub struct Header {
    #[serde(default)]
    pub creation_build: String,
    #[serde(default = "yes")]
    pub uses_default_assets: bool,
    #[serde(default)]
    pub asset_manifest: Vec<PackRef>,
    #[serde(default)]
    pub editor_state: Value,
    #[serde(flatten)]
    pub extra: Extra,
}

/// An asset pack the map depends on.
#[derive(Debug, Deserialize)]
pub struct PackRef {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub author: String,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Deserialize)]
pub struct World {
    pub format: u32,
    /// Size in grid cells.
    pub width: u32,
    pub height: u32,
    #[serde(default)]
    pub wall_shadow: bool,
    #[serde(default)]
    pub object_shadow: bool,
    #[serde(default)]
    pub grid: Option<Grid>,
    pub levels: BTreeMap<i32, Level>,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Deserialize)]
pub struct Grid {
    #[serde(deserialize_with = "variant::serde_color::deserialize")]
    pub color: Color,
    #[serde(default, deserialize_with = "variant::serde_opt_str::deserialize")]
    pub texture: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct Level {
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub environment: Option<Environment>,
    /// Layer number -> name. Objects, paths and patterns draw by layer.
    #[serde(default)]
    pub layers: BTreeMap<i32, String>,
    #[serde(default)]
    pub tiles: Option<Tiles>,
    /// Room floor outlines; tiles only show inside them.
    #[serde(default)]
    pub shapes: Option<Shapes>,
    #[serde(default)]
    pub terrain: Option<Terrain>,
    #[serde(default)]
    pub cave: Option<Cave>,
    #[serde(default)]
    pub patterns: Vec<Pattern>,
    #[serde(default)]
    pub walls: Vec<Wall>,
    /// Freestanding portals (not attached to a wall).
    #[serde(default)]
    pub portals: Vec<Portal>,
    #[serde(default)]
    pub paths: Vec<PathNode>,
    #[serde(default)]
    pub objects: Vec<Object>,
    #[serde(default)]
    pub lights: Vec<Light>,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Deserialize)]
pub struct Environment {
    #[serde(default)]
    pub baked_lighting: bool,
    #[serde(deserialize_with = "variant::serde_color::deserialize")]
    pub ambient_light: Color,
    #[serde(flatten)]
    pub extra: Extra,
}

/// Room floors drawn with the building tool. `walls[i]` is the node id of
/// the wall around `polygons[i]`.
#[derive(Debug, Deserialize)]
pub struct Shapes {
    #[serde(
        default,
        deserialize_with = "variant::serde_vector2_array_list::deserialize"
    )]
    pub polygons: Vec<Vec<Vec2>>,
    #[serde(default)]
    pub walls: Vec<i64>,
}

/// Grid of tileset cells, `world.width * world.height`, row-major.
#[derive(Debug, Deserialize)]
pub struct Tiles {
    /// Index into `lookup`, or -1 for empty.
    #[serde(deserialize_with = "variant::serde_int_array::deserialize")]
    pub cells: Vec<i32>,
    #[serde(default, deserialize_with = "variant::serde_color_list::deserialize")]
    pub colors: Vec<Color>,
    /// Tileset index -> tileset texture path.
    #[serde(default)]
    pub lookup: BTreeMap<i32, String>,
}

#[derive(Debug, Deserialize)]
pub struct Terrain {
    #[serde(default)]
    pub enabled: bool,
    /// 8 texture slots instead of 4.
    #[serde(default)]
    pub expand_slots: bool,
    #[serde(default)]
    pub smooth_blending: bool,
    #[serde(default)]
    pub texture_1: Option<String>,
    #[serde(default)]
    pub texture_2: Option<String>,
    #[serde(default)]
    pub texture_3: Option<String>,
    #[serde(default)]
    pub texture_4: Option<String>,
    #[serde(default)]
    pub texture_5: Option<String>,
    #[serde(default)]
    pub texture_6: Option<String>,
    #[serde(default)]
    pub texture_7: Option<String>,
    #[serde(default)]
    pub texture_8: Option<String>,
    /// Blend weights, one byte per texture slot per sample.
    #[serde(default, deserialize_with = "variant::serde_byte_array::deserialize")]
    pub splat: Vec<u8>,
    #[serde(flatten)]
    pub extra: Extra,
}

impl Terrain {
    pub fn textures(&self) -> [Option<&str>; 8] {
        [
            &self.texture_1,
            &self.texture_2,
            &self.texture_3,
            &self.texture_4,
            &self.texture_5,
            &self.texture_6,
            &self.texture_7,
            &self.texture_8,
        ]
        .map(|t| t.as_deref())
    }

    pub fn slot_count(&self) -> usize {
        if self.expand_slots { 8 } else { 4 }
    }
}

#[derive(Debug, Deserialize)]
pub struct Cave {
    /// Encoding not yet decoded; kept raw until we have a map with caves.
    #[serde(default, deserialize_with = "variant::serde_byte_array::deserialize")]
    pub bitmap: Vec<u8>,
    #[serde(default, deserialize_with = "variant::serde_byte_array::deserialize")]
    pub entrance_bitmap: Vec<u8>,
    #[serde(default, deserialize_with = "variant::serde_color::deserialize")]
    pub ground_color: Color,
    #[serde(default, deserialize_with = "variant::serde_color::deserialize")]
    pub wall_color: Color,
    #[serde(default)]
    pub texture: Option<String>,
    #[serde(flatten)]
    pub extra: Extra,
}

/// A textured floor polygon.
#[derive(Debug, Deserialize)]
pub struct Pattern {
    #[serde(deserialize_with = "variant::serde_vector2::deserialize")]
    pub position: Vec2,
    #[serde(default)]
    pub rotation: f32,
    #[serde(default)]
    pub shape_rotation: f32,
    #[serde(
        default = "one",
        deserialize_with = "variant::serde_vector2::deserialize"
    )]
    pub scale: Vec2,
    #[serde(deserialize_with = "variant::serde_vector2_array::deserialize")]
    pub points: Vec<Vec2>,
    #[serde(default)]
    pub layer: i32,
    #[serde(default, deserialize_with = "variant::serde_color::deserialize")]
    pub color: Color,
    #[serde(default)]
    pub outline: bool,
    pub texture: String,
    #[serde(default)]
    pub node_id: String,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Deserialize)]
pub struct Wall {
    #[serde(deserialize_with = "variant::serde_vector2_array::deserialize")]
    pub points: Vec<Vec2>,
    pub texture: String,
    #[serde(default, deserialize_with = "variant::serde_color::deserialize")]
    pub color: Color,
    #[serde(default, rename = "loop")]
    pub closed_loop: bool,
    #[serde(default, rename = "type")]
    pub kind: u32,
    #[serde(default)]
    pub joint: u32,
    #[serde(default)]
    pub normalize_uv: bool,
    #[serde(default)]
    pub shadow: bool,
    #[serde(default)]
    pub node_id: String,
    /// Doors/windows set into this wall.
    #[serde(default)]
    pub portals: Vec<Portal>,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Deserialize)]
pub struct Portal {
    #[serde(deserialize_with = "variant::serde_vector2::deserialize")]
    pub position: Vec2,
    #[serde(default)]
    pub rotation: f32,
    #[serde(
        default = "one",
        deserialize_with = "variant::serde_vector2::deserialize"
    )]
    pub scale: Vec2,
    #[serde(default, deserialize_with = "variant::serde_opt_vector2::deserialize")]
    pub direction: Option<Vec2>,
    pub texture: String,
    #[serde(default)]
    pub radius: f32,
    /// Index of the wall segment this portal sits on. Can be stale after
    /// the wall is edited.
    #[serde(default)]
    pub point_index: Option<u32>,
    #[serde(default)]
    pub wall_id: Option<String>,
    /// Position along the wall in segments: 2.5 is halfway along segment 2.
    /// Can be stale after the wall is edited; `position` is authoritative.
    #[serde(default)]
    pub wall_distance: Option<f32>,
    #[serde(default)]
    pub closed: bool,
    #[serde(default)]
    pub node_id: String,
    #[serde(flatten)]
    pub extra: Extra,
}

/// A textured spline (roads, rivers, fences...). `edit_points` are relative
/// to `position`.
#[derive(Debug, Deserialize)]
pub struct PathNode {
    #[serde(deserialize_with = "variant::serde_vector2::deserialize")]
    pub position: Vec2,
    #[serde(default)]
    pub rotation: f32,
    #[serde(
        default = "one",
        deserialize_with = "variant::serde_vector2::deserialize"
    )]
    pub scale: Vec2,
    #[serde(deserialize_with = "variant::serde_vector2_array::deserialize")]
    pub edit_points: Vec<Vec2>,
    #[serde(default)]
    pub smoothness: f32,
    pub texture: String,
    #[serde(default)]
    pub width: f32,
    #[serde(default)]
    pub layer: i32,
    #[serde(default)]
    pub fade_in: bool,
    #[serde(default)]
    pub fade_out: bool,
    #[serde(default)]
    pub grow: bool,
    #[serde(default)]
    pub shrink: bool,
    #[serde(default)]
    pub block_light: bool,
    #[serde(default, rename = "loop")]
    pub closed_loop: bool,
    #[serde(default)]
    pub node_id: String,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Deserialize)]
pub struct Object {
    #[serde(deserialize_with = "variant::serde_vector2::deserialize")]
    pub position: Vec2,
    #[serde(default)]
    pub rotation: f32,
    #[serde(
        default = "one",
        deserialize_with = "variant::serde_vector2::deserialize"
    )]
    pub scale: Vec2,
    #[serde(default)]
    pub mirror: bool,
    pub texture: String,
    #[serde(default)]
    pub layer: i32,
    #[serde(default)]
    pub shadow: bool,
    #[serde(default)]
    pub block_light: bool,
    #[serde(default, deserialize_with = "variant::serde_opt_color::deserialize")]
    pub custom_color: Option<Color>,
    #[serde(default)]
    pub node_id: String,
    #[serde(flatten)]
    pub extra: Extra,
}

#[derive(Debug, Deserialize)]
pub struct Light {
    #[serde(deserialize_with = "variant::serde_vector2::deserialize")]
    pub position: Vec2,
    #[serde(default)]
    pub rotation: f32,
    /// Radius in grid cells.
    #[serde(default)]
    pub range: f32,
    #[serde(default)]
    pub intensity: f32,
    #[serde(default, deserialize_with = "variant::serde_color::deserialize")]
    pub color: Color,
    pub texture: String,
    #[serde(default)]
    pub shadows: bool,
    #[serde(default)]
    pub node_id: String,
    #[serde(flatten)]
    pub extra: Extra,
}

impl DdMap {
    pub fn from_slice(bytes: &[u8]) -> Result<Self, Error> {
        let map: DdMap = serde_json::from_slice(bytes)?;
        if map.world.format != 3 {
            return Err(Error::Unsupported(format!(
                "map format {}",
                map.world.format
            )));
        }
        Ok(map)
    }

    pub fn open(path: impl AsRef<Path>) -> Result<Self, Error> {
        Self::from_slice(&std::fs::read(path)?)
    }

    /// Every texture path the map references, across all levels.
    pub fn referenced_textures(&self) -> BTreeSet<&str> {
        let mut out = BTreeSet::new();
        for level in self.world.levels.values() {
            out.extend(level.patterns.iter().map(|p| p.texture.as_str()));
            out.extend(level.paths.iter().map(|p| p.texture.as_str()));
            out.extend(level.objects.iter().map(|o| o.texture.as_str()));
            out.extend(level.lights.iter().map(|l| l.texture.as_str()));
            out.extend(level.portals.iter().map(|p| p.texture.as_str()));
            for wall in &level.walls {
                out.insert(&wall.texture);
                out.extend(wall.portals.iter().map(|p| p.texture.as_str()));
            }
            if let Some(t) = &level.terrain {
                out.extend(t.textures().into_iter().flatten());
            }
            if let Some(t) = &level.tiles {
                out.extend(t.lookup.values().map(String::as_str));
            }
            if let Some(tex) = level.cave.as_ref().and_then(|c| c.texture.as_deref()) {
                out.insert(tex);
            }
        }
        out
    }
}

/// The pack id in `res://packs/<id>/...`, or `None` for built-in assets.
pub fn pack_id(texture_path: &str) -> Option<&str> {
    texture_path.strip_prefix("res://packs/")?.split('/').next()
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINI: &str = r#"{
        "header": {
            "creation_build": "1.2.0.1",
            "asset_manifest": [{"id": "AB12", "name": "Pack", "version": "1", "author": "x",
                                "allow_3rd_party_mapping_software_to_read": false}]
        },
        "world": {
            "format": 3, "width": 2, "height": 1, "object_shadow": true,
            "grid": {"color": "7f000000", "texture": "res://textures/grid/dotted_line.png"},
            "levels": {"0": {
                "label": "Ground",
                "environment": {"baked_lighting": true, "ambient_light": "ff434343"},
                "layers": {"-400": "Below Ground", "100": "User Layer 1"},
                "tiles": {"cells": "PoolIntArray( -1, 0 )", "colors": ["ffffffff", "ff00ff00"],
                          "lookup": {"0": "res://textures/tilesets/smart/wood.png"}},
                "terrain": {"enabled": true, "texture_1": "res://packs/AB12/textures/terrain/sand.webp",
                            "splat": "PoolByteArray( 255, 0, 0, 0 )"},
                "objects": [{"position": "Vector2( 10, 20.5 )", "rotation": -0.785398,
                             "scale": "Vector2( 0.5, 0.5 )", "texture": "res://packs/AB12/textures/objects/a.png",
                             "layer": 100, "custom_color": "fff3a768", "node_id": "104", "future_field": 7}],
                "walls": [{"points": "PoolVector2Array( 0, 0, 256, 0 )", "texture": "res://textures/walls/stone.png",
                           "loop": true, "type": 1, "portals": [{"position": "Vector2( 128, 0 )",
                           "direction": "Vector2( 1, 0 )", "texture": "res://textures/portals/door.png",
                           "radius": 128, "point_index": 0, "wall_id": "11", "wall_distance": 0.5}]}],
                "lights": [{"position": "Vector2( 1, 2 )", "range": 18.5, "intensity": 0.7,
                            "color": "ffffad58", "texture": "res://textures/lights/soft.png", "shadows": true}],
                "roofs": {"shade": true, "roofs": []}
            }}
        },
        "mod": {"EdgeBlurPatterns": {"data": {}}}
    }"#;

    #[test]
    fn parses_minimal_map() {
        let map = DdMap::from_slice(MINI.as_bytes()).unwrap();
        assert_eq!(map.header.asset_manifest[0].id, "AB12");
        assert!(
            map.header.asset_manifest[0]
                .extra
                .contains_key("allow_3rd_party_mapping_software_to_read")
        );
        assert_eq!(map.world.grid.as_ref().unwrap().color.a, 0x7f);

        let level = &map.world.levels[&0];
        assert_eq!(level.layers[&-400], "Below Ground");
        assert_eq!(level.tiles.as_ref().unwrap().cells, [-1, 0]);

        let obj = &level.objects[0];
        assert_eq!(obj.position, Vec2::new(10.0, 20.5));
        assert_eq!(obj.scale, Vec2::new(0.5, 0.5));
        assert_eq!(
            obj.custom_color,
            Some(Color {
                r: 0xf3,
                g: 0xa7,
                b: 0x68,
                a: 0xff
            })
        );
        assert_eq!(obj.extra["future_field"], 7);

        let wall = &level.walls[0];
        assert!(wall.closed_loop);
        assert_eq!(wall.points.len(), 2);
        assert_eq!(wall.portals[0].wall_distance, Some(0.5));
        assert_eq!(wall.portals[0].scale, Vec2::ONE);

        assert!(level.extra.contains_key("roofs"));
        assert!(map.mod_data.contains_key("EdgeBlurPatterns"));

        let textures = map.referenced_textures();
        assert_eq!(textures.len(), 6);
        assert!(textures.contains("res://textures/tilesets/smart/wood.png"));
    }

    #[test]
    fn rejects_other_formats() {
        let json = MINI.replace("\"format\": 3", "\"format\": 2");
        assert!(matches!(
            DdMap::from_slice(json.as_bytes()),
            Err(Error::Unsupported(_))
        ));
    }

    #[test]
    fn pack_ids() {
        assert_eq!(
            pack_id("res://packs/FA35OB01/textures/objects/a.png"),
            Some("FA35OB01")
        );
        assert_eq!(pack_id("res://textures/lights/soft.png"), None);
    }
}
