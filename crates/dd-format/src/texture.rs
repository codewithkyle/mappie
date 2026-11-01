//! Resolving a `res://` texture path to pixels.
//!
//! Textures show up two ways:
//! - Imported (built-in assets): `foo.png` doesn't exist in the archive;
//!   `foo.png.import` remaps it to a `.stex` under `res://.import/`.
//!   A few use Godot's `Image` importer instead, which writes a `.image`
//!   wrapper: `"GDIM" | u32 ext_len | ext | original file bytes`.
//! - Raw (asset packs): the PNG/WebP/JPEG bytes are stored at the path as-is.

use image::RgbaImage;

use crate::pck::Pck;
use crate::{Error, stex};

/// Loads and decodes the texture at `path`, following `.import` remaps.
pub fn load(pck: &Pck, path: &str) -> Result<RgbaImage, Error> {
    let bytes = match pck.entry(path) {
        Some(entry) => pck.read_entry(entry)?,
        None => {
            let import_path = format!("{path}.import");
            let import = pck.read(&import_path).map_err(|e| match e {
                Error::NotFound(_) => Error::NotFound(path.to_string()),
                e => e,
            })?;
            let text = String::from_utf8_lossy(&import);
            let target = remap_path(&text)
                .ok_or_else(|| Error::Corrupt(format!("{import_path} has no remap path")))?;
            pck.read(target)?
        }
    };
    decode(&bytes)
}

/// True if `path` exists in the pack, directly or via an `.import` remap.
pub fn exists(pck: &Pck, path: &str) -> bool {
    pck.contains(path) || pck.contains(&format!("{path}.import"))
}

/// Decodes `.stex`, `.image`, or a plain image file, detected by content.
pub fn decode(bytes: &[u8]) -> Result<RgbaImage, Error> {
    if stex::is_stex(bytes) {
        return Ok(stex::decode(bytes)?.1);
    }
    let bytes = match bytes.strip_prefix(b"GDIM") {
        Some(rest) => unwrap_gdim(rest)?,
        None => bytes,
    };
    Ok(image::load_from_memory(bytes)?.into_rgba8())
}

fn unwrap_gdim(rest: &[u8]) -> Result<&[u8], Error> {
    let truncated = || Error::Corrupt(".image truncated".into());
    let len_bytes = rest.get(..4).ok_or_else(truncated)?;
    let ext_len = u32::from_le_bytes(len_bytes.try_into().unwrap()) as usize;
    rest.get(4 + ext_len..).ok_or_else(truncated)
}

/// Lists the logical texture paths in a pack: raw images plus the source
/// paths of imported textures (with `.import` stripped).
pub fn texture_paths(pck: &Pck) -> impl Iterator<Item = &str> {
    pck.entries().iter().filter_map(|e| {
        let p = e.path.as_str();
        let logical = p.strip_suffix(".import").unwrap_or(p);
        let ext = logical.rsplit_once('.')?.1.to_ascii_lowercase();
        matches!(ext.as_str(), "png" | "webp" | "jpg" | "jpeg").then_some(logical)
    })
}

/// Extracts `path="..."` from the `[remap]` section of a Godot `.import` file.
fn remap_path(text: &str) -> Option<&str> {
    let mut in_remap = false;
    let mut fallback = None;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            in_remap = line == "[remap]";
            continue;
        }
        if !in_remap {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim().trim_matches('"');
        match key.trim() {
            "path" => return Some(value),
            // VRAM-compressed imports list one path per GPU format instead.
            k if k.starts_with("path.") && fallback.is_none() => fallback = Some(value),
            _ => {}
        }
    }
    fallback
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pck::tests::{build_pck, write_temp};
    use crate::stex::tests::{build_webp_stex, sample_image};

    const IMPORT: &str = r#"[remap]

importer="texture"
type="StreamTexture"
path="res://.import/chair.png-abc.stex"
metadata={
"vram_texture": false
}

[deps]

source_file="res://textures/chair.png"
"#;

    #[test]
    fn parses_remap() {
        assert_eq!(remap_path(IMPORT), Some("res://.import/chair.png-abc.stex"));
        let vram = "[remap]\npath.s3tc=\"res://a.stex\"\npath.etc2=\"res://b.stex\"\n";
        assert_eq!(remap_path(vram), Some("res://a.stex"));
        assert_eq!(remap_path("[deps]\npath=\"x\"\n"), None);
    }

    #[test]
    fn loads_imported_and_raw_textures() {
        let img = sample_image();
        let stex = build_webp_stex(&img);
        let mut png = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();

        let mut gdim = b"GDIM\x03\0\0\0png".to_vec();
        gdim.extend_from_slice(&png);
        let brush_import =
            "[remap]\nimporter=\"image\"\npath=\"res://.import/brush.png-1.image\"\n";

        let bytes = build_pck(&[
            ("res://textures/chair.png.import", IMPORT.as_bytes()),
            ("res://.import/chair.png-abc.stex", &stex),
            ("res://packs/x/textures/table.png", &png),
            ("res://brush.png.import", brush_import.as_bytes()),
            ("res://.import/brush.png-1.image", &gdim),
        ]);
        let pck = Pck::open(write_temp("textures.pck", &bytes)).unwrap();

        assert_eq!(load(&pck, "res://textures/chair.png").unwrap(), img);
        assert_eq!(load(&pck, "res://packs/x/textures/table.png").unwrap(), img);
        assert_eq!(load(&pck, "res://brush.png").unwrap(), img);
        assert!(
            matches!(load(&pck, "res://nope.png"), Err(Error::NotFound(p)) if p == "res://nope.png")
        );

        let paths: Vec<_> = texture_paths(&pck).collect();
        assert_eq!(
            paths,
            [
                "res://textures/chair.png",
                "res://packs/x/textures/table.png",
                "res://brush.png"
            ]
        );
    }
}
