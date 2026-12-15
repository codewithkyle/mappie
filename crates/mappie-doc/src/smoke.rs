//! Smoke, fog and haze: painting them, undoing that, and ready-made looks.

use glam::Vec2;
use serde::{Deserialize, Serialize};

use crate::area::{Mask, MaskChange};
use crate::{Color, Grid, Level};

/// The widest smoke fades out over, in cells.
pub const MAX_EDGE: f32 = 8.0;

/// What hangs in the air over a level: smoke, fog, haze, dust. It's painted
/// anywhere, laid over the whole map, or both, and drawn by Mappie's own
/// shader over everything but the grid. The light where it is lights it, so
/// it glows by a fire and is dark at night; it casts no shade of its own.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Smoke {
    /// Where it's painted, and how much of it: half full is half as thick.
    pub area: Mask,
    /// How much of it lies over the whole map, painted or not, 0..1.
    pub everywhere: f32,
    /// Its colour in full light. The alpha isn't used.
    pub color: Color,
    /// How much of what's beneath it hides where there's most of it, 0..1.
    pub thickness: f32,
    /// How broken up it is: 0 an even haze, 1 separate billows and wisps.
    pub patchiness: f32,
    /// How big its billows are, in cells.
    pub size: f32,
    /// How far the wind draws it out, 0 (round billows) to 1 (long
    /// streaks).
    pub streaks: f32,
    /// Where the wind blows it, as a compass bearing in degrees: 0 is
    /// towards the top of the map, 90 towards its right.
    pub wind: f32,
    /// How fast it drifts with the wind where the map moves, in cells a
    /// second.
    pub drift: f32,
    /// How far it takes to fade out at the edge of what's painted, in
    /// cells: up to [`MAX_EDGE`].
    pub edge: f32,
    /// Which pattern of billows: each number scatters them differently.
    pub seed: u32,
    /// How far the billows are moved right and down, in cells.
    pub offset: Vec2,
}

impl Default for Smoke {
    fn default() -> Self {
        Style::SMOKE.apply(Self {
            area: Mask::default(),
            everywhere: 0.0,
            color: Color::WHITE,
            thickness: 1.0,
            patchiness: 0.0,
            size: 1.0,
            streaks: 0.0,
            wind: 90.0,
            drift: 0.3,
            edge: 1.0,
            seed: 0,
            offset: Vec2::ZERO,
        })
    }
}

/// A ready-made look for smoke: what it's made of.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Style {
    pub name: &'static str,
    pub color: Color,
    pub thickness: f32,
    pub patchiness: f32,
    pub size: f32,
    pub streaks: f32,
    pub edge: f32,
}

impl Style {
    pub const SMOKE: Style = Style {
        name: "Smoke",
        color: Color::rgba(112, 106, 102, 255),
        thickness: 0.9,
        patchiness: 0.7,
        size: 3.5,
        streaks: 0.4,
        edge: 1.5,
    };

    pub const ALL: [Style; 8] = [
        Style::SMOKE,
        Style {
            name: "Black smoke",
            color: Color::rgba(46, 42, 41, 255),
            thickness: 0.95,
            patchiness: 0.7,
            size: 3.5,
            streaks: 0.4,
            edge: 1.5,
        },
        Style {
            name: "Steam",
            color: Color::rgba(236, 240, 242, 255),
            thickness: 0.75,
            patchiness: 0.75,
            size: 2.2,
            streaks: 0.2,
            edge: 1.0,
        },
        Style {
            name: "Fog",
            color: Color::rgba(200, 208, 214, 255),
            thickness: 0.85,
            patchiness: 0.45,
            size: 7.0,
            streaks: 0.2,
            edge: 2.5,
        },
        Style {
            name: "Mist",
            color: Color::rgba(208, 218, 222, 255),
            thickness: 0.55,
            patchiness: 0.85,
            size: 5.0,
            streaks: 0.5,
            edge: 2.0,
        },
        Style {
            name: "Haze",
            color: Color::rgba(196, 182, 160, 255),
            thickness: 0.45,
            patchiness: 0.15,
            size: 12.0,
            streaks: 0.2,
            edge: 3.0,
        },
        Style {
            name: "Dust",
            color: Color::rgba(198, 164, 114, 255),
            thickness: 0.75,
            patchiness: 0.6,
            size: 4.0,
            streaks: 0.75,
            edge: 2.0,
        },
        Style {
            name: "Poison gas",
            color: Color::rgba(128, 160, 60, 255),
            thickness: 0.75,
            patchiness: 0.65,
            size: 2.5,
            streaks: 0.0,
            edge: 1.0,
        },
    ];

    /// `smoke` made of this, where it was and blowing the way it did.
    pub fn apply(&self, smoke: Smoke) -> Smoke {
        Smoke {
            color: self.color,
            thickness: self.thickness,
            patchiness: self.patchiness,
            size: self.size,
            streaks: self.streaks,
            edge: self.edge,
            ..smoke
        }
    }

    /// Whether `smoke` is made of this, as far as its colour tells: one
    /// that's been adjusted is still the same thing.
    pub fn matches(&self, smoke: &Smoke) -> bool {
        smoke.color == self.color
    }
}

impl Smoke {
    /// Smoke over `grid` with nothing painted yet.
    pub fn new(grid: &Grid) -> Self {
        Self {
            area: Mask::new(grid),
            ..Self::default()
        }
    }

    /// Whether there's any smoke to draw.
    pub fn is_empty(&self) -> bool {
        self.everywhere <= 0.0 && self.area.is_blank()
    }

    /// Makes the mask fit `grid`, starting it empty if it doesn't.
    pub fn fit(&mut self, grid: &Grid) {
        if !self.area.fits(grid) {
            self.area = Mask::new(grid);
        }
    }

    /// A unit vector on the map (y down) pointing where the wind blows.
    pub fn blows(&self) -> Vec2 {
        let b = self.wind.to_radians();
        Vec2::new(b.sin(), -b.cos())
    }
}

/// A change to a level's smoke, for undo.
// Few are kept, so their size doesn't matter.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone)]
pub enum SmokeChange {
    /// Its settings changed, or it came or went, so keep all of it.
    Replaced {
        before: Option<Smoke>,
        after: Option<Smoke>,
    },
    /// A stroke or fill, keeping only the samples it reached.
    Painted(MaskChange),
}

impl SmokeChange {
    pub(crate) fn apply(&self, level: &mut Level, undo: bool) {
        match self {
            Self::Replaced { before, after } => {
                level.smoke = if undo { before } else { after }.clone();
            }
            Self::Painted(change) => {
                if let Some(smoke) = &mut level.smoke {
                    change.apply(&mut smoke.area, undo);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CELL_SIZE, Document};

    #[test]
    fn painting_undoes_and_styles_apply() {
        let mut doc = Document::new(4, 4);
        let grid = doc.grid.clone();
        let level = &mut doc.levels[0];
        level.smoke = Some(Smoke::new(&grid));
        let smoke = level.smoke.as_mut().unwrap();
        assert!(Style::SMOKE.matches(smoke) && smoke.is_empty());
        let old = smoke.area.clone();
        let square = vec![Vec2::ZERO, Vec2::new(512.0, 0.0), Vec2::new(512.0, 512.0)];
        let region = smoke.area.fill(&[square], true, CELL_SIZE).unwrap();
        let change = SmokeChange::Painted(MaskChange::between(&old, &smoke.area, region).unwrap());
        change.apply(level, true);
        assert!(level.smoke.as_ref().unwrap().is_empty());
        change.apply(level, false);
        assert!(!level.smoke.as_ref().unwrap().is_empty());

        // A look changes what it's made of, not where it is or how it blows.
        let before = Smoke {
            everywhere: 0.25,
            wind: 200.0,
            seed: 7,
            offset: Vec2::new(1.0, -2.0),
            ..level.smoke.clone().unwrap()
        };
        let fog = Style::ALL.iter().find(|s| s.name == "Fog").unwrap();
        let after = fog.apply(before.clone());
        assert!(fog.matches(&after) && !Style::SMOKE.matches(&after));
        assert_eq!(Style::SMOKE.apply(after), before);
    }

    #[test]
    fn looks_can_be_told_apart() {
        for (i, a) in Style::ALL.iter().enumerate() {
            for b in &Style::ALL[i + 1..] {
                assert_ne!(a.name, b.name);
                assert_ne!(a.color, b.color, "{} and {}", a.name, b.name);
            }
        }
    }

    #[test]
    fn it_can_cover_the_whole_map_without_being_painted() {
        let mut smoke = Smoke::new(&Document::new(4, 4).grid);
        assert!(smoke.is_empty());
        smoke.everywhere = 0.1;
        assert!(!smoke.is_empty());
    }

    #[test]
    fn it_blows_where_the_bearing_says() {
        let to = |wind| {
            Smoke {
                wind,
                ..Smoke::default()
            }
            .blows()
        };
        assert!(to(0.0).abs_diff_eq(Vec2::new(0.0, -1.0), 1e-6));
        assert!(to(90.0).abs_diff_eq(Vec2::new(1.0, 0.0), 1e-6));
    }

    #[test]
    fn maps_keep_it_and_older_ones_have_none() {
        let mut doc = Document::new(4, 4);
        let saved = serde_json::to_string(&doc.levels[0]).unwrap();
        assert!(!saved.contains("smoke"), "only written when there is some");
        let level: Level = serde_json::from_str(&saved).unwrap();
        assert_eq!(level.smoke, None);

        let mut smoke = Smoke::new(&doc.grid);
        smoke.everywhere = 0.5;
        smoke.area.data[3] = 90;
        doc.levels[0].smoke = Some(smoke.clone());
        let saved = serde_json::to_string(&doc.levels[0]).unwrap();
        let level: Level = serde_json::from_str(&saved).unwrap();
        assert_eq!(level.smoke, Some(smoke));
    }
}
