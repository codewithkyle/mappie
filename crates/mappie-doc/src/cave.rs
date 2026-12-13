//! Caves: painting them, undoing that, and reading Dungeondraft's.

use glam::Vec2;

use crate::area::{Mask, MaskChange};
use crate::{Cave, Color, Grid, Level};

/// The grey Dungeondraft gives new caves' floors and walls.
pub const DEFAULT_COLOR: Color = Color::rgba(0x7f, 0x7e, 0x71, 0xff);

/// Which of a cave's masks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    /// Where the floor is.
    Area,
    /// Where the edge is left open.
    Entrances,
}

impl Cave {
    /// A cave over `grid` with nothing painted yet.
    pub fn new(grid: &Grid) -> Self {
        Self {
            area: Mask::new(grid),
            entrances: Mask::new(grid),
            ..Self::default()
        }
    }

    /// Whether there's any cave to draw.
    pub fn is_empty(&self) -> bool {
        self.area.is_blank()
    }

    pub fn mask(&self, part: Part) -> &Mask {
        match part {
            Part::Area => &self.area,
            Part::Entrances => &self.entrances,
        }
    }

    pub fn mask_mut(&mut self, part: Part) -> &mut Mask {
        match part {
            Part::Area => &mut self.area,
            Part::Entrances => &mut self.entrances,
        }
    }

    /// Makes both masks fit `grid`, starting empty ones that don't (a cave
    /// imported without data, or saved by an older Mappie).
    pub fn fit(&mut self, grid: &Grid) {
        for part in [Part::Area, Part::Entrances] {
            if !self.mask(part).fits(grid) {
                *self.mask_mut(part) = Mask::new(grid);
            }
        }
    }

    /// Whether the edge is open at world point `p`.
    pub fn is_entrance(&self, p: Vec2, cell_size: f32) -> bool {
        !self.entrances.data.is_empty() && self.entrances.contains(p, cell_size)
    }
}

/// A change to a level's cave, for undo.
// Few are kept, so their size doesn't matter.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone)]
pub enum CaveChange {
    /// Its settings changed, or it came or went, so keep all of it.
    Replaced {
        before: Option<Cave>,
        after: Option<Cave>,
    },
    /// A stroke or fill, keeping only the samples it reached.
    Painted { part: Part, change: MaskChange },
}

impl CaveChange {
    pub(crate) fn apply(&self, level: &mut Level, undo: bool) {
        match self {
            Self::Replaced { before, after } => {
                level.cave = if undo { before } else { after }.clone();
            }
            Self::Painted { part, change } => {
                if let Some(cave) = &mut level.cave {
                    change.apply(cave.mask_mut(*part), undo);
                }
            }
        }
    }
}

/// Reads one of Dungeondraft's cave bitmaps into a mask for `grid`, or
/// `None` if it isn't the size we expect.
///
/// The bitmaps hold one bit per sample, four samples per cell, on a grid
/// of `(4 * width + 3) x (4 * height + 3)` samples (the sizes in the sample
/// maps fit only that). We take it as samples on cell corners and quarter
/// points with one extra sample around the outside, bits packed
/// least-significant first, row by row, as Godot's `BitMap` does. Not yet
/// checked against a map with a cave in it.
pub fn from_dungeondraft(bits: &[u8], grid: &Grid) -> Option<Mask> {
    const DD_SAMPLES: u32 = 4;
    let (w, h) = (grid.width * DD_SAMPLES + 3, grid.height * DD_SAMPLES + 3);
    if bits.len() != (w * h).div_ceil(8) as usize {
        return None;
    }
    let mut mask = Mask::new(grid);
    if bits.iter().all(|&b| b == 0) {
        return Some(mask);
    }
    let bit = |x: i32, y: i32| -> f32 {
        if x < 0 || y < 0 || x >= w as i32 || y >= h as i32 {
            return 0.0;
        }
        let i = (y as u32 * w + x as u32) as usize;
        f32::from((bits[i / 8] >> (i % 8)) & 1) * 255.0
    };
    let spc = mask.samples_per_cell as f32;
    for y in 0..mask.height {
        for x in 0..mask.width {
            // Where our sample is in Dungeondraft's samples.
            let q = (Vec2::new(x as f32, y as f32) + 0.5) / spc * DD_SAMPLES as f32 + 1.0;
            let base = q.floor();
            let f = q - base;
            let (bx, by) = (base.x as i32, base.y as i32);
            let top = bit(bx, by) + (bit(bx + 1, by) - bit(bx, by)) * f.x;
            let bottom = bit(bx, by + 1) + (bit(bx + 1, by + 1) - bit(bx, by + 1)) * f.x;
            let v = top + (bottom - top) * f.y;
            mask.data[(y * mask.width + x) as usize] = v.round() as u8;
        }
    }
    Some(mask)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CELL_SIZE;

    fn grid(width: u32, height: u32) -> Grid {
        Grid {
            cell_size: CELL_SIZE,
            width,
            height,
            color: Color::BLACK,
            texture: None,
        }
    }

    #[test]
    fn dungeondraft_bitmaps_of_the_sample_maps_size_are_read() {
        // The sizes the two sample maps' (empty) bitmaps have.
        let outpost = grid(40, 20);
        assert!(from_dungeondraft(&[0; 1692], &outpost).unwrap().is_blank());
        let hideout = grid(40, 30);
        assert!(from_dungeondraft(&[0; 2507], &hideout).unwrap().is_blank());
        assert!(from_dungeondraft(&[0; 1000], &outpost).is_none());
    }

    #[test]
    fn a_dungeondraft_square_lands_where_its_bits_are() {
        let g = grid(4, 4);
        let w: usize = 4 * 4 + 3;
        let mut bits = vec![0u8; (w * w).div_ceil(8)];
        // Cells 1..3 each way: samples 4..=12 counting the border.
        for y in 5..=13 {
            for x in 5..=13 {
                let i = y * w + x;
                bits[i / 8] |= 1 << (i % 8);
            }
        }
        let mask = from_dungeondraft(&bits, &g).unwrap();
        let at = |x: f32, y: f32| mask.contains(Vec2::new(x, y) * CELL_SIZE, CELL_SIZE);
        assert!(at(2.0, 2.0));
        assert!(at(1.2, 2.8));
        assert!(!at(0.5, 2.0));
        assert!(!at(3.5, 3.5));
    }

    #[test]
    fn painting_undoes() {
        let g = grid(4, 4);
        let mut level = Level {
            cave: Some(Cave::new(&g)),
            ..Level::default()
        };
        let cave = level.cave.as_mut().unwrap();
        let old = cave.area.clone();
        let square = vec![Vec2::ZERO, Vec2::new(512.0, 0.0), Vec2::new(512.0, 512.0)];
        let region = cave.area.fill(&[square], true, CELL_SIZE).unwrap();
        let change = MaskChange::between(&old, &cave.area, region).unwrap();
        let change = CaveChange::Painted {
            part: Part::Area,
            change,
        };
        change.apply(&mut level, true);
        assert!(level.cave.as_ref().unwrap().is_empty());
        change.apply(&mut level, false);
        assert!(!level.cave.as_ref().unwrap().is_empty());
    }
}
