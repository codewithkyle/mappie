//! Decoder for Godot 3 `StreamTexture` (`.stex`) files.
//!
//! Godot's importer converts every source image into one of these. All of
//! Dungeondraft's built-in textures are lossless WebP inside a `.stex`.
//!
//! ```text
//! "GDST" | u16 width | u16 width_custom | u16 height | u16 height_custom
//! u32 texture_flags | u32 data_format
//! if data_format has PNG or WEBP bit:
//!     u32 mipmap_count, then per mipmap: u32 size | "PNG " or "WEBP" | encoded bytes
//! else:
//!     raw pixel data in the Image::Format given by the low bits of data_format
//! ```

use image::RgbaImage;

use crate::Error;

const MAGIC: &[u8; 4] = b"GDST";
const HEADER_LEN: usize = 20;

const FORMAT_MASK_IMAGE_FORMAT: u32 = (1 << 20) - 1;
const FORMAT_BIT_PNG: u32 = 1 << 20;
const FORMAT_BIT_WEBP: u32 = 1 << 21;

// Subset of Godot 3 `Image::Format` we can decode from raw data.
const IMAGE_FORMAT_L8: u32 = 0;
const IMAGE_FORMAT_LA8: u32 = 1;
const IMAGE_FORMAT_RGB8: u32 = 4;
const IMAGE_FORMAT_RGBA8: u32 = 5;

/// Godot 3 `Texture::Flags`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextureFlags(pub u32);

impl TextureFlags {
    pub fn mipmaps(self) -> bool {
        self.0 & 1 != 0
    }
    pub fn repeat(self) -> bool {
        self.0 & 2 != 0
    }
    pub fn filter(self) -> bool {
        self.0 & 4 != 0
    }
}

#[derive(Debug, Clone, Copy)]
pub struct StexHeader {
    pub width: u16,
    pub height: u16,
    pub flags: TextureFlags,
    pub data_format: u32,
}

/// Returns true if `bytes` look like a `.stex` file.
pub fn is_stex(bytes: &[u8]) -> bool {
    bytes.starts_with(MAGIC)
}

pub fn read_header(bytes: &[u8]) -> Result<StexHeader, Error> {
    if !is_stex(bytes) {
        return Err(Error::BadMagic { expected: "GDST" });
    }
    let mut c = Cursor::new(&bytes[4..]);
    let width = c.u16()?;
    let _width_custom = c.u16()?;
    let height = c.u16()?;
    let _height_custom = c.u16()?;
    let flags = TextureFlags(c.u32()?);
    let data_format = c.u32()?;
    Ok(StexHeader {
        width,
        height,
        flags,
        data_format,
    })
}

/// Decodes the full-resolution image (mipmap 0) to RGBA8.
pub fn decode(bytes: &[u8]) -> Result<(StexHeader, RgbaImage), Error> {
    let header = read_header(bytes)?;
    let mut c = Cursor::new(&bytes[HEADER_LEN..]);

    if header.data_format & (FORMAT_BIT_PNG | FORMAT_BIT_WEBP) != 0 {
        let mipmaps = c.u32()?;
        if mipmaps == 0 {
            return Err(Error::Corrupt("stex has no mipmaps".into()));
        }
        let size = c.u32()? as usize;
        let payload = c.take(size)?;
        if size < 4 {
            return Err(Error::Corrupt("stex mipmap payload too small".into()));
        }
        // The 4-byte tag is authoritative; the format bits only say "compressed".
        let format = match &payload[..4] {
            b"WEBP" => image::ImageFormat::WebP,
            b"PNG " => image::ImageFormat::Png,
            tag => {
                return Err(Error::Unsupported(format!("stex payload tag {tag:?}")));
            }
        };
        let data = crate::texture::with_webp_alpha_flag(&payload[4..]);
        let img = image::load_from_memory_with_format(&data, format)?;
        return Ok((header, img.into_rgba8()));
    }

    let (w, h) = (header.width as u32, header.height as u32);
    let pixels = (w * h) as usize;
    let raw_format = header.data_format & FORMAT_MASK_IMAGE_FORMAT;
    let rgba: Vec<u8> = match raw_format {
        IMAGE_FORMAT_L8 => c
            .take(pixels)?
            .iter()
            .flat_map(|&l| [l, l, l, 255])
            .collect(),
        IMAGE_FORMAT_LA8 => c
            .take(pixels * 2)?
            .chunks_exact(2)
            .flat_map(|p| [p[0], p[0], p[0], p[1]])
            .collect(),
        IMAGE_FORMAT_RGB8 => c
            .take(pixels * 3)?
            .chunks_exact(3)
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect(),
        IMAGE_FORMAT_RGBA8 => c.take(pixels * 4)?.to_vec(),
        other => {
            return Err(Error::Unsupported(format!("raw stex image format {other}")));
        }
    };
    let img = RgbaImage::from_raw(w, h, rgba)
        .ok_or_else(|| Error::Corrupt("stex raw data size mismatch".into()))?;
    Ok((header, img))
}

struct Cursor<'a> {
    data: &'a [u8],
}

impl<'a> Cursor<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data }
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], Error> {
        if n > self.data.len() {
            return Err(Error::Corrupt("stex truncated".into()));
        }
        let (head, rest) = self.data.split_at(n);
        self.data = rest;
        Ok(head)
    }

    fn u16(&mut self) -> Result<u16, Error> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into().unwrap()))
    }

    fn u32(&mut self) -> Result<u32, Error> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use image::codecs::webp::WebPEncoder;
    use image::{ExtendedColorType, Rgba};

    pub(crate) fn sample_image() -> RgbaImage {
        RgbaImage::from_fn(5, 3, |x, y| Rgba([x as u8 * 40, y as u8 * 80, 7, 200]))
    }

    fn header(w: u16, h: u16, flags: u32, format: u32) -> Vec<u8> {
        let mut out = MAGIC.to_vec();
        for v in [w, 0, h, 0] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out.extend_from_slice(&flags.to_le_bytes());
        out.extend_from_slice(&format.to_le_bytes());
        out
    }

    /// Builds a `.stex` the way Godot's lossless WebP import does.
    pub(crate) fn build_webp_stex(img: &RgbaImage) -> Vec<u8> {
        let mut webp = Vec::new();
        WebPEncoder::new_lossless(&mut webp)
            .encode(
                img.as_raw(),
                img.width(),
                img.height(),
                ExtendedColorType::Rgba8,
            )
            .unwrap();
        let mut out = header(img.width() as u16, img.height() as u16, 6, FORMAT_BIT_WEBP);
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend_from_slice(&((webp.len() + 4) as u32).to_le_bytes());
        out.extend_from_slice(b"WEBP");
        out.extend_from_slice(&webp);
        out
    }

    #[test]
    fn decodes_webp_stex() {
        let img = sample_image();
        let (h, decoded) = decode(&build_webp_stex(&img)).unwrap();
        assert_eq!((h.width, h.height), (5, 3));
        assert!(h.flags.repeat() && h.flags.filter() && !h.flags.mipmaps());
        assert_eq!(decoded, img);
    }

    #[test]
    fn decodes_raw_rgb8() {
        let mut bytes = header(2, 1, 0, IMAGE_FORMAT_RGB8);
        bytes.extend_from_slice(&[1, 2, 3, 4, 5, 6]);
        let (_, img) = decode(&bytes).unwrap();
        assert_eq!(img.as_raw(), &[1, 2, 3, 255, 4, 5, 6, 255]);
    }

    #[test]
    fn rejects_truncated() {
        let bytes = build_webp_stex(&sample_image());
        assert!(decode(&bytes[..bytes.len() / 2]).is_err());
    }
}
