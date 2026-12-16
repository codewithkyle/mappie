//! Pictures of assets to choose from, numbered, on one sheet. Names alone
//! mislead: a "bed frame" is bare slats, and a "wardrobe" can be its door.

use image::{Rgba, RgbaImage, imageops};

/// The most pictures on a sheet, and in a row.
pub const MOST: usize = 24;
const ROW: usize = 8;
/// The size of each picture, and the space around it for its number.
const PICTURE: u32 = 128;
const MARGIN: u32 = 8;
const LABEL: u32 = 22;
/// How big a digit's dots are.
const DOT: u32 = 3;

/// Dark and light art both stand out on this.
const PAPER: Rgba<u8> = Rgba([118, 118, 126, 255]);
const INK: Rgba<u8> = Rgba([255, 255, 255, 255]);

/// Digits, 3 dots wide and 5 high, a row to each 3 bits from the top.
const DIGITS: [u16; 10] = [
    0b111_101_101_101_111,
    0b010_110_010_010_111,
    0b111_001_111_100_111,
    0b111_001_111_001_111,
    0b101_101_111_001_001,
    0b111_100_111_001_111,
    0b111_100_111_101_111,
    0b111_001_001_001_001,
    0b111_101_111_101_111,
    0b111_101_111_001_111,
];

/// `pictures` in rows, numbered from 1. Past [`MOST`], they're left out.
pub fn sheet(pictures: &[RgbaImage]) -> RgbaImage {
    let pictures = &pictures[..pictures.len().min(MOST)];
    let columns = pictures.len().clamp(1, ROW) as u32;
    let rows = pictures.len().div_ceil(ROW).max(1) as u32;
    let (w, h) = (PICTURE + MARGIN, PICTURE + MARGIN + LABEL);
    let mut out = RgbaImage::from_pixel(columns * w + MARGIN, rows * h + MARGIN, PAPER);
    for (i, picture) in pictures.iter().enumerate() {
        let x = MARGIN + i as u32 % columns * w;
        let y = MARGIN + i as u32 / columns * h;
        number(&mut out, i + 1, x, y);
        let art = mappie_assets::shrink(mappie_assets::trim(picture.clone()), PICTURE);
        let left = x + (PICTURE - art.width().min(PICTURE)) / 2;
        let top = y + LABEL + (PICTURE - art.height().min(PICTURE)) / 2;
        imageops::overlay(&mut out, &art, left.into(), top.into());
    }
    out
}

fn number(out: &mut RgbaImage, n: usize, x: u32, y: u32) {
    for (i, digit) in n.to_string().bytes().enumerate() {
        let dots = DIGITS[usize::from(digit - b'0')];
        for dot in (0..15).filter(|d| dots >> (14 - d) & 1 == 1) {
            let left = x + (i as u32 * 4 + dot % 3) * DOT;
            let top = y + dot / 3 * DOT;
            for (dx, dy) in (0..DOT * DOT).map(|k| (k % DOT, k / DOT)) {
                out.put_pixel(left + dx, top + dy, INK);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_are_laid_out_in_numbered_rows() {
        let red = Rgba([255, 0, 0, 255]);
        let pictures = vec![RgbaImage::from_pixel(300, 100, red); 10];
        let s = sheet(&pictures);
        assert_eq!(s.dimensions(), (8 * 136 + 8, 2 * 158 + 8));
        // The ninth starts the second row.
        let middle = (MARGIN + PICTURE / 2, MARGIN + 158 + LABEL + PICTURE / 2);
        assert_eq!(*s.get_pixel(middle.0, middle.1), red);
        assert_eq!(*s.get_pixel(middle.0 + 2 * 136, middle.1), PAPER);
        assert_eq!(*s.get_pixel(MARGIN, MARGIN + 158), INK);
        assert_eq!(sheet(&vec![RgbaImage::new(4, 4); 40]).height(), 3 * 158 + 8);
        assert!(sheet(&[]).width() > 0);
    }
}
