//! Terrain textures as one texture array, so any number of them can blend
//! in a single draw.
//!
//! Terrain textures come in all sizes and each repeats at one texel per
//! world unit, so every one is resampled (wrapping round its edges, so the
//! repeat stays seamless) to one square size for its layer, and the shader
//! is told its real size to repeat it at.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use glam::{UVec2, Vec2};
use image::RgbaImage;
use mappie_assets::AssetLibrary;
use mappie_doc::Glow;
use mappie_doc::terrain::MAX_SLOTS;

use crate::textures::{PreparedTexture, TextureKind, prepare};

/// Layers are never bigger than this a side.
const MAX_LAYER: u32 = 2048;
/// Layers shrink until all of them fit in this much GPU memory.
const MEMORY_BUDGET: u64 = 512 << 20;

/// What a slot shows when it has no texture: mid-gray.
const NEUTRAL: [u8; 4] = [128, 128, 128, 255];

/// The uniform the terrain shader reads.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Params {
    /// 1 = plain weighted average; 0 = height-based blending.
    smooth_blending: u32,
    count: u32,
    _pad: [u32; 2],
    /// Each slot's texture size in texels (x, y), which is how many world
    /// units it covers before repeating, and its glow's match (z).
    sizes: [[f32; 4]; MAX_SLOTS],
    /// Each slot's glow: its colour (sRGB) and strength, 0 for none.
    glows: [[f32; 4]; MAX_SLOTS],
}

impl Params {
    /// `glows` has each slot's glow, if it has one.
    pub fn new(smooth_blending: bool, sizes: &[Vec2], glows: &[Option<Glow>]) -> Self {
        let mut params = Self {
            smooth_blending: u32::from(smooth_blending),
            count: sizes.len().min(MAX_SLOTS) as u32,
            _pad: [0; 2],
            sizes: [[1.0, 1.0, 0.0, 0.0]; MAX_SLOTS],
            glows: [[0.0; 4]; MAX_SLOTS],
        };
        for (to, size) in params.sizes.iter_mut().zip(sizes) {
            *to = [size.x, size.y, 0.0, 0.0];
        }
        for (i, glow) in glows.iter().enumerate().take(MAX_SLOTS) {
            if let Some(g) = glow {
                let [r, gr, b, _] = g.color.to_f32();
                params.glows[i] = [r, gr, b, g.strength.clamp(0.0, Glow::MAX_STRENGTH)];
                params.sizes[i][2] = g.matching.clamp(0.0, 1.0);
            }
        }
        params
    }
}

/// A slot's texture, ready to go in the array.
struct Source {
    image: Arc<RgbaImage>,
    /// How far it reaches before repeating, in world units.
    size: Vec2,
}

/// Decoded terrain textures and the layers made from them, kept so
/// changing one slot doesn't decode and resample the rest again.
#[derive(Default)]
pub struct LayerCache {
    images: HashMap<String, Arc<RgbaImage>>,
    layers: HashMap<(String, u32), Arc<PreparedTexture>>,
}

/// The slot textures as one array, and their sizes.
pub struct Layers {
    pub view: wgpu::TextureView,
    pub sizes: Vec<Vec2>,
}

impl LayerCache {
    /// Lets go of everything, so textures are read afresh.
    pub fn clear(&mut self) {
        self.images.clear();
        self.layers.clear();
    }

    /// Makes the array for `slots`. Also returns textures that failed to
    /// load, which show as a magenta checker.
    pub fn build(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        assets: &AssetLibrary,
        slots: &[Option<String>],
    ) -> (Layers, Vec<(String, String)>) {
        let slots = &slots[..slots.len().clamp(1, MAX_SLOTS)];
        let failed = self.decode(assets, slots.iter().flatten().map(String::as_str));
        let keep: Vec<&str> = slots.iter().flatten().map(String::as_str).collect();
        self.images.retain(|p, _| keep.contains(&p.as_str()));

        let sources: Vec<(String, Source)> = slots
            .iter()
            .map(|slot| match slot {
                Some(path) => match self.images.get(path) {
                    Some(image) => (path.clone(), Source::of(image.clone())),
                    None => ("<missing>".to_owned(), Source::missing()),
                },
                None => ("<neutral>".to_owned(), Source::neutral()),
            })
            .collect();
        let side = layer_side(device, &sources);
        self.layers
            .retain(|(p, s), _| *s == side && keep.contains(&p.as_str()));

        let mut prepared = Vec::with_capacity(sources.len());
        let todo: Vec<&(String, Source)> = sources
            .iter()
            .filter(|(key, _)| !self.layers.contains_key(&(key.clone(), side)))
            .collect();
        let made = in_parallel(&todo, |(_, source)| {
            prepare(resample(&source.image, side), side, TextureKind::Data)
        });
        for ((key, _), layer) in todo.into_iter().zip(made) {
            self.layers.insert((key.clone(), side), Arc::new(layer));
        }
        for (key, _) in &sources {
            prepared.push(self.layers[&(key.clone(), side)].clone());
        }
        // Placeholders aren't worth keeping between builds.
        self.layers.retain(|(p, _), _| !p.starts_with('<'));

        let layers = Layers {
            view: upload(device, queue, side, &prepared),
            sizes: sources.iter().map(|(_, s)| s.size).collect(),
        };
        (layers, failed)
    }

    /// Decodes every path not already decoded. Returns those that failed.
    fn decode<'a>(
        &mut self,
        assets: &AssetLibrary,
        paths: impl Iterator<Item = &'a str>,
    ) -> Vec<(String, String)> {
        let mut todo: Vec<&str> = paths.filter(|p| !self.images.contains_key(*p)).collect();
        todo.sort_unstable();
        todo.dedup();
        let results = in_parallel(&todo, |path| assets.load_image(path));
        let mut failed = Vec::new();
        for (path, result) in todo.into_iter().zip(results) {
            match result {
                Ok(image) => {
                    self.images.insert(path.to_owned(), Arc::new(image));
                }
                Err(e) => failed.push((path.to_owned(), e.to_string())),
            }
        }
        failed
    }
}

impl Source {
    fn of(image: Arc<RgbaImage>) -> Self {
        let size = Vec2::new(image.width() as f32, image.height() as f32);
        Self { image, size }
    }

    /// The magenta checker missing textures show as, in 16-unit squares.
    fn missing() -> Self {
        let checker = RgbaImage::from_fn(64, 64, |x, y| {
            if (x / 16 + y / 16) % 2 == 0 {
                image::Rgba([255, 0, 255, 255])
            } else {
                image::Rgba([40, 0, 40, 255])
            }
        });
        Self::of(Arc::new(checker))
    }

    fn neutral() -> Self {
        Self::of(Arc::new(RgbaImage::from_pixel(4, 4, image::Rgba(NEUTRAL))))
    }
}

/// How big a side each layer is: the biggest texture's, within limits.
fn layer_side(device: &wgpu::Device, sources: &[(String, Source)]) -> u32 {
    let biggest = sources
        .iter()
        .map(|(_, s)| s.image.width().max(s.image.height()))
        .max()
        .unwrap_or(4);
    let mut side = biggest
        .min(MAX_LAYER)
        .min(device.limits().max_texture_dimension_2d)
        .max(4);
    // Each layer with its mips is about 4/3 of its top level.
    let bytes = |side: u32| u64::from(side) * u64::from(side) * 16 / 3 * sources.len() as u64;
    while side > 256 && bytes(side) > MEMORY_BUDGET {
        side /= 2;
    }
    side
}

/// `image` stretched to `side` square, sampled with wrapping so its edges
/// still meet when it repeats.
fn resample(image: &RgbaImage, side: u32) -> RgbaImage {
    let (w, h) = image.dimensions();
    if (w, h) == (side, side) {
        return image.clone();
    }
    let source = image.as_raw();
    let texel = |x: i64, y: i64| {
        let x = x.rem_euclid(i64::from(w)) as usize;
        let y = y.rem_euclid(i64::from(h)) as usize;
        let at = (y * w as usize + x) * 4;
        &source[at..at + 4]
    };
    let scale = Vec2::new(w as f32, h as f32) / side as f32;
    RgbaImage::from_fn(side, side, |x, y| {
        let p = (UVec2::new(x, y).as_vec2() + 0.5) * scale - 0.5;
        let low = p.floor();
        let t = p - low;
        let (x0, y0) = (low.x as i64, low.y as i64);
        let corners = [
            (texel(x0, y0), (1.0 - t.x) * (1.0 - t.y)),
            (texel(x0 + 1, y0), t.x * (1.0 - t.y)),
            (texel(x0, y0 + 1), (1.0 - t.x) * t.y),
            (texel(x0 + 1, y0 + 1), t.x * t.y),
        ];
        image::Rgba(std::array::from_fn(|c| {
            let v: f32 = corners.iter().map(|(px, k)| f32::from(px[c]) * k).sum();
            v.round().clamp(0.0, 255.0) as u8
        }))
    })
}

/// One texture array holding every layer with its mips.
fn upload(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    side: u32,
    layers: &[Arc<PreparedTexture>],
) -> wgpu::TextureView {
    let mip_count = layers.first().map_or(1, |l| l.mip_count);
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("terrain layers"),
        size: wgpu::Extent3d {
            width: side,
            height: side,
            depth_or_array_layers: layers.len() as u32,
        },
        mip_level_count: mip_count,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    for (z, layer) in layers.iter().enumerate() {
        let mut start = 0;
        let mut w = side;
        for mip in 0..mip_count {
            let bytes = (w * w * 4) as usize;
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &texture,
                    mip_level: mip,
                    origin: wgpu::Origin3d {
                        x: 0,
                        y: 0,
                        z: z as u32,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                &layer.data[start..start + bytes],
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(w * 4),
                    rows_per_image: None,
                },
                wgpu::Extent3d {
                    width: w,
                    height: w,
                    depth_or_array_layers: 1,
                },
            );
            start += bytes;
            w = (w / 2).max(1);
        }
    }
    texture.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::D2Array),
        ..Default::default()
    })
}

/// `f` of each item, on every core, in order.
fn in_parallel<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let next = AtomicUsize::new(0);
    let results = Mutex::new(Vec::with_capacity(items.len()));
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
    std::thread::scope(|s| {
        for _ in 0..threads.min(items.len()) {
            s.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(item) = items.get(i) else { break };
                    let result = f(item);
                    results.lock().unwrap().push((i, result));
                }
            });
        }
    });
    let mut results = results.into_inner().unwrap();
    results.sort_unstable_by_key(|(i, _)| *i);
    results.into_iter().map(|(_, r)| r).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resampling_wraps_round_the_edges() {
        // Black on the left half, white on the right: stretched, the left
        // edge blends with the right one it repeats into.
        let image = RgbaImage::from_fn(2, 1, |x, _| image::Rgba([x as u8 * 255, 0, 0, 255]));
        let out = resample(&image, 4);
        let reds: Vec<u8> = (0..4).map(|x| out.get_pixel(x, 0)[0]).collect();
        assert_eq!(reds, [64, 64, 191, 191]);
    }

    #[test]
    fn same_size_isnt_resampled() {
        let image = RgbaImage::from_fn(8, 8, |x, y| image::Rgba([x as u8, y as u8, 3, 4]));
        assert_eq!(resample(&image, 8), image);
    }

    #[test]
    fn params_hold_each_size() {
        let p = Params::new(
            true,
            &[Vec2::new(770.0, 770.0), Vec2::new(584.0, 574.0)],
            &[],
        );
        assert_eq!((p.smooth_blending, p.count), (1, 2));
        assert_eq!(p.sizes[1], [584.0, 574.0, 0.0, 0.0]);
        assert_eq!(std::mem::size_of::<Params>(), 16 + 32 * MAX_SLOTS);
    }
}
