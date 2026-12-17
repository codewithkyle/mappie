//! The tools: the one place each is listed, and what every one of them has
//! to answer.
//!
//! A new tool is added in three steps, and leaving any of them out doesn't
//! compile:
//! 1. its name in [`tools!`] below, where it's wanted on the rail;
//! 2. what the rail says about it, in [`Tool::info`];
//! 3. its state as a field of [`App`], which implements [`ToolState`], in
//!    [`App::tool_state`] and [`App::tool_state_mut`].
//!
//! After that the compiler asks for what it draws: on the map, in the asset
//! column, in its options, and its hint (`match self.tool` in `app.rs` and
//! `panels.rs`).

use glam::Vec2;
use mappie_assets::AssetLibrary;
use mappie_doc::edit::{Element, ElementRef};

use crate::app::App;
use crate::select::MoreOf;
use crate::theme::icon;

/// Declares [`Tool`] and [`Tool::ALL`] together, so there's no listing one
/// without the other.
macro_rules! tools {
    ($($name:ident),* $(,)?) => {
        /// What the primary button does on the map.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub(crate) enum Tool {
            $($name),*
        }

        impl Tool {
            /// Every tool, in the rail's order.
            pub(crate) const ALL: &'static [Tool] = &[$(Tool::$name),*];
        }
    };
}

tools!(
    Select, Room, Pattern, Wall, Door, Path, Object, Prefab, Light, Terrain, Cave, Water, Roof,
    Smoke,
);

/// A tool as the rail and shortcuts offer it.
pub(crate) struct ToolInfo {
    pub name: &'static str,
    /// The key that switches to it.
    pub key: &'static str,
    pub glyph: &'static str,
    pub about: &'static str,
    /// Whether it places or paints something chosen from the asset column.
    pub assets: bool,
}

impl Tool {
    pub(crate) const fn info(self) -> ToolInfo {
        let (name, key, glyph, about, assets) = match self {
            Tool::Select => (
                "Select",
                "V",
                icon::CURSOR,
                "Select, move and change what's on the map",
                false,
            ),
            Tool::Room => (
                "Room",
                "B",
                icon::HOUSE_LINE,
                "Draw rooms with floors and walls",
                true,
            ),
            Tool::Pattern => (
                "Pattern",
                "A",
                icon::CHECKERBOARD,
                "Fill any shape with floor tiles, apart from rooms",
                true,
            ),
            Tool::Wall => (
                "Wall",
                "W",
                icon::WALL,
                "Draw walls that aren't part of a room",
                true,
            ),
            Tool::Door => (
                "Portal",
                "D",
                icon::DOOR,
                "Set doors and windows into walls",
                true,
            ),
            Tool::Path => (
                "Path",
                "P",
                icon::PATH,
                "Draw cliffs, fences, roads and more along a line",
                true,
            ),
            Tool::Object => (
                "Object",
                "O",
                icon::ARMCHAIR,
                "Place and scatter objects",
                true,
            ),
            Tool::Prefab => (
                "Prefab",
                "K",
                icon::PUZZLE_PIECE,
                "Place pieces saved from maps: furnished rooms, campfires, anything",
                true,
            ),
            Tool::Light => ("Light", "L", icon::LIGHTBULB, "Place lights", true),
            Tool::Terrain => ("Terrain", "T", icon::PAINT_BRUSH, "Paint the ground", true),
            Tool::Cave => (
                "Cave",
                "C",
                icon::MOUNTAINS,
                "Paint caves: a floor with rock walls along its edge",
                true,
            ),
            Tool::Water => (
                "Water",
                "H",
                icon::WAVES,
                "Paint water: deep in the middle, shallow at the shore",
                true,
            ),
            Tool::Roof => (
                "Roof",
                "U",
                icon::UMBRELLA_SIMPLE,
                "Cover a porch from the sun and sky, or cut a skylight into a roof",
                false,
            ),
            Tool::Smoke => (
                "Smoke",
                "S",
                icon::CLOUD_FOG,
                "Paint smoke, fog, haze or dust, or cover the whole map in it",
                true,
            ),
        };
        ToolInfo {
            name,
            key,
            glyph,
            about,
            assets,
        }
    }

    /// The keys that switch tools, in the rail's order, for the shortcuts
    /// window.
    pub(crate) fn keys() -> String {
        let keys: Vec<&str> = Tool::ALL.iter().map(|t| t.info().key).collect();
        keys.join(" ")
    }
}

/// What the app has to be able to ask of every tool, whichever is in use.
/// None of these has a default, so that a new tool says what it does about
/// each: one that changes the map as it goes and didn't say so would let
/// undo, saving or a change of level run in the middle of its work.
pub(crate) trait ToolState {
    /// Whether it's partway through changing the map: it has already put
    /// something in the map that isn't an undo step yet (a stroke being
    /// painted, a drag moving things). Undo, saving, opening, and switching
    /// tool or level all wait for it. A shape that's only being drawn, with
    /// nothing in the map yet, doesn't count.
    fn is_changing_map(&self) -> bool;

    /// Puts away what's half drawn and not in the map yet (a shape with
    /// some of its corners placed, a drag that's begun), which would
    /// otherwise finish itself the next time the tool is used.
    fn cancel_drawing(&mut self);

    /// Lets go of anything that refers to the level that was showing, which
    /// has been replaced or is no longer the one shown.
    fn forget_level(&mut self);

    /// The asset packs changed; what was chosen may be gone.
    fn assets_changed(&mut self, assets: &AssetLibrary);
}

impl App {
    fn tool_state(&self, tool: Tool) -> &dyn ToolState {
        match tool {
            Tool::Select => &self.select,
            Tool::Room => &self.room,
            Tool::Pattern => &self.patterns,
            Tool::Wall => &self.walls,
            Tool::Door => &self.doors,
            Tool::Path => &self.paths,
            Tool::Object => &self.objects,
            Tool::Prefab => &self.prefabs,
            Tool::Light => &self.lights,
            Tool::Terrain => &self.terrain,
            Tool::Cave => &self.caves,
            Tool::Water => &self.water,
            Tool::Roof => &self.roofs,
            Tool::Smoke => &self.smoke,
        }
    }

    fn tool_state_mut(&mut self, tool: Tool) -> &mut dyn ToolState {
        match tool {
            Tool::Select => &mut self.select,
            Tool::Room => &mut self.room,
            Tool::Pattern => &mut self.patterns,
            Tool::Wall => &mut self.walls,
            Tool::Door => &mut self.doors,
            Tool::Path => &mut self.paths,
            Tool::Object => &mut self.objects,
            Tool::Prefab => &mut self.prefabs,
            Tool::Light => &mut self.lights,
            Tool::Terrain => &mut self.terrain,
            Tool::Cave => &mut self.caves,
            Tool::Water => &mut self.water,
            Tool::Roof => &mut self.roofs,
            Tool::Smoke => &mut self.smoke,
        }
    }

    /// A tool is partway through something that undo or switching tools
    /// would disturb, or the assistant is at work on the map.
    pub(crate) fn is_busy(&self) -> bool {
        self.assistant.is_working()
            || Tool::ALL
                .iter()
                .any(|&tool| self.tool_state(tool).is_changing_map())
    }

    /// Abandons whatever a drawing tool is partway through: a shape with
    /// some of its corners placed, a drag that's begun. Left alone, it
    /// would finish itself the next time its tool is used.
    pub(crate) fn cancel_drawing(&mut self) {
        for &tool in Tool::ALL {
            self.tool_state_mut(tool).cancel_drawing();
        }
    }

    /// Every tool lets go of the level that was showing.
    pub(crate) fn forget_level(&mut self) {
        for &tool in Tool::ALL {
            let state = self.tool_state_mut(tool);
            state.cancel_drawing();
            state.forget_level();
        }
    }

    /// Switches to the tool that makes more of what was Alt+clicked with the
    /// Select tool, set as that was made.
    pub(crate) fn make_more(&mut self, of: MoreOf) {
        match of {
            MoreOf::Element(r) => self.make_more_like(r),
            MoreOf::Ground(p) => self.paint_more(p),
        }
    }

    fn make_more_like(&mut self, r: ElementRef) {
        let Some(open) = &mut self.doc else { return };
        let level = &open.doc.levels[self.level];
        let Some(e) = level.element(r) else { return };
        let tool = match &e {
            Element::Tiles(t) => {
                self.room.match_to(level, t, &self.assets);
                Tool::Room
            }
            Element::Pattern(p) => {
                self.patterns.match_to(p, &self.assets);
                Tool::Pattern
            }
            Element::Wall(w) => {
                self.walls.match_to(w, &self.assets);
                Tool::Wall
            }
            Element::Portal(p) => {
                self.doors.match_to(level, p);
                Tool::Door
            }
            Element::Path(p) => {
                self.paths.match_to(p);
                Tool::Path
            }
            Element::Object(o) => {
                self.objects.match_to(o);
                Tool::Object
            }
            Element::Light(l) => {
                self.lights.match_to(l);
                Tool::Light
            }
            Element::Roof(r) => {
                self.roofs.match_to(r);
                Tool::Roof
            }
        };
        // Properties is then only about what's made next.
        open.selection.clear();
        self.set_tool(tool);
    }

    /// The same for what's painted at `p`, topmost first. All but terrain
    /// have one look for the whole level, which their tools show already.
    fn paint_more(&mut self, p: Vec2) {
        let Some(open) = &mut self.doc else { return };
        let level = &open.doc.levels[self.level];
        let cell = open.doc.grid.cell_size;
        let tool = if level
            .smoke
            .as_ref()
            .is_some_and(|s| s.area.contains(p, cell))
        {
            self.smoke.mode = crate::smoke::Mode::Paint;
            Tool::Smoke
        } else if level
            .water
            .as_ref()
            .is_some_and(|w| w.area.contains(p, cell))
        {
            self.water.mode = crate::water::Mode::Paint;
            Tool::Water
        } else if level
            .cave
            .as_ref()
            .is_some_and(|c| c.area.contains(p, cell))
        {
            self.caves.mode = crate::caves::Mode::Paint;
            Tool::Cave
        } else {
            let terrain = level.terrain.as_ref().filter(|t| t.enabled);
            let Some(slot) = terrain.and_then(|t| t.strongest_slot(&open.doc.grid, p)) else {
                return;
            };
            self.terrain.match_to(slot);
            Tool::Terrain
        };
        open.selection.clear();
        self.set_tool(tool);
    }

    /// Tells every tool the asset packs changed.
    pub(crate) fn tools_assets_changed(&mut self) {
        let assets = self.assets.clone();
        for &tool in Tool::ALL {
            self.tool_state_mut(tool).assets_changed(&assets);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::Key;

    #[test]
    fn every_tool_has_a_key_and_a_name_of_its_own() {
        let mut keys = std::collections::BTreeSet::new();
        let mut names = std::collections::BTreeSet::new();
        for tool in Tool::ALL {
            let info = tool.info();
            assert!(Key::from_name(info.key).is_some(), "{tool:?}: {}", info.key);
            assert!(keys.insert(info.key), "{tool:?} shares {}", info.key);
            assert!(names.insert(info.name), "{tool:?} shares its name");
        }
        // G shows the grid, and Q, R and F belong to the tools themselves.
        for taken in ["G", "Q", "R", "F"] {
            assert!(!keys.contains(taken), "{taken} is taken");
        }
    }
}
