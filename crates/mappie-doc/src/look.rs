//! How a lit level is finished for display and export: exposure, colour
//! grading and bloom, the touches usually added afterwards in a photo
//! editor. They only apply with lighting on; unlit, the map shows as drawn.

use serde::{Deserialize, Serialize};

use crate::{Color, ElementId};

/// A level's finishing touches. The default changes nothing.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Look {
    /// Brightness in stops: +1 doubles it, −1 halves it.
    pub exposure: f32,
    /// 1 as lit; more deepens shadows and brightens lit parts.
    pub contrast: f32,
    /// 1 as lit, 0 grey, 2 twice as vivid.
    pub saturation: f32,
    /// −1 (cool, blue) to 1 (warm, orange); 0 as lit.
    pub warmth: f32,
    /// A colour the darker parts take on; white for none.
    pub shadow_tint: Color,
    /// A colour the brighter parts take on; white for none.
    pub light_tint: Color,
    /// How much light brighter than the threshold spills around it: 0 for
    /// none, 1 for all of it.
    pub bloom: f32,
    /// How far it spills, in cells.
    pub bloom_size: f32,
    /// How bright something must be to bloom: 1 is as bright as the
    /// map's art in full light.
    pub bloom_threshold: f32,
    /// The map's [`Lut`](crate::Lut) its colours go through last of all.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lut: Option<ElementId>,
    /// How much of what the LUT does shows: 0 for none, 1 for all of it.
    pub lut_strength: f32,
}

impl Default for Look {
    fn default() -> Self {
        Self {
            exposure: 0.0,
            contrast: 1.0,
            saturation: 1.0,
            warmth: 0.0,
            shadow_tint: Color::WHITE,
            light_tint: Color::WHITE,
            bloom: 0.0,
            bloom_size: 1.5,
            bloom_threshold: 0.9,
            lut: None,
            lut_strength: 1.0,
        }
    }
}

impl Look {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// What a new map's levels start with: a gentle bloom, so lights and
    /// glowing things shine.
    pub fn new_map() -> Self {
        Self {
            bloom: 0.3,
            ..Self::default()
        }
    }

    /// Starts over from `preset`. The LUT stays, as presets have none.
    pub fn start_from(&mut self, preset: Preset) {
        *self = Self {
            lut: self.lut,
            lut_strength: self.lut_strength,
            ..preset.look()
        };
    }

    pub fn has_bloom(&self) -> bool {
        self.bloom > 0.0 && self.bloom_size > 0.0
    }
}

/// Starting points for a level's look, chosen from a list and then
/// adjusted one by one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Preset {
    Neutral,
    /// Firelit rooms: warm, a little richer, and glowing.
    Warm,
    /// Crypts and caves: cool, muted and hard.
    Cold,
    /// Night: deep darks with a little blue, and lights that shine.
    Night,
    /// Late afternoon: golden light and warm shade.
    Golden,
    /// Rich colour and contrast.
    Vivid,
}

impl Preset {
    pub const ALL: [Preset; 6] = [
        Preset::Neutral,
        Preset::Warm,
        Preset::Cold,
        Preset::Night,
        Preset::Golden,
        Preset::Vivid,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Neutral => "Neutral",
            Self::Warm => "Warm interior",
            Self::Cold => "Cold crypt",
            Self::Night => "Night",
            Self::Golden => "Golden",
            Self::Vivid => "Vivid",
        }
    }

    pub fn look(self) -> Look {
        let rgb = |r, g, b| Color::rgba(r, g, b, 255);
        let base = Look::new_map();
        match self {
            Self::Neutral => Look::default(),
            Self::Warm => Look {
                contrast: 1.1,
                saturation: 1.1,
                warmth: 0.3,
                shadow_tint: rgb(255, 220, 190),
                bloom: 0.45,
                bloom_size: 1.5,
                bloom_threshold: 0.8,
                ..base
            },
            Self::Cold => Look {
                contrast: 1.15,
                saturation: 0.75,
                warmth: -0.35,
                shadow_tint: rgb(190, 210, 255),
                bloom: 0.25,
                ..base
            },
            Self::Night => Look {
                exposure: 0.2,
                contrast: 1.1,
                shadow_tint: rgb(200, 215, 255),
                bloom: 0.6,
                bloom_size: 2.0,
                bloom_threshold: 0.3,
                ..base
            },
            Self::Golden => Look {
                contrast: 1.05,
                saturation: 1.15,
                warmth: 0.5,
                light_tint: rgb(255, 235, 200),
                shadow_tint: rgb(220, 205, 255),
                bloom: 0.35,
                ..base
            },
            Self::Vivid => Look {
                contrast: 1.15,
                saturation: 1.3,
                bloom: 0.25,
                ..base
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_changes_nothing_and_presets_differ() {
        let look = Look::default();
        assert!(look.is_default() && !look.has_bloom());
        assert!(Look::new_map().has_bloom());
        for (i, a) in Preset::ALL.iter().enumerate() {
            for b in &Preset::ALL[i + 1..] {
                assert_ne!(a.look(), b.look(), "{} vs {}", a.name(), b.name());
            }
        }
    }

    #[test]
    fn looks_are_saved_only_when_set() {
        let mut level = crate::Level::default();
        let saved = serde_json::to_value(&level).unwrap();
        assert!(saved.get("look").is_none());
        level.look = Preset::Night.look();
        let saved = serde_json::to_string(&level).unwrap();
        let back: crate::Level = serde_json::from_str(&saved).unwrap();
        assert_eq!(back.look, Preset::Night.look());
    }
}
