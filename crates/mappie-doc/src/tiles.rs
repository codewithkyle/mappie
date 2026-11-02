//! Turning Dungeondraft's floor tiles into [`Tiles`] elements.
//!
//! Dungeondraft paints tiles into a grid of cells and only shows them inside
//! room outlines, cut exactly along them. Cells left over from deleted rooms
//! stay painted but hidden, and no tool can reach them. Here each room
//! becomes one [`Tiles`] per tileset (and colour) painted in it, so every
//! visible tile belongs to something that can be selected. Hidden cells are
//! dropped.

use std::collections::BTreeMap;

use glam::Vec2;
use i_overlay::core::fill_rule::FillRule;
use i_overlay::core::overlay_rule::OverlayRule;
use i_overlay::float::single::SingleFloatOverlay;
use serde::Deserialize;

use crate::{AssetPath, Color, ElementId, Error, Tiles};

pub(crate) type Contour = Vec<[f64; 2]>;

/// Painted cells, as Dungeondraft stores them.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct CellGrid {
    /// Row-major per cell: key into `tilesets`, or -1 for empty.
    pub cells: Vec<i32>,
    pub colors: Vec<Color>,
    pub tilesets: BTreeMap<i32, AssetPath>,
}

/// A room's floor outline, and the wall built around it.
#[derive(Debug, Deserialize)]
pub(crate) struct Room {
    pub outline: Vec<Vec2>,
    pub wall: Option<ElementId>,
}

/// The visible tiles, and how many painted cells were hidden outside every
/// room.
pub(crate) fn from_grid(
    grid: &CellGrid,
    width: usize,
    cell_size: f32,
    rooms: &[Room],
    next_id: &mut ElementId,
) -> (Vec<Tiles>, usize) {
    let mut out = Vec::new();
    let mut shown = vec![false; grid.cells.len()];
    let height = grid.cells.len().checked_div(width).unwrap_or(0);
    for room in rooms {
        if room.outline.len() < 3 {
            continue;
        }
        let outline = contour(&room.outline);
        let (min, max) = room
            .outline
            .iter()
            .fold((Vec2::MAX, Vec2::MIN), |(lo, hi), &p| {
                (lo.min(p), hi.max(p))
            });
        let lo = (min / cell_size).floor().max(Vec2::ZERO);
        let hi = (max / cell_size).ceil();
        let (x0, y0) = (lo.x as usize, lo.y as usize);
        let (x1, y1) = ((hi.x as usize).min(width), (hi.y as usize).min(height));

        // Cells the room shows, grouped by how they look.
        let mut groups: BTreeMap<(i32, [u8; 4]), Vec<Contour>> = BTreeMap::new();
        for y in y0..y1 {
            for x in x0..x1 {
                let i = y * width + x;
                let key = grid.cells[i];
                if !grid.tilesets.contains_key(&key) {
                    continue;
                }
                let cell = square(Vec2::new(x as f32, y as f32) * cell_size, cell_size);
                if area(&outline.overlay(&cell, OverlayRule::Intersect, FillRule::NonZero)) <= 0.0 {
                    continue;
                }
                shown[i] = true;
                let color = grid.colors.get(i).copied().unwrap_or(Color::WHITE);
                groups
                    .entry((key, color.to_array()))
                    .or_default()
                    .push(cell);
            }
        }

        let room_area = area(&[vec![outline.clone()]]);
        let mut pieces: Vec<(f64, Tiles)> = Vec::new();
        for ((key, color), cells) in groups {
            let tiles = |outline: Vec<Vec2>, holes: Vec<Vec<Vec2>>| Tiles {
                id: 0,
                outline,
                holes,
                tileset: grid.tilesets[&key].clone(),
                color: Color::rgba(color[0], color[1], color[2], color[3]),
                origin: Vec2::ZERO,
                rotation: 0.0,
                wall: None,
            };
            let shapes = outline.overlay(&cells, OverlayRule::Intersect, FillRule::NonZero);
            let covered = area(&shapes);
            // One look over the whole room keeps the room's own outline.
            if (covered - room_area).abs() <= room_area * 1e-6 {
                pieces.push((covered, tiles(room.outline.clone(), Vec::new())));
                continue;
            }
            for shape in shapes {
                let a = area(std::slice::from_ref(&shape));
                let mut rings = shape
                    .into_iter()
                    .map(|c| c.into_iter().map(point).collect());
                let Some(outer) = rings.next() else { continue };
                pieces.push((a, tiles(outer, rings.collect())));
            }
        }
        // A room split between tilesets keeps its wall with its biggest part.
        if let Some((_, biggest)) = pieces.iter_mut().max_by(|a, b| a.0.total_cmp(&b.0)) {
            biggest.wall = room.wall;
        }
        for (_, mut t) in pieces {
            t.id = *next_id;
            *next_id += 1;
            out.push(t);
        }
    }
    let hidden = grid
        .cells
        .iter()
        .zip(&shown)
        .filter(|&(c, &s)| grid.tilesets.contains_key(c) && !s)
        .count();
    (out, hidden)
}

/// Rewrites version 1 levels, whose tiles were a [`CellGrid`] clipped to
/// `rooms`, to hold [`Tiles`].
pub(crate) fn upgrade_v1(doc: &mut serde_json::Value) -> Result<(), Error> {
    let grid = &doc["grid"];
    let width = grid["width"].as_u64().unwrap_or(0) as usize;
    let cell_size = grid["cell_size"].as_f64().unwrap_or(256.0) as f32;
    let mut next_id = doc["next_id"].as_u64().unwrap_or(0);
    if let Some(levels) = doc["levels"].as_array_mut() {
        for level in levels {
            let Some(level) = level.as_object_mut() else {
                continue;
            };
            let grid: Option<CellGrid> = level
                .remove("tiles")
                .map(serde_json::from_value)
                .transpose()?;
            let rooms: Vec<Room> = level
                .remove("rooms")
                .map(serde_json::from_value)
                .transpose()?
                .unwrap_or_default();
            let tiles = grid.map_or_else(Vec::new, |g| {
                from_grid(&g, width, cell_size, &rooms, &mut next_id).0
            });
            level.insert("tiles".into(), serde_json::to_value(tiles)?);
        }
    }
    doc["next_id"] = next_id.into();
    Ok(())
}

pub(crate) fn contour(points: &[Vec2]) -> Contour {
    points.iter().map(|p| [p.x as f64, p.y as f64]).collect()
}

pub(crate) fn point(p: [f64; 2]) -> Vec2 {
    Vec2::new(p[0] as f32, p[1] as f32)
}

fn square(min: Vec2, size: f32) -> Contour {
    let max = min + size;
    contour(&[min, Vec2::new(max.x, min.y), max, Vec2::new(min.x, max.y)])
}

/// Total area of shapes, holes subtracted.
pub(crate) fn area(shapes: &[Vec<Contour>]) -> f64 {
    let ring = |c: &[[f64; 2]]| {
        let n = c.len();
        (0..n)
            .map(|i| {
                let (a, b) = (c[i], c[(i + 1) % n]);
                a[0] * b[1] - b[0] * a[1]
            })
            .sum::<f64>()
            .abs()
            * 0.5
    };
    shapes
        .iter()
        .flat_map(|s| s.iter().enumerate())
        .map(|(i, c)| if i == 0 { ring(c) } else { -ring(c) })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Cells keyed 0 (stone) and 1 (wood) on a 4x2 grid of 10-unit cells.
    fn grid(cells: [i32; 8]) -> CellGrid {
        CellGrid {
            cells: cells.to_vec(),
            colors: vec![Color::WHITE; 8],
            tilesets: [(0, "stone".into()), (1, "wood".into())].into(),
        }
    }

    fn room(min: Vec2, max: Vec2, wall: Option<ElementId>) -> Room {
        Room {
            outline: vec![min, Vec2::new(max.x, min.y), max, Vec2::new(min.x, max.y)],
            wall,
        }
    }

    #[test]
    fn a_room_of_one_tileset_keeps_its_outline() {
        // The room cuts through cells; leftovers sit outside it.
        let g = grid([0, 0, -1, 0, 0, 0, -1, 0]);
        let r = room(Vec2::new(5.0, 0.0), Vec2::new(18.0, 20.0), Some(7));
        let mut next = 100;
        let (tiles, hidden) = from_grid(&g, 4, 10.0, &[r], &mut next);
        assert_eq!(tiles.len(), 1);
        assert_eq!(tiles[0].outline[0], Vec2::new(5.0, 0.0));
        assert_eq!((tiles[0].id, tiles[0].wall), (100, Some(7)));
        assert_eq!(tiles[0].tileset, "stone");
        assert_eq!(next, 101);
        assert_eq!(hidden, 2, "the column at x = 30 is outside the room");
    }

    #[test]
    fn mixed_rooms_split_by_tileset() {
        // Left half stone, right half wood, one empty cell.
        let g = grid([0, 0, 1, 1, 0, 0, 1, -1]);
        let r = room(Vec2::ZERO, Vec2::new(40.0, 20.0), Some(7));
        let (tiles, hidden) = from_grid(&g, 4, 10.0, &[r], &mut 0);
        assert_eq!(hidden, 0);
        let [stone, wood] = tiles.as_slice() else {
            panic!("{tiles:?}")
        };
        assert_eq!(stone.tileset, "stone");
        assert_eq!(wood.tileset, "wood");
        // Stone is the bigger part (4 cells to 3), so it keeps the wall.
        assert_eq!((stone.wall, wood.wall), (Some(7), None));
        let a = area(&[vec![contour(&wood.outline)]]);
        assert!((a - 300.0).abs() < 1e-3, "{a}");
    }

    #[test]
    fn version_1_files_upgrade() {
        let v1 = serde_json::json!({
            "grid": { "cell_size": 10.0, "width": 4 },
            "next_id": 5,
            "levels": [{
                "tiles": { "cells": [0, 0, 0, 0, 0, 0, 0, 0], "colors": [], "tilesets": { "0": "stone" } },
                "rooms": [{ "outline": [[0, 0], [10, 0], [10, 10], [0, 10]], "wall": 3 }],
            }],
        });
        let mut doc = v1;
        upgrade_v1(&mut doc).unwrap();
        let tiles: Vec<Tiles> = serde_json::from_value(doc["levels"][0]["tiles"].clone()).unwrap();
        assert_eq!(tiles.len(), 1);
        assert_eq!((tiles[0].id, tiles[0].wall), (5, Some(3)));
        assert_eq!(doc["next_id"], 6);
        assert!(doc["levels"][0].get("rooms").is_none());
    }
}
