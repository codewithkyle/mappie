//! LUTs (colour lookup tables): pictures that say what each colour becomes,
//! made in photo and video editors to give a whole look at once. A map
//! keeps the ones it uses in its own file, so it looks the same wherever
//! it's opened, and a level's [`Look`](crate::Look) picks one of them.

use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::{Document, ElementId};

/// The kinds of picture a LUT can be read from, by file extension.
pub const EXTENSIONS: &[&str] = &["png", "webp", "jpg", "jpeg"];

/// Steps a side that a LUT is kept with at most. Colours between steps are
/// blended, so more only makes the map's file bigger.
const MAX_SIDE: u32 = 64;
/// With fewer steps than this it's some other little picture.
const MIN_SIDE: u32 = 8;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("it isn't a picture that can be read ({0})")]
    Picture(#[from] image::ImageError),
    #[error(
        "a {0} × {1} picture can't be a LUT. They're a strip or grid of squares, \
         such as 1024 × 32 or 512 × 512, or a HALD image"
    )]
    Size(u32, u32),
    #[error("it's the size of a LUT, but its colours aren't laid out like one")]
    Colors,
}

/// One of a map's LUTs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Lut {
    pub id: ElementId,
    pub name: String,
    #[serde(rename = "image", with = "as_png")]
    pub cube: Cube,
}

/// What every colour becomes, for a number of evenly spaced steps of red,
/// green and blue (sRGB-encoded).
#[derive(Clone, Default, PartialEq)]
pub struct Cube {
    side: u32,
    /// Red, green and blue bytes; the step of red changes fastest, then
    /// green's.
    texels: Arc<[u8]>,
}

impl std::fmt::Debug for Cube {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Cube({} a side)", self.side)
    }
}

/// How a picture lays a cube out.
#[derive(Clone, Copy)]
enum Layout {
    /// Squares of red across and green down, one for each step of blue, in
    /// rows of `columns`.
    Squares { columns: u32 },
    /// Every colour in order, row by row: a HALD image.
    Rows { width: u32 },
}

impl Cube {
    /// Reads a picture of a LUT: squares in a strip or a grid, with green
    /// going either way, or a HALD image.
    pub fn from_picture(bytes: &[u8]) -> Result<Self, Error> {
        let picture = image::load_from_memory(bytes)?.into_rgb8();
        let (width, height) = picture.dimensions();
        let count = u64::from(width) * u64::from(height);
        let side = (count as f64).cbrt().round() as u32;
        if side < MIN_SIDE || u64::from(side).pow(3) != count {
            return Err(Error::Size(width, height));
        }
        let mut layouts = Vec::new();
        if width % side == 0 && height % side == 0 {
            layouts.push(Layout::Squares {
                columns: width / side,
            });
        }
        // The same size can be either, so the colours decide.
        if width == height {
            layouts.push(Layout::Rows { width });
        }
        let (roughness, squares, mut cube) = (layouts.into_iter())
            .map(|layout| {
                let cube = Self::laid_out(&picture, side, layout);
                let squares = matches!(layout, Layout::Squares { .. });
                (cube.roughness(), squares, cube)
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .ok_or(Error::Size(width, height))?;
        // Going from black to white in each colour at once would be 765.
        if roughness > 1200.0 {
            return Err(Error::Colors);
        }
        if squares && cube.is_upside_down() {
            cube = Self::made(side, |[r, g, b]| cube.at([r, side - 1 - g, b]));
        }
        Ok(cube.within(MAX_SIDE))
    }

    fn made(side: u32, color: impl Fn([u32; 3]) -> [u8; 3]) -> Self {
        let mut texels = Vec::with_capacity(side.pow(3) as usize * 3);
        for b in 0..side {
            for g in 0..side {
                for r in 0..side {
                    texels.extend(color([r, g, b]));
                }
            }
        }
        Self {
            side,
            texels: texels.into(),
        }
    }

    fn laid_out(picture: &image::RgbImage, side: u32, layout: Layout) -> Self {
        Self::made(side, |[r, g, b]| {
            let (x, y) = match layout {
                Layout::Squares { columns } => (b % columns * side + r, b / columns * side + g),
                Layout::Rows { width } => {
                    let i = r + (g + b * side) * side;
                    (i % width, i / width)
                }
            };
            picture.get_pixel(x, y).0
        })
    }

    fn at(&self, [r, g, b]: [u32; 3]) -> [u8; 3] {
        let i = (r + (g + b * self.side) * self.side) as usize * 3;
        [self.texels[i], self.texels[i + 1], self.texels[i + 2]]
    }

    /// How many steps of each colour there are.
    pub fn side(&self) -> u32 {
        self.side
    }

    /// Its colours as red, green, blue and 255, the step of red changing
    /// fastest, then green's.
    pub fn rgba(&self) -> Vec<u8> {
        let colors = self.texels.chunks_exact(3);
        colors.flat_map(|c| [c[0], c[1], c[2], 255]).collect()
    }

    /// One from its colours as [`Cube::rgba`] gives them, if there are as
    /// many as `side` says.
    pub fn from_rgba(side: u32, rgba: &[u8]) -> Option<Self> {
        let colors = rgba.chunks_exact(4);
        let fits = side > 1 && side <= MAX_SIDE && rgba.len() == side.pow(3) as usize * 4;
        fits.then(|| Self {
            side,
            texels: colors.flat_map(|c| [c[0], c[1], c[2]]).collect(),
        })
    }

    /// Whether this is `other` itself, or a clone of it.
    pub fn is_same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.texels, &other.texels)
    }

    /// How far the colours go, all steps added up, from one side of the
    /// cube to the other: 255 if it changes nothing, and far more if what
    /// was read as a cube isn't one.
    fn roughness(&self) -> f64 {
        let last = self.side - 1;
        let mut total = 0;
        for b in 0..self.side {
            for g in 0..self.side {
                for r in 0..self.side {
                    let here = self.at([r, g, b]);
                    let next = [[r + 1, g, b], [r, g + 1, b], [r, g, b + 1]];
                    for n in next.into_iter().filter(|n| n.iter().all(|&i| i <= last)) {
                        let there = self.at(n);
                        let apart = here.iter().zip(there).map(|(a, b)| a.abs_diff(b));
                        total += apart.map(u64::from).sum::<u64>();
                    }
                }
            }
        }
        total as f64 / (3.0 * f64::from(self.side).powi(2))
    }

    /// Whether green goes from the most to the least. Some programs count
    /// a picture's rows from the bottom. More of any colour makes things
    /// brighter (or darker, in a negative), so green should do as the
    /// others do.
    fn is_upside_down(&self) -> bool {
        let mut trend = [0i64; 3];
        let middle = i64::from(self.side) - 1;
        for b in 0..self.side {
            for g in 0..self.side {
                for r in 0..self.side {
                    let light: i64 = self.at([r, g, b]).map(i64::from).iter().sum();
                    for (t, step) in trend.iter_mut().zip([r, g, b]) {
                        *t += light * (2 * i64::from(step) - middle);
                    }
                }
            }
        }
        let [red, green, blue] = trend;
        match red + blue {
            0 => green < 0,
            others => (green < 0) != (others < 0) && green != 0,
        }
    }

    /// The same with at most `most` steps a side.
    fn within(self, most: u32) -> Self {
        if self.side <= most {
            return self;
        }
        let scale = (self.side - 1) as f32 / (most - 1) as f32;
        Self::made(most, |steps| {
            let at = steps.map(|s| s as f32 * scale);
            let from = at.map(|a| (a as u32).min(self.side - 2));
            let mut sum = [0.0; 3];
            for corner in 0..8u32 {
                let up = [corner & 1, corner >> 1 & 1, corner >> 2];
                let share: f32 = (0..3)
                    .map(|i| {
                        let past = at[i] - from[i] as f32;
                        if up[i] == 1 { past } else { 1.0 - past }
                    })
                    .product();
                let color = self.at(std::array::from_fn(|i| from[i] + up[i]));
                for (s, c) in sum.iter_mut().zip(color) {
                    *s += f32::from(c) * share;
                }
            }
            sum.map(|s| s.round() as u8)
        })
    }
}

impl Document {
    pub fn lut(&self, id: ElementId) -> Option<&Lut> {
        self.luts.iter().find(|l| l.id == id)
    }

    /// Keeps a LUT in the map, for levels' looks to use by the id returned.
    /// One that's already there isn't kept twice.
    pub fn add_lut(&mut self, name: &str, cube: Cube) -> ElementId {
        if let Some(lut) = self.luts.iter().find(|l| l.cube == cube) {
            return lut.id;
        }
        let taken = |n: &str| self.luts.iter().any(|l| l.name == n);
        let name = std::iter::once(name.to_owned())
            .chain((2..).map(|i| format!("{name} {i}")))
            .find(|n| !taken(n))
            .unwrap_or_default();
        let id = self.next_id;
        self.next_id += 1;
        self.luts.push(Lut { id, name, cube });
        id
    }

    /// Takes a LUT out of the map, and out of every level's look.
    pub fn remove_lut(&mut self, id: ElementId) {
        self.luts.retain(|l| l.id != id);
        for level in &mut self.levels {
            level.look.lut.take_if(|l| *l == id);
        }
    }

    /// Takes out LUTs that were too damaged to read, and returns their
    /// names.
    pub(crate) fn drop_broken_luts(&mut self) -> Vec<String> {
        let broken = self.luts.extract_if(.., |l| l.cube.side < 2);
        let names = broken.map(|l| l.name).collect();
        let kept: Vec<ElementId> = self.luts.iter().map(|l| l.id).collect();
        for level in &mut self.levels {
            level.look.lut.take_if(|l| !kept.contains(l));
        }
        names
    }
}

/// Saved as a PNG, a square for each step of blue from the top down, in
/// base64. One that can't be read is left empty, so that it doesn't keep
/// the rest of the map from opening.
mod as_png {
    use std::io::Cursor;

    use base64::Engine;
    use base64::engine::general_purpose::STANDARD;
    use image::codecs::png::{CompressionType, FilterType, PngEncoder};
    use image::{ExtendedColorType, ImageEncoder};
    use serde::{Deserialize, Deserializer, Serializer, ser::Error};

    use super::Cube;

    pub fn serialize<S: Serializer>(cube: &Cube, s: S) -> Result<S::Ok, S::Error> {
        if cube.side == 0 {
            return s.serialize_str("");
        }
        let mut png = Cursor::new(Vec::new());
        PngEncoder::new_with_quality(&mut png, CompressionType::Best, FilterType::Adaptive)
            .write_image(
                &cube.texels,
                cube.side,
                cube.side * cube.side,
                ExtendedColorType::Rgb8,
            )
            .map_err(S::Error::custom)?;
        s.serialize_str(&STANDARD.encode(png.into_inner()))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Cube, D::Error> {
        Ok(read(&String::deserialize(d)?).unwrap_or_default())
    }

    fn read(saved: &str) -> Option<Cube> {
        let png = STANDARD.decode(saved).ok()?;
        let picture = image::load_from_memory(&png).ok()?.into_rgb8();
        let (side, height) = picture.dimensions();
        let fits = (2..=super::MAX_SIDE).contains(&side) && height == side * side;
        fits.then(|| Cube {
            side,
            texels: picture.into_raw().into(),
        })
    }
}

#[cfg(test)]
mod tests {
    use image::{Rgb, RgbImage};

    use super::*;

    /// What a LUT makes of a colour, all 0 to 1.
    type Grade = fn([f32; 3]) -> [f32; 3];

    const GRADES: [(&str, Grade); 5] = [
        ("nothing", |c| c),
        ("warm", |[r, g, b]| [r.sqrt(), g, b * b * 0.8]),
        ("grey", |[r, g, b]| [0.3 * r + 0.6 * g + 0.1 * b; 3]),
        ("negative", |c| c.map(|c| 1.0 - c)),
        ("swapped", |[r, g, b]| [g, b, r]),
    ];

    fn graded(grade: Grade, side: u32) -> Cube {
        Cube::made(side, |steps| {
            grade(steps.map(|s| s as f32 / (side - 1) as f32)).map(|c| (c * 255.0).round() as u8)
        })
    }

    fn png(picture: &RgbImage) -> Vec<u8> {
        let mut bytes = std::io::Cursor::new(Vec::new());
        picture
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        bytes.into_inner()
    }

    /// `cube` as squares in rows of `columns`.
    fn squares(cube: &Cube, columns: u32, upside_down: bool) -> Vec<u8> {
        let n = cube.side;
        png(&RgbImage::from_fn(columns * n, n / columns * n, |x, y| {
            let g = if upside_down { n - 1 - y % n } else { y % n };
            Rgb(cube.at([x % n, g, x / n + y / n * columns]))
        }))
    }

    fn hald(cube: &Cube, level: u32) -> Vec<u8> {
        let raw = cube.texels.to_vec();
        png(&RgbImage::from_raw(level.pow(3), level.pow(3), raw).unwrap())
    }

    #[test]
    fn every_layout_reads_the_same() {
        for (name, grade) in GRADES {
            for (side, columns) in [(16, 16), (16, 4), (16, 1), (32, 32), (32, 8)] {
                let cube = graded(grade, side);
                for upside_down in [false, true] {
                    let read = Cube::from_picture(&squares(&cube, columns, upside_down)).unwrap();
                    let what = format!("{name}, {side} in {columns}, {upside_down}");
                    assert!(read == cube, "{what}");
                }
            }
            // As big as 4 by 4 squares of 16.
            let cube = graded(grade, 16);
            let read = Cube::from_picture(&hald(&cube, 4)).unwrap();
            assert!(read == cube, "{name}, HALD");
        }
    }

    #[test]
    fn big_ones_are_kept_smaller() {
        for (name, grade) in GRADES {
            let read = Cube::from_picture(&hald(&graded(grade, 100), 10)).unwrap();
            assert_eq!(read.side(), MAX_SIDE);
            let want = graded(grade, MAX_SIDE);
            let off = (read.texels.iter().zip(want.texels.iter())).map(|(a, b)| a.abs_diff(*b));
            // Steep near black, where `warm` takes a root.
            let most = if name == "warm" { 16 } else { 1 };
            assert!(off.max().unwrap() <= most, "{name}");
        }
    }

    #[test]
    fn other_pictures_are_turned_down() {
        assert!(matches!(
            Cube::from_picture(b"not a picture"),
            Err(Error::Picture(_))
        ));
        let photo = |w, h| {
            png(&RgbImage::from_fn(w, h, |x, y| {
                let wave = |f: f32| ((x as f32 * f).sin() * (y as f32 * f).cos() * 120.0) as u8;
                Rgb([wave(0.05), wave(0.08), wave(0.02)])
            }))
        };
        assert!(matches!(
            Cube::from_picture(&photo(800, 600)),
            Err(Error::Size(800, 600))
        ));
        assert!(matches!(
            Cube::from_picture(&photo(512, 512)),
            Err(Error::Colors)
        ));
    }

    #[test]
    fn a_map_keeps_its_luts_in_its_file() {
        let mut doc = Document::new(4, 3);
        let saved = serde_json::to_value(&doc).unwrap();
        assert!(saved.get("luts").is_none());

        let [warm, grey] = [GRADES[1].1, GRADES[2].1].map(|g| graded(g, 32));
        let a = doc.add_lut("Film", warm.clone());
        let b = doc.add_lut("Film", grey.clone());
        assert_eq!(doc.add_lut("Same again", warm.clone()), a);
        let names: Vec<&str> = doc.luts.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(names, ["Film", "Film 2"]);
        doc.levels[0].look.lut = Some(b);
        doc.levels[0].look.lut_strength = 0.5;

        let mut back = Document::from_json(&doc.to_json().unwrap()).unwrap();
        assert_eq!(back.luts, doc.luts);
        assert_eq!(back.levels[0].look, doc.levels[0].look);
        assert!(back.lut(b).unwrap().cube == grey);

        back.remove_lut(b);
        assert_eq!(back.levels[0].look.lut, None);
        assert_eq!(back.luts.len(), 1);
        // Its id isn't given to another.
        assert!(back.add_lut("Grey", grey) > b);
    }

    #[test]
    fn a_damaged_lut_doesnt_keep_a_map_from_opening() {
        let mut doc = Document::new(4, 3);
        let id = doc.add_lut("Film", graded(GRADES[1].1, 16));
        doc.levels[0].look.lut = Some(id);
        let mut json = serde_json::to_value(&doc).unwrap();
        json["luts"][0]["image"] = "AAAA".into();
        json["next_id"] = 0.into();
        let (back, notes) = Document::load(&serde_json::to_vec(&json).unwrap()).unwrap();
        assert!(back.luts.is_empty());
        assert_eq!(back.levels[0].look.lut, None);
        assert!(notes[0].contains("Film"), "{notes:?}");

        // New elements stay clear of a LUT's id.
        let mut json = serde_json::to_value(&doc).unwrap();
        json["next_id"] = 0.into();
        let back = Document::from_json(&serde_json::to_vec(&json).unwrap()).unwrap();
        assert!(back.next_id > id);
    }
}
