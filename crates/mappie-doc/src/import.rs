//! Dungeondraft map -> Mappie document.

use std::collections::BTreeSet;

use dd_format::map as dd;
use dd_format::variant::Vec2 as DdVec2;
use glam::Vec2;

use crate::*;

/// Converts a parsed Dungeondraft map. Returns the document plus warnings
/// about anything that couldn't be carried over faithfully. A map with no
/// size, or one bigger than Mappie's maps go, is an error.
pub fn import_dungeondraft(
    map: &dd::DdMap,
    file_name: &str,
) -> Result<(Document, Vec<String>), crate::Error> {
    let mut cx = Importer::default();
    let world = &map.world;
    // Everything below multiplies these together.
    let sides = 1..=Grid::MAX_SIDE;
    if !sides.contains(&world.width) || !sides.contains(&world.height) {
        return Err(crate::Error::BadSize(world.width, world.height));
    }

    let grid = Grid {
        cell_size: CELL_SIZE,
        width: world.width,
        height: world.height,
        color: world
            .grid
            .as_ref()
            .map_or(Color::rgba(0, 0, 0, 127), |g| g.color.into()),
        texture: world.grid.as_ref().and_then(|g| g.texture.clone()),
    };

    // Seed with every id already in the file so freshly assigned ids can't collide.
    for level in world.levels.values() {
        cx.reserve_ids(level);
    }
    if let Some(n) = world
        .extra
        .get("next_node_id")
        .and_then(|v| v.as_str())
        .and_then(parse_node_id)
    {
        cx.next_id = cx.next_id.max(n);
    }

    let levels = world
        .levels
        .iter()
        .map(|(&id, level)| cx.level(id, level, world))
        .collect();

    let mut unmodeled = BTreeSet::new();
    unmodeled.extend(
        world
            .extra
            .iter()
            .filter(|(k, v)| !IGNORED_WORLD_KEYS.contains(&k.as_str()) && is_set(v))
            .map(|(k, _)| k.clone()),
    );
    if !unmodeled.is_empty() {
        cx.warn(format!(
            "world settings not imported: {}",
            Vec::from_iter(unmodeled).join(", ")
        ));
    }
    let mods: Vec<_> = map
        .mod_data
        .iter()
        .filter(|(_, v)| has_mod_data(v))
        .map(|(k, _)| k.as_str())
        .collect();
    if !mods.is_empty() {
        cx.warn(format!("mod data not imported: {}", mods.join(", ")));
    }

    let mut doc = Document {
        format: FORMAT_NAME.into(),
        version: FORMAT_VERSION,
        grid,
        packs: map
            .header
            .asset_manifest
            .iter()
            .map(|p| PackRef {
                id: p.id.clone(),
                name: p.name.clone(),
                version: p.version.clone(),
                author: p.author.clone(),
            })
            .collect(),
        uses_default_assets: map.header.uses_default_assets,
        next_id: cx.next_id,
        object_shadows: DropShadow {
            enabled: map.world.object_shadow,
            ..Default::default()
        },
        lighting: Lighting::default(),
        water_effects: Default::default(),
        luts: Vec::new(),
        levels,
        imported_from: Some(ImportSource {
            file_name: file_name.into(),
            dungeondraft_build: map.header.creation_build.clone(),
        }),
    };
    cx.warnings.extend(doc.repair()?);
    Ok((doc, cx.warnings))
}

/// World keys that are Dungeondraft bookkeeping, not map content.
const IGNORED_WORLD_KEYS: &[&str] = &[
    "next_node_id",
    "next_prefab_id",
    "msi",
    "trace_image_visible",
];

/// Mods often save empty containers (plus a color palette); only warn when
/// there's real data.
fn has_mod_data(v: &serde_json::Value) -> bool {
    match v {
        serde_json::Value::Object(m) => m.iter().any(|(k, v)| k != "palette" && has_mod_data(v)),
        serde_json::Value::Array(a) => !a.is_empty(),
        serde_json::Value::Null => false,
        _ => true,
    }
}

#[derive(Default)]
struct Importer {
    next_id: ElementId,
    warnings: Vec<String>,
}

impl Importer {
    fn warn(&mut self, msg: String) {
        self.warnings.push(msg);
    }

    fn reserve_ids(&mut self, level: &dd::Level) {
        let ids = level
            .objects
            .iter()
            .map(|e| &e.node_id)
            .chain(level.lights.iter().map(|e| &e.node_id))
            .chain(level.paths.iter().map(|e| &e.node_id))
            .chain(level.patterns.iter().map(|e| &e.node_id))
            .chain(level.portals.iter().map(|e| &e.node_id))
            .chain(level.walls.iter().flat_map(|w| {
                std::iter::once(&w.node_id).chain(w.portals.iter().map(|p| &p.node_id))
            }));
        for id in ids.filter_map(|s| parse_node_id(s)) {
            self.next_id = self.next_id.max(id + 1);
        }
    }

    /// Dungeondraft node ids are hex strings; mint a new id if absent or bad.
    fn id(&mut self, node_id: &str) -> ElementId {
        parse_node_id(node_id).unwrap_or_else(|| {
            let id = self.next_id;
            self.next_id += 1;
            id
        })
    }

    /// A level's cave, if it has one painted. Dungeondraft's bitmaps are
    /// kept as they were too, since how we read them is still a guess.
    fn cave(&mut self, id: i32, c: &dd::Cave, world: &dd::World) -> Option<Cave> {
        let grid = Grid {
            cell_size: CELL_SIZE,
            width: world.width,
            height: world.height,
            color: Color::BLACK,
            texture: None,
        };
        let area = crate::cave::from_dungeondraft(&c.bitmap, &grid);
        let painted = c.bitmap.iter().any(|&b| b != 0);
        if !painted {
            return None;
        }
        let Some(area) = area else {
            self.warn(format!(
                "level {id}: the cave's data isn't the size expected, so it isn't drawn; kept for later"
            ));
            return Some(Cave {
                dd_bitmap: c.bitmap.clone(),
                dd_entrance_bitmap: c.entrance_bitmap.clone(),
                ..Cave::default()
            });
        };
        self.warn(format!(
            "level {id}: reading Dungeondraft caves is new and untested; check the cave's shape"
        ));
        let entrances = crate::cave::from_dungeondraft(&c.entrance_bitmap, &grid)
            .unwrap_or_else(|| crate::area::Mask::new(&grid));
        let texture = c.texture.clone();
        // Dungeondraft's cave floors come with matching walls.
        let wall_texture = texture
            .as_deref()
            .filter(|t| t.starts_with("res://textures/caves/") && t.ends_with("/floor.png"))
            .map(|t| t.replace("/floor.png", "/wall.png"));
        Some(Cave {
            area,
            entrances,
            texture,
            wall_texture,
            ground_color: c.ground_color.into(),
            wall_color: c.wall_color.into(),
            dd_bitmap: c.bitmap.clone(),
            dd_entrance_bitmap: c.entrance_bitmap.clone(),
            ..Cave::default()
        })
    }

    fn level(&mut self, id: i32, l: &dd::Level, world: &dd::World) -> Level {
        let cells = (world.width * world.height) as usize;

        let walls: Vec<Wall> = l
            .walls
            .iter()
            .map(|w| Wall {
                id: self.id(&w.node_id),
                points: w.points.iter().map(v).collect(),
                closed: w.closed_loop,
                texture: w.texture.clone(),
                color: w.color.into(),
                kind: w.kind,
                joint: w.joint,
                normalize_uv: w.normalize_uv,
                shadow: w.shadow,
                blocks: Blocks::LightAndVision,
                blocked_side: Default::default(),
            })
            .collect();

        let mut portals: Vec<Portal> = l.portals.iter().map(|p| self.portal(p, None)).collect();
        for (dd_wall, wall) in l.walls.iter().zip(&walls) {
            for p in &dd_wall.portals {
                let Some(attach) = attach_to_wall(wall, v(&p.position), p.wall_distance) else {
                    self.warn(format!("level {id}: portal on a wall with no segments"));
                    continue;
                };
                let portal = self.portal(p, Some(attach));
                portals.push(portal);
            }
        }

        let rooms: Vec<tiles::Room> = l.shapes.as_ref().map_or_else(Vec::new, |s| {
            s.polygons
                .iter()
                .enumerate()
                .map(|(i, outline)| tiles::Room {
                    outline: outline.iter().map(v).collect(),
                    wall: s.walls.get(i).and_then(|&w| ElementId::try_from(w).ok()),
                })
                .collect()
        });
        let tiles = l.tiles.as_ref().map_or_else(Vec::new, |t| {
            if t.cells.len() != cells {
                self.warn(format!(
                    "level {id}: tile grid has {} cells, expected {cells}",
                    t.cells.len()
                ));
            }
            let grid = tiles::CellGrid {
                cells: t.cells.clone(),
                colors: t.colors.iter().map(|&c| c.into()).collect(),
                tilesets: t.lookup.clone(),
            };
            let (tiles, hidden) = tiles::from_grid(
                &grid,
                world.width as usize,
                CELL_SIZE,
                &rooms,
                &mut self.next_id,
            );
            if hidden > 0 {
                self.warn(format!(
                    "level {id}: dropped {hidden} painted tile cells outside every room \
                     (hidden in Dungeondraft too, left over from deleted rooms)"
                ));
            }
            let smart = tiles.iter().filter(|t| Tiles::is_smart(&t.tileset)).count();
            if smart > 0 {
                self.warn(format!(
                    "level {id}: {smart} tile areas use smart tilesets, which don't draw yet"
                ));
            }
            tiles
        });

        let terrain = l.terrain.as_ref().and_then(|t| self.terrain(id, t, world));

        // Kept wholesale; only warn about features the map actually uses.
        let used: Vec<_> = l
            .extra
            .iter()
            .filter(|(_, v)| has_content(v))
            .map(|(k, _)| k.as_str())
            .collect();
        if !used.is_empty() {
            self.warn(format!(
                "level {id}: not yet supported, kept for later: {}",
                used.join(", ")
            ));
        }

        Level {
            id,
            elevation: 0.0,
            roofs: Vec::new(),
            name: l.label.clone(),
            ambient_light: l
                .environment
                .as_ref()
                .map_or(Color::WHITE, |e| e.ambient_light.into()),
            layers: l
                .layers
                .iter()
                .map(|(&z, name)| Layer {
                    z,
                    name: name.clone(),
                })
                .collect(),
            terrain,
            tiles,
            cave: l.cave.as_ref().and_then(|c| self.cave(id, c, world)),
            // Dungeondraft's water stays in `unmodeled` until it's decoded.
            water: None,
            smoke: None,
            sun: Default::default(),
            sky: Default::default(),
            look: Default::default(),
            // `Document::repair` finds which levels are lit alike.
            own_settings: false,
            patterns: l
                .patterns
                .iter()
                .map(|p| Pattern {
                    glow: Default::default(),
                    id: self.id(&p.node_id),
                    transform: transform(p.position, p.rotation, p.scale),
                    shape_rotation: p.shape_rotation,
                    points: p.points.iter().map(v).collect(),
                    layer: p.layer,
                    color: p.color.into(),
                    outline: p.outline,
                    texture: p.texture.clone(),
                })
                .collect(),
            walls,
            portals,
            paths: l
                .paths
                .iter()
                .map(|p| PathElement {
                    shadow: None,
                    glow: Default::default(),
                    id: self.id(&p.node_id),
                    transform: transform(p.position, p.rotation, p.scale),
                    points: p.edit_points.iter().map(v).collect(),
                    closed: p.closed_loop,
                    smoothness: p.smoothness,
                    texture: p.texture.clone(),
                    width: p.width,
                    layer: p.layer,
                    fade_in: p.fade_in,
                    fade_out: p.fade_out,
                    grow: p.grow,
                    shrink: p.shrink,
                    blocks: p.block_light.into(),
                    blocked_side: Default::default(),
                    height: Default::default(),
                })
                .collect(),
            objects: l
                .objects
                .iter()
                .map(|o| Object {
                    in_water: false,
                    wiggle: 0.0,
                    glow: Default::default(),
                    id: self.id(&o.node_id),
                    transform: transform(o.position, o.rotation, o.scale),
                    mirror: o.mirror,
                    texture: o.texture.clone(),
                    layer: o.layer,
                    shadow: o.shadow,
                    blocks: o.block_light.into(),
                    custom_color: o.custom_color.map(Into::into),
                    height: Default::default(),
                })
                .collect(),
            lights: l
                .lights
                .iter()
                .map(|li| Light {
                    id: self.id(&li.node_id),
                    position: v(&li.position),
                    rotation: li.rotation,
                    range: li.range,
                    intensity: li.intensity,
                    color: li.color.into(),
                    texture: li.texture.clone(),
                    shadows: li.shadows,
                    height: Default::default(),
                })
                .collect(),
            unmodeled: l.extra.clone(),
        }
    }

    fn portal(&mut self, p: &dd::Portal, wall: Option<WallAttachment>) -> Portal {
        Portal {
            id: self.id(&p.node_id),
            transform: transform(p.position, p.rotation, p.scale),
            direction: p.direction.as_ref().map(v),
            texture: p.texture.clone(),
            radius: p.radius,
            closed: p.closed,
            kind: None,
            wall,
        }
    }

    fn terrain(&mut self, level: i32, t: &dd::Terrain, world: &dd::World) -> Option<Terrain> {
        let slots: Vec<Option<AssetPath>> = t.textures()[..t.slot_count()]
            .iter()
            .map(|s| s.map(str::to_owned))
            .collect();
        let cells = (world.width * world.height) as usize;
        // Dungeondraft stores 4x4 weight samples per cell, one byte per slot.
        let samples_per_cell = 4;
        let expected = cells * 16 * slots.len();
        if t.splat.len() != expected {
            self.warn(format!(
                "level {level}: terrain weights are {} bytes, expected {expected} for {} slots; terrain dropped",
                t.splat.len(),
                slots.len()
            ));
            return None;
        }
        if !t.extra.is_empty() {
            let keys: Vec<_> = t.extra.keys().cloned().collect();
            self.warn(format!(
                "level {level}: terrain settings not imported: {}",
                keys.join(", ")
            ));
        }
        let mut terrain = Terrain {
            glow: Default::default(),
            enabled: t.enabled,
            smooth_blending: t.smooth_blending,
            slots,
            samples_per_cell,
            weights: t.splat.clone(),
        };
        // Dungeondraft always has 4 or 8 slots; Mappie only keeps the ones in use.
        for i in (0..terrain.slots.len()).rev() {
            let channels = terrain.slots.len();
            let unused = terrain.slots[i].is_none()
                && terrain
                    .weights
                    .iter()
                    .skip(i)
                    .step_by(channels)
                    .all(|&w| w == 0);
            if unused {
                terrain.remove_slot(i);
            }
        }
        Some(terrain)
    }
}

/// Finds where `pos` sits on `wall`. Dungeondraft's own `wall_distance`
/// and `point_index` aren't updated when a wall is edited, so the portal's
/// position decides; `wall_distance` only breaks ties (e.g. at corners).
fn attach_to_wall(wall: &Wall, pos: Vec2, wall_distance: Option<f32>) -> Option<WallAttachment> {
    let n = wall.points.len();
    let segments = wall.segments();
    let hint = wall_distance.map(|d| d.floor() as isize);
    (0..segments)
        .map(|i| {
            let (a, b) = (wall.points[i], wall.points[(i + 1) % n]);
            let ab = b - a;
            let t = ((pos - a).dot(ab) / ab.length_squared().max(1e-6)).clamp(0.0, 1.0);
            let dist = pos.distance(a + ab * t);
            let miss = hint.map_or(0, |h| (h - i as isize).unsigned_abs());
            (i, t, dist, miss)
        })
        // Within half a unit counts as on the segment.
        .min_by(|x, y| {
            let key = |d: f32| (d * 2.0).round();
            key(x.2).total_cmp(&key(y.2)).then(x.3.cmp(&y.3))
        })
        .map(|(i, t, _, _)| WallAttachment {
            wall: wall.id,
            segment: i as u32,
            t,
        })
}

fn parse_node_id(s: &str) -> Option<ElementId> {
    u64::from_str_radix(s, 16).ok()
}

fn v(p: &DdVec2) -> Vec2 {
    Vec2::new(p.x, p.y)
}

fn transform(position: DdVec2, rotation: f32, scale: DdVec2) -> Transform {
    Transform {
        position: v(&position),
        rotation,
        scale: v(&scale),
    }
}

/// False for null and empty containers.
fn is_set(v: &serde_json::Value) -> bool {
    use serde_json::Value;
    match v {
        Value::Null => false,
        Value::Array(a) => !a.is_empty(),
        Value::Object(m) => !m.is_empty(),
        _ => true,
    }
}

/// True if a Dungeondraft value holds map content rather than just default
/// settings: any non-empty list or Godot pool array, at any depth.
fn has_content(v: &serde_json::Value) -> bool {
    use serde_json::Value;
    match v {
        Value::Array(a) => !a.is_empty(),
        Value::Object(m) => m.values().any(has_content),
        Value::String(s) => s.starts_with("Pool"),
        _ => false,
    }
}
