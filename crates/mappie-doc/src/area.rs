//! Painted areas: a mask over the map, edited with a brush and drawn from
//! its outline. A cave is one.
//!
//! Each sample is 0 (outside) to 255 (inside), and the outline runs where
//! the samples cross halfway, so soft brushes and anti-aliased fills give
//! edges that bend smoothly within a sample.

use std::collections::HashMap;

use glam::{IVec2, UVec2, Vec2};
use serde::{Deserialize, Serialize};

use crate::geom::{distance_to_segment, in_rings};
use crate::resize::Margins;
use crate::terrain::{Brush, Region};
use crate::{Grid, Level};

/// Samples per grid cell along each axis of a new mask.
pub const SAMPLES_PER_CELL: u32 = 8;
const FULL: u8 = 255;
/// Where the outline runs: halfway between empty and full.
const LEVEL: f32 = 127.5;
/// How far (in samples) outlines may stray from the marching-squares
/// contour when they're simplified.
const SIMPLIFY: f32 = 0.2;
/// How far (in samples) the smoothing brush averages over.
const SMOOTH_REACH: i32 = 3;

/// A grid of samples over the whole map.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Mask {
    pub samples_per_cell: u32,
    /// Samples across and down.
    pub width: u32,
    pub height: u32,
    /// Row-major, one byte a sample. Saved run-length encoded, since most
    /// of a map is usually all one value.
    #[serde(with = "rle")]
    pub data: Vec<u8>,
}

impl Mask {
    /// An empty mask over `grid`.
    pub fn new(grid: &Grid) -> Self {
        let spc = SAMPLES_PER_CELL;
        let (width, height) = (grid.width * spc, grid.height * spc);
        Self {
            samples_per_cell: spc,
            width,
            height,
            data: vec![0; (width * height) as usize],
        }
    }

    /// Whether it has the right number of samples for `grid`.
    pub fn fits(&self, grid: &Grid) -> bool {
        let spc = self.samples_per_cell;
        spc > 0
            && self.width == grid.width * spc
            && self.height == grid.height * spc
            && self.data.len() == (self.width * self.height) as usize
    }

    /// Makes a mask read from a file safe to use: one whose samples aren't
    /// as many as its size says, or that's bigger than any map, becomes
    /// the empty mask, which everything treats as not there yet. Returns
    /// whether it had to.
    pub(crate) fn repair(&mut self) -> bool {
        let side = Grid::MAX_SIDE * SAMPLES_PER_CELL;
        let sound = self.width <= side
            && self.height <= side
            && self.data.len() == self.width as usize * self.height as usize
            && (self.samples_per_cell > 0 || self.data.is_empty());
        if !sound {
            *self = Self::default();
        }
        !sound
    }

    /// Nothing is painted.
    pub fn is_blank(&self) -> bool {
        self.data.iter().all(|&v| v == 0)
    }

    /// World units between samples.
    pub fn spacing(&self, cell_size: f32) -> f32 {
        cell_size / self.samples_per_cell.max(1) as f32
    }

    /// Sample `(x, y)`, or 0 off the mask.
    pub fn at(&self, x: i32, y: i32) -> u8 {
        if x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 {
            return 0;
        }
        self.data[(y as u32 * self.width + x as u32) as usize]
    }

    /// The mask's value at world point `p`, blended between samples, 0..255.
    pub fn value_at(&self, p: Vec2, cell_size: f32) -> f32 {
        let q = p / self.spacing(cell_size) - 0.5;
        let base = q.floor();
        let f = q - base;
        let (x, y) = (base.x as i32, base.y as i32);
        let v = |dx, dy| f32::from(self.at(x + dx, y + dy));
        let top = v(0, 0) + (v(1, 0) - v(0, 0)) * f.x;
        let bottom = v(0, 1) + (v(1, 1) - v(0, 1)) * f.x;
        top + (bottom - top) * f.y
    }

    /// Whether world point `p` is inside.
    pub fn contains(&self, p: Vec2, cell_size: f32) -> bool {
        self.value_at(p, cell_size) >= LEVEL
    }

    fn rows(&self, region: Region) -> impl Iterator<Item = std::ops::Range<usize>> + use<> {
        let width = self.width;
        (region.y..region.y + region.height).map(move |y| {
            let start = (y * width + region.x) as usize;
            start..start + region.width as usize
        })
    }

    /// The samples of `region`, one row after another.
    pub fn read(&self, region: Region) -> Vec<u8> {
        self.rows(region)
            .flat_map(|r| self.data[r].iter().copied())
            .collect()
    }

    /// Puts back samples [`Mask::read`] took.
    pub fn write(&mut self, region: Region, bytes: &[u8]) {
        let mut from = 0;
        for row in self.rows(region) {
            let to = from + row.len();
            self.data[row].copy_from_slice(&bytes[from..to]);
            from = to;
        }
    }

    /// The samples within `reach` world units of the box `low..high`,
    /// clamped to the mask. `None` if that's none of them.
    fn samples_near(&self, low: Vec2, high: Vec2, reach: f32, spacing: f32) -> Option<Region> {
        if self.width == 0 || self.height == 0 {
            return None;
        }
        let lo = ((low - reach) / spacing - 0.5).floor();
        let hi = ((high + reach) / spacing - 0.5).ceil();
        let last = Vec2::new(self.width as f32 - 1.0, self.height as f32 - 1.0);
        if hi.x < 0.0 || hi.y < 0.0 || lo.x > last.x || lo.y > last.y {
            return None;
        }
        let lo = lo.max(Vec2::ZERO).as_uvec2();
        let hi = hi.min(last).as_uvec2();
        Some(Region::spanning(lo, hi))
    }

    /// Fills the polygon `rings` (world space; holes as further rings,
    /// even-odd) with `inside`, or empties it if `inside` is false. Edges
    /// are anti-aliased so the outline follows the polygon exactly.
    /// Returns the samples that changed.
    pub fn fill(&mut self, rings: &[Vec<Vec2>], inside: bool, cell_size: f32) -> Option<Region> {
        let spacing = self.spacing(cell_size);
        let points = rings.iter().flatten();
        let low = points.clone().fold(Vec2::INFINITY, |a, &b| a.min(b));
        let high = points.fold(Vec2::NEG_INFINITY, |a, &b| a.max(b));
        let region = self.samples_near(low, high, spacing, spacing)?;
        let mut changed: Option<Region> = None;
        for y in region.y..region.y + region.height {
            for x in region.x..region.x + region.width {
                let p = (UVec2::new(x, y).as_vec2() + 0.5) * spacing;
                let edge = rings
                    .iter()
                    .flat_map(|r| ring_segments(r))
                    .map(|(a, b)| distance_to_segment(p, a, b))
                    .fold(f32::INFINITY, f32::min);
                let depth = if in_rings(rings, p) { edge } else { -edge };
                let cover = (0.5 + depth / spacing).clamp(0.0, 1.0);
                let index = (y * self.width + x) as usize;
                let old = self.data[index];
                let new = if inside {
                    old.max((cover * FULL as f32).round() as u8)
                } else {
                    old.min(((1.0 - cover) * FULL as f32).round() as u8)
                };
                if new != old {
                    self.data[index] = new;
                    let at = Region::spanning(UVec2::new(x, y), UVec2::new(x, y));
                    changed = Some(changed.map_or(at, |r| r.union(at)));
                }
            }
        }
        changed
    }

    /// The edges of the painted parts as closed loops in world space. The
    /// inside is always on the loop's right as drawn on screen (y down):
    /// outer edges go one way round and the edges of holes the other.
    pub fn outlines(&self, cell_size: f32) -> Vec<Vec<Vec2>> {
        let spacing = self.spacing(cell_size);
        let Some((low, high)) = self.painted_bounds() else {
            return Vec::new();
        };
        // The cells between samples, one row and column past the painted
        // samples so every loop closes.
        let (low, high) = (low - IVec2::ONE, high);
        let value = |x: i32, y: i32| f32::from(self.at(x, y));
        let corner = |x: i32, y: i32| (Vec2::new(x as f32, y as f32) + 0.5) * spacing;
        // Edges between samples: horizontal ones from (x, y) to (x + 1, y),
        // vertical ones from (x, y) to (x, y + 1).
        let crossing = |(x, y, vertical): Edge| {
            let (bx, by) = if vertical { (x, y + 1) } else { (x + 1, y) };
            let (va, vb) = (value(x, y), value(bx, by));
            let t = (LEVEL - va) / (vb - va);
            corner(x, y).lerp(corner(bx, by), t)
        };

        let mut next: HashMap<Edge, Edge> = HashMap::new();
        for cy in low.y..=high.y {
            for cx in low.x..=high.x {
                let corners = [(cx, cy), (cx + 1, cy), (cx + 1, cy + 1), (cx, cy + 1)];
                let inside = corners.map(|(x, y)| value(x, y) >= LEVEL);
                if inside.iter().all(|&i| i == inside[0]) {
                    continue;
                }
                // Top, right, bottom, left; edge i runs from corner i to corner i + 1.
                let edges: [Edge; 4] = [
                    (cx, cy, false),
                    (cx + 1, cy, true),
                    (cx, cy + 1, false),
                    (cx, cy, true),
                ];
                let crosses: Vec<usize> = (0..4)
                    .filter(|&i| inside[i] != inside[(i + 1) % 4])
                    .collect();
                let pairs: Vec<(usize, usize)> = if crosses.len() == 2 {
                    vec![(crosses[0], crosses[1])]
                } else {
                    // A saddle: two corners each way. The middle decides
                    // which pair joins up across it.
                    let middle = corners.iter().map(|&(x, y)| value(x, y)).sum::<f32>() / 4.0;
                    if (middle >= LEVEL) == inside[0] {
                        // Corners 0 and 2 meet; cut off corners 1 and 3.
                        vec![(0, 1), (2, 3)]
                    } else {
                        vec![(3, 0), (1, 2)]
                    }
                };
                for (a, b) in pairs {
                    // The corner the two edges share, if they meet; one
                    // segment alone splits the cell, so any corner will do.
                    let reference = if (a + 1) % 4 == b {
                        b
                    } else if (b + 1) % 4 == a {
                        a
                    } else {
                        0
                    };
                    let (pa, pb) = (crossing(edges[a]), crossing(edges[b]));
                    let (rx, ry) = corners[reference];
                    let side = (pb - pa).perp_dot(corner(rx, ry) - pa);
                    // Inside goes on the right (positive perp_dot, y down).
                    if (side > 0.0) == inside[reference] {
                        next.insert(edges[a], edges[b]);
                    } else {
                        next.insert(edges[b], edges[a]);
                    }
                }
            }
        }

        let mut loops = Vec::new();
        let mut keys: Vec<Edge> = next.keys().copied().collect();
        keys.sort_unstable();
        for start in keys {
            if !next.contains_key(&start) {
                continue;
            }
            let mut ring = Vec::new();
            let mut at = start;
            while let Some(to) = next.remove(&at) {
                ring.push(crossing(at));
                at = to;
            }
            let ring = simplify_ring(&ring, SIMPLIFY * spacing);
            if ring.len() >= 3 {
                loops.push(ring);
            }
        }
        loops
    }

    /// The first and last painted sample in each direction.
    fn painted_bounds(&self) -> Option<(IVec2, IVec2)> {
        let mut low = IVec2::MAX;
        let mut high = IVec2::MIN;
        for (i, &v) in self.data.iter().enumerate() {
            if f32::from(v) >= LEVEL {
                let at = IVec2::new(
                    (i as u32 % self.width) as i32,
                    (i as u32 / self.width) as i32,
                );
                low = low.min(at);
                high = high.max(at);
            }
        }
        (low.x <= high.x).then_some((low, high))
    }

    /// Adds and removes samples for `margins`, while `grid` is still the
    /// old size. New samples are empty.
    pub(crate) fn resize(&mut self, grid: &Grid, margins: Margins) {
        if !self.fits(grid) {
            return;
        }
        let spc = self.samples_per_cell as i32;
        let old = IVec2::new(self.width as i32, self.height as i32);
        let new = margins.size(grid) * spc;
        let shift = IVec2::new(margins.left, margins.top) * spc;
        let mut data = vec![0; (new.x * new.y) as usize];
        let (left, right) = (shift.x.max(0), (old.x + shift.x).min(new.x));
        if left < right {
            let count = (right - left) as usize;
            for y in shift.y.max(0)..(old.y + shift.y).min(new.y) {
                let from = ((y - shift.y) * old.x + left - shift.x) as usize;
                let to = (y * new.x + left) as usize;
                data[to..to + count].copy_from_slice(&self.data[from..from + count]);
            }
        }
        self.width = new.x as u32;
        self.height = new.y as u32;
        self.data = data;
    }
}

/// An edge between two samples: `(x, y, vertical)`.
type Edge = (i32, i32, bool);

/// Each side of a closed ring.
fn ring_segments(ring: &[Vec2]) -> impl Iterator<Item = (Vec2, Vec2)> + '_ {
    (0..ring.len()).map(move |i| (ring[i], ring[(i + 1) % ring.len()]))
}

/// A closed ring with points dropped wherever that moves it less than
/// `tolerance` (Douglas-Peucker).
pub fn simplify_ring(ring: &[Vec2], tolerance: f32) -> Vec<Vec2> {
    let n = ring.len();
    if n < 4 {
        return ring.to_vec();
    }
    // Split at the point farthest from the first, and simplify each half.
    let far = (1..n)
        .max_by(|&a, &b| {
            ring[a]
                .distance_squared(ring[0])
                .total_cmp(&ring[b].distance_squared(ring[0]))
        })
        .unwrap_or(n / 2);
    let mut keep = vec![false; n + 1];
    keep[0] = true;
    keep[far] = true;
    keep[n] = true;
    let at = |i: usize| ring[i % n];
    let mut stack = vec![(0, far), (far, n)];
    while let Some((a, b)) = stack.pop() {
        let (pa, pb) = (at(a), at(b));
        let worst = (a + 1..b)
            .map(|i| (i, distance_to_segment(at(i), pa, pb)))
            .max_by(|x, y| x.1.total_cmp(&y.1));
        if let Some((i, d)) = worst
            && d > tolerance
        {
            keep[i] = true;
            stack.push((a, i));
            stack.push((i, b));
        }
    }
    (0..n).filter(|&i| keep[i]).map(|i| ring[i]).collect()
}

/// What a brush stroke does to a mask.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StrokeMode {
    Paint,
    Erase,
    /// Rounds the edge off where the brush goes.
    Smooth,
}

/// A brush stroke in progress. As with terrain, each sample keeps the most
/// the brush has covered it and changes from how it was when the stroke
/// began, so going over a spot again makes no difference.
pub struct Stroke {
    mode: StrokeMode,
    spacing: f32,
    start: Vec<u8>,
    coverage: Vec<f32>,
    touched: Option<Region>,
}

impl Stroke {
    pub fn begin(mask: &Mask, cell_size: f32, mode: StrokeMode) -> Self {
        Self {
            mode,
            spacing: mask.spacing(cell_size),
            start: mask.data.clone(),
            coverage: vec![0.0; mask.data.len()],
            touched: None,
        }
    }

    /// Runs the brush from `from` to `to`, returning the samples it changed.
    pub fn paint(
        &mut self,
        mask: &mut Mask,
        from: Vec2,
        to: Vec2,
        brush: &Brush,
    ) -> Option<Region> {
        if mask.data.len() != self.start.len() {
            return None;
        }
        let region = mask.samples_near(from.min(to), from.max(to), brush.radius, self.spacing)?;
        let mut changed: Option<Region> = None;
        for y in region.y..region.y + region.height {
            for x in region.x..region.x + region.width {
                let center = (UVec2::new(x, y).as_vec2() + 0.5) * self.spacing;
                let coverage = brush.coverage(distance_to_segment(center, from, to));
                let index = (y * mask.width + x) as usize;
                if coverage <= self.coverage[index] {
                    continue;
                }
                self.coverage[index] = coverage;
                let start = f32::from(self.start[index]);
                let target = match self.mode {
                    StrokeMode::Paint => FULL as f32,
                    StrokeMode::Erase => 0.0,
                    StrokeMode::Smooth => self.average(mask, x as i32, y as i32),
                };
                let new = (start + (target - start) * coverage).round() as u8;
                if new != mask.data[index] {
                    mask.data[index] = new;
                    let at = Region::spanning(UVec2::new(x, y), UVec2::new(x, y));
                    changed = Some(changed.map_or(at, |r| r.union(at)));
                }
            }
        }
        if let Some(r) = changed {
            self.touched = Some(self.touched.map_or(r, |t| t.union(r)));
        }
        changed
    }

    /// The mean of the samples around `(x, y)` as they were when the stroke
    /// began.
    fn average(&self, mask: &Mask, x: i32, y: i32) -> f32 {
        let (w, h) = (mask.width as i32, mask.height as i32);
        let mut sum = 0.0;
        let mut count = 0.0;
        for dy in -SMOOTH_REACH..=SMOOTH_REACH {
            for dx in -SMOOTH_REACH..=SMOOTH_REACH {
                let (sx, sy) = (x + dx, y + dy);
                let v = if sx < 0 || sy < 0 || sx >= w || sy >= h {
                    0.0
                } else {
                    f32::from(self.start[(sy * w + sx) as usize])
                };
                sum += v;
                count += 1.0;
            }
        }
        sum / count
    }

    fn start_of(&self, mask: &Mask, region: Region) -> Vec<u8> {
        mask.rows(region)
            .flat_map(|r| self.start[r].iter().copied())
            .collect()
    }

    /// Ends the stroke, returning what it did, if anything.
    pub fn finish(self, mask: &Mask) -> Option<MaskChange> {
        let region = self.touched?;
        let before = self.start_of(mask, region);
        let after = mask.read(region);
        (before != after).then_some(MaskChange {
            region,
            before,
            after,
        })
    }

    /// Puts back what the stroke changed, returning where.
    pub fn cancel(self, mask: &mut Mask) -> Option<Region> {
        let region = self.touched?;
        if mask.data.len() == self.start.len() {
            let before = self.start_of(mask, region);
            mask.write(region, &before);
        }
        Some(region)
    }
}

/// Samples that changed, for undo.
#[derive(Debug, Clone, PartialEq)]
pub struct MaskChange {
    pub region: Region,
    pub before: Vec<u8>,
    pub after: Vec<u8>,
}

impl MaskChange {
    /// What filling (or emptying) `rings` did to `mask`, which had `old` samples.
    pub fn between(old: &Mask, new: &Mask, region: Region) -> Option<Self> {
        let (before, after) = (old.read(region), new.read(region));
        (before != after).then_some(Self {
            region,
            before,
            after,
        })
    }

    pub(crate) fn apply(&self, mask: &mut Mask, undo: bool) {
        mask.write(self.region, if undo { &self.before } else { &self.after });
    }
}

/// Something a level has one of, or none, that's painted on as masks: a
/// cave, water, smoke. Saying these few things about it is all a new one
/// needs for its strokes, fills and settings to be undo steps
/// ([`Change`], [`crate::edit::Edit::painted`]).
pub trait Painted: Clone + std::fmt::Debug + Sized {
    /// Which of its masks, for something with more than one.
    type Part: Copy + std::fmt::Debug;

    /// The level's, if it has one.
    fn on(level: &mut Level) -> &mut Option<Self>;
    fn mask(&self, part: Self::Part) -> &Mask;
    fn mask_mut(&mut self, part: Self::Part) -> &mut Mask;
    /// `change` as what a step holds, which is how a step knows whose it is.
    fn payload(change: Change<Self>) -> crate::edit::Payload;
}

/// A change to something painted on a level, for undo.
// Few are kept, so their size doesn't matter.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone)]
pub enum Change<T: Painted> {
    /// Its settings changed, or it came or went, so keep all of it.
    Replaced { before: Option<T>, after: Option<T> },
    /// A stroke or fill, keeping only the samples it reached.
    Painted { part: T::Part, change: MaskChange },
}

impl<T: Painted> Change<T> {
    /// Makes the change to `level`, or takes it back.
    pub(crate) fn apply(&self, level: &mut Level, undo: bool) {
        match self {
            Self::Replaced { before, after } => {
                *T::on(level) = if undo { before } else { after }.clone();
            }
            Self::Painted { part, change } => {
                if let Some(it) = T::on(level) {
                    change.apply(it.mask_mut(*part), undo);
                }
            }
        }
    }

    /// Whether it keeps the whole thing, so that of two in a row only the
    /// later one's `after` matters.
    pub(crate) fn is_whole(&self) -> bool {
        matches!(self, Self::Replaced { .. })
    }

    /// Takes in `later`, which followed it, when both are whole.
    pub(crate) fn fold(&mut self, later: Self) {
        if let (Self::Replaced { after, .. }, Self::Replaced { after: now, .. }) = (self, later) {
            *after = now;
        }
    }
}

/// Run-length encoding then base64: pairs of (value, run length as a
/// little-endian base-128 varint).
mod rle {
    use base64::Engine;
    use base64::engine::general_purpose::STANDARD;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn encode(data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut i = 0;
        while i < data.len() {
            let value = data[i];
            let run = data[i..].iter().take_while(|&&v| v == value).count();
            out.push(value);
            let mut n = run;
            loop {
                let byte = (n & 0x7f) as u8;
                n >>= 7;
                if n == 0 {
                    out.push(byte);
                    break;
                }
                out.push(byte | 0x80);
            }
            i += run;
        }
        out
    }

    /// More samples than the biggest map has: a run length that says more
    /// is damage, not something to make room for.
    const MAX_SAMPLES: usize = 1 << 26;

    pub fn decode(bytes: &[u8]) -> Result<Vec<u8>, &'static str> {
        let mut out = Vec::new();
        let mut it = bytes.iter();
        while let Some(&value) = it.next() {
            let mut run = 0usize;
            let mut shift = 0;
            loop {
                let &byte = it.next().ok_or("run length cut short")?;
                run |= usize::from(byte & 0x7f) << shift;
                shift += 7;
                if byte & 0x80 == 0 {
                    break;
                }
                if shift > 56 {
                    return Err("run length too long");
                }
            }
            if run > MAX_SAMPLES - out.len() {
                return Err("more samples than any map has");
            }
            out.resize(out.len() + run, value);
        }
        Ok(out)
    }

    pub fn serialize<S: Serializer>(bytes: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&STANDARD.encode(encode(bytes)))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        let s = String::deserialize(d)?;
        let bytes = STANDARD.decode(s).map_err(serde::de::Error::custom)?;
        decode(&bytes).map_err(serde::de::Error::custom)
    }
}

impl Mask {
    /// The samples (0..1) blurred so that a sharp edge fades out over about
    /// `width` samples, half of it on each side. The map's border isn't an
    /// edge: what's there goes on past it.
    pub fn blurred(&self, width: f32) -> Vec<f32> {
        let (w, h) = (self.width as usize, self.height as usize);
        let mut data: Vec<f32> = self.data.iter().map(|&v| f32::from(v) / 255.0).collect();
        // Three plain averages in a row come close to a Gaussian. Each
        // reaches this far, so together they fade over `width`.
        let reach = width / 6.0;
        if !reach.is_finite() || reach <= 0.0 || w == 0 || h == 0 {
            return data;
        }
        // Down the columns is along the rows of it turned on its side.
        let mut turned = vec![0.0; data.len()];
        for _ in 0..3 {
            average_rows(&mut data, w, reach);
        }
        transpose(&data, &mut turned, w);
        for _ in 0..3 {
            average_rows(&mut turned, h, reach);
        }
        transpose(&turned, &mut data, h);
        data
    }
}

/// Averages each value with those up to `reach` (not always a whole number)
/// either side of it in its row of `width`, taking a row's ends to go on.
fn average_rows(data: &mut [f32], width: usize, reach: f32) {
    let whole = reach as usize;
    let part = f64::from(reach.fract());
    let total = (2 * whole + 1) as f64 + 2.0 * part;
    let pad = whole + 1;
    // sums[i] is the sum of the first i values of the padded row.
    let mut sums = vec![0.0f64; width + 2 * pad + 1];
    for row in data.chunks_exact_mut(width) {
        for i in 0..width + 2 * pad {
            let v = row[i.saturating_sub(pad).min(width - 1)];
            sums[i + 1] = sums[i] + f64::from(v);
        }
        for (x, out) in row.iter_mut().enumerate() {
            let at = x + pad;
            let inner = sums[at + whole + 1] - sums[at - whole];
            let outer = sums[at + whole + 2] - sums[at - whole - 1];
            *out = ((inner + (outer - inner) * part) / total) as f32;
        }
    }
}

/// Writes `from`, in rows of `width`, to `to` with rows and columns swapped.
fn transpose(from: &[f32], to: &mut [f32], width: usize) {
    let height = from.len() / width;
    for (y, row) in from.chunks_exact(width).enumerate() {
        for (x, &v) in row.iter().enumerate() {
            to[x * height + y] = v;
        }
    }
}

/// How one mask differs from another.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Difference {
    /// Not at all.
    None,
    /// Only in samples within this.
    Within(Region),
    /// They aren't the same size, so there's no saying where.
    Everywhere,
}

impl Mask {
    /// Where its samples aren't `old`'s: what a stroke, a fill or an undo
    /// changed, without having to be told. What's worked out from a mask
    /// (its blur, the distances to its edge) is then redone only near there
    /// ([`Mask::blurred_near`], [`Mask::signed_distance_near`]).
    pub fn difference(&self, old: &Mask) -> Difference {
        if (self.width, self.height) != (old.width, old.height)
            || self.samples_per_cell != old.samples_per_cell
            || self.data.len() != old.data.len()
            || self.data.len() != (self.width * self.height) as usize
        {
            return Difference::Everywhere;
        }
        let w = self.width as usize;
        if w == 0 {
            return Difference::None;
        }
        let rows = || self.data.chunks_exact(w).zip(old.data.chunks_exact(w));
        let Some(top) = rows().position(|(a, b)| a != b) else {
            return Difference::None;
        };
        let bottom = rows().rposition(|(a, b)| a != b).unwrap_or(top);
        let (mut left, mut right) = (w, 0);
        for (a, b) in rows().skip(top).take(bottom - top + 1) {
            let differ = |(x, y): (&u8, &u8)| x != y;
            if let Some(first) = a.iter().zip(b).position(differ) {
                let last = a.iter().zip(b).rposition(differ).unwrap_or(first);
                left = left.min(first);
                right = right.max(last);
            }
        }
        Difference::Within(Region::spanning(
            UVec2::new(left as u32, top as u32),
            UVec2::new(right as u32, bottom as u32),
        ))
    }

    /// `region` with `by` more samples all round, as far as the mask goes.
    fn grown(&self, region: Region, by: u32) -> Region {
        let low = UVec2::new(region.x.saturating_sub(by), region.y.saturating_sub(by));
        let far = |from: u32, size: u32| from.saturating_add(size).saturating_add(by);
        let high = UVec2::new(
            far(region.x, region.width).min(self.width),
            far(region.y, region.height).min(self.height),
        );
        Region::spanning(low, high.max(low + 1) - 1)
    }

    /// The part of it within `region`, as a mask of its own.
    fn cropped(&self, region: Region) -> Mask {
        Mask {
            samples_per_cell: self.samples_per_cell,
            width: region.width,
            height: region.height,
            data: self.read(region),
        }
    }

    /// Works something out for the samples a change within `changed` could
    /// have altered, when a sample's value depends on nothing more than
    /// `reach` samples from it: from just enough of the mask around them,
    /// which is far less than all of it on a big map. Returns where they
    /// are, and their values in rows.
    fn near(
        &self,
        changed: Region,
        reach: u32,
        of: impl Fn(&Mask) -> Vec<f32>,
    ) -> (Region, Vec<f32>) {
        // Only as much of the change as is on the mask.
        let right = (changed.x.saturating_add(changed.width)).min(self.width);
        let bottom = (changed.y.saturating_add(changed.height)).min(self.height);
        if changed.x >= right || changed.y >= bottom {
            let nowhere = Region {
                x: 0,
                y: 0,
                width: 0,
                height: 0,
            };
            return (nowhere, Vec::new());
        }
        let low = UVec2::new(changed.x, changed.y);
        let changed = Region::spanning(low, UVec2::new(right, bottom) - 1);
        // What's altered is within reach of the change, and is right if
        // all that's within reach of it is there to work from.
        let altered = self.grown(changed, reach);
        let from = self.grown(altered, reach);
        let values = of(&self.cropped(from));
        let (x, y) = ((altered.x - from.x) as usize, (altered.y - from.y) as usize);
        let (w, h) = (altered.width as usize, altered.height as usize);
        let rows = values.chunks_exact(from.width as usize).skip(y).take(h);
        let near = rows.flat_map(|row| row[x..x + w].iter().copied()).collect();
        (altered, near)
    }

    /// [`Mask::blurred`], for only the samples that a change within
    /// `changed` could have altered.
    pub fn blurred_near(&self, width: f32, changed: Region) -> (Region, Vec<f32>) {
        // Each of the three averages reaches a sample further than its
        // whole part, either way.
        let each = (width / 6.0).max(0.0);
        let reach = if each.is_finite() {
            3 * (each as u32).saturating_add(1)
        } else {
            0
        };
        self.near(changed, reach.min(self.width.max(self.height)), |part| {
            part.blurred(width)
        })
    }

    /// [`Mask::signed_distance`], for only the samples that a change
    /// within `changed` could have altered: those within `limit` of it,
    /// as nothing further off was any nearer to what changed than `limit`.
    pub fn signed_distance_near(&self, limit: f32, changed: Region) -> (Region, Vec<f32>) {
        let reach = if limit.is_finite() {
            (limit.max(0.0).ceil() as u32).saturating_add(2)
        } else {
            u32::MAX
        };
        self.near(changed, reach.min(self.width.max(self.height)), |part| {
            part.signed_distance(limit)
        })
    }
}

/// Stands for "no edge anywhere near" in the distance transform.
const FAR: f32 = 1e20;

impl Mask {
    /// How far each sample is from the edge, in samples: positive inside,
    /// negative outside, crossing zero where the outline runs. Samples
    /// next to the edge use their own value, so soft edges stay smooth.
    /// Distances are capped at `limit`, which is also what every sample
    /// gets when there's no edge at all. The map's border isn't an edge.
    pub fn signed_distance(&self, limit: f32) -> Vec<f32> {
        let (w, h) = (self.width as usize, self.height as usize);
        let inside: Vec<bool> = self.data.iter().map(|&v| f32::from(v) >= LEVEL).collect();
        let to_outside = squared_distance(&inside, w, h, false);
        let to_inside = squared_distance(&inside, w, h, true);
        self.data
            .iter()
            .enumerate()
            .map(|(i, &v)| {
                let squared = if inside[i] {
                    to_outside[i]
                } else {
                    to_inside[i]
                };
                let d = if squared <= 1.0 {
                    // Right next to the edge: the sample says where it is.
                    ((f32::from(v) - LEVEL) / f32::from(FULL)).clamp(-0.5, 0.5)
                } else {
                    let d = squared.sqrt() - 0.5;
                    if inside[i] { d } else { -d }
                };
                d.clamp(-limit, limit)
            })
            .collect()
    }
}

/// Squared distance from each sample to the nearest sample where
/// `inside` is `want`, in samples (Felzenszwalb and Huttenlocher's
/// distance transform: columns, then rows).
pub(crate) fn squared_distance(inside: &[bool], w: usize, h: usize, want: bool) -> Vec<f32> {
    let mut grid: Vec<f32> = inside
        .iter()
        .map(|&i| if i == want { 0.0 } else { FAR })
        .collect();
    let n = w.max(h);
    let (mut f, mut d) = (vec![0.0; n], vec![0.0; n]);
    let (mut v, mut z) = (vec![0usize; n], vec![0.0; n + 1]);
    for x in 0..w {
        for y in 0..h {
            f[y] = grid[y * w + x];
        }
        transform_line(&f[..h], &mut d[..h], &mut v, &mut z);
        for y in 0..h {
            grid[y * w + x] = d[y];
        }
    }
    for y in 0..h {
        let row = &mut grid[y * w..(y + 1) * w];
        f[..w].copy_from_slice(row);
        transform_line(&f[..w], &mut d[..w], &mut v, &mut z);
        row.copy_from_slice(&d[..w]);
    }
    grid
}

/// One line of the distance transform: the lower envelope of parabolas
/// rooted at each sample, `f` high.
fn transform_line(f: &[f32], d: &mut [f32], v: &mut [usize], z: &mut [f32]) {
    if f.iter().all(|&x| x >= FAR) {
        d.fill(FAR);
        return;
    }
    let mut k = 0;
    v[0] = 0;
    z[0] = f32::NEG_INFINITY;
    z[1] = f32::INFINITY;
    for q in 1..f.len() {
        let fq = f[q] + (q * q) as f32;
        loop {
            let p = v[k];
            let s = (fq - (f[p] + (p * p) as f32)) / (2.0 * (q - p) as f32);
            if s <= z[k] && k > 0 {
                k -= 1;
                continue;
            }
            if s <= z[k] {
                // Replaces the first parabola outright.
                v[0] = q;
                z[1] = f32::INFINITY;
                break;
            }
            k += 1;
            v[k] = q;
            z[k] = s;
            z[k + 1] = f32::INFINITY;
            break;
        }
    }
    k = 0;
    for (q, out) in d.iter_mut().enumerate() {
        while z[k + 1] < q as f32 {
            k += 1;
        }
        let p = v[k];
        let gap = q as f32 - p as f32;
        *out = (gap * gap + f[p]).min(FAR);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CELL_SIZE, Color};

    fn grid(width: u32, height: u32) -> Grid {
        Grid {
            cell_size: CELL_SIZE,
            width,
            height,
            color: Color::BLACK,
            texture: None,
        }
    }

    fn brush(cells: f32) -> Brush {
        Brush {
            radius: cells * CELL_SIZE,
            strength: 1.0,
            softness: 0.3,
        }
    }

    use crate::geom::signed_area;

    /// A mask with blobs on it, and the same after `strokes` more strokes,
    /// all from `seed`.
    fn worked_on(w: u32, h: u32, seed: u64, strokes: usize) -> (Mask, Mask) {
        let mut state = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 11) as f32 / (1u64 << 53) as f32
        };
        let size = Vec2::new(w as f32, h as f32) * CELL_SIZE;
        let mut dab = |mask: &mut Mask, mode| {
            let from = Vec2::new(next(), next()) * size * 1.2 - size * 0.1;
            let to = from + (Vec2::new(next(), next()) - 0.5) * size * 0.5;
            let brush = Brush {
                radius: (0.3 + next() * 2.5) * CELL_SIZE,
                strength: 0.4 + next() * 0.6,
                softness: next(),
            };
            let mut stroke = Stroke::begin(mask, CELL_SIZE, mode);
            stroke.paint(mask, from, to, &brush);
        };
        let mut mask = Mask::new(&grid(w, h));
        for i in 0..6 {
            let mode = [StrokeMode::Paint, StrokeMode::Paint, StrokeMode::Erase][i % 3];
            dab(&mut mask, mode);
        }
        let before = mask.clone();
        for i in 0..strokes {
            let mode = [StrokeMode::Paint, StrokeMode::Erase, StrokeMode::Smooth][i % 3];
            dab(&mut mask, mode);
        }
        (before, mask)
    }

    #[test]
    fn a_difference_is_found_and_no_wider_than_it_is() {
        let (before, after) = worked_on(20, 14, 3, 1);
        assert_eq!(before.difference(&before), Difference::None);
        let Difference::Within(r) = after.difference(&before) else {
            panic!("a stroke changes something");
        };
        // Outside it they're the same, and each of its edges has a sample
        // that isn't.
        let differs = |x: u32, y: u32| {
            let i = (y * after.width + x) as usize;
            after.data[i] != before.data[i]
        };
        let (right, bottom) = (r.x + r.width - 1, r.y + r.height - 1);
        for y in 0..after.height {
            for x in 0..after.width {
                let within = (r.x..=right).contains(&x) && (r.y..=bottom).contains(&y);
                assert!(within || !differs(x, y), "({x}, {y}) is outside {r:?}");
            }
        }
        assert!(
            (r.x..=right).any(|x| differs(x, r.y)) && (r.x..=right).any(|x| differs(x, bottom))
        );
        assert!(
            (r.y..=bottom).any(|y| differs(r.x, y)) && (r.y..=bottom).any(|y| differs(right, y))
        );

        // One sample, in a corner.
        let mut one = before.clone();
        *one.data.last_mut().unwrap() ^= 0xff;
        let corner = UVec2::new(one.width - 1, one.height - 1);
        assert_eq!(
            one.difference(&before),
            Difference::Within(Region::spanning(corner, corner))
        );
        // Another size altogether.
        let other = Mask::new(&grid(20, 15));
        assert_eq!(other.difference(&before), Difference::Everywhere);
        assert_eq!(
            Mask::default().difference(&Mask::default()),
            Difference::None
        );
    }

    /// Puts `values` for `region` into `all`, which is `width` across.
    fn patch(all: &mut [f32], width: u32, region: Region, values: &[f32]) {
        assert_eq!(values.len(), (region.width * region.height) as usize);
        for (row, values) in values.chunks_exact(region.width as usize).enumerate() {
            let start = ((region.y + row as u32) * width + region.x) as usize;
            all[start..start + values.len()].copy_from_slice(values);
        }
    }

    #[test]
    fn distances_redone_near_a_change_are_those_of_the_whole_mask() {
        for seed in 0..24 {
            let (w, h) = [(24, 16), (9, 30), (40, 40)][seed as usize % 3];
            let (before, after) = worked_on(w, h, seed, 1 + seed as usize % 3);
            for limit in [0.0, 3.0, 17.5, 64.0, 1000.0] {
                let mut kept = before.signed_distance(limit);
                if let Difference::Within(changed) = after.difference(&before) {
                    let (region, near) = after.signed_distance_near(limit, changed);
                    patch(&mut kept, after.width, region, &near);
                }
                let whole = after.signed_distance(limit);
                let wrong = kept.iter().zip(&whole).position(|(a, b)| a != b);
                assert_eq!(wrong, None, "seed {seed}, limit {limit}");
            }
        }
    }

    #[test]
    fn a_blur_redone_near_a_change_is_that_of_the_whole_mask() {
        for seed in 0..24 {
            let (w, h) = [(24, 16), (9, 30), (40, 40)][seed as usize % 3];
            let (before, after) = worked_on(w, h, seed, 1 + seed as usize % 3);
            for width in [0.0, 0.7, 6.0, 13.0, 64.0, 500.0] {
                let mut kept = before.blurred(width);
                if let Difference::Within(changed) = after.difference(&before) {
                    let (region, near) = after.blurred_near(width, changed);
                    patch(&mut kept, after.width, region, &near);
                }
                // Sums that start from somewhere else round differently in
                // their last place, and nothing more.
                let whole = after.blurred(width);
                let off = kept.iter().zip(&whole).map(|(a, b)| (a - b).abs());
                let worst = off.fold(0.0, f32::max);
                assert!(worst < 2e-6, "seed {seed}, width {width}: off by {worst}");
            }
        }
    }

    #[test]
    fn a_change_off_the_mask_alters_nothing() {
        let (_, mask) = worked_on(6, 6, 1, 0);
        let off = Region {
            x: 500,
            y: 2,
            width: 3,
            height: 3,
        };
        assert!(mask.blurred_near(8.0, off).1.is_empty());
        assert!(mask.signed_distance_near(8.0, off).1.is_empty());
        // One that's partly on it is taken as far as the mask goes.
        let over = Region {
            x: 40,
            y: 40,
            width: 4000,
            height: u32::MAX,
        };
        let (region, values) = mask.signed_distance_near(f32::INFINITY, over);
        assert_eq!((region.width, region.height), (mask.width, mask.height));
        assert_eq!(values, mask.signed_distance(f32::INFINITY));
    }

    #[test]
    fn a_run_longer_than_any_map_is_refused() {
        // One value, then a run length of 2^56.
        let mut bytes = vec![255u8];
        bytes.extend([0x80; 8]);
        bytes.push(0x01);
        assert!(rle::decode(&bytes).is_err());
        assert_eq!(rle::decode(&rle::encode(&[7; 300])).unwrap(), [7; 300]);
    }

    fn cells(x: f32, y: f32) -> Vec2 {
        Vec2::new(x, y) * CELL_SIZE
    }

    #[test]
    fn distance_to_the_edge_is_signed_and_capped() {
        let g = grid(10, 10);
        let mut mask = Mask::new(&g);
        assert!(mask.signed_distance(16.0).iter().all(|&d| d == -16.0));
        // Cells 2..8 one way, 3..7 the other: 48 x 32 samples.
        let square = vec![
            cells(2.0, 3.0),
            cells(8.0, 3.0),
            cells(8.0, 7.0),
            cells(2.0, 7.0),
        ];
        mask.fill(&[square], true, CELL_SIZE).unwrap();
        let d = mask.signed_distance(20.0);
        let at = |x: f32, y: f32| {
            // Sample nearest to cell point (x, y).
            let s = (Vec2::new(x, y) * 8.0).floor();
            d[(s.y as u32 * mask.width + s.x as u32) as usize]
        };
        // The middle is 2 cells (16 samples) from the nearest edge.
        assert!((at(5.0, 5.0) - 15.5).abs() < 0.6, "{}", at(5.0, 5.0));
        // A cell outside, a cell (8 samples) away.
        assert!((at(1.0, 5.0) + 7.5).abs() < 0.6, "{}", at(1.0, 5.0));
        // Right at the edge it's about zero.
        assert!(at(2.0, 5.0).abs() <= 0.5 && at(1.99, 5.0).abs() <= 0.5);
        // Diagonally off a corner.
        let corner = at(1.0, 2.0);
        let want = -(Vec2::new(8.0, 8.0).length() - 0.5);
        assert!((corner - want).abs() < 0.8, "{corner} vs {want}");
        // Capped.
        assert_eq!(
            mask.signed_distance(4.0)
                .iter()
                .cloned()
                .fold(0.0, f32::max),
            4.0
        );

        // All water: no shore anywhere.
        mask.data.fill(255);
        assert!(mask.signed_distance(16.0).iter().all(|&d| d == 16.0));
    }

    #[test]
    fn blurring_fades_an_edge_over_its_width_and_keeps_the_border() {
        let mut mask = Mask::new(&grid(10, 6));
        let (w, h) = (mask.width as usize, mask.height as usize);
        // Filled from x = 40 to the right-hand border.
        for row in mask.data.chunks_exact_mut(w) {
            row[40..].fill(255);
        }
        let plain = mask.blurred(0.0);
        assert!(plain[39] == 0.0 && plain[40] == 1.0);
        for width in [3.0, 16.0, 25.0] {
            let soft = mask.blurred(width);
            let row = &soft[(h / 2) * w..][..w];
            let half = width / 2.0;
            let at = |x: f32| row[(40.0 + x) as usize];
            assert!(at(-half - 3.0) < 1e-4, "{width}: {}", at(-half - 3.0));
            assert!(at(half + 3.0) > 1.0 - 1e-4, "{width}: {}", at(half + 3.0));
            let middle = (row[39] + row[40]) / 2.0;
            assert!((middle - 0.5).abs() < 1e-3, "{width}: {middle}");
            assert!(row.windows(2).all(|p| p[1] >= p[0] - 1e-5));
            // Right up to the map's border, and the same on every row.
            assert!(row[w - 1] > 1.0 - 1e-4);
            assert!((soft[w - 1] - 1.0).abs() < 1e-4);
            assert!((soft[40] - row[40]).abs() < 1e-5);
        }
        // Wider than the map is no trouble.
        assert!(mask.blurred(1000.0).iter().all(|v| (0.0..=1.0).contains(v)));
        assert!(Mask::default().blurred(4.0).is_empty());
    }

    #[test]
    fn a_disc_with_its_middle_erased_has_an_edge_and_a_hole() {
        let g = grid(10, 10);
        let mut mask = Mask::new(&g);
        let centre = cells(5.0, 5.0);
        let mut paint = Stroke::begin(&mask, CELL_SIZE, StrokeMode::Paint);
        paint.paint(&mut mask, centre, centre, &brush(3.0));
        paint.finish(&mask).unwrap();
        let mut erase = Stroke::begin(&mask, CELL_SIZE, StrokeMode::Erase);
        erase.paint(&mut mask, centre, centre, &brush(1.0));
        erase.finish(&mask).unwrap();

        let loops = mask.outlines(CELL_SIZE);
        assert_eq!(loops.len(), 2, "{loops:?}");
        let areas: Vec<f32> = loops.iter().map(|l| signed_area(l)).collect();
        // One goes each way round.
        assert!(areas[0] * areas[1] < 0.0, "{areas:?}");
        // Both are round, at about the radius where the brush is half on.
        for l in &loops {
            let r: Vec<f32> = l.iter().map(|p| p.distance(centre) / CELL_SIZE).collect();
            let (lo, hi) = r
                .iter()
                .fold((f32::MAX, 0f32), |(a, b), &x| (a.min(x), b.max(x)));
            assert!(hi - lo < 0.1, "{lo}..{hi}");
            assert!((0.7..1.0).contains(&lo) || (2.5..3.0).contains(&lo), "{lo}");
        }
        assert!(mask.contains(cells(5.0, 3.0), CELL_SIZE));
        assert!(!mask.contains(centre, CELL_SIZE));
        assert!(!mask.contains(cells(1.0, 1.0), CELL_SIZE));
    }

    #[test]
    fn the_inside_is_on_the_right_of_each_outline() {
        let g = grid(6, 6);
        let mut mask = Mask::new(&g);
        let square = vec![
            cells(1.0, 1.0),
            cells(5.0, 1.0),
            cells(5.0, 5.0),
            cells(1.0, 5.0),
        ];
        mask.fill(&[square], true, CELL_SIZE);
        let loops = mask.outlines(CELL_SIZE);
        assert_eq!(loops.len(), 1);
        let ring = &loops[0];
        for (a, b) in ring_segments(ring) {
            let mid = (a + b) / 2.0;
            let right = (b - a).normalize().perp() * 8.0;
            assert!(mask.contains(mid + right, CELL_SIZE));
            assert!(!mask.contains(mid - right, CELL_SIZE));
        }
    }

    #[test]
    fn a_filled_square_has_a_square_outline() {
        let g = grid(6, 6);
        let mut mask = Mask::new(&g);
        let square = vec![
            cells(1.0, 1.0),
            cells(4.0, 1.0),
            cells(4.0, 3.5),
            cells(1.0, 3.5),
        ];
        let region = mask
            .fill(std::slice::from_ref(&square), true, CELL_SIZE)
            .unwrap();
        assert!(region.width <= 3 * 8 + 2, "{region:?}");
        let loops = mask.outlines(CELL_SIZE);
        assert_eq!(loops.len(), 1);
        // Every corner of the square is on the outline, and nothing else
        // strays from its sides.
        for corner in &square {
            let nearest = loops[0]
                .iter()
                .map(|p| p.distance(*corner))
                .fold(f32::MAX, f32::min);
            // Corners round off by up to about half a sample.
            assert!(nearest < 24.0, "{corner} {nearest}");
        }
        for p in &loops[0] {
            let edge = ring_segments(&square)
                .map(|(a, b)| distance_to_segment(*p, a, b))
                .fold(f32::MAX, f32::min);
            assert!(edge < 2.0, "{p} is {edge} from the square");
        }
        // Emptying it again leaves nothing.
        mask.fill(&[square], false, CELL_SIZE);
        assert!(mask.is_blank());
    }

    #[test]
    fn undoing_a_stroke_restores_the_exact_samples() {
        let g = grid(8, 8);
        let mut mask = Mask::new(&g);
        mask.fill(
            &[vec![cells(1.0, 1.0), cells(6.0, 1.0), cells(6.0, 6.0)]],
            true,
            CELL_SIZE,
        );
        let before = mask.clone();
        let mut stroke = Stroke::begin(&mask, CELL_SIZE, StrokeMode::Smooth);
        stroke.paint(&mut mask, cells(2.0, 2.0), cells(6.0, 6.0), &brush(1.5));
        let change = stroke.finish(&mask).unwrap();
        let after = mask.clone();
        assert_ne!(before, after);
        change.apply(&mut mask, true);
        assert_eq!(mask, before);
        change.apply(&mut mask, false);
        assert_eq!(mask, after);
    }

    #[test]
    fn a_stroke_only_touches_samples_near_it() {
        let g = grid(40, 40);
        let mut mask = Mask::new(&g);
        let mut stroke = Stroke::begin(&mask, CELL_SIZE, StrokeMode::Paint);
        let region = stroke
            .paint(&mut mask, cells(10.0, 10.0), cells(12.0, 10.0), &brush(1.0))
            .unwrap();
        assert!(
            region.width <= 4 * 8 + 2 && region.height <= 2 * 8 + 2,
            "{region:?}"
        );
        let change = stroke.finish(&mask).unwrap();
        assert_eq!(change.before.len(), (region.width * region.height) as usize);
    }

    #[test]
    fn saving_round_trips_and_stays_small() {
        let g = grid(64, 64);
        let mut mask = Mask::new(&g);
        mask.fill(
            &[vec![cells(3.0, 3.0), cells(30.0, 5.0), cells(12.0, 40.0)]],
            true,
            CELL_SIZE,
        );
        let json = serde_json::to_string(&mask).unwrap();
        assert!(json.len() < 40_000, "{} bytes", json.len());
        let back: Mask = serde_json::from_str(&json).unwrap();
        assert_eq!(back, mask);
        assert_eq!(rle::decode(&rle::encode(&[])).unwrap(), Vec::<u8>::new());
        let long = vec![7u8; 100_000];
        assert_eq!(rle::decode(&rle::encode(&long)).unwrap(), long);
    }

    #[test]
    fn resizing_moves_the_samples_with_the_map() {
        let g = grid(4, 4);
        let mut mask = Mask::new(&g);
        mask.fill(
            &[vec![
                cells(1.0, 1.0),
                cells(2.0, 1.0),
                cells(2.0, 2.0),
                cells(1.0, 2.0),
            ]],
            true,
            CELL_SIZE,
        );
        let margins = Margins {
            left: 2,
            top: 1,
            right: -1,
            bottom: 0,
        };
        mask.resize(&g, margins);
        assert_eq!((mask.width, mask.height), (5 * 8, 5 * 8));
        assert!(mask.contains(cells(3.5, 2.5), CELL_SIZE));
        assert!(!mask.contains(cells(1.5, 1.5), CELL_SIZE));
    }
}
