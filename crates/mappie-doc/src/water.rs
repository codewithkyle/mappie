//! Water: painting it, undoing that, and ready-made looks for it.

use serde::{Deserialize, Serialize};

use crate::area::{Mask, MaskChange};
use crate::{Color, Grid, Level, Water};

/// A ready-made look for water: its colours.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Style {
    pub name: &'static str,
    pub deep: Color,
    pub shallow: Color,
    pub wet: Color,
    pub foam: Color,
}

impl Style {
    pub const POND: Style = Style {
        name: "Pond",
        deep: Color::rgba(22, 74, 96, 225),
        shallow: Color::rgba(56, 150, 182, 120),
        wet: Color::rgba(18, 14, 8, 95),
        foam: Color::rgba(232, 244, 240, 170),
    };

    pub const ALL: [Style; 6] = [
        Style::POND,
        Style {
            name: "Deep lake",
            deep: Color::rgba(10, 40, 78, 240),
            shallow: Color::rgba(48, 108, 148, 130),
            wet: Color::rgba(14, 12, 10, 100),
            foam: Color::rgba(225, 236, 245, 150),
        },
        Style {
            name: "Tropical",
            deep: Color::rgba(6, 88, 132, 220),
            shallow: Color::rgba(72, 206, 196, 85),
            wet: Color::rgba(40, 30, 10, 70),
            foam: Color::rgba(255, 255, 255, 200),
        },
        Style {
            name: "Swamp",
            deep: Color::rgba(38, 50, 26, 242),
            shallow: Color::rgba(90, 100, 50, 175),
            wet: Color::rgba(24, 20, 8, 115),
            foam: Color::rgba(168, 178, 120, 120),
        },
        Style {
            name: "Sewer",
            deep: Color::rgba(44, 46, 28, 246),
            shallow: Color::rgba(98, 98, 58, 195),
            wet: Color::rgba(20, 18, 10, 120),
            foam: Color::rgba(150, 148, 108, 140),
        },
        Style {
            name: "Icy",
            deep: Color::rgba(56, 108, 140, 205),
            shallow: Color::rgba(172, 216, 232, 115),
            wet: Color::rgba(30, 40, 50, 70),
            foam: Color::rgba(255, 255, 255, 210),
        },
    ];

    /// `water` with this style's colours.
    pub fn apply(&self, water: Water) -> Water {
        Water {
            deep_color: self.deep,
            shallow_color: self.shallow,
            wet_color: self.wet,
            foam_color: self.foam,
            ..water
        }
    }

    /// Whether `water` has this style's colours.
    pub fn matches(&self, water: &Water) -> bool {
        water.deep_color == self.deep
            && water.shallow_color == self.shallow
            && water.wet_color == self.wet
            && water.foam_color == self.foam
    }
}

/// How water plays with light, on every level of a map. The water's own
/// ripples set how much of it there is: still water does none of this.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WaterEffects {
    /// How much ripples bend what's seen through them, 0..1.
    pub refraction: f32,
    /// How strongly they gather light into bright lines on the bottom,
    /// 0..1.
    pub caustics: f32,
    /// How wide the lines' meshes are, in cells.
    pub caustic_size: f32,
    /// How brightly they glint where they mirror a light, 0..1.
    pub glints: f32,
}

impl Default for WaterEffects {
    fn default() -> Self {
        Self {
            refraction: 0.5,
            caustics: 0.5,
            caustic_size: 1.0,
            glints: 0.5,
        }
    }
}

impl WaterEffects {
    pub fn is_off(&self) -> bool {
        self.refraction <= 0.0 && self.caustics <= 0.0 && self.glints <= 0.0
    }
}

impl Water {
    /// Water over `grid` with nothing painted yet.
    pub fn new(grid: &Grid) -> Self {
        Self {
            area: Mask::new(grid),
            ..Self::default()
        }
    }

    /// Whether there's any water to draw.
    pub fn is_empty(&self) -> bool {
        self.area.is_blank()
    }

    /// Makes the mask fit `grid`, starting it empty if it doesn't.
    pub fn fit(&mut self, grid: &Grid) {
        if !self.area.fits(grid) {
            self.area = Mask::new(grid);
        }
    }
}

/// A change to a level's water, for undo.
// Few are kept, so their size doesn't matter.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone)]
pub enum WaterChange {
    /// Its settings changed, or it came or went, so keep all of it.
    Replaced {
        before: Option<Water>,
        after: Option<Water>,
    },
    /// A stroke or fill, keeping only the samples it reached.
    Painted(MaskChange),
}

impl WaterChange {
    pub(crate) fn apply(&self, level: &mut Level, undo: bool) {
        match self {
            Self::Replaced { before, after } => {
                level.water = if undo { before } else { after }.clone();
            }
            Self::Painted(change) => {
                if let Some(water) = &mut level.water {
                    change.apply(&mut water.area, undo);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use glam::Vec2;

    use super::*;
    use crate::CELL_SIZE;

    #[test]
    fn painting_undoes_and_styles_apply() {
        let g = Grid {
            cell_size: CELL_SIZE,
            width: 4,
            height: 4,
            color: Color::BLACK,
            texture: None,
        };
        let mut level = Level {
            water: Some(Water::new(&g)),
            ..Level::default()
        };
        let water = level.water.as_mut().unwrap();
        assert!(Style::POND.matches(water));
        let old = water.area.clone();
        let square = vec![Vec2::ZERO, Vec2::new(512.0, 0.0), Vec2::new(512.0, 512.0)];
        let region = water.area.fill(&[square], true, CELL_SIZE).unwrap();
        let change = WaterChange::Painted(MaskChange::between(&old, &water.area, region).unwrap());
        change.apply(&mut level, true);
        assert!(level.water.as_ref().unwrap().is_empty());
        change.apply(&mut level, false);
        assert!(!level.water.as_ref().unwrap().is_empty());

        let swamp = Style::ALL[3];
        let water = swamp.apply(level.water.clone().unwrap());
        assert!(swamp.matches(&water) && !Style::POND.matches(&water));
        assert_eq!(water.area, level.water.unwrap().area);
    }
}
