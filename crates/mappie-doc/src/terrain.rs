//! Painting terrain: a brush blends one texture into the weights.

use glam::{IVec2, UVec2, Vec2};

use crate::geom::distance_to_segment;
use crate::resize::Margins;
use crate::{AssetPath, Grid, Level, Terrain};

/// Weight samples per cell along each axis of new terrain, as in Dungeondraft.
const SAMPLES_PER_CELL: u32 = 4;
/// A sample that's all one texture has this weight for it.
const FULL: u8 = 255;
/// The most textures terrain can blend. Each one costs a byte per sample
/// and a layer on the GPU, so there has to be some limit.
pub const MAX_SLOTS: usize = 64;
/// The finest terrain weights can be: they're drawn from a texture, and
/// finer than this a big map's wouldn't fit in one.
const MAX_SAMPLES_PER_CELL: u32 = 8;

/// A rectangle of weight samples.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Region {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl Region {
    pub(crate) fn spanning(low: UVec2, high: UVec2) -> Self {
        Self {
            x: low.x,
            y: low.y,
            width: high.x - low.x + 1,
            height: high.y - low.y + 1,
        }
    }

    /// The smallest region holding both.
    pub fn union(self, other: Region) -> Region {
        let low = UVec2::new(self.x.min(other.x), self.y.min(other.y));
        let high = UVec2::new(
            (self.x + self.width).max(other.x + other.width),
            (self.y + self.height).max(other.y + other.height),
        );
        Region::spanning(low, high - UVec2::ONE)
    }
}

impl Terrain {
    /// Terrain that's all the first slot's texture.
    pub fn new(grid: &Grid, slots: Vec<Option<AssetPath>>) -> Self {
        let channels = slots.len().max(1);
        let samples = (grid.width * grid.height * SAMPLES_PER_CELL * SAMPLES_PER_CELL) as usize;
        let mut weights = vec![0; samples * channels];
        for sample in weights.chunks_exact_mut(channels) {
            sample[0] = FULL;
        }
        Self {
            glow: Default::default(),
            enabled: true,
            smooth_blending: false,
            slots,
            samples_per_cell: SAMPLES_PER_CELL,
            weights,
        }
    }

    /// How many samples it has across and down.
    pub fn size(&self, grid: &Grid) -> UVec2 {
        UVec2::new(grid.width, grid.height) * self.samples_per_cell
    }

    /// All of its samples.
    pub fn whole(&self, grid: &Grid) -> Region {
        let size = self.size(grid);
        Region {
            x: 0,
            y: 0,
            width: size.x,
            height: size.y,
        }
    }

    fn channels(&self) -> usize {
        self.slots.len().max(1)
    }

    /// Whether its weights are as many as `grid` and its slots call for.
    /// Everything that reads them takes that on trust.
    pub fn fits(&self, grid: &Grid) -> bool {
        let spc = self.samples_per_cell as usize;
        let samples = grid.width as usize * spc * grid.height as usize * spc;
        (1..=MAX_SAMPLES_PER_CELL).contains(&self.samples_per_cell)
            && self.weights.len() == samples * self.channels()
    }

    /// Where each row of `region` is in the weights.
    fn rows(&self, stride: u32, region: Region) -> impl Iterator<Item = std::ops::Range<usize>> {
        let channels = self.channels();
        (region.y..region.y + region.height).map(move |y| {
            let start = (y * stride + region.x) as usize * channels;
            start..start + region.width as usize * channels
        })
    }

    /// The weights of `region`, one row after another.
    fn read(&self, stride: u32, region: Region) -> Vec<u8> {
        self.rows(stride, region)
            .flat_map(|r| self.weights[r].iter().copied())
            .collect()
    }

    fn write(&mut self, stride: u32, region: Region, bytes: &[u8]) {
        let mut from = 0;
        for row in self.rows(stride, region).collect::<Vec<_>>() {
            let to = from + row.len();
            self.weights[row].copy_from_slice(&bytes[from..to]);
            from = to;
        }
    }

    /// How many four-channel images the weights take.
    pub fn groups(&self) -> usize {
        self.channels().div_ceil(4)
    }

    /// Weights `4 * group` to `4 * group + 3` of each sample in `region`,
    /// for a texture. Slots past the last are 0.
    pub fn rgba(&self, grid: &Grid, region: Region, group: usize) -> Vec<u8> {
        let first = group * 4;
        self.rows(self.size(grid).x, region)
            .flat_map(|r| self.weights[r].chunks_exact(self.channels()))
            .flat_map(|px| {
                std::array::from_fn::<u8, 4, _>(|i| px.get(first + i).copied().unwrap_or(0))
            })
            .collect()
    }

    /// Adds a slot after the others, painted nowhere yet.
    pub fn add_slot(&mut self, texture: Option<AssetPath>) {
        let old = self.channels();
        let had_none = self.slots.is_empty();
        self.slots.push(texture);
        if had_none {
            // The weights already had a channel for it.
            return;
        }
        let new = self.channels();
        let mut weights = Vec::with_capacity(self.weights.len() / old * new);
        for sample in self.weights.chunks_exact(old) {
            weights.extend_from_slice(sample);
            weights.resize(weights.len() + new - old, 0);
        }
        self.weights = weights;
    }

    /// Takes slot `index` away. Where it was painted, the others share its
    /// weight as they're already mixed there; where nothing else was, the
    /// first slot left takes over. The last slot can't be removed.
    pub fn remove_slot(&mut self, index: usize) {
        let old = self.channels();
        if self.slots.len() < 2 || index >= self.slots.len() {
            return;
        }
        self.slots.remove(index);
        let mut weights = Vec::with_capacity(self.weights.len() / old * (old - 1));
        for sample in self.weights.chunks_exact(old) {
            let gone = u32::from(sample[index]);
            let start = weights.len();
            weights.extend(
                sample
                    .iter()
                    .enumerate()
                    .filter(|&(i, _)| i != index)
                    .map(|(_, &w)| w),
            );
            let rest = &mut weights[start..];
            let left: u32 = rest.iter().map(|&w| u32::from(w)).sum();
            if left == 0 {
                rest[0] = gone as u8;
            } else if gone > 0 {
                for w in rest {
                    let share = u32::from(*w) * (left + gone) / left;
                    *w = share.min(u32::from(FULL)) as u8;
                }
            }
        }
        self.weights = weights;
    }

    /// Moves slot `from` to `to`, along with where it's painted.
    pub fn move_slot(&mut self, from: usize, to: usize) {
        let channels = self.channels();
        if from >= self.slots.len() || to >= self.slots.len() || from == to {
            return;
        }
        let slot = self.slots.remove(from);
        self.slots.insert(to, slot);
        for sample in self.weights.chunks_exact_mut(channels) {
            if from < to {
                sample[from..=to].rotate_left(1);
            } else {
                sample[to..=from].rotate_right(1);
            }
        }
    }

    /// The slot with the most weight at `p`.
    pub fn strongest_slot(&self, grid: &Grid, p: Vec2) -> Option<usize> {
        let size = self.size(grid);
        let at = (p / sample_spacing(self, grid)).floor();
        if at.min_element() < 0.0 || at.x >= size.x as f32 || at.y >= size.y as f32 {
            return None;
        }
        let start = (at.y as usize * size.x as usize + at.x as usize) * self.channels();
        let sample = self.weights.get(start..start + self.channels())?;
        let strongest = (0..sample.len()).max_by_key(|&i| sample[i])?;
        (sample[strongest] > 0).then_some(strongest)
    }

    /// Adds and removes samples for `margins`, while `grid` is still the old
    /// size. New ground is all the texture most of the old edge was, so it
    /// carries on from what's there.
    pub(crate) fn resize(&mut self, grid: &Grid, margins: Margins) {
        let channels = self.channels();
        let spc = self.samples_per_cell as i32;
        let old = self.size(grid).as_ivec2();
        let new = margins.size(grid) * spc;
        let shift = IVec2::new(margins.left, margins.top) * spc;

        let mut ground = vec![0; channels];
        ground[self.edge_slot(old.as_uvec2())] = FULL;
        let mut weights = ground.repeat((new.x * new.y) as usize);
        let (left, right) = (shift.x.max(0), (old.x + shift.x).min(new.x));
        if left < right {
            let bytes = (right - left) as usize * channels;
            for y in shift.y.max(0)..(old.y + shift.y).min(new.y) {
                let from = ((y - shift.y) * old.x + left - shift.x) as usize * channels;
                let to = (y * new.x + left) as usize * channels;
                weights[to..to + bytes].copy_from_slice(&self.weights[from..from + bytes]);
            }
        }
        self.weights = weights;
    }

    /// The slot with the most weight around the edge of `size` samples.
    fn edge_slot(&self, size: UVec2) -> usize {
        let channels = self.channels();
        let mut totals = vec![0u64; channels];
        for y in 0..size.y {
            let across = if y == 0 || y == size.y - 1 {
                1
            } else {
                (size.x - 1).max(1)
            };
            for x in (0..size.x).step_by(across as usize) {
                let start = (y * size.x + x) as usize * channels;
                for (total, &weight) in totals.iter_mut().zip(&self.weights[start..]) {
                    *total += u64::from(weight);
                }
            }
        }
        (0..channels).max_by_key(|&i| totals[i]).unwrap_or(0)
    }
}

/// World units between weight samples.
fn sample_spacing(terrain: &Terrain, grid: &Grid) -> f32 {
    grid.cell_size / terrain.samples_per_cell as f32
}

/// The shape and strength of a brush.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Brush {
    /// World units.
    pub radius: f32,
    /// How much a stroke replaces what's under it, 0..1.
    pub strength: f32,
    /// How much of the radius fades out, 0..1.
    pub softness: f32,
}

impl Brush {
    /// How much it covers something `distance` from its center, 0..1.
    pub(crate) fn coverage(&self, distance: f32) -> f32 {
        let fade = (self.radius * self.softness).max(1e-3);
        let t = ((self.radius - distance) / fade).clamp(0.0, 1.0);
        self.strength * t * t * (3.0 - 2.0 * t)
    }
}

/// A brush stroke in progress. Each sample keeps the most the brush has
/// covered it and blends from how it looked when the stroke began, so going
/// over a spot again, or a slower frame rate, makes no difference.
pub struct Stroke {
    slot: usize,
    size: UVec2,
    spacing: f32,
    start: Vec<u8>,
    coverage: Vec<f32>,
    touched: Option<Region>,
}

impl Stroke {
    /// Starts painting slot `slot`, or `None` if the terrain has no such
    /// slot or its weights are the wrong size.
    pub fn begin(terrain: &Terrain, grid: &Grid, slot: usize) -> Option<Self> {
        let size = terrain.size(grid);
        let samples = (size.x * size.y) as usize;
        if slot >= terrain.slots.len() || terrain.weights.len() != samples * terrain.channels() {
            return None;
        }
        Some(Self {
            slot,
            size,
            spacing: sample_spacing(terrain, grid),
            start: terrain.weights.clone(),
            coverage: vec![0.0; samples],
            touched: None,
        })
    }

    /// Runs the brush from `from` to `to`, returning the samples it changed.
    pub fn paint(
        &mut self,
        terrain: &mut Terrain,
        from: Vec2,
        to: Vec2,
        brush: &Brush,
    ) -> Option<Region> {
        let last = self.size - UVec2::ONE;
        let reach = Vec2::splat(brush.radius);
        let low = ((from.min(to) - reach) / self.spacing - 0.5).floor();
        let high = ((from.max(to) + reach) / self.spacing - 0.5).ceil();
        let low = low.max(Vec2::ZERO).as_uvec2();
        let high = high.max(Vec2::ZERO).as_uvec2().min(last);

        let channels = terrain.channels();
        let mut changed: Option<Region> = None;
        for y in low.y..=high.y {
            for x in low.x..=high.x {
                let center = (UVec2::new(x, y).as_vec2() + 0.5) * self.spacing;
                let coverage = brush.coverage(distance_to_segment(center, from, to));
                let index = (y * self.size.x + x) as usize;
                if coverage <= self.coverage[index] {
                    continue;
                }
                self.coverage[index] = coverage;
                for c in 0..channels {
                    let at = index * channels + c;
                    let start = self.start[at] as f32;
                    let target = if c == self.slot { FULL as f32 } else { 0.0 };
                    terrain.weights[at] = (start + (target - start) * coverage).round() as u8;
                }
                let sample = Region::spanning(UVec2::new(x, y), UVec2::new(x, y));
                changed = Some(changed.map_or(sample, |r| r.union(sample)));
            }
        }
        if let Some(r) = changed {
            self.touched = Some(self.touched.map_or(r, |t| t.union(r)));
        }
        changed
    }

    fn start_of(&self, terrain: &Terrain, region: Region) -> Vec<u8> {
        terrain
            .rows(self.size.x, region)
            .flat_map(|r| self.start[r].iter().copied())
            .collect()
    }

    /// Ends the stroke, returning what it did, if anything.
    pub fn finish(self, terrain: &Terrain) -> Option<TerrainChange> {
        let region = self.touched?;
        let before = self.start_of(terrain, region);
        let after = terrain.read(self.size.x, region);
        (before != after).then_some(TerrainChange::Painted {
            region,
            before,
            after,
        })
    }

    /// Puts back what the stroke changed, returning where.
    pub fn cancel(self, terrain: &mut Terrain) -> Option<Region> {
        let region = self.touched?;
        let before = self.start_of(terrain, region);
        terrain.write(self.size.x, region, &before);
        Some(region)
    }
}

/// A change to a level's terrain, for undo.
#[derive(Debug, Clone)]
pub enum TerrainChange {
    /// Its settings or textures changed, so keep all of it.
    Replaced {
        before: Option<Terrain>,
        after: Option<Terrain>,
    },
    /// A stroke, keeping only the samples it reached.
    Painted {
        region: Region,
        before: Vec<u8>,
        after: Vec<u8>,
    },
}

impl TerrainChange {
    /// Puts the terrain as it was before the change, or after it.
    pub(crate) fn apply(&self, level: &mut Level, grid: &Grid, undo: bool) {
        match self {
            Self::Replaced { before, after } => {
                level.terrain = if undo { before } else { after }.clone();
            }
            Self::Painted {
                region,
                before,
                after,
            } => {
                if let Some(terrain) = &mut level.terrain {
                    let stride = terrain.size(grid).x;
                    terrain.write(stride, *region, if undo { before } else { after });
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Color;
    use crate::edit::{Edit, History};
    use crate::{Document, Level};

    fn document(level: Level) -> Document {
        Document {
            format: crate::FORMAT_NAME.into(),
            version: crate::FORMAT_VERSION,
            grid: grid(),
            packs: Vec::new(),
            uses_default_assets: true,
            next_id: 1,
            object_shadows: Default::default(),
            lighting: Default::default(),
            water_effects: Default::default(),
            luts: Vec::new(),
            levels: vec![level],
            imported_from: None,
        }
    }

    const CELL: f32 = 256.0;
    const SPACING: f32 = CELL / SAMPLES_PER_CELL as f32;

    fn grid() -> Grid {
        Grid {
            cell_size: CELL,
            width: 4,
            height: 3,
            color: Color::WHITE,
            texture: None,
        }
    }

    fn terrain() -> Terrain {
        let slots = ["a", "b", "c", "d"].map(|s| Some(s.to_owned())).to_vec();
        Terrain::new(&grid(), slots)
    }

    fn brush(radius: f32) -> Brush {
        Brush {
            radius,
            strength: 1.0,
            softness: 0.0,
        }
    }

    /// The weights of the sample at column `x`, row `y`.
    fn at(t: &Terrain, x: usize, y: usize) -> [u8; 4] {
        let start = (y * 16 + x) * 4;
        t.weights[start..start + 4].try_into().unwrap()
    }

    /// Where the sample at column `x`, row `y` is.
    fn center(x: u32, y: u32) -> Vec2 {
        (UVec2::new(x, y).as_vec2() + 0.5) * SPACING
    }

    #[test]
    fn new_terrain_is_all_the_first_texture() {
        let t = terrain();
        assert_eq!(t.weights.len(), 16 * 12 * 4);
        assert_eq!(at(&t, 15, 11), [255, 0, 0, 0]);
    }

    #[test]
    fn a_dab_changes_only_what_it_reaches() {
        let mut t = terrain();
        let mut stroke = Stroke::begin(&t, &grid(), 2).unwrap();
        let p = center(5, 5);
        let changed = stroke.paint(&mut t, p, p, &brush(SPACING * 1.1)).unwrap();
        assert_eq!(at(&t, 5, 5), [0, 0, 255, 0]);
        assert_eq!(at(&t, 6, 5), [0, 0, 255, 0]);
        assert_eq!(at(&t, 7, 5), [255, 0, 0, 0]);
        assert_eq!(
            changed,
            Region {
                x: 4,
                y: 4,
                width: 3,
                height: 3
            }
        );
    }

    #[test]
    fn going_over_a_spot_doesnt_build_up() {
        let mut t = terrain();
        let mut stroke = Stroke::begin(&t, &grid(), 1).unwrap();
        let weak = Brush {
            strength: 0.5,
            ..brush(SPACING)
        };
        let p = center(3, 3);
        stroke.paint(&mut t, p, p, &weak);
        let once = at(&t, 3, 3);
        assert_eq!(once, [128, 128, 0, 0]);
        // Nothing more to do, so it reports no change.
        assert_eq!(stroke.paint(&mut t, p, p, &weak), None);
        assert_eq!(at(&t, 3, 3), once);
        // A new stroke goes further.
        let mut second = Stroke::begin(&t, &grid(), 1).unwrap();
        second.paint(&mut t, p, p, &weak);
        assert_eq!(at(&t, 3, 3), [64, 192, 0, 0]);
    }

    #[test]
    fn soft_brushes_fade_towards_the_edge() {
        let mut t = terrain();
        let mut stroke = Stroke::begin(&t, &grid(), 1).unwrap();
        let soft = Brush {
            softness: 1.0,
            ..brush(SPACING * 4.0)
        };
        let p = center(8, 6);
        stroke.paint(&mut t, p, p, &soft);
        let b = |x| at(&t, x, 6)[1];
        assert_eq!(b(8), 255);
        assert!(b(8) > b(10) && b(10) > b(11) && b(11) > b(12));
        assert_eq!(b(12), 0);
    }

    #[test]
    fn fast_strokes_leave_no_gaps() {
        let mut t = terrain();
        let mut stroke = Stroke::begin(&t, &grid(), 3).unwrap();
        stroke.paint(&mut t, center(0, 4), center(15, 4), &brush(SPACING));
        assert!((0..16).all(|x| at(&t, x, 4) == [0, 0, 0, 255]));
    }

    #[test]
    fn brushes_stop_at_the_map_edge() {
        let mut t = terrain();
        let mut stroke = Stroke::begin(&t, &grid(), 1).unwrap();
        let outside = Vec2::new(-200.0, 5000.0);
        assert_eq!(stroke.paint(&mut t, outside, outside, &brush(10.0)), None);
        let corner = Vec2::new(-1.0, -1.0);
        let changed = stroke.paint(&mut t, corner, corner, &brush(SPACING));
        assert_eq!(
            changed,
            Some(Region {
                x: 0,
                y: 0,
                width: 1,
                height: 1
            })
        );
    }

    #[test]
    fn strokes_undo_and_can_be_abandoned() {
        let original = terrain();
        let mut level = Level {
            terrain: Some(original.clone()),
            ..Level::default()
        };
        let t = level.terrain.as_mut().unwrap();
        let mut stroke = Stroke::begin(t, &grid(), 1).unwrap();
        stroke.paint(t, center(2, 2), center(9, 7), &brush(SPACING * 2.0));
        let painted = t.weights.clone();
        assert_ne!(painted, original.weights);
        let change = stroke.finish(t).unwrap();

        let mut doc = document(level);
        let mut history = History::default();
        history.push(Edit::terrain("Paint", 0, change));
        let weights = |doc: &Document| doc.levels[0].terrain.as_ref().unwrap().weights.clone();
        history.undo(&mut doc).unwrap();
        assert_eq!(weights(&doc), original.weights);
        history.redo(&mut doc).unwrap();
        assert_eq!(weights(&doc), painted);

        // Abandoning leaves no trace.
        let t = doc.levels[0].terrain.as_mut().unwrap();
        let mut stroke = Stroke::begin(t, &grid(), 3).unwrap();
        stroke.paint(t, center(0, 0), center(15, 11), &brush(SPACING));
        stroke.cancel(t).unwrap();
        assert_eq!(weights(&doc), painted);
    }

    #[test]
    fn strokes_that_change_nothing_arent_recorded() {
        let mut t = terrain();
        let mut stroke = Stroke::begin(&t, &grid(), 0).unwrap();
        let p = center(4, 4);
        stroke.paint(&mut t, p, p, &brush(SPACING));
        assert!(stroke.finish(&t).is_none());
    }

    #[test]
    fn finds_the_strongest_slot() {
        let mut t = terrain();
        let mut stroke = Stroke::begin(&t, &grid(), 2).unwrap();
        let p = center(6, 6);
        stroke.paint(&mut t, p, p, &brush(SPACING));
        assert_eq!(t.strongest_slot(&grid(), p), Some(2));
        assert_eq!(t.strongest_slot(&grid(), center(12, 1)), Some(0));
        assert_eq!(t.strongest_slot(&grid(), Vec2::new(-1.0, 0.0)), None);
    }

    #[test]
    fn hands_the_renderer_four_weights_per_sample() {
        let grid = Grid {
            width: 1,
            height: 1,
            ..grid()
        };
        let slots = vec![Some("a".to_owned()); 6];
        let mut six = Terrain::new(&grid, slots);
        six.weights[5] = 7;
        assert_eq!(six.groups(), 2);
        let first = six.rgba(&grid, six.whole(&grid), 0);
        assert_eq!(first.len(), 16 * 4);
        assert_eq!(first[..4], [255, 0, 0, 0]);
        let second = six.rgba(&grid, six.whole(&grid), 1);
        assert_eq!(second[..8], [0, 7, 0, 0, 0, 0, 0, 0]);
    }

    /// The weights of every sample, one slot after another.
    fn samples(t: &Terrain) -> Vec<Vec<u8>> {
        t.weights
            .chunks(t.slots.len())
            .map(<[u8]>::to_vec)
            .collect()
    }

    #[test]
    fn slots_can_be_added_moved_and_removed() {
        let mut t = Terrain::new(&grid(), vec![None]);
        assert_eq!(t.weights.len(), 16 * 12);
        t.add_slot(Some("b".into()));
        assert_eq!(t.slots, [None, Some("b".into())]);
        assert!(samples(&t).iter().all(|s| s == &[255, 0]));

        let mut stroke = Stroke::begin(&t, &grid(), 1).unwrap();
        let p = center(5, 5);
        stroke.paint(&mut t, p, p, &brush(SPACING * 0.5));
        t.add_slot(Some("c".into()));
        let painted = 5 * 16 + 5;
        assert_eq!(samples(&t)[painted], [0, 255, 0]);

        t.move_slot(1, 2);
        assert_eq!(t.slots, [None, Some("c".into()), Some("b".into())]);
        assert_eq!(samples(&t)[painted], [0, 0, 255]);
        t.move_slot(2, 0);
        assert_eq!(t.slots[0].as_deref(), Some("b"));
        assert_eq!(samples(&t)[painted], [255, 0, 0]);
        assert_eq!(samples(&t)[0], [0, 255, 0]);

        // Where only it was painted, the first slot left takes over.
        t.remove_slot(0);
        assert_eq!(t.slots, [None, Some("c".into())]);
        assert!(samples(&t).iter().all(|s| s == &[255, 0]));
        // The last one stays.
        t.remove_slot(1);
        t.remove_slot(0);
        assert_eq!(t.slots, [None]);
        assert!(t.weights.iter().all(|&w| w == 255));
    }

    #[test]
    fn a_removed_slots_weight_goes_to_what_its_mixed_with() {
        let slots = ["a", "b", "c"].map(|s| Some(s.to_owned())).to_vec();
        let mut t = Terrain::new(&grid(), slots);
        t.weights[..3].copy_from_slice(&[51, 102, 102]);
        t.remove_slot(1);
        assert_eq!(samples(&t)[0], [85, 170]);
        assert_eq!(samples(&t)[1], [255, 0]);
    }
}
