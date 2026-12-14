//! Sunlight: a light infinitely far away that lights everything open to
//! the sky from one direction, casting shadows as long as what casts them
//! is tall.

use std::collections::VecDeque;

use glam::Vec2;
use serde::{Deserialize, Serialize};

use crate::area::{self, Mask};
use crate::{Color, Grid, Level};

/// The lowest the sun goes, in degrees above the horizon. Lower, shadows
/// would reach across most maps and take long to trace.
pub const MIN_ANGLE: f32 = 10.0;

/// Sunlight on a level. It lights what's open to the sky, which is all but
/// the inside of closed walls and caves, and is added to the level's
/// ambient light the way lights are.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Sun {
    pub enabled: bool,
    /// Where the sun is, as a compass bearing in degrees: 0 is towards the
    /// top of the map, 90 towards its right.
    pub direction: f32,
    /// How high it is, in degrees above the horizon: [`MIN_ANGLE`] to 90.
    pub angle: f32,
    /// How strong it is; 1 adds its full colour.
    pub intensity: f32,
    pub color: Color,
    /// How soft its shadows' edges are, as its radius across the sky in
    /// degrees. The real sun's is about ¼°.
    pub softness: f32,
}

impl Default for Sun {
    fn default() -> Self {
        Self {
            enabled: false,
            // Top left, the way object shadows fall by default.
            direction: 315.0,
            angle: 45.0,
            intensity: 1.0,
            color: Color::rgba(255, 244, 224, 255),
            softness: 1.5,
        }
    }
}

impl Sun {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// A unit vector on the map (y down) pointing towards the sun.
    pub fn toward(&self) -> Vec2 {
        let b = self.direction.to_radians();
        Vec2::new(b.sin(), -b.cos())
    }

    /// Its angle above the horizon in radians, kept in range.
    pub fn elevation(&self) -> f32 {
        self.angle.clamp(MIN_ANGLE, 90.0).to_radians()
    }

    /// How long the shadow of something `height` tall is, in the same
    /// units.
    pub fn shadow_length(&self, height: f32) -> f32 {
        height / self.elevation().tan()
    }
}

/// A starting light for a new map's level: its sun (or moon) and ambient
/// light together. Afterwards they're set one by one.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TimeOfDay {
    /// High sun, and shade a cool half as bright as sunlit ground.
    #[default]
    Day,
    /// A low, orange sun and long shadows.
    GoldenHour,
    /// Faint blue light from high up, soft shadows, dark shade.
    Moonlight,
    /// No sun or moon, only dim ambient light.
    NoMoon,
}

impl TimeOfDay {
    pub const ALL: [TimeOfDay; 4] = [
        TimeOfDay::Day,
        TimeOfDay::GoldenHour,
        TimeOfDay::Moonlight,
        TimeOfDay::NoMoon,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Day => "Day",
            Self::GoldenHour => "Golden hour",
            Self::Moonlight => "Moonlight",
            Self::NoMoon => "Night, no moon",
        }
    }

    /// Gives `level` this light: its sun and its ambient light.
    pub fn apply(self, level: &mut Level) {
        let sun = |angle, color, intensity, softness| Sun {
            enabled: true,
            angle,
            color,
            intensity,
            softness,
            ..Sun::default()
        };
        let (sun, ambient) = match self {
            // Sunlit ground adds up to about white.
            Self::Day => (
                sun(45.0, Color::rgba(255, 244, 224, 255), 0.5, 1.5),
                Color::rgba(125, 133, 150, 255),
            ),
            Self::GoldenHour => (
                sun(15.0, Color::rgba(255, 186, 120, 255), 0.6, 2.0),
                Color::rgba(112, 106, 128, 255),
            ),
            Self::Moonlight => (
                sun(60.0, Color::rgba(170, 190, 255, 255), 0.25, 3.0),
                Color::rgba(40, 46, 66, 255),
            ),
            Self::NoMoon => (Sun::default(), Color::rgba(26, 28, 40, 255)),
        };
        level.sun = sun;
        level.ambient_light = ambient;
    }
}

/// Gaps in walls up to this wide, in cells, still close what's inside off
/// from the sky: rooms often have openings without a door.
pub const CLOSED_GAP: f32 = 1.5;

/// Where `level` is covered from the sky: what its light-blocking walls
/// close off from the map's edge (bridging gaps up to [`CLOSED_GAP`]),
/// and its cave floor. Full samples are covered, empty ones open.
pub fn covered(level: &Level, grid: &Grid) -> Mask {
    // Finer than the lighting would show is wasted: at most 4 samples a
    // cell, and about 1536 across the map (as the lighting's grid), but at
    // least one a cell.
    // A power of two, so a cave's samples (8 a cell) fit whole into ours.
    let fits = COVERED_SAMPLES / grid.width.max(grid.height).max(1);
    let spc = [4, 2, 1].into_iter().find(|&s| s <= fits).unwrap_or(1);
    let mut mask = Mask {
        samples_per_cell: spc,
        width: grid.width * spc,
        height: grid.height * spc,
        data: vec![0; (grid.width * spc * grid.height * spc) as usize],
    };
    let (w, h) = (mask.width as usize, mask.height as usize);
    let cave = level
        .cave
        .as_ref()
        .filter(|c| c.area.fits(grid) && !c.area.is_blank());
    let walls = level.walls.iter().any(|w| w.blocks.light());
    if w == 0 || h == 0 || (!walls && cave.is_none()) {
        return mask;
    }
    let to_samples = mask.samples_per_cell as f32 / grid.cell_size;
    // Samples the walls' centre lines run through.
    let mut lines = vec![false; w * h];
    for wall in level.walls.iter().filter(|w| w.blocks.light()) {
        let points: Vec<Vec2> = wall.points.iter().map(|&p| p * to_samples).collect();
        let closing =
            (wall.closed && points.len() > 2).then(|| [points[points.len() - 1], points[0]]);
        for [a, b] in points.windows(2).map(|s| [s[0], s[1]]).chain(closing) {
            mark_segment(&mut lines, w, h, a, b);
        }
    }
    // Thickened by half the widest gap, walls close their gaps; what the
    // map's edge reaches past them is open...
    let half_gap = CLOSED_GAP * 0.5 * mask.samples_per_cell as f32;
    let to_line = area::squared_distance(&lines, w, h, true);
    let blocked: Vec<bool> = to_line.iter().map(|&d| d <= half_gap * half_gap).collect();
    let mut open = vec![false; w * h];
    let mut queue = VecDeque::new();
    let reach = |i: usize, open: &mut Vec<bool>, queue: &mut VecDeque<usize>| {
        if !blocked[i] && !open[i] {
            open[i] = true;
            queue.push_back(i);
        }
    };
    for x in 0..w {
        reach(x, &mut open, &mut queue);
        reach((h - 1) * w + x, &mut open, &mut queue);
    }
    for y in 0..h {
        reach(y * w, &mut open, &mut queue);
        reach(y * w + w - 1, &mut open, &mut queue);
    }
    while let Some(i) = queue.pop_front() {
        let (x, y) = (i % w, i / w);
        if x > 0 {
            reach(i - 1, &mut open, &mut queue);
        }
        if x + 1 < w {
            reach(i + 1, &mut open, &mut queue);
        }
        if y > 0 {
            reach(i - w, &mut open, &mut queue);
        }
        if y + 1 < h {
            reach(i + w, &mut open, &mut queue);
        }
    }
    // ...as far as the walls themselves, which the thickening took back.
    let to_open = area::squared_distance(&open, w, h, true);
    for (i, v) in mask.data.iter_mut().enumerate() {
        if to_open[i] > half_gap * half_gap {
            *v = 255;
        }
    }
    // The cave's floor, at the most of the cave's finer samples in each.
    if let Some(cave) = cave {
        let area = &cave.area;
        let k = (area.samples_per_cell / spc).max(1) as i32;
        for y in 0..h {
            for x in 0..w {
                let mut most = 0;
                for dy in 0..k {
                    for dx in 0..k {
                        most = most.max(area.at(x as i32 * k + dx, y as i32 * k + dy));
                    }
                }
                let v = &mut mask.data[y * w + x];
                *v = (*v).max(most);
            }
        }
    }
    mask
}

/// About how many samples across the map [`covered`] takes.
const COVERED_SAMPLES: u32 = 1536;

/// Marks the samples whose centres lie within a sample of segment `a`–`b`
/// (in samples).
fn mark_segment(marks: &mut [bool], w: usize, h: usize, a: Vec2, b: Vec2) {
    let lo = (a.min(b) - 1.5).floor().max(Vec2::ZERO);
    let hi = (a.max(b) + 1.5).ceil().min(Vec2::new(w as f32, h as f32));
    let ab = b - a;
    let len2 = ab.length_squared();
    for y in lo.y as usize..hi.y as usize {
        for x in lo.x as usize..hi.x as usize {
            let p = Vec2::new(x as f32 + 0.5, y as f32 + 0.5);
            let t = if len2 > 0.0 {
                ((p - a).dot(ab) / len2).clamp(0.0, 1.0)
            } else {
                0.0
            };
            if p.distance_squared(a + ab * t) <= 1.0 {
                marks[y * w + x] = true;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Wall;

    #[test]
    fn bearings_point_across_the_map_and_shadows_lengthen_as_it_sets() {
        let mut sun = Sun {
            direction: 0.0,
            ..Sun::default()
        };
        assert!(sun.toward().abs_diff_eq(Vec2::new(0.0, -1.0), 1e-6));
        sun.direction = 90.0;
        assert!(sun.toward().abs_diff_eq(Vec2::new(1.0, 0.0), 1e-6));
        sun.angle = 45.0;
        assert!((sun.shadow_length(2.0) - 2.0).abs() < 1e-5);
        sun.angle = 90.0;
        assert!(sun.shadow_length(2.0).abs() < 1e-5);
        // It's never lower than the least angle.
        sun.angle = 0.0;
        assert!((sun.shadow_length(1.0) - 1.0 / MIN_ANGLE.to_radians().tan()).abs() < 1e-4);
    }

    fn room(points: &[(f32, f32)], closed: bool) -> Wall {
        Wall {
            id: 1,
            points: points
                .iter()
                .map(|&(x, y)| Vec2::new(x, y) * 256.0)
                .collect(),
            closed,
            texture: "wall".into(),
            color: Color::WHITE,
            kind: 0,
            joint: 0,
            normalize_uv: false,
            shadow: false,
            blocks: crate::Blocks::LightAndVision,
            blocked_side: Default::default(),
        }
    }

    #[test]
    fn walls_cover_what_they_close_off_even_with_a_doorway() {
        let grid = Grid {
            cell_size: 256.0,
            width: 20,
            height: 12,
            color: Color::WHITE,
            texture: None,
        };
        let covered_at = |level: &Level, x: f32, y: f32| {
            covered(level, &grid).contains(Vec2::new(x, y) * 256.0, 256.0)
        };
        // A room of two walls meeting end to end, with a one-cell gap.
        let level = Level {
            walls: vec![
                room(&[(2.0, 2.0), (8.0, 2.0), (8.0, 8.0)], false),
                room(&[(8.0, 8.0), (2.0, 8.0), (2.0, 6.0)], false),
                room(&[(2.0, 5.0), (2.0, 2.0)], false),
            ],
            ..Default::default()
        };
        assert!(covered_at(&level, 5.0, 5.0));
        assert!(covered_at(&level, 2.5, 5.5), "the doorway's inside");
        assert!(!covered_at(&level, 10.0, 5.0));
        assert!(!covered_at(&level, 1.5, 5.5), "just outside the doorway");
        assert!(!covered_at(&level, 5.0, 1.6), "right outside a wall");
        assert!(covered_at(&level, 5.0, 2.4), "right inside it");
        // A wide gap leaves it open.
        let open = Level {
            walls: vec![room(
                &[(2.0, 2.0), (8.0, 2.0), (8.0, 8.0), (2.0, 8.0)],
                false,
            )],
            ..Default::default()
        };
        assert!(!covered_at(&open, 5.0, 5.0));
        // So does a wall that doesn't block light.
        let mut glass = Level {
            walls: vec![room(
                &[(2.0, 2.0), (8.0, 2.0), (8.0, 8.0), (2.0, 8.0)],
                true,
            )],
            ..Default::default()
        };
        assert!(covered_at(&glass, 5.0, 5.0));
        glass.walls[0].blocks = crate::Blocks::None;
        assert!(!covered_at(&glass, 5.0, 5.0));
    }
}
