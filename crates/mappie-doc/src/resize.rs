//! Growing and shrinking the map, a side at a time.
//!
//! The map's top left corner is the world origin, so adding to the top or
//! left moves everything on the map along with it.

use std::collections::{BTreeMap, HashSet};

use glam::{IVec2, UVec2, Vec2};

use crate::edit::{Edit, ElementRef, Kind};
use crate::{Document, ElementId, Grid, Level, Transform};

/// Cells added to each side of the map; negative takes them off.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Margins {
    pub top: i32,
    pub bottom: i32,
    pub left: i32,
    pub right: i32,
}

impl Margins {
    pub fn is_zero(self) -> bool {
        self == Self::default()
    }

    /// How many cells across and down the map becomes.
    pub fn size(self, grid: &Grid) -> IVec2 {
        IVec2::new(grid.width as i32, grid.height as i32)
            + IVec2::new(self.left + self.right, self.top + self.bottom)
    }

    /// How many elements of each kind, on all levels, would have to go.
    pub fn removes(self, doc: &Document) -> BTreeMap<Kind, usize> {
        let mut counts = BTreeMap::new();
        for r in doc.levels.iter().flat_map(|l| self.off_map(&doc.grid, l)) {
            *counts.entry(r.kind).or_default() += 1;
        }
        counts
    }

    /// Resizes the map, as one undoable step shown from `level`. The new
    /// size must be at least one cell each way.
    pub fn resize_map(self, doc: &mut Document, level: usize) -> Edit {
        let change = Resize {
            margins: self,
            size: UVec2::new(doc.grid.width, doc.grid.height),
            levels: doc.levels.clone(),
        };
        self.apply(doc);
        Edit::resize("Resize map", level, change)
    }

    fn apply(self, doc: &mut Document) {
        let by = self.offset(&doc.grid);
        for level in &mut doc.levels {
            let gone = self.off_map(&doc.grid, level);
            remove(level, &gone);
            shift(level, by);
            if let Some(terrain) = &mut level.terrain {
                terrain.resize(&doc.grid, self);
            }
            if let Some(cave) = &mut level.cave {
                cave.area.resize(&doc.grid, self);
                cave.entrances.resize(&doc.grid, self);
                // Dungeondraft's own data no longer fits the map.
                cave.dd_bitmap.clear();
                cave.dd_entrance_bitmap.clear();
            }
            if let Some(water) = &mut level.water {
                water.area.resize(&doc.grid, self);
            }
            if let Some(smoke) = &mut level.smoke {
                smoke.area.resize(&doc.grid, self);
                // Its billows stay over what they were over.
                smoke.offset += Vec2::new(self.left as f32, self.top as f32);
            }
        }
        let size = self.size(&doc.grid).as_uvec2();
        doc.grid.width = size.x;
        doc.grid.height = size.y;
    }

    /// How far everything on the map moves.
    fn offset(self, grid: &Grid) -> Vec2 {
        Vec2::new(self.left as f32, self.top as f32) * grid.cell_size
    }

    /// The elements with nothing left on the map. A door in a wall goes
    /// with the wall, and anything partly on the map stays whole.
    fn off_map(self, grid: &Grid, level: &Level) -> HashSet<ElementRef> {
        let area = Area {
            size: self.size(grid).as_vec2() * grid.cell_size,
            offset: self.offset(grid),
        };
        let at = |kind, id: ElementId| ElementRef { kind, id };
        let walls: HashSet<ElementId> = level
            .walls
            .iter()
            .filter(|w| !area.overlaps(&w.points))
            .map(|w| w.id)
            .collect();
        let tiles = level
            .tiles
            .iter()
            .filter(|t| !area.overlaps(&t.outline))
            .map(|t| at(Kind::Tiles, t.id));
        let patterns = level
            .patterns
            .iter()
            .filter(|p| !area.overlaps(&p.outline()))
            .map(|p| at(Kind::Pattern, p.id));
        let paths = level
            .paths
            .iter()
            .filter(|p| !area.overlaps(&p.transform.apply_all(&p.points)))
            .map(|p| at(Kind::Path, p.id));
        let objects = level
            .objects
            .iter()
            .filter(|o| !area.holds(o.transform.position))
            .map(|o| at(Kind::Object, o.id));
        let portals = level
            .portals
            .iter()
            .filter(|p| match p.wall {
                Some(attached) => walls.contains(&attached.wall),
                None => !area.holds(p.transform.position),
            })
            .map(|p| at(Kind::Portal, p.id));
        let lights = level
            .lights
            .iter()
            .filter(|l| !area.holds(l.position))
            .map(|l| at(Kind::Light, l.id));
        let roofs = level
            .roofs
            .iter()
            .filter(|r| !area.overlaps(&r.outline))
            .map(|r| at(Kind::Roof, r.id));
        tiles
            .chain(patterns)
            .chain(paths)
            .chain(objects)
            .chain(walls.iter().map(|&id| at(Kind::Wall, id)))
            .chain(portals)
            .chain(lights)
            .chain(roofs)
            .collect()
    }
}

/// The map after a resize, in the coordinates elements have before it.
struct Area {
    size: Vec2,
    offset: Vec2,
}

impl Area {
    fn holds(&self, p: Vec2) -> bool {
        let p = p + self.offset;
        p.cmpge(Vec2::ZERO).all() && p.cmple(self.size).all()
    }

    /// Whether anything inside the bounds of `points` is on the map. A wall
    /// lying along the edge is; a room that only touches the edge from
    /// outside isn't.
    fn overlaps(&self, points: &[Vec2]) -> bool {
        let low = points.iter().fold(Vec2::MAX, |a, &p| a.min(p)) + self.offset;
        let high = points.iter().fold(Vec2::MIN, |a, &p| a.max(p)) + self.offset;
        let along = |low: f32, high: f32, end: f32| {
            if low == high {
                (0.0..=end).contains(&low)
            } else {
                low < end && high > 0.0
            }
        };
        along(low.x, high.x, self.size.x) && along(low.y, high.y, self.size.y)
    }
}

fn remove(level: &mut Level, gone: &HashSet<ElementRef>) {
    let kept = |kind, id| !gone.contains(&ElementRef { kind, id });
    // Kind by kind, here and in `shift`, so a new kind can't be left out.
    for kind in Kind::ALL {
        match kind {
            Kind::Tiles => level.tiles.retain(|e| kept(kind, e.id)),
            Kind::Pattern => level.patterns.retain(|e| kept(kind, e.id)),
            Kind::Path => level.paths.retain(|e| kept(kind, e.id)),
            Kind::Object => level.objects.retain(|e| kept(kind, e.id)),
            Kind::Wall => level.walls.retain(|e| kept(kind, e.id)),
            Kind::Portal => level.portals.retain(|e| kept(kind, e.id)),
            Kind::Light => level.lights.retain(|e| kept(kind, e.id)),
            Kind::Roof => level.roofs.retain(|e| kept(kind, e.id)),
        }
    }
    for t in &mut level.tiles {
        t.wall = t.wall.filter(|&w| kept(Kind::Wall, w));
    }
}

fn shift(level: &mut Level, by: Vec2) {
    for kind in Kind::ALL {
        match kind {
            Kind::Tiles => {
                for t in &mut level.tiles {
                    for p in t.outline.iter_mut().chain(t.holes.iter_mut().flatten()) {
                        *p += by;
                    }
                    t.origin += by;
                }
            }
            Kind::Wall => {
                for p in level.walls.iter_mut().flat_map(|w| &mut w.points) {
                    *p += by;
                }
            }
            Kind::Pattern => level
                .patterns
                .iter_mut()
                .for_each(|p| p.transform.position += by),
            Kind::Path => level
                .paths
                .iter_mut()
                .for_each(|p| p.transform.position += by),
            Kind::Object => level
                .objects
                .iter_mut()
                .for_each(|o| o.transform.position += by),
            Kind::Portal => level
                .portals
                .iter_mut()
                .for_each(|p| p.transform.position += by),
            Kind::Light => level.lights.iter_mut().for_each(|l| l.position += by),
            Kind::Roof => {
                for r in &mut level.roofs {
                    for p in r.outline.iter_mut().chain(r.holes.iter_mut().flatten()) {
                        *p += by;
                    }
                }
            }
        }
    }
}

impl Transform {
    /// `points` taken from this transform's space into the world.
    pub fn apply_all(&self, points: &[Vec2]) -> Vec<Vec2> {
        let turn = Vec2::from_angle(self.rotation);
        points
            .iter()
            .map(|&p| self.position + turn.rotate(p * self.scale))
            .collect()
    }
}

/// What's needed to take a resize back or do it again. Levels are kept whole
/// because a resize touches everything on them that has a place.
#[derive(Debug, Clone)]
pub struct Resize {
    margins: Margins,
    size: UVec2,
    levels: Vec<Level>,
}

impl Resize {
    pub(crate) fn undo(&self, doc: &mut Document) {
        for (level, was) in doc.levels.iter_mut().zip(&self.levels) {
            // What has no place on the map isn't the resize's to put back:
            // light and look settings aren't undo steps, so they stay as
            // they are now rather than as they were when the map was resized.
            let now = std::mem::take(level);
            *level = Level {
                id: now.id,
                name: now.name,
                elevation: now.elevation,
                ambient_light: now.ambient_light,
                layers: now.layers,
                sun: now.sun,
                sky: now.sky,
                look: now.look,
                unmodeled: now.unmodeled,
                ..was.clone()
            };
        }
        doc.grid.width = self.size.x;
        doc.grid.height = self.size.y;
    }

    pub(crate) fn redo(&self, doc: &mut Document) {
        self.margins.apply(doc);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edit::History;
    use crate::{Blocks, Light, Object, Portal, Terrain, Tiles, Wall, WallAttachment};

    const CELL: f32 = 256.0;

    fn object(id: ElementId, x: f32, y: f32) -> Object {
        Object {
            in_water: false,
            glow: Default::default(),
            id,
            transform: Transform {
                position: Vec2::new(x, y) * CELL,
                ..Default::default()
            },
            mirror: false,
            texture: "res://chair.png".into(),
            layer: 100,
            shadow: false,
            blocks: Blocks::None,
            custom_color: None,
            height: Default::default(),
        }
    }

    fn square(x: f32, y: f32, side: f32) -> Vec<Vec2> {
        [(0.0, 0.0), (side, 0.0), (side, side), (0.0, side)]
            .map(|(a, b)| Vec2::new(x + a, y + b) * CELL)
            .to_vec()
    }

    fn wall(id: ElementId, points: Vec<Vec2>) -> Wall {
        Wall {
            id,
            points,
            closed: true,
            texture: "res://wall.png".into(),
            color: crate::Color::WHITE,
            kind: 0,
            joint: 1,
            normalize_uv: true,
            shadow: false,
            blocks: Blocks::LightAndVision,
            blocked_side: Default::default(),
        }
    }

    fn floor(id: ElementId, outline: Vec<Vec2>, wall: Option<ElementId>) -> Tiles {
        Tiles {
            id,
            origin: outline[0],
            outline,
            holes: Vec::new(),
            tileset: "res://tiles.png".into(),
            color: crate::Color::WHITE,
            rotation: 0.0,
            wall,
        }
    }

    fn door(id: ElementId, x: f32, y: f32, wall: Option<ElementId>) -> Portal {
        Portal {
            id,
            transform: Transform {
                position: Vec2::new(x, y) * CELL,
                ..Default::default()
            },
            direction: None,
            texture: "res://door.png".into(),
            radius: 128.0,
            closed: true,
            kind: None,
            wall: wall.map(|wall| WallAttachment {
                wall,
                segment: 0,
                t: 0.5,
            }),
        }
    }

    fn light(id: ElementId, x: f32, y: f32) -> Light {
        Light {
            id,
            position: Vec2::new(x, y) * CELL,
            rotation: 0.0,
            range: 5.0,
            intensity: 1.0,
            color: crate::Color::WHITE,
            texture: "res://light.png".into(),
            shadows: true,
            height: Default::default(),
        }
    }

    /// A terrain's weight for `slot` at sample `(x, y)`.
    fn weight(doc: &Document, x: u32, y: u32, slot: usize) -> u8 {
        let t = doc.levels[0].terrain.as_ref().unwrap();
        let start = (y * t.size(&doc.grid).x + x) as usize * t.slots.len();
        t.weights[start + slot]
    }

    fn set_weight(doc: &mut Document, x: u32, y: u32, sample: [u8; 2]) {
        let stride = doc.levels[0].terrain.as_ref().unwrap().size(&doc.grid).x;
        let t = doc.levels[0].terrain.as_mut().unwrap();
        let start = (y * stride + x) as usize * 2;
        t.weights[start..start + 2].copy_from_slice(&sample);
    }

    fn with_terrain(width: u32, height: u32) -> Document {
        let mut doc = Document::new(width, height);
        let slots = vec![
            Some("res://a.png".to_owned()),
            Some("res://b.png".to_owned()),
        ];
        doc.levels[0].terrain = Some(Terrain::new(&doc.grid, slots));
        doc
    }

    #[test]
    fn adding_to_the_top_and_left_moves_everything_with_the_map() {
        let mut doc = Document::new(10, 10);
        let level = &mut doc.levels[0];
        level.objects.push(object(1, 2.0, 3.0));
        level.lights.push(light(2, 4.0, 5.0));
        level.walls.push(wall(3, square(1.0, 1.0, 2.0)));
        level.tiles.push(floor(4, square(1.0, 1.0, 2.0), Some(3)));
        let margins = Margins {
            top: 1,
            left: 2,
            bottom: 3,
            right: 4,
        };
        margins.resize_map(&mut doc, 0);

        assert_eq!((doc.grid.width, doc.grid.height), (16, 14));
        let level = &doc.levels[0];
        assert_eq!(
            level.objects[0].transform.position,
            Vec2::new(4.0, 4.0) * CELL
        );
        assert_eq!(level.lights[0].position, Vec2::new(6.0, 6.0) * CELL);
        assert_eq!(level.walls[0].points[0], Vec2::new(3.0, 2.0) * CELL);
        assert_eq!(level.tiles[0].outline[0], Vec2::new(3.0, 2.0) * CELL);
        assert_eq!(level.tiles[0].origin, Vec2::new(3.0, 2.0) * CELL);
        assert_eq!(level.tiles[0].wall, Some(3));
    }

    #[test]
    fn adding_to_the_right_and_bottom_moves_nothing() {
        let mut doc = Document::new(10, 10);
        doc.levels[0].objects.push(object(1, 2.0, 3.0));
        let margins = Margins {
            bottom: 2,
            right: 5,
            ..Margins::default()
        };
        margins.resize_map(&mut doc, 0);
        assert_eq!((doc.grid.width, doc.grid.height), (15, 12));
        assert_eq!(
            doc.levels[0].objects[0].transform.position,
            Vec2::new(2.0, 3.0) * CELL
        );
    }

    #[test]
    fn terrain_stays_put_and_new_ground_matches_the_edge() {
        let mut doc = with_terrain(4, 4);
        // All edge samples are the second texture, except a painted middle.
        let side = 16;
        for y in 0..side {
            for x in 0..side {
                set_weight(&mut doc, x, y, [0, 255]);
            }
        }
        set_weight(&mut doc, 5, 6, [255, 0]);
        let margins = Margins {
            top: 1,
            left: 1,
            ..Margins::default()
        };
        margins.resize_map(&mut doc, 0);

        assert_eq!((doc.grid.width, doc.grid.height), (5, 5));
        assert_eq!(
            weight(&doc, 9, 10, 0),
            255,
            "the painted sample moved along"
        );
        assert_eq!(weight(&doc, 9, 10, 1), 0);
        assert_eq!(
            weight(&doc, 0, 0, 1),
            255,
            "new ground is the edge's texture"
        );
        let terrain = doc.levels[0].terrain.as_ref().unwrap();
        assert_eq!(terrain.weights.len(), 20 * 20 * 2);
    }

    #[test]
    fn shrinking_crops_the_terrain() {
        let mut doc = with_terrain(4, 4);
        set_weight(&mut doc, 8, 9, [7, 9]);
        let margins = Margins {
            top: -2,
            left: -2,
            ..Margins::default()
        };
        margins.resize_map(&mut doc, 0);
        assert_eq!((doc.grid.width, doc.grid.height), (2, 2));
        assert_eq!(weight(&doc, 0, 1, 0), 7);
        assert_eq!(weight(&doc, 0, 1, 1), 9);
        let terrain = doc.levels[0].terrain.as_ref().unwrap();
        assert_eq!(terrain.weights.len(), 8 * 8 * 2);
    }

    #[test]
    fn a_map_can_shrink_to_somewhere_it_never_covered() {
        let mut doc = with_terrain(4, 4);
        let margins = Margins {
            left: 6,
            right: -9,
            ..Margins::default()
        };
        margins.resize_map(&mut doc, 0);
        assert_eq!((doc.grid.width, doc.grid.height), (1, 4));
        assert_eq!(weight(&doc, 0, 0, 0), 255);
    }

    #[test]
    fn only_what_is_wholly_off_the_map_goes() {
        let mut doc = Document::new(10, 10);
        let level = &mut doc.levels[0];
        level.objects.push(object(1, 2.0, 2.0));
        level.objects.push(object(2, 8.0, 2.0));
        level.walls.push(wall(3, square(4.0, 1.0, 2.0)));
        level.tiles.push(floor(4, square(4.0, 1.0, 2.0), Some(3)));
        level.walls.push(wall(5, square(7.0, 1.0, 2.0)));
        level.tiles.push(floor(6, square(7.0, 1.0, 2.0), Some(5)));
        // In a wall that stays, though the door itself would be off the map.
        level.portals.push(door(7, 6.5, 1.0, Some(3)));
        level.portals.push(door(8, 8.0, 1.0, Some(5)));
        level.portals.push(door(9, 8.0, 5.0, None));
        level.lights.push(light(10, 9.0, 9.0));
        let margins = Margins {
            right: -5,
            ..Margins::default()
        };
        let counts = margins.removes(&doc);
        assert_eq!(counts[&Kind::Object], 1);
        assert_eq!(counts[&Kind::Wall], 1);
        assert_eq!(counts[&Kind::Tiles], 1);
        assert_eq!(counts[&Kind::Portal], 2);
        assert_eq!(counts[&Kind::Light], 1);

        margins.resize_map(&mut doc, 0);
        let level = &doc.levels[0];
        assert_eq!(level.objects.iter().map(|e| e.id).collect::<Vec<_>>(), [1]);
        assert_eq!(level.walls.iter().map(|e| e.id).collect::<Vec<_>>(), [3]);
        assert_eq!(level.tiles.iter().map(|e| e.id).collect::<Vec<_>>(), [4]);
        assert_eq!(level.portals.iter().map(|e| e.id).collect::<Vec<_>>(), [7]);
        assert!(level.lights.is_empty());
    }

    #[test]
    fn a_room_touching_the_new_edge_from_outside_goes() {
        let mut doc = Document::new(10, 10);
        doc.levels[0].walls.push(wall(1, square(5.0, 1.0, 2.0)));
        doc.levels[0].walls.push(wall(
            2,
            vec![Vec2::new(5.0, 1.0) * CELL, Vec2::new(5.0, 4.0) * CELL],
        ));
        let margins = Margins {
            right: -5,
            ..Margins::default()
        };
        margins.resize_map(&mut doc, 0);
        let kept: Vec<ElementId> = doc.levels[0].walls.iter().map(|w| w.id).collect();
        assert_eq!(kept, [2], "a wall along the edge is still on the map");
    }

    #[test]
    fn a_floor_loses_its_link_to_a_wall_that_went() {
        let mut doc = Document::new(10, 10);
        let level = &mut doc.levels[0];
        level.walls.push(wall(1, square(7.0, 1.0, 2.0)));
        level.tiles.push(floor(2, square(3.0, 1.0, 5.0), Some(1)));
        let margins = Margins {
            right: -3,
            ..Margins::default()
        };
        margins.resize_map(&mut doc, 0);
        assert!(doc.levels[0].walls.is_empty());
        assert_eq!(doc.levels[0].tiles[0].wall, None);
    }

    #[test]
    fn every_level_is_resized() {
        let mut doc = with_terrain(4, 4);
        doc.levels.push(Level {
            objects: vec![object(1, 1.0, 1.0)],
            terrain: doc.levels[0].terrain.clone(),
            ..Level::default()
        });
        let margins = Margins {
            left: 3,
            ..Margins::default()
        };
        margins.resize_map(&mut doc, 0);
        let other = &doc.levels[1];
        assert_eq!(
            other.objects[0].transform.position,
            Vec2::new(4.0, 1.0) * CELL
        );
        assert_eq!(other.terrain.as_ref().unwrap().weights.len(), 28 * 16 * 2);
    }

    #[test]
    fn smoke_moves_with_what_it_was_painted_over() {
        let mut doc = Document::new(4, 4);
        let mut smoke = crate::Smoke::new(&doc.grid);
        let square = [(1.0, 1.0), (2.0, 1.0), (2.0, 2.0), (1.0, 2.0)];
        let square = square.map(|(x, y)| Vec2::new(x, y) * CELL).to_vec();
        smoke.area.fill(&[square], true, CELL);
        smoke.offset = Vec2::new(0.5, 0.0);
        doc.levels[0].smoke = Some(smoke.clone());
        let margins = Margins {
            left: 2,
            top: 1,
            ..Margins::default()
        };
        let mut edit = margins.resize_map(&mut doc, 0);
        let moved = doc.levels[0].smoke.as_ref().unwrap();
        assert!(moved.area.fits(&doc.grid));
        assert!(moved.area.contains(Vec2::new(3.5, 2.5) * CELL, CELL));
        assert!(!moved.area.contains(Vec2::new(1.5, 1.5) * CELL, CELL));
        assert_eq!(moved.offset, Vec2::new(2.5, 1.0));
        edit.undo(&mut doc);
        assert_eq!(doc.levels[0].smoke, Some(smoke));
    }

    #[test]
    fn undo_brings_it_all_back_and_redo_does_it_again() {
        let mut doc = with_terrain(4, 4);
        doc.levels[0].objects.push(object(1, 3.5, 1.0));
        set_weight(&mut doc, 14, 2, [1, 2]);
        let before = doc.to_json().unwrap();

        let mut history = History::default();
        let margins = Margins {
            top: 2,
            right: -2,
            ..Margins::default()
        };
        history.push(margins.resize_map(&mut doc, 0));
        assert!(doc.levels[0].objects.is_empty());
        let after = doc.to_json().unwrap();
        assert_ne!(before, after);
        assert_eq!(history.undo_label(), Some("Resize map"));

        assert!(history.undo(&mut doc).unwrap().resizes_map());
        assert_eq!(doc.to_json().unwrap(), before);
        assert!(history.redo(&mut doc).unwrap().resizes_map());
        assert_eq!(doc.to_json().unwrap(), after);
    }
}
