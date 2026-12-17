//! The set of asset packs available to the editor: Dungeondraft's built-in
//! assets plus any `.dungeondraft_pack` files, indexed by `res://` path.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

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
#[serde(default)]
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
    /// [`AssetLibrary::tags`], once asked for: the tag files run to tens
    /// of megabytes, and every browser wants them.
    tags: OnceLock<Vec<(String, Vec<String>)>>,
    /// The assets tagged as taking a colour, once asked for.
    colorable: OnceLock<HashSet<String>>,
    /// What packs say of their walls' and floors' colours, once asked for.
    surfaces: OnceLock<HashMap<String, Surface>>,
}

/// What a pack's `data` folder says of one of its walls or floors.
#[derive(Debug, Clone, Copy)]
struct Surface {
    /// The colour it has until another is chosen.
    color: [u8; 3],
    /// Its art is red where the colour goes.
    recolors: bool,
}

/// The tag packs give to objects that take a colour.
const COLORABLE: &str = "Colorable";

impl AssetLibrary {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds `Dungeondraft.pck` or a `.dungeondraft_pack`. When two packs
    /// provide the same path, the first one added wins, and a second copy
    /// of a pack (the same id) is left out.
    pub fn add_pack(&mut self, path: impl AsRef<Path>) -> Result<&Pack, Error> {
        let pck = Pck::open(path)?;
        let meta = read_meta(&pck);
        if let Some(id) = meta.as_ref().map(|m| &m.id)
            && let Some(copy) = self
                .packs
                .iter()
                .position(|p| p.meta.as_ref().is_some_and(|m| m.id == *id))
        {
            return Ok(&self.packs[copy]);
        }
        let idx = self.packs.len();
        for tex in texture::texture_paths(&pck) {
            self.textures.entry(tex.to_owned()).or_insert(idx);
        }
        self.packs.push(Pack { pck, meta });
        self.tags = OnceLock::new();
        self.colorable = OnceLock::new();
        self.surfaces = OnceLock::new();
        Ok(&self.packs[idx])
    }

    /// Adds every `.dungeondraft_pack` under `dir`. Packs that fail to open
    /// are returned rather than aborting the whole scan.
    pub fn add_pack_dir(&mut self, dir: impl AsRef<Path>) -> Result<Vec<(PathBuf, Error)>, Error> {
        let mut failures = Vec::new();
        for path in find_packs(dir)? {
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

    /// Every texture path with the index (in [`Self::packs`]) of the pack
    /// providing it, in no particular order.
    pub fn textures(&self) -> impl Iterator<Item = (&str, usize)> {
        self.textures
            .iter()
            .map(|(path, &idx)| (path.as_str(), idx))
    }

    /// Which of `path`'s pixels take a custom color. Packs' own rules are
    /// for their objects: FA's, pure red alone, would leave out all of its
    /// acid pattern, whose red isn't quite pure.
    pub fn recolor_rule(&self, path: &str) -> RecolorRule {
        if self.recolors(path) {
            return RecolorRule::default();
        }
        self.textures
            .get(path)
            .and_then(|&idx| self.packs[idx].meta.as_ref()?.custom_color_overrides)
            .filter(|o| o.enabled)
            .map_or_else(RecolorRule::default, |o| o.rule)
    }

    /// Whether the object `path` is made to take a custom colour: its pack
    /// tags it so, or its name says so, as packs miss some. Reads the tags
    /// ([`Self::tags`]) the first time, if the name doesn't say.
    pub fn is_colorable(&self, path: &str) -> bool {
        let named = |word: &str| path.to_ascii_lowercase().contains(word);
        named("colorable") || named("colourable") || {
            let tagged = self.colorable.get_or_init(|| {
                let tags = self.tags().iter();
                tags.filter(|(tag, _)| tag.eq_ignore_ascii_case(COLORABLE))
                    .flat_map(|(_, paths)| paths.iter().cloned())
                    .collect()
            });
            tagged.contains(path)
        }
    }

    /// Whether the colour of the floor or pattern `path` goes where its art
    /// is red, as objects' does, rather than tinting all of it.
    pub fn recolors(&self, path: &str) -> bool {
        path.contains("/patterns/colorable/")
            || self.surfaces().get(path).is_some_and(|s| s.recolors)
    }

    /// The colour a wall, floor or pattern has until another is chosen: its
    /// pack's choice, or else one that shows its art as it is.
    pub fn surface_color(&self, path: &str) -> [u8; 3] {
        match self.surfaces().get(path) {
            Some(s) => s.color,
            None if self.recolors(path) => RED,
            None => [255; 3],
        }
    }

    fn surfaces(&self) -> &HashMap<String, Surface> {
        self.surfaces.get_or_init(|| self.read_surfaces())
    }

    fn read_surfaces(&self) -> HashMap<String, Surface> {
        let mut surfaces = HashMap::new();
        for (idx, pack) in self.packs.iter().enumerate() {
            for entry in pack.pck.entries() {
                if !(entry.path.ends_with(".dungeondraft_wall")
                    || entry.path.ends_with(".dungeondraft_tileset"))
                {
                    continue;
                }
                let Some((root, _)) = entry.path.split_once("data/") else {
                    continue;
                };
                let Some(file) = pack
                    .pck
                    .read_entry(entry)
                    .ok()
                    .and_then(|bytes| serde_json::from_slice::<SurfaceFile>(&bytes).ok())
                else {
                    continue;
                };
                let path = match file.path.starts_with("res://") {
                    true => file.path,
                    false => format!("{root}{}", file.path),
                };
                if self.textures.get(&path) == Some(&idx)
                    && let Some(color) = parse_rgb(&file.color)
                {
                    let recolors = file.kind == "custom_color";
                    surfaces.insert(path, Surface { color, recolors });
                }
            }
        }
        surfaces
    }

    /// Loads and decodes a texture. Safe to call from many threads at once.
    pub fn load_image(&self, path: &str) -> Result<RgbaImage, Error> {
        let &idx = self
            .textures
            .get(path)
            .ok_or_else(|| Error::NotFound(path.to_owned()))?;
        Ok(texture::load(&self.packs[idx].pck, path)?)
    }

    /// A small picture of a texture for browsing, at most `max` pixels on a
    /// side: the pack's own thumbnail if it ships one, else the texture
    /// scaled down. Safe to call from many threads at once.
    pub fn thumbnail(&self, path: &str, max: u32) -> Result<RgbaImage, Error> {
        let &idx = self
            .textures
            .get(path)
            .ok_or_else(|| Error::NotFound(path.to_owned()))?;
        let pck = &self.packs[idx].pck;
        let own = pack_root(path)
            .map(|root| format!("{root}thumbnails/{}.png", md5_hex(path)))
            .and_then(|thumb| pck.read(&thumb).ok())
            .and_then(|bytes| texture::decode(&bytes).ok());
        let img = match own {
            Some(img) => img,
            None => texture::load(pck, path)?,
        };
        Ok(shrink(img, max))
    }

    /// The tags packs give their assets, merged across packs by tag name,
    /// with their assets in pack order. Tags list assets of every kind.
    /// Read from the packs the first time it's asked for.
    pub fn tags(&self) -> &[(String, Vec<String>)] {
        self.tags.get_or_init(|| self.read_tags())
    }

    fn read_tags(&self) -> Vec<(String, Vec<String>)> {
        let mut tags: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (idx, pack) in self.packs.iter().enumerate() {
            let Some(entry) = pack
                .pck
                .entries()
                .iter()
                .find(|e| e.path.ends_with("/data/default.dungeondraft_tags"))
            else {
                continue;
            };
            let root = entry.path.strip_suffix("data/default.dungeondraft_tags");
            let Some(file) = pack
                .pck
                .read_entry(entry)
                .ok()
                .and_then(|bytes| parse_tags(&bytes))
            else {
                continue;
            };
            for (tag, paths) in file.tags {
                let list = tags.entry(tag).or_default();
                for p in paths {
                    // Packs list their own assets relative to the pack.
                    let p = match (p.starts_with("res://"), root) {
                        (false, Some(root)) => format!("{root}{p}"),
                        _ => p,
                    };
                    if self.textures.get(&p) == Some(&idx) {
                        list.push(p);
                    }
                }
            }
        }
        tags.retain(|_, paths| !paths.is_empty());
        tags.into_iter().collect()
    }
}

/// What the pack at `path` says about itself, without adding it to
/// anything. Packs list their `pack.json` near the start, so this reads
/// only the first few entries of an index that can hold hundreds of
/// thousands.
pub fn pack_meta(path: impl AsRef<Path>) -> Result<Option<PackMeta>, Error> {
    let bytes = Pck::read_first(path, is_pack_json)?;
    Ok(bytes.and_then(|b| serde_json::from_slice(&b).ok()))
}

/// How deep [`find_packs`] looks: packs are kept a folder or two down,
/// and a library pointed at a whole drive shouldn't be walked to the end.
const MAX_PACK_DEPTH: usize = 8;

/// Every `.dungeondraft_pack` in `dir` and the folders inside it, and every
/// `.pck` (Dungeondraft's own assets, put with the packs), sorted.
/// Only trouble reading `dir` itself is an error.
pub fn find_packs(dir: impl AsRef<Path>) -> Result<Vec<PathBuf>, Error> {
    let mut packs = Vec::new();
    let top = std::fs::read_dir(&dir)?;
    // Folders are opened one at a time, as they're reached: a library with
    // a thousand subfolders would otherwise hold a thousand open at once.
    let mut folders = vec![(dir.as_ref().to_path_buf(), 0, Some(top))];
    while let Some((folder, depth, opened)) = folders.pop() {
        let Some(entries) = opened.or_else(|| std::fs::read_dir(&folder).ok()) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                if depth < MAX_PACK_DEPTH {
                    folders.push((path, depth + 1, None));
                }
            } else if path
                .extension()
                .is_some_and(|e| e == "dungeondraft_pack" || e == "pck")
            {
                packs.push(path);
            }
        }
    }
    packs.sort();
    Ok(packs)
}

/// `res://packs/<id>/` for a pack asset.
fn pack_root(path: &str) -> Option<&str> {
    let rest = path.strip_prefix("res://packs/")?;
    let id = rest.split_once('/')?.0;
    Some(&path[.."res://packs/".len() + id.len() + 1])
}

/// Packs name each asset's thumbnail after the MD5 of its `res://` path.
fn md5_hex(s: &str) -> String {
    use md5::Digest;
    md5::Md5::digest(s.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The start of a long texture: cut to at most `aspect` times as wide as
/// it is tall, then shrunk to at most `max` pixels on a side.
pub fn strip(img: RgbaImage, aspect: u32, max: u32) -> RgbaImage {
    let (w, h) = img.dimensions();
    let w = w.min(h.saturating_mul(aspect));
    shrink(image::imageops::crop_imm(&img, 0, 0, w, h).to_image(), max)
}

/// Pixels at least this opaque count as part of the picture when trimming.
const VISIBLE_ALPHA: u8 = 8;

/// `img` cut to the box around its visible pixels, so empty borders don't
/// shrink the picture. A wholly see-through image is kept as it is.
pub fn trim(img: RgbaImage) -> RgbaImage {
    let (w, h) = img.dimensions();
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
    for (x, y, px) in img.enumerate_pixels() {
        if px[3] >= VISIBLE_ALPHA {
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x + 1);
            y1 = y1.max(y + 1);
        }
    }
    if x1 <= x0 || (x0, y0, x1, y1) == (0, 0, w, h) {
        return img;
    }
    image::imageops::crop_imm(&img, x0, y0, x1 - x0, y1 - y0).to_image()
}

/// Scales `img` down to fit in `max` pixels, averaging premultiplied colours so
/// transparent pixels don't darken the edges.
pub fn shrink(mut img: RgbaImage, max: u32) -> RgbaImage {
    let (w, h) = img.dimensions();
    if w <= max && h <= max {
        return img;
    }
    let scale = max as f32 / w.max(h) as f32;
    let (tw, th) = (
        ((w as f32 * scale).round() as u32).max(1),
        ((h as f32 * scale).round() as u32).max(1),
    );
    for px in img.pixels_mut() {
        let a = px[3] as u32;
        for c in &mut px.0[..3] {
            *c = ((*c as u32 * a + 127) / 255) as u8;
        }
    }
    let mut small = image::imageops::thumbnail(&img, tw, th);
    for px in small.pixels_mut() {
        let a = px[3] as u32;
        for c in &mut px.0[..3] {
            if let Some(v) = (*c as u32 * 255 + a / 2).checked_div(a) {
                *c = v.min(255) as u8;
            }
        }
    }
    small
}

/// The custom colour that leaves art as it is: what it's drawn with where
/// the colour goes.
pub const RED: [u8; 3] = [255, 0, 0];

/// Splits `img` for showing in any colour: what stays as it is, and how
/// much of the custom colour goes over that, in gray. A pixel is gray plus
/// so much red, and the colour takes the red's place, so the colour times
/// the second, added to the first, is what's seen.
///
/// It's split at its full size, as shrinking mixes red pixels with the ones
/// beside them, which the rule would then leave red.
pub fn split_red(mut img: RgbaImage, rule: RecolorRule) -> (RgbaImage, RgbaImage) {
    let mut red = img.clone();
    for (rest, red) in img.pixels_mut().zip(red.pixels_mut()) {
        let [r, g, b, _] = rest.0;
        let lo = g.min(b);
        let part = if rule.applies([r, g, b]) { r - lo } else { 0 };
        red.0[..3].fill(part);
        if part > 0 {
            rest.0[..3].fill(lo);
        }
    }
    (img, red)
}

impl RecolorRule {
    /// Whether the custom colour replaces the red of a pixel.
    fn applies(&self, rgb: [u8; 3]) -> bool {
        let [r, g, b] = rgb.map(|v| f32::from(v) / 255.0);
        let (hi, lo) = (g.max(b), g.min(b));
        let redness = r - hi;
        redness > 0.0
            && redness >= self.min_redness
            && (r - lo) / r >= self.min_saturation - 1e-3
            && (g - b).abs() / (r - lo) / 6.0 <= self.red_tolerance + 1e-4
    }
}

/// A wall's or tileset's file in a pack's `data` folder.
#[derive(Deserialize)]
struct SurfaceFile {
    path: String,
    color: String,
    #[serde(default, rename = "type")]
    kind: String,
}

/// `rrggbb`, with or without alpha before it.
fn parse_rgb(hex: &str) -> Option<[u8; 3]> {
    let hex = hex.trim_start_matches('#');
    let rgb = hex.get(hex.len().checked_sub(6)?..)?;
    let [_, r, g, b] = u32::from_str_radix(rgb, 16).ok()?.to_be_bytes();
    Some([r, g, b])
}

#[derive(Deserialize)]
struct TagFile {
    #[serde(default)]
    tags: BTreeMap<String, Vec<String>>,
}

/// Tag files are hand-edited JSON; some have trailing commas.
fn parse_tags(bytes: &[u8]) -> Option<TagFile> {
    serde_json::from_slice(bytes)
        .ok()
        .or_else(|| serde_json::from_slice(&strip_trailing_commas(bytes)).ok())
}

/// Drops commas that directly precede `]` or `}` (outside strings).
fn strip_trailing_commas(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let (mut in_string, mut escaped) = (false, false);
    let mut comma = None;
    for &b in bytes {
        if in_string {
            in_string = b != b'"' || escaped;
            escaped = b == b'\\' && !escaped;
            out.push(b);
            continue;
        }
        match b {
            b'"' => {
                in_string = true;
                comma = None;
            }
            b']' | b'}' => {
                if let Some(at) = comma.take() {
                    out[at] = b' ';
                }
            }
            b if b.is_ascii_whitespace() => {}
            _ => comma = None,
        }
        if b == b',' {
            comma = Some(out.len());
        }
        out.push(b);
    }
    out
}

/// Asset packs keep their metadata at `res://packs/<id>/pack.json`.
fn is_pack_json(path: &str) -> bool {
    path.strip_prefix("res://packs/")
        .and_then(|rest| rest.split_once('/'))
        .is_some_and(|(_, file)| file == "pack.json")
}

fn read_meta(pck: &Pck) -> Option<PackMeta> {
    let entry = pck.entries().iter().find(|e| is_pack_json(&e.path))?;
    let bytes = pck.read_entry(entry).ok()?;
    serde_json::from_slice(&bytes).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trimming_cuts_empty_borders_only() {
        let mut img = RgbaImage::new(10, 8);
        img.put_pixel(2, 3, image::Rgba([255, 0, 0, 255]));
        img.put_pixel(6, 4, image::Rgba([0, 255, 0, 40]));
        img.put_pixel(9, 7, image::Rgba([0, 0, 255, 3]));
        let cut = trim(img);
        assert_eq!(cut.dimensions(), (5, 2));
        assert_eq!(cut.get_pixel(0, 0)[0], 255);
        let empty = trim(RgbaImage::new(4, 4));
        assert_eq!(empty.dimensions(), (4, 4));
    }

    fn samples() -> Option<PathBuf> {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../samples");
        dir.is_dir().then_some(dir)
    }

    #[test]
    fn packs_are_found_in_nested_folders() {
        let dir = std::env::temp_dir().join(format!("mappie-find-packs-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("vendor/set")).unwrap();
        for file in [
            "b.dungeondraft_pack",
            "vendor/set/a.dungeondraft_pack",
            "vendor/Dungeondraft.pck",
            "notes.txt",
        ] {
            std::fs::write(dir.join(file), "").unwrap();
        }
        let found = find_packs(&dir).unwrap();
        assert_eq!(
            found,
            [
                dir.join("b.dungeondraft_pack"),
                dir.join("vendor/Dungeondraft.pck"),
                dir.join("vendor/set/a.dungeondraft_pack"),
            ]
        );
        std::fs::remove_dir_all(dir).unwrap();
        assert!(find_packs(std::env::temp_dir().join("mappie-no-such-folder")).is_err());
    }

    #[test]
    fn a_second_copy_of_a_pack_is_left_out() {
        let Some(dir) = samples() else { return };
        let Some(pack) = find_packs(dir).unwrap().into_iter().next() else {
            return;
        };
        let mut lib = AssetLibrary::new();
        lib.add_pack(&pack).unwrap();
        lib.add_pack(&pack).unwrap();
        assert_eq!(lib.packs().len(), 1);
    }

    #[test]
    fn tag_files_may_have_trailing_commas() {
        let file = br#"{"tags": {"A, B": ["x,", "y",
            ], "C": [],}, }"#;
        let tags = parse_tags(file).unwrap().tags;
        assert_eq!(tags["A, B"], ["x,", "y"]);
        assert!(tags["C"].is_empty());
    }

    #[test]
    fn thumbnails_name_and_size() {
        assert_eq!(md5_hex(""), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(
            pack_root("res://packs/ab/textures/x.png"),
            Some("res://packs/ab/")
        );
        assert_eq!(pack_root("res://textures/x.png"), None);
        // A clear pixel next to an opaque one shouldn't darken it.
        let img = RgbaImage::from_fn(4, 2, |x, _| {
            if x % 2 == 0 {
                image::Rgba([255, 255, 255, 255])
            } else {
                image::Rgba([0, 0, 0, 0])
            }
        });
        let small = shrink(img, 2);
        assert_eq!(small.dimensions(), (2, 1));
        let px = small.get_pixel(0, 0);
        assert!(px[0] > 250 && (100..156).contains(&px[3]), "{px:?}");
    }

    #[test]
    fn strips_keep_the_start_at_full_height() {
        // Red at the start, blue past where the strip ends.
        let img = RgbaImage::from_fn(2000, 40, |x, _| {
            image::Rgba(if x < 160 {
                [255, 0, 0, 255]
            } else {
                [0, 0, 255, 255]
            })
        });
        let cut = strip(img, 4, 128);
        assert_eq!(cut.dimensions(), (128, 32));
        assert!(cut.pixels().all(|p| p[0] > 250 && p[2] < 5));
        // Already short enough: nothing to cut.
        let short = RgbaImage::new(64, 64);
        assert_eq!(strip(short, 4, 128).dimensions(), (64, 64));
    }

    #[test]
    fn colours_of_walls_and_floors_are_read() {
        assert_eq!(parse_rgb("726e65"), Some([0x72, 0x6e, 0x65]));
        assert_eq!(parse_rgb("#ff726e65"), Some([0x72, 0x6e, 0x65]));
        assert_eq!(parse_rgb("red"), None);
        assert_eq!(parse_rgb("nothex"), None);
        // Nobody says, so it's as the art is.
        let lib = AssetLibrary::new();
        let red = "res://packs/x/textures/patterns/colorable/acid.webp";
        assert_eq!(lib.surface_color(red), RED);
        assert!(lib.recolors(red));
        let plain = "res://packs/x/textures/patterns/normal/stone.webp";
        assert_eq!(lib.surface_color(plain), [255; 3]);
        assert!(!lib.recolors(plain));
        assert!(lib.is_colorable("res://packs/x/textures/objects/Mug_Colorable_A.png"));
    }

    #[test]
    fn dungeondraft_says_what_colour_its_walls_and_floors_are() {
        let pck = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../dd/Dungeondraft.pck");
        if !pck.exists() {
            return;
        }
        let mut lib = AssetLibrary::new();
        lib.add_pack(pck).unwrap();
        let wall = "res://textures/walls/battlements.png";
        assert_eq!(lib.surface_color(wall), [0x72, 0x6e, 0x65]);
        assert!(!lib.recolors(wall));
        let diamond = "res://textures/tilesets/simple/tileset_diamond.png";
        assert_eq!(lib.surface_color(diamond), [0x5b, 0x79, 0x7a]);
        assert!(lib.recolors(diamond));
        // Tagged, though its name doesn't say.
        let cloth = "res://textures/objects/activities/administration/cloth_01.png";
        assert!(lib.is_colorable(cloth));
    }

    #[test]
    fn red_art_splits_into_what_stays_and_where_the_colour_goes() {
        let px = [
            [200, 0, 0, 255],
            [255, 60, 60, 128],
            [90, 90, 90, 255],
            [0, 0, 0, 0],
            [20, 90, 30, 255],
        ];
        let img = RgbaImage::from_fn(px.len() as u32, 1, |x, _| image::Rgba(px[x as usize]));
        let (rest, red) = split_red(img.clone(), RecolorRule::default());
        let of = |img: &RgbaImage| img.pixels().map(|p| p.0).collect::<Vec<_>>();
        assert_eq!(
            of(&rest),
            [[0, 0, 0, 255], [60, 60, 60, 128], px[2], px[3], px[4]]
        );
        assert_eq!(
            of(&red),
            [
                [200, 200, 200, 255],
                [195, 195, 195, 128],
                [0, 0, 0, 255],
                [0; 4],
                [0, 0, 0, 255]
            ]
        );
        // Packs can ask for pure red alone.
        let pure = RecolorRule {
            min_redness: 0.001,
            min_saturation: 1.0,
            red_tolerance: 0.0,
        };
        let (rest, _) = split_red(img, pure);
        assert_eq!(of(&rest)[1], px[1]);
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
        let coffin = "res://packs/FA35OB01/textures/objects/Burial_and_Graves/Coffins/Coffin_Black_A_Cloth_Colorable_1x2.png";
        if lib.contains(coffin) {
            // FA ships its own thumbnails, 64 pixels at most.
            let thumb = lib.thumbnail(coffin, 128).unwrap();
            assert_eq!(thumb.dimensions(), (26, 64));
            let tags = lib.tags();
            let colorable = tags.iter().find(|(t, _)| t == "Colorable").unwrap();
            assert!(colorable.1.iter().any(|p| p == coffin));
            assert!(lib.is_colorable(coffin));
            let barrel = "res://packs/FA35OB01/textures/objects/Decor/Storage/Barrels/Barrel.png";
            assert!(!lib.is_colorable(barrel));
        }
    }
}
