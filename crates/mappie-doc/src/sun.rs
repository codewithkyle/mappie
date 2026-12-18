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
    /// How much of the map lies in the shade of clouds: 0 (a clear sky)
    /// to 1 (overcast).
    pub clouds: f32,
    /// How big clouds are, in cells.
    pub cloud_size: f32,
    /// Which pattern of clouds: each number scatters them differently.
    pub cloud_seed: u32,
    /// How far the clouds are moved right and down, in cells.
    pub cloud_offset: Vec2,
    /// The share of the clouds left out, 0 (none) to 1: fewer of them, the
    /// rest about as big and where they were.
    pub cloud_gaps: f32,
    /// Where the wind blows the clouds, as a compass bearing in degrees: 0
    /// is towards the top of the map, 90 towards its right.
    pub cloud_wind: f32,
    /// How fast they drift with the wind where the map moves, in cells a
    /// second; 0 holds them still.
    pub cloud_drift: f32,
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
            clouds: 0.0,
            cloud_size: DEFAULT_CLOUD_SIZE,
            cloud_seed: 0,
            cloud_offset: Vec2::ZERO,
            cloud_gaps: 0.0,
            cloud_wind: 90.0,
            cloud_drift: 0.0,
        }
    }
}

/// How big clouds are unless set, in cells.
pub const DEFAULT_CLOUD_SIZE: f32 = 12.0;
/// The most the shade of a cloud takes away from sunlight: they're seldom
/// thick enough to stop it all.
pub const CLOUD_SHADE: f32 = 0.75;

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

    pub fn has_clouds(&self) -> bool {
        self.clouds > 0.0 && self.cloud_size > 0.0
    }

    /// Whether there are clouds and they drift. Their shade is then laid
    /// over the light as it's drawn rather than worked into it, so they
    /// can move without the map being lit again.
    pub fn clouds_drift(&self) -> bool {
        self.enabled && self.has_clouds() && self.cloud_drift > 0.0
    }

    /// A unit vector on the map (y down) the way the wind blows the clouds.
    pub fn cloud_blows(&self) -> Vec2 {
        let b = self.cloud_wind.to_radians();
        Vec2::new(b.sin(), -b.cos())
    }

    /// How far the clouds are moved right and down, in cells, `time`
    /// seconds into the map's motion.
    pub fn cloud_offset_at(&self, time: f32) -> Vec2 {
        self.cloud_offset + self.cloud_blows() * (self.cloud_drift * time)
    }

    /// The pattern value (0 to 1) above which a spot is in the shade of a
    /// cloud, so that about `clouds` of the map is. The lighting's
    /// pattern (`cloud_cover` in clouds.wgsl) is spread about 0.5,
    /// roughly evenly to either side, like a bell curve 0.135 wide.
    pub fn cloud_threshold(&self) -> f32 {
        let open = (1.0 - self.clouds).clamp(0.001, 0.999);
        0.5 + 0.135 * (open / (1.0 - open)).ln() / 1.702
    }

    /// The value (0 to 1) of the gaps' pattern (`cloud_gap` in
    /// clouds.wgsl) below which clouds are left out, so that about
    /// `cloud_gaps` of them are; below 0 for no gaps. The pattern's spread
    /// is like a bell curve 0.17 wide about 0.5; the 0.06 over that makes up
    /// for clouds reaching a little way into the gaps.
    pub fn cloud_gap_threshold(&self) -> f32 {
        if self.cloud_gaps <= 0.0 {
            return -1.0;
        }
        let gaps = self.cloud_gaps.clamp(0.001, 0.999);
        0.56 + 0.1 * (gaps / (1.0 - gaps)).ln()
    }

    /// How long the shadow of something `height` tall is, in the same
    /// units.
    pub fn shadow_length(&self, height: f32) -> f32 {
        height / self.elevation().tan()
    }
}

/// Light from the open sky. Each spot gets as much of it as it sees open
/// sky above it, so open ground gets all of it, and the foot of a wall and
/// a narrow alley less: shade that looks lit, not just tinted. Roofed
/// areas get what comes in through open doors, windows and cave mouths,
/// which is how a room is lit by day. It's added to the level's ambient
/// light the way lights are, and its intensity is 0 (none) unless set.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Sky {
    /// How strong it is; 1 adds its full colour where the sky is wide open.
    pub intensity: f32,
    pub color: Color,
}

impl Default for Sky {
    fn default() -> Self {
        Self {
            intensity: 0.0,
            color: Color::rgba(170, 200, 255, 255),
        }
    }
}

impl Sky {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn is_on(&self) -> bool {
        self.intensity > 0.0
    }
}

/// Whether lighting `level` needs to know where the sky is covered
/// ([`crate::roofs::of`]): when the sun or the sky lights it.
pub fn needs_covered(level: &Level) -> bool {
    level.sun.enabled || level.sky.is_on()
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

    /// Gives `level` this light: its sun, sky and ambient light.
    pub fn apply(self, level: &mut Level) {
        let sun = |angle, color, intensity, softness| Sun {
            enabled: true,
            angle,
            color,
            intensity,
            softness,
            ..Sun::default()
        };
        let sky = |color, intensity| Sky { intensity, color };
        let rgb = |r, g, b| Color::rgba(r, g, b, 255);
        // Open sunlit ground adds up to about white, and open shade to
        // about half of it; roofed areas get the ambient light, and the
        // sky's through their openings.
        let (sun, sky, ambient) = match self {
            Self::Day => (
                sun(45.0, rgb(255, 244, 224), 0.5, 1.5),
                sky(rgb(170, 200, 255), 0.35),
                rgb(70, 70, 72),
            ),
            Self::GoldenHour => (
                sun(15.0, rgb(255, 186, 120), 0.6, 2.0),
                sky(rgb(150, 160, 210), 0.3),
                rgb(70, 62, 68),
            ),
            Self::Moonlight => (
                sun(60.0, rgb(170, 190, 255), 0.25, 3.0),
                sky(rgb(90, 110, 170), 0.25),
                rgb(20, 22, 28),
            ),
            Self::NoMoon => (Sun::default(), sky(rgb(60, 70, 120), 0.2), rgb(14, 15, 20)),
        };
        // Clouds stay as they were.
        level.sun = Sun {
            clouds: level.sun.clouds,
            cloud_size: level.sun.cloud_size,
            cloud_seed: level.sun.cloud_seed,
            cloud_offset: level.sun.cloud_offset,
            cloud_gaps: level.sun.cloud_gaps,
            cloud_wind: level.sun.cloud_wind,
            cloud_drift: level.sun.cloud_drift,
            ..sun
        };
        level.sky = sky;
        level.ambient_light = ambient;
    }
}

/// Gaps in walls up to this wide, in cells, still close what's inside off
/// from the sky: rooms often have openings without a door.
pub const CLOSED_GAP: f32 = 1.5;

/// Where `level` is covered from the sky without anyone drawing a roof: what
/// its light-blocking walls close off from the map's edge (bridging gaps up
/// to [`CLOSED_GAP`]), and its cave floor. Full samples are covered, empty
/// ones open. [`crate::roofs`] adds what's drawn.
pub fn closed_in(level: &Level, grid: &Grid) -> Mask {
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
    let half_gap = CLOSED_GAP * 0.5 * mask.samples_per_cell as f32;
    // Worked out over the map and a margin around it, as open as the map's
    // edge: a wall near the edge would otherwise close off the strip
    // between them.
    let m = half_gap.ceil() as usize + 1;
    let (pw, ph) = (w + 2 * m, h + 2 * m);
    let shift = Vec2::splat(m as f32);
    // Samples the walls' centre lines run through.
    let mut lines = vec![false; pw * ph];
    for wall in level.walls.iter().filter(|w| w.blocks.light()) {
        let points: Vec<Vec2> = wall
            .points
            .iter()
            .map(|&p| p * to_samples + shift)
            .collect();
        let closing =
            (wall.closed && points.len() > 2).then(|| [points[points.len() - 1], points[0]]);
        for [a, b] in points.windows(2).map(|s| [s[0], s[1]]).chain(closing) {
            mark_segment(&mut lines, pw, ph, a, b);
        }
    }
    // Thickened by half the widest gap, walls close their gaps; what the
    // margin reaches past them is open...
    let to_line = area::squared_distance(&lines, pw, ph, true);
    let blocked: Vec<bool> = to_line.iter().map(|&d| d <= half_gap * half_gap).collect();
    let mut open = vec![false; pw * ph];
    let mut queue = VecDeque::new();
    let reach = |i: usize, open: &mut Vec<bool>, queue: &mut VecDeque<usize>| {
        if !blocked[i] && !open[i] {
            open[i] = true;
            queue.push_back(i);
        }
    };
    for x in 0..pw {
        reach(x, &mut open, &mut queue);
        reach((ph - 1) * pw + x, &mut open, &mut queue);
    }
    for y in 0..ph {
        reach(y * pw, &mut open, &mut queue);
        reach(y * pw + pw - 1, &mut open, &mut queue);
    }
    while let Some(i) = queue.pop_front() {
        let (x, y) = (i % pw, i / pw);
        if x > 0 {
            reach(i - 1, &mut open, &mut queue);
        }
        if x + 1 < pw {
            reach(i + 1, &mut open, &mut queue);
        }
        if y > 0 {
            reach(i - pw, &mut open, &mut queue);
        }
        if y + 1 < ph {
            reach(i + pw, &mut open, &mut queue);
        }
    }
    // ...as far as the walls themselves, which the thickening took back.
    let to_open = area::squared_distance(&open, pw, ph, true);
    for y in 0..h {
        for x in 0..w {
            if to_open[(y + m) * pw + x + m] > half_gap * half_gap {
                mask.data[y * w + x] = 255;
            }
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

/// About how many samples across the map [`closed_in`] takes.
const COVERED_SAMPLES: u32 = 1536;

/// Marks the samples whose centres lie within a sample of segment `a`–`b`
/// (in samples).
pub(crate) fn mark_segment(marks: &mut [bool], w: usize, h: usize, a: Vec2, b: Vec2) {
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
    fn more_clouds_shade_more_of_the_map() {
        let at = |clouds| {
            Sun {
                clouds,
                ..Sun::default()
            }
            .cloud_threshold()
        };
        assert!(!Sun::default().has_clouds());
        assert!((at(0.5) - 0.5).abs() < 1e-6);
        assert!(at(0.0) > at(0.25) && at(0.25) > at(0.5));
        assert!(at(0.5) > at(0.75) && at(0.75) > at(1.0));
        // A clear sky's threshold is above anything the pattern reaches,
        // and overcast is below.
        assert!(at(0.0) > 0.95 && at(1.0) < 0.05);
    }

    #[test]
    fn drifting_clouds_move_with_the_wind() {
        let sun = Sun {
            enabled: true,
            clouds: 0.5,
            cloud_offset: Vec2::new(1.0, 2.0),
            cloud_wind: 180.0,
            cloud_drift: 0.5,
            ..Sun::default()
        };
        assert!(sun.clouds_drift());
        // Towards the bottom of the map, half a cell a second.
        assert!(
            sun.cloud_offset_at(0.0)
                .abs_diff_eq(Vec2::new(1.0, 2.0), 1e-5)
        );
        assert!(
            sun.cloud_offset_at(4.0)
                .abs_diff_eq(Vec2::new(1.0, 4.0), 1e-5)
        );
        // Still, without clouds, or without a sun, nothing moves.
        let still = Sun {
            cloud_drift: 0.0,
            ..sun
        };
        assert_eq!(still.cloud_offset_at(10.0), sun.cloud_offset);
        assert!(!still.clouds_drift());
        assert!(!Sun { clouds: 0.0, ..sun }.clouds_drift());
        assert!(
            !Sun {
                enabled: false,
                ..sun
            }
            .clouds_drift()
        );
    }

    #[test]
    fn more_gaps_leave_out_more_clouds() {
        let at = |cloud_gaps| {
            Sun {
                cloud_gaps,
                ..Sun::default()
            }
            .cloud_gap_threshold()
        };
        // No gaps leave the clouds alone, and only just some hardly touch
        // them.
        assert!(at(0.0) < 0.0 && at(0.001) < 0.0);
        assert!(at(0.25) < at(0.5) && at(0.5) < at(0.9));
        // All gaps is past anything their pattern reaches.
        assert!(at(1.0) > 1.0);
    }

    #[test]
    fn clouds_stay_put_through_the_day_and_older_maps_keep_theirs() {
        let mut level = crate::Document::new(8, 8).levels.remove(0);
        level.sun = Sun {
            clouds: 0.4,
            cloud_size: 5.0,
            cloud_seed: u32::MAX,
            cloud_offset: Vec2::new(-3.5, 2.0),
            cloud_gaps: 0.6,
            cloud_wind: 200.0,
            cloud_drift: 1.5,
            ..Sun::default()
        };
        let before = level.sun;
        for time in TimeOfDay::ALL {
            time.apply(&mut level);
            let clouds = Sun {
                clouds: before.clouds,
                cloud_size: before.cloud_size,
                cloud_seed: before.cloud_seed,
                cloud_offset: before.cloud_offset,
                cloud_gaps: before.cloud_gaps,
                cloud_wind: before.cloud_wind,
                cloud_drift: before.cloud_drift,
                ..level.sun
            };
            assert_eq!(level.sun, clouds);
        }
        let saved = serde_json::to_string(&before).unwrap();
        assert_eq!(serde_json::from_str::<Sun>(&saved).unwrap(), before);

        // Saved before clouds could be moved or have gaps.
        let old: Sun =
            serde_json::from_str(r#"{"clouds":0.5,"cloud_size":9.0,"cloud_seed":7}"#).unwrap();
        assert_eq!((old.clouds, old.cloud_size, old.cloud_seed), (0.5, 9.0, 7));
        assert_eq!((old.cloud_offset, old.cloud_gaps), (Vec2::ZERO, 0.0));
        // and before they could drift: they hold still.
        assert!(!old.clouds_drift());
    }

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
            closed_in(level, &grid).contains(Vec2::new(x, y) * 256.0, 256.0)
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
        // A room half a cell from the map's edge doesn't close off the
        // strip between them.
        let edge = Level {
            walls: vec![room(
                &[(2.0, 0.5), (8.0, 0.5), (8.0, 6.0), (2.0, 6.0)],
                true,
            )],
            ..Default::default()
        };
        assert!(covered_at(&edge, 5.0, 3.0));
        assert!(
            !covered_at(&edge, 5.0, 0.2),
            "between the room and the edge"
        );
    }
}
