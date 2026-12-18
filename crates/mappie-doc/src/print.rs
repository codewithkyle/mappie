//! Maps for printing: what's left out so they print well in black and
//! white, and the PDF they're printed from, at the map's real size. That's
//! one page as big as the map, for a print shop, or the map split over
//! sheets of paper with marks to trim them along.
//!
//! The PDF is written here by hand. It's simple: a grey picture on each
//! page, a few lines and a line of text.

use std::io::{self, Write};

use glam::{UVec2, Vec2};
use image::{GrayImage, RgbaImage};
use serde::{Deserialize, Serialize};

use crate::Document;
use crate::look::Look;

/// Points, the PDF's unit, in an inch.
pub const POINTS_PER_INCH: f32 = 72.0;
pub const MM_PER_INCH: f32 = 25.4;
/// The space left around what's printed on a sheet, in points: more than
/// most printers can't print in, with room for the trim marks and the note
/// of where the sheet goes.
pub const MARGIN: f32 = 24.0;
/// How much of the ground's ink an ink saver keeps: the floors, terrain,
/// caves and water. What stands on them and the grid keep all of theirs.
pub const INK_SAVER_GROUND: f32 = 0.25;
/// The biggest a page can be across in points, as most PDF readers go.
/// Bigger pages are given in bigger units.
const MAX_PAGE: f32 = 14_400.0;

/// A sheet of paper home printers take.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Paper {
    Letter,
    A4,
}

impl Paper {
    pub const ALL: [Paper; 2] = [Paper::Letter, Paper::A4];

    pub fn name(self) -> &'static str {
        match self {
            Paper::Letter => "Letter",
            Paper::A4 => "A4",
        }
    }

    /// Its size upright, in points.
    pub fn size(self) -> Vec2 {
        match self {
            Paper::Letter => Vec2::new(8.5, 11.0) * POINTS_PER_INCH,
            Paper::A4 => Vec2::new(210.0, 297.0) / MM_PER_INCH * POINTS_PER_INCH,
        }
    }

    /// Whether where it's used, sizes are given in inches rather than
    /// millimetres.
    pub fn in_inches(self) -> bool {
        self == Paper::Letter
    }
}

/// How a map is laid out for printing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Options {
    /// How big a cell is on paper, in points.
    pub cell: f32,
    /// How many pixels across a cell is in the picture.
    pub pixels_per_cell: u32,
    /// The sheets to split it onto, or `None` for one page as big as the
    /// map.
    pub paper: Option<Paper>,
}

/// A page, and the part of the picture on it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Page {
    /// Which column and row of pages it is, from the top left.
    pub column: u32,
    pub row: u32,
    /// The part of the picture on it: its top-left corner and its size,
    /// in pixels.
    pub from: UVec2,
    pub pixels: UVec2,
    /// Where that part's top-left corner is on the page, in points from
    /// the page's top left.
    pub at: Vec2,
}

/// The pages a map is printed on.
#[derive(Debug, Clone, PartialEq)]
pub struct Layout {
    /// Row by row, from the top left.
    pub pages: Vec<Page>,
    pub columns: u32,
    pub rows: u32,
    /// Every page's size, in points.
    pub page: Vec2,
    /// How many points across a pixel of the picture is.
    pub point_per_pixel: f32,
    /// The sheets it's split onto, if it is: those pages have trim marks
    /// and say where they go.
    pub paper: Option<Paper>,
}

impl Layout {
    /// How `cells` cells are printed.
    pub fn new(cells: UVec2, options: &Options) -> Self {
        let ppc = options.pixels_per_cell.max(1);
        let picture = cells * ppc;
        let point_per_pixel = options.cell / ppc as f32;
        let Some(paper) = options.paper else {
            return Self {
                pages: vec![Page {
                    column: 0,
                    row: 0,
                    from: UVec2::ZERO,
                    pixels: picture,
                    at: Vec2::ZERO,
                }],
                columns: 1,
                rows: 1,
                page: picture.as_vec2() * point_per_pixel,
                point_per_pixel,
                paper: None,
            };
        };
        // As much of the picture as a sheet holds: whole cells if one
        // fits, so the sheets meet along the grid, where a seam shows least.
        let piece = |sheet: Vec2| {
            let room = sheet - 2.0 * MARGIN;
            let cells = (room / options.cell + 1e-4).floor();
            let pixels = Vec2::select(
                cells.cmpge(Vec2::ONE),
                cells * ppc as f32,
                (room / point_per_pixel).floor(),
            );
            pixels.as_uvec2().max(UVec2::ONE)
        };
        let upright = paper.size();
        let count = |piece: UVec2| {
            UVec2::new(picture.x.div_ceil(piece.x), picture.y.div_ceil(piece.y)).max(UVec2::ONE)
        };
        let (tall, wide) = (piece(upright), piece(Vec2::new(upright.y, upright.x)));
        let pages = |piece: UVec2| count(piece).element_product();
        // Upright unless lying down takes fewer sheets.
        let (page, piece) = match pages(wide) < pages(tall) {
            true => (Vec2::new(upright.y, upright.x), wide),
            false => (upright, tall),
        };
        let grid = count(piece);
        // Every piece starts where a whole one would sit in the middle.
        let shown = piece.min(picture).as_vec2() * point_per_pixel;
        let at = (page - shown) * 0.5;
        let pages = (0..grid.y)
            .flat_map(|row| (0..grid.x).map(move |column| UVec2::new(column, row)))
            .map(|place| {
                let from = place * piece;
                Page {
                    column: place.x,
                    row: place.y,
                    from,
                    pixels: (picture - from).min(piece),
                    at,
                }
            })
            .collect();
        Self {
            pages,
            columns: grid.x,
            rows: grid.y,
            page,
            point_per_pixel,
            paper: Some(paper),
        }
    }

    /// How big the printed map is, in points.
    pub fn printed(&self) -> Vec2 {
        let last = self.pages.last().expect("there's always a page");
        (last.from + last.pixels).as_vec2() * self.point_per_pixel
    }
}

/// `doc` as it's printed: without smoke, fog and haze, or clouds, which
/// print as smudges, and with its levels' looks left plain, as their tints
/// and bloom don't print. Unless `lighting` is on, it's not lit at all.
pub fn printable(doc: &Document, lighting: bool) -> Document {
    let mut doc = doc.clone();
    doc.lighting.enabled &= lighting;
    for level in &mut doc.levels {
        level.smoke = None;
        level.sun.clouds = 0.0;
        level.sun.cloud_drift = 0.0;
        level.look = Look::default();
    }
    doc
}

/// `doc`, made [`printable`], with only what stands on the ground: no
/// terrain, floors, patterns, caves or water. Drawn over white paper, it's
/// what [`save_ink`] fades the ground towards.
pub fn above_ground(doc: &Document, lighting: bool) -> Document {
    let mut doc = printable(doc, lighting);
    for level in &mut doc.levels {
        level.terrain = None;
        level.tiles.clear();
        level.patterns.clear();
        level.cave = None;
        level.water = None;
    }
    doc
}

/// Fades the ground in `picture` to [`INK_SAVER_GROUND`] of its darkness,
/// given `bare`, the same picture drawn [`above_ground`] over white. What
/// stands on the ground and the grid are drawn over it as before, so
/// they keep their own darkness, and what's see-through, like dust and
/// shadows, lies over the faded ground as it lay over the ground.
///
/// (The level is blended in sRGB terms: a picture is what stands on the
/// ground, `a·c`, plus the ground showing through it, `(1 − a)·g`. Over
/// white `g` is 1, so mixing the two fades just the ground.)
pub fn save_ink(picture: &mut RgbaImage, bare: &RgbaImage) {
    let keep = INK_SAVER_GROUND;
    for (p, b) in picture.pixels_mut().zip(bare.pixels()) {
        for c in 0..3 {
            let (p_c, b_c) = (p[c] as f32, b[c] as f32);
            p[c] = (b_c + (p_c - b_c) * keep).round() as u8;
        }
    }
}

/// `picture` in greys, each as bright as its colour looks. What's
/// see-through is on white paper.
pub fn grey(picture: &RgbaImage) -> GrayImage {
    // Brightness is added up in linear light, then encoded again.
    let linear: Vec<f32> = (0..=255u8)
        .map(|c| {
            let c = c as f32 / 255.0;
            match c <= 0.04045 {
                true => c / 12.92,
                false => ((c + 0.055) / 1.055).powf(2.4),
            }
        })
        .collect();
    const STEPS: usize = 4096;
    let encode: Vec<u8> = (0..=STEPS)
        .map(|i| {
            let l = i as f32 / STEPS as f32;
            let c = match l <= 0.003_130_8 {
                true => l * 12.92,
                false => 1.055 * l.powf(1.0 / 2.4) - 0.055,
            };
            (c * 255.0).round() as u8
        })
        .collect();
    let pixels = picture
        .pixels()
        .map(|p| {
            let [r, g, b, a] = p.0;
            let y = 0.2126 * linear[r as usize]
                + 0.7152 * linear[g as usize]
                + 0.0722 * linear[b as usize];
            let y = encode[(y.clamp(0.0, 1.0) * STEPS as f32).round() as usize] as f32;
            (255.0 - (255.0 - y) * a as f32 / 255.0).round() as u8
        })
        .collect();
    GrayImage::from_raw(picture.width(), picture.height(), pixels).expect("one byte a pixel")
}

/// Writes the PDF of `picture` laid out as `layout` to `out`.
pub fn write_pdf(picture: &GrayImage, layout: &Layout, out: impl Write) -> io::Result<()> {
    let mut pdf = Pdf {
        out: io::BufWriter::new(out),
        written: 0,
        offsets: Vec::new(),
    };
    pdf.raw(b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n")?;
    // The catalog, the page list and the font come first, then each page,
    // what's drawn on it and its picture.
    const FIRST_PAGE: usize = 4;
    let count = layout.pages.len();
    pdf.object(1, |o| o.raw(b"<< /Type /Catalog /Pages 2 0 R >>"))?;
    let kids: Vec<String> = (0..count)
        .map(|i| format!("{} 0 R", FIRST_PAGE + 3 * i))
        .collect();
    pdf.object(2, |o| {
        o.text(&format!(
            "<< /Type /Pages /Kids [{}] /Count {count} >>",
            kids.join(" ")
        ))
    })?;
    pdf.object(3, |o| {
        o.raw(b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>")
    })?;
    // Pages too big to give in points are given in bigger units.
    let unit = (layout.page.max_element() / MAX_PAGE).ceil().max(1.0);
    for (i, page) in layout.pages.iter().enumerate() {
        let id = FIRST_PAGE + 3 * i;
        let size = layout.page / unit;
        let user_unit = match unit > 1.0 {
            true => format!(" /UserUnit {unit}"),
            false => String::new(),
        };
        pdf.object(id, |o| {
            o.text(&format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {} {}]{user_unit} \
                 /Resources << /XObject << /Map {} 0 R >> /Font << /Note 3 0 R >> >> \
                 /Contents {} 0 R >>",
                number(size.x),
                number(size.y),
                id + 2,
                id + 1,
            ))
        })?;
        let drawn = page_content(page, layout, unit);
        pdf.object(id + 1, |o| {
            o.text(&format!("<< /Length {} >>\nstream\n", drawn.len()))?;
            o.raw(drawn.as_bytes())?;
            o.raw(b"\nendstream")
        })?;
        let packed = packed(picture, page.from, page.pixels)?;
        pdf.object(id + 2, |o| {
            o.text(&format!(
                "<< /Type /XObject /Subtype /Image /Width {} /Height {} \
                 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /FlateDecode \
                 /DecodeParms << /Predictor 15 /Colors 1 /BitsPerComponent 8 /Columns {} >> \
                 /Length {} >>\nstream\n",
                page.pixels.x,
                page.pixels.y,
                page.pixels.x,
                packed.len()
            ))?;
            o.raw(&packed)?;
            o.raw(b"\nendstream")
        })?;
    }
    let objects = FIRST_PAGE + 3 * count;
    let xref = pdf.written;
    pdf.text(&format!("xref\n0 {objects}\n0000000000 65535 f \n"))?;
    let mut offsets = std::mem::take(&mut pdf.offsets);
    offsets.sort_unstable();
    for (_, at) in offsets {
        pdf.text(&format!("{at:010} 00000 n \n"))?;
    }
    pdf.text(&format!(
        "trailer\n<< /Size {objects} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n"
    ))?;
    pdf.out.flush()
}

/// What's drawn on `page`: its part of the picture, and on a sheet, the
/// marks to trim it along and where it goes.
fn page_content(page: &Page, layout: &Layout, unit: f32) -> String {
    let mut s = String::new();
    if unit > 1.0 {
        let scale = number(1.0 / unit);
        s += &format!("{scale} 0 0 {scale} 0 0 cm\n");
    }
    let height = layout.page.y;
    let size = page.pixels.as_vec2() * layout.point_per_pixel;
    // PDF's y goes up from the bottom.
    let (left, top) = (page.at.x, height - page.at.y);
    let (right, bottom) = (left + size.x, top - size.y);
    s += &format!(
        "q {} 0 0 {} {} {} cm /Map Do Q\n",
        number(size.x),
        number(size.y),
        number(left),
        number(bottom)
    );
    if layout.paper.is_none() {
        return s;
    }
    // Short lines out from each corner, along its edges, clear of the map.
    const GAP: f32 = 3.0;
    const LENGTH: f32 = 12.0;
    s += "0 G 0.4 w\n";
    for (x, y, out_x, out_y) in [
        (left, top, -1.0, 1.0),
        (right, top, 1.0, 1.0),
        (left, bottom, -1.0, -1.0),
        (right, bottom, 1.0, -1.0),
    ] {
        let near = |d: f32| GAP * d;
        let far = |d: f32| (GAP + LENGTH) * d;
        s += &format!(
            "{} {} m {} {} l S {} {} m {} {} l S\n",
            number(x + near(out_x)),
            number(y),
            number(x + far(out_x)),
            number(y),
            number(x),
            number(y + near(out_y)),
            number(x),
            number(y + far(out_y)),
        );
    }
    let note = format!(
        "Row {} of {}, column {} of {}. Trim along the marks and join the sheets edge to edge.",
        page.row + 1,
        layout.rows,
        page.column + 1,
        layout.columns
    );
    s += &format!(
        "BT /Note 7 Tf {} {} Td ({}) Tj ET\n",
        number(left + GAP + 2.0),
        number(bottom - GAP - 8.0),
        note
    );
    s
}

/// The `size` pixels of `picture` from `from`, deflated, each row first
/// guessed from the ones beside it (PNG's Paeth predictor), which squeezes
/// a picture much smaller.
fn packed(picture: &GrayImage, from: UVec2, size: UVec2) -> io::Result<Vec<u8>> {
    let width = picture.width() as usize;
    let (x, w) = (from.x as usize, size.x as usize);
    let row = |y: u32| {
        let start = (from.y + y) as usize * width + x;
        &picture.as_raw()[start..start + w]
    };
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    let blank = vec![0u8; w];
    let mut line = vec![0u8; w + 1];
    for y in 0..size.y {
        let (here, up) = (row(y), if y == 0 { &blank[..] } else { row(y - 1) });
        // Paeth.
        line[0] = 4;
        for i in 0..w {
            let a = if i > 0 { here[i - 1] } else { 0 } as i16;
            let b = up[i] as i16;
            let c = if i > 0 { up[i - 1] } else { 0 } as i16;
            let p = a + b - c;
            let (pa, pb, pc) = ((p - a).abs(), (p - b).abs(), (p - c).abs());
            let guess = if pa <= pb && pa <= pc {
                a
            } else if pb <= pc {
                b
            } else {
                c
            };
            line[i + 1] = here[i].wrapping_sub(guess as u8);
        }
        z.write_all(&line)?;
    }
    z.finish()
}

/// `n` as PDF writes numbers: never in exponent form, and short.
fn number(n: f32) -> String {
    let s = format!("{n:.3}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    match s {
        "-0" | "" => "0".to_owned(),
        s => s.to_owned(),
    }
}

/// A PDF being written, keeping where each object starts.
struct Pdf<W: Write> {
    out: io::BufWriter<W>,
    written: usize,
    offsets: Vec<(usize, usize)>,
}

impl<W: Write> Pdf<W> {
    fn raw(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.written += bytes.len();
        self.out.write_all(bytes)
    }

    fn text(&mut self, text: &str) -> io::Result<()> {
        self.raw(text.as_bytes())
    }

    fn object(
        &mut self,
        id: usize,
        body: impl FnOnce(&mut Self) -> io::Result<()>,
    ) -> io::Result<()> {
        self.offsets.push((id, self.written));
        self.text(&format!("{id} 0 obj\n"))?;
        body(self)?;
        self.raw(b"\nendobj\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inch(ppc: u32, paper: Option<Paper>) -> Options {
        Options {
            cell: POINTS_PER_INCH,
            pixels_per_cell: ppc,
            paper,
        }
    }

    #[test]
    fn one_page_is_the_maps_real_size() {
        let layout = Layout::new(UVec2::new(40, 20), &inch(200, None));
        assert_eq!(layout.pages.len(), 1);
        assert_eq!(layout.page, Vec2::new(40.0, 20.0) * 72.0);
        assert_eq!(layout.pages[0].pixels, UVec2::new(8000, 4000));
        assert_eq!(layout.printed(), layout.page);
    }

    #[test]
    fn sheets_hold_whole_cells_and_lie_down_if_that_takes_fewer() {
        // Letter less the margins is 7.83 by 10.33 inches: 7 by 10 cells.
        let layout = Layout::new(UVec2::new(30, 20), &inch(100, Some(Paper::Letter)));
        // Lying down, 10 by 7: 3 by 3 sheets rather than 5 by 2 upright.
        assert_eq!(layout.page, Vec2::new(792.0, 612.0));
        assert_eq!((layout.columns, layout.rows), (3, 3));
        assert_eq!(layout.pages.len(), 9);
        let first = layout.pages[0];
        assert_eq!(first.pixels, UVec2::new(1000, 700));
        // In the middle of the sheet.
        assert!(
            (first.at - Vec2::new(36.0, 54.0)).length() < 1e-3,
            "{}",
            first.at
        );
        // The last ones hold what's left, from where a whole one starts.
        let last = layout.pages[8];
        assert_eq!((last.column, last.row), (2, 2));
        assert_eq!(last.from, UVec2::new(2000, 1400));
        assert_eq!(last.pixels, UVec2::new(1000, 600));
        assert_eq!(last.at, first.at);
        assert_eq!(layout.printed(), Vec2::new(30.0, 20.0) * 72.0);
    }

    #[test]
    fn a_small_map_sits_in_the_middle_of_one_sheet() {
        let layout = Layout::new(UVec2::new(4, 2), &inch(50, Some(Paper::A4)));
        assert_eq!(layout.pages.len(), 1);
        let page = layout.pages[0];
        assert_eq!(page.pixels, UVec2::new(200, 100));
        let middle = page.at + page.pixels.as_vec2() * layout.point_per_pixel * 0.5;
        assert!((middle - layout.page * 0.5).length() < 1e-3, "{middle}");
    }

    #[test]
    fn cells_bigger_than_a_sheet_are_split_between_sheets() {
        let options = Options {
            cell: 12.0 * POINTS_PER_INCH,
            pixels_per_cell: 120,
            paper: Some(Paper::Letter),
        };
        let layout = Layout::new(UVec2::new(1, 1), &options);
        assert!(layout.pages.len() > 1);
        for page in &layout.pages {
            let size = page.pixels.as_vec2() * layout.point_per_pixel;
            assert!(size.cmple(layout.page - 2.0 * MARGIN).all(), "{size}");
        }
        assert_eq!(layout.printed(), Vec2::splat(12.0 * 72.0));
    }

    #[test]
    fn printing_leaves_out_what_smudges() {
        let mut doc = Document::new(4, 4);
        let level = &mut doc.levels[0];
        level.smoke = Some(Default::default());
        level.sun.clouds = 0.5;
        level.look.bloom = 1.0;
        let lit = printable(&doc, true);
        let l = &lit.levels[0];
        assert!(l.smoke.is_none());
        assert_eq!(l.sun.clouds, 0.0);
        assert_eq!(l.look, Look::default());
        assert!(lit.lighting.enabled);
        assert!(!printable(&doc, false).lighting.enabled);
    }

    #[test]
    fn greys_are_as_bright_as_the_colours_look() {
        let mut picture = RgbaImage::new(5, 1);
        let colours = [
            [255, 255, 255, 255],
            [0, 0, 0, 255],
            [0, 255, 0, 255],
            [0, 0, 255, 255],
            [0, 0, 0, 0],
        ];
        for (x, c) in colours.into_iter().enumerate() {
            picture.put_pixel(x as u32, 0, image::Rgba(c));
        }
        let g = grey(&picture);
        assert_eq!(g.as_raw()[..2], [255, 0]);
        // Green looks far brighter than blue.
        assert!(
            g.as_raw()[2] > 200 && g.as_raw()[3] < 90,
            "{:?}",
            g.as_raw()
        );
        // Nothing there is paper.
        assert_eq!(g.as_raw()[4], 255);
    }

    #[test]
    fn an_ink_saver_fades_only_the_ground() {
        // Dark ground; on it a solid black thing, a light see-through one
        // at half, and bare ground.
        let ground = 40.0;
        let (light, half) = (220.0, 0.5);
        let over = |under: f32| [0.0, light * half + under * (1.0 - half), under];
        let pixels = |values: [f32; 3]| {
            RgbaImage::from_fn(3, 1, |x, _| {
                let v = values[x as usize].round() as u8;
                image::Rgba([v, v, v, 255])
            })
        };
        let mut picture = pixels(over(ground));
        save_ink(&mut picture, &pixels(over(255.0)));
        let faded = 255.0 - (255.0 - ground) * INK_SAVER_GROUND;
        let got: Vec<f32> = picture.pixels().map(|p| p[0] as f32).collect();
        let want = over(faded);
        for (g, w) in got.iter().zip(want) {
            assert!((g - w).abs() <= 1.0, "{got:?} not {want:?}");
        }
    }

    #[test]
    fn above_the_ground_is_all_but_the_ground() {
        let mut doc = Document::new(4, 4);
        let level = &mut doc.levels[0];
        level.smoke = Some(Default::default());
        let above = above_ground(&doc, false);
        let l = &above.levels[0];
        assert!(l.terrain.is_none() && l.water.is_none() && l.smoke.is_none());
        assert!(!above.lighting.enabled);
        assert!(above_ground(&doc, true).lighting.enabled);
    }

    #[test]
    fn numbers_are_short_and_plain() {
        assert_eq!(number(612.0), "612");
        assert_eq!(number(595.2756), "595.276");
        assert_eq!(number(0.5), "0.5");
        assert_eq!(number(-0.0001), "0");
        assert_eq!(number(1e-7), "0");
    }

    /// The page dictionaries, contents and pictures of `pdf`, found by
    /// where the cross-reference table says each object is.
    fn objects(pdf: &[u8]) -> Vec<String> {
        let find = |from: usize, what: &[u8]| {
            pdf[from..]
                .windows(what.len())
                .position(|w| w == what)
                .map(|i| from + i)
        };
        let tail = String::from_utf8_lossy(&pdf[pdf.len() - 40..]).into_owned();
        let start: usize = tail
            .rsplit("startxref\n")
            .next()
            .unwrap()
            .lines()
            .next()
            .unwrap()
            .parse()
            .unwrap();
        let table = String::from_utf8_lossy(&pdf[start..]).into_owned();
        table
            .lines()
            .skip(3)
            .take_while(|l| l.ends_with(" n "))
            .enumerate()
            .map(|(i, l)| {
                let at: usize = l[..10].parse().unwrap();
                let head = format!("{} 0 obj", i + 1);
                assert!(
                    pdf[at..].starts_with(head.as_bytes()),
                    "object {} at {at}",
                    i + 1
                );
                let end = find(at, b"endobj").unwrap();
                String::from_utf8_lossy(&pdf[at..end]).into_owned()
            })
            .collect()
    }

    #[test]
    fn the_pdf_has_a_page_and_a_picture_for_each_sheet() {
        let cells = UVec2::new(30, 20);
        let options = inch(10, Some(Paper::Letter));
        let layout = Layout::new(cells, &options);
        let size = cells * 10;
        let picture = GrayImage::from_fn(size.x, size.y, |x, y| image::Luma([(x ^ y) as u8]));
        let mut pdf = Vec::new();
        write_pdf(&picture, &layout, &mut pdf).unwrap();
        assert!(pdf.starts_with(b"%PDF-1.7"));
        assert!(pdf.ends_with(b"%%EOF\n"));
        let objects = objects(&pdf);
        assert_eq!(objects.len(), 3 + 3 * layout.pages.len());
        assert!(objects[1].contains("/Count 9"));
        let content = &objects[4];
        assert!(content.contains("/Map Do"), "{content}");
        assert!(content.contains("(Row 1 of 3, column 1 of 3."), "{content}");
        let image = &objects[5];
        assert!(image.contains("/Width 100 /Height 70"), "{image}");

        // The picture comes back out as it went in.
        let last = layout.pages[8];
        let image = &objects[3 + 3 * 8 + 2];
        // The last picture is the last stream.
        let raw = {
            let at = pdf.windows(10).rposition(|w| w == b">>\nstream\n").unwrap() + 10;
            let length: usize = image
                .split("/Length ")
                .nth(1)
                .unwrap()
                .split(' ')
                .next()
                .unwrap()
                .parse()
                .unwrap();
            pdf[at..at + length].to_vec()
        };
        let mut unpacked = Vec::new();
        std::io::Read::read_to_end(&mut flate2::read::ZlibDecoder::new(&raw[..]), &mut unpacked)
            .unwrap();
        let w = last.pixels.x as usize;
        let mut rows: Vec<Vec<u8>> = Vec::new();
        for line in unpacked.chunks(w + 1) {
            assert_eq!(line[0], 4);
            let up = rows.last().cloned().unwrap_or(vec![0; w]);
            let mut row = vec![0u8; w];
            for i in 0..w {
                let a = if i > 0 { row[i - 1] } else { 0 } as i16;
                let b = up[i] as i16;
                let c = if i > 0 { up[i - 1] } else { 0 } as i16;
                let p = a + b - c;
                let (pa, pb, pc) = ((p - a).abs(), (p - b).abs(), (p - c).abs());
                let guess = if pa <= pb && pa <= pc {
                    a
                } else if pb <= pc {
                    b
                } else {
                    c
                };
                row[i] = line[i + 1].wrapping_add(guess as u8);
            }
            rows.push(row);
        }
        assert_eq!(rows.len(), last.pixels.y as usize);
        for (y, row) in rows.iter().enumerate() {
            for (x, &v) in row.iter().enumerate() {
                let at = last.from + UVec2::new(x as u32, y as u32);
                assert_eq!(v, picture.get_pixel(at.x, at.y).0[0]);
            }
        }
    }

    #[test]
    fn a_huge_page_is_given_in_bigger_units() {
        let layout = Layout::new(UVec2::new(300, 10), &inch(1, None));
        let picture = GrayImage::new(300, 10);
        let mut pdf = Vec::new();
        write_pdf(&picture, &layout, &mut pdf).unwrap();
        let page = &objects(&pdf)[3];
        // 300 inches is 21600 points: in units of two points.
        assert!(
            page.contains("/MediaBox [0 0 10800 360] /UserUnit 2"),
            "{page}"
        );
        let content = &objects(&pdf)[4];
        assert!(content.starts_with("5 0 obj\n<< /Length"), "{content}");
        assert!(content.contains("0.5 0 0 0.5 0 0 cm"), "{content}");
    }
}
