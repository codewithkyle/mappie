//! What Mappie remembers between runs: where the assets are and which maps
//! were open lately.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// How many maps the recent list holds.
const RECENT_KEPT: usize = 10;

#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Where Dungeondraft's own assets were set up before they became a pack
    /// like any other. Only read, to move them to `packs`.
    #[serde(skip_serializing)]
    pub dungeondraft: Option<PathBuf>,
    /// Folders of packs and single pack files.
    pub packs: Vec<PathBuf>,
    /// The ids of the packs that have been turned on. Packs start off.
    pub turned_on: Vec<String>,
    /// Maps opened or saved lately, latest first.
    pub recent: Vec<PathBuf>,
    /// Where prefabs are kept, if not in the usual place
    /// ([`Settings::default_prefab_folder`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prefab_folder: Option<PathBuf>,
    /// Water's ripples move, smoke and clouds drift and objects wiggle. Off, the map is
    /// only redrawn when something changes.
    pub moving_water: bool,
    /// The level below the one being edited doesn't show faintly.
    pub hide_below: bool,
    /// The export dialog's choices last time.
    pub export: crate::export::Settings,
    /// Which AI the assistant uses. Its key is never kept here
    /// ([`crate::keys`]).
    pub assistant: crate::assistant_setup::Choice,
    /// How big the asset browsers' cells are, if they've been resized.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cell_size: Option<f32>,
    /// The groups of settings (on the Global page and in the tools' and
    /// selection's properties) that have been opened or closed by hand, by
    /// title, and which way each was left.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub groups: BTreeMap<String, bool>,
}

impl Settings {
    /// Makes Dungeondraft's own assets, if they were set up the old way, a
    /// pack that's turned on, so they stay as they were. True if anything
    /// changed.
    pub fn move_dungeondraft_to_packs(&mut self) -> bool {
        let Some(path) = self.dungeondraft.take() else {
            return false;
        };
        let full = absolute(&path);
        if !self.packs.iter().any(|p| absolute(p) == full) {
            self.packs.push(full);
        }
        // It has no pack.json, so it goes by its file name, as in the list.
        if let Some(id) = path.file_stem().map(|s| s.to_string_lossy().into_owned())
            && !self.turned_on.contains(&id)
        {
            self.turned_on.push(id);
            self.turned_on.sort();
        }
        true
    }

    /// Where settings are kept. Tests never touch the real ones.
    pub fn default_path() -> Option<PathBuf> {
        if cfg!(test) {
            return None;
        }
        if cfg!(windows) {
            return Some(PathBuf::from(std::env::var_os("APPDATA")?).join("mappie/settings.json"));
        }
        let config = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|dir| !dir.is_empty())
            .map(PathBuf::from)
            .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".config")))?;
        Some(config.join("mappie/settings.json"))
    }

    /// Where prefabs are kept unless another folder is chosen: Mappie's data
    /// folder (`~/.local/share/mappie/prefabs`, honouring `$XDG_DATA_HOME`,
    /// or `%APPDATA%\mappie\prefabs` on Windows). Tests never touch it.
    pub fn default_prefab_folder() -> Option<PathBuf> {
        if cfg!(test) {
            return None;
        }
        if cfg!(windows) {
            return Some(PathBuf::from(std::env::var_os("APPDATA")?).join("mappie/prefabs"));
        }
        let data = std::env::var_os("XDG_DATA_HOME")
            .filter(|dir| !dir.is_empty())
            .map(PathBuf::from)
            .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".local/share")))?;
        Some(data.join("mappie/prefabs"))
    }

    /// Where prefabs are kept.
    pub fn prefabs(&self) -> Option<PathBuf> {
        self.prefab_folder
            .clone()
            .or_else(Self::default_prefab_folder)
    }

    /// Reads `path`. It not being there yet is fine: nothing's been saved.
    pub fn load(path: &Path) -> Result<Self, String> {
        let bytes = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// Writes them so that a crash never leaves half a file.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        mappie_doc::write_atomically(path, &serde_json::to_vec_pretty(self)?)
    }

    /// Puts `path` at the top of the recent list.
    pub fn add_recent(&mut self, path: &Path) {
        let path = absolute(path);
        self.recent.retain(|p| *p != path);
        self.recent.insert(0, path);
        self.recent.truncate(RECENT_KEPT);
    }

    pub fn forget_recent(&mut self, path: &Path) {
        let path = absolute(path);
        self.recent.retain(|p| *p != path);
    }
}

/// `path` the same way however it was reached, where that can be found out.
pub fn absolute(path: &Path) -> PathBuf {
    path.canonicalize()
        .or_else(|_| std::path::absolute(path))
        .unwrap_or_else(|_| path.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recent_maps_are_latest_first_without_repeats() {
        let mut settings = Settings::default();
        for i in 0..14 {
            settings.add_recent(Path::new(&format!("/maps/{i}.mappie")));
        }
        assert_eq!(settings.recent.len(), RECENT_KEPT);
        assert_eq!(settings.recent[0], Path::new("/maps/13.mappie"));

        settings.add_recent(Path::new("/maps/8.mappie"));
        assert_eq!(settings.recent[0], Path::new("/maps/8.mappie"));
        assert_eq!(settings.recent.len(), RECENT_KEPT);

        settings.forget_recent(Path::new("/maps/8.mappie"));
        assert!(!settings.recent.contains(&PathBuf::from("/maps/8.mappie")));
    }

    #[test]
    fn dungeondraft_set_up_the_old_way_becomes_a_pack_thats_on() {
        let mut settings: Settings = serde_json::from_str(
            r#"{"dungeondraft": "/opt/dd/Dungeondraft.pck", "packs": ["/packs"], "turned_on": ["ABC"]}"#,
        )
        .unwrap();
        assert!(settings.move_dungeondraft_to_packs());
        assert_eq!(settings.dungeondraft, None);
        assert_eq!(
            settings.packs,
            [PathBuf::from("/packs"), "/opt/dd/Dungeondraft.pck".into()]
        );
        assert_eq!(settings.turned_on, ["ABC", "Dungeondraft"]);
        assert!(!settings.move_dungeondraft_to_packs());
        let saved = serde_json::to_string(&settings).unwrap();
        assert!(!saved.contains("\"dungeondraft\""), "{saved}");
    }

    #[test]
    fn settings_come_back_as_they_were_saved() {
        let dir = std::env::temp_dir().join(format!("mappie-settings-{}", std::process::id()));
        let path = dir.join("nested/settings.json");
        assert_eq!(Settings::load(&path), Ok(Settings::default()));

        let settings = Settings {
            dungeondraft: None,
            packs: vec!["/packs".into()],
            turned_on: vec!["ABC123".into()],
            recent: vec!["/maps/a.mappie".into()],
            prefab_folder: Some("/prefabs".into()),
            moving_water: true,
            hide_below: true,
            export: crate::export::Settings {
                pixels_per_cell: 70,
                format: crate::export::Format::Vtt,
                tabletop: crate::export::Tabletop {
                    vision_only_as_walls: false,
                    ..Default::default()
                },
                ..Default::default()
            },
            assistant: crate::assistant_setup::Choice {
                maker: Some(crate::keys::Maker::Ollama),
                claude: "claude-opus-5-5".into(),
                gpt: "gpt-6-luna".into(),
                ollama: "gemma4:26b".into(),
                address: "192.168.1.50".into(),
            },
            cell_size: Some(96.0),
            groups: [("Bloom".to_owned(), true), ("Lighting".to_owned(), false)].into(),
        };
        settings.save(&path).unwrap();
        assert_eq!(Settings::load(&path), Ok(settings));

        std::fs::write(&path, "not json").unwrap();
        assert!(Settings::load(&path).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
