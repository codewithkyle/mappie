//! The set of asset packs available to the editor: Dungeondraft's built-in
//! assets plus any `.dungeondraft_pack` files, indexed by `res://` path.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use dd_format::{Pck, texture};
use image::RgbaImage;
use serde::Deserialize;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Format(#[from] dd_format::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("asset not found: {0}")]
    NotFound(String),
}

/// Contents of a pack's `pack.json`.
#[derive(Debug, Clone, Deserialize)]
pub struct PackMeta {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub custom_color_overrides: Option<RecolorOverrides>,
}

/// A pack's own rule for which pixels an object's custom color replaces.
#[derive(Debug, Clone, Copy, Deserialize)]
pub struct RecolorOverrides {
    #[serde(default)]
    pub enabled: bool,
    #[serde(flatten)]
    pub rule: RecolorRule,
}

/// Which pixels an object's custom color applies to: reddish ones, judged in
/// sRGB. A pixel qualifies when its red exceeds both green and blue by at
/// least `min_redness`, its saturation is at least `min_saturation`, and its
/// hue is within `red_tolerance` (in turns) of pure red.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
pub struct RecolorRule {
    pub min_redness: f32,
    pub min_saturation: f32,
    pub red_tolerance: f32,
}

impl Default for RecolorRule {
    /// What packs without their own rule get (the values Dungeondraft writes
    /// into new packs' `pack.json`).
    fn default() -> Self {
        Self {
            min_redness: 0.1,
            min_saturation: 0.0,
            red_tolerance: 0.04,
        }
    }
}

pub struct Pack {
    pub pck: Pck,
    /// `None` for Dungeondraft's built-in assets.
    pub meta: Option<PackMeta>,
}

impl Pack {
    pub fn name(&self) -> &str {
        self.meta
            .as_ref()
            .map_or("Dungeondraft (built-in)", |m| m.name.as_str())
    }
}

#[derive(Default)]
pub struct AssetLibrary {
    packs: Vec<Pack>,
    /// Logical texture path -> index into `packs`.
    textures: HashMap<String, usize>,
}

impl AssetLibrary {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds `Dungeondraft.pck` or a `.dungeondraft_pack`. When two packs
    /// provide the same path, the first one added wins.
    pub fn add_pack(&mut self, path: impl AsRef<Path>) -> Result<&Pack, Error> {
        let pck = Pck::open(path)?;
        let meta = read_meta(&pck);
        let idx = self.packs.len();
        for tex in texture::texture_paths(&pck) {
            self.textures.entry(tex.to_owned()).or_insert(idx);
        }
        self.packs.push(Pack { pck, meta });
        Ok(&self.packs[idx])
    }

    /// Adds every `.dungeondraft_pack` in `dir` (not recursive). Packs that
    /// fail to open are returned rather than aborting the whole scan.
    pub fn add_pack_dir(&mut self, dir: impl AsRef<Path>) -> Result<Vec<(PathBuf, Error)>, Error> {
        let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|e| e == "dungeondraft_pack"))
            .collect();
        paths.sort();
        let mut failures = Vec::new();
        for path in paths {
            if let Err(e) = self.add_pack(&path) {
                failures.push((path, e));
            }
        }
        Ok(failures)
    }

    pub fn packs(&self) -> &[Pack] {
        &self.packs
    }

    pub fn texture_count(&self) -> usize {
        self.textures.len()
    }

    pub fn contains(&self, path: &str) -> bool {
        self.textures.contains_key(path)
    }

    /// Every texture path with the pack providing it, in no particular order.
    pub fn textures(&self) -> impl Iterator<Item = (&str, &Pack)> {
        self.textures
            .iter()
            .map(|(path, &idx)| (path.as_str(), &self.packs[idx]))
    }

    /// The custom-color rule for the pack providing `path`.
    pub fn recolor_rule(&self, path: &str) -> RecolorRule {
        self.textures
            .get(path)
            .and_then(|&idx| self.packs[idx].meta.as_ref()?.custom_color_overrides)
            .filter(|o| o.enabled)
            .map_or_else(RecolorRule::default, |o| o.rule)
    }

    /// Loads and decodes a texture. Safe to call from many threads at once.
    pub fn load_image(&self, path: &str) -> Result<RgbaImage, Error> {
        let &idx = self
            .textures
            .get(path)
            .ok_or_else(|| Error::NotFound(path.to_owned()))?;
        Ok(texture::load(&self.packs[idx].pck, path)?)
    }
}

/// Asset packs keep their metadata at `res://packs/<id>/pack.json`.
fn read_meta(pck: &Pck) -> Option<PackMeta> {
    let entry = pck.entries().iter().find(|e| {
        e.path
            .strip_prefix("res://packs/")
            .and_then(|rest| rest.split_once('/'))
            .is_some_and(|(_, file)| file == "pack.json")
    })?;
    let bytes = pck.read_entry(entry).ok()?;
    serde_json::from_slice(&bytes).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn samples() -> Option<PathBuf> {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../samples");
        dir.is_dir().then_some(dir)
    }

    #[test]
    fn loads_sample_packs() {
        let Some(dir) = samples() else { return };
        let mut lib = AssetLibrary::new();
        let failures = lib.add_pack_dir(&dir).unwrap();
        assert!(failures.is_empty(), "{failures:?}");
        for pack in lib.packs() {
            let meta = pack.meta.as_ref().expect("asset packs have pack.json");
            assert!(!meta.id.is_empty());
        }
        let fa = "res://packs/FA35OB01/textures/objects/Overlays_and_Effects/Magic/Magic_Circles/MagicCircle_Arcane_Colorable_A_2x2.png";
        if lib.contains(fa) {
            assert_eq!(lib.recolor_rule(fa).min_saturation, 1.0);
        }
        assert_eq!(
            lib.recolor_rule("res://missing.png"),
            RecolorRule::default()
        );
        let bb = lib
            .packs()
            .iter()
            .find(|p| p.name() == "BB 118 Basic City Assets");
        if bb.is_some() {
            let img = lib
                .load_image("res://packs/xyMU0adZ/textures/terrain/BB_Grass_terrain.png")
                .unwrap();
            assert!(img.width() > 0);
        }
        assert!(matches!(
            lib.load_image("res://nope.png"),
            Err(Error::NotFound(_))
        ));
    }
}
