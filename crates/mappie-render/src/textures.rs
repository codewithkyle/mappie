//! GPU texture cache keyed by asset path.
//!
//! Textures are stored premultiplied with a full CPU-generated mip chain, so
//! zoomed-out maps don't shimmer and transparent edges don't get dark halos.
//! They stay sRGB-encoded on the GPU (sampled as plain `Unorm` values): the
//! scene is blended in encoded terms, as Dungeondraft does.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use glam::UVec2;
use image::RgbaImage;
use mappie_assets::{AssetLibrary, split_red};
use wgpu::util::DeviceExt;

use crate::path_shadows::{bake_depths, bake_outline};

/// How a texture repeats when sampled outside 0..1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Wrap {
    Clamp,
    Repeat,
    /// Repeat along u (length of walls/paths), clamp across v.
    RepeatU,
}

const WRAPS: [Wrap; 3] = [Wrap::Clamp, Wrap::Repeat, Wrap::RepeatU];

/// How a texture's alpha channel is used.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TextureKind {
    /// Alpha is coverage; stored premultiplied.
    Color,
    /// Alpha is data (terrain textures keep a height map there); stored as-is.
    Data,
    /// The asset's silhouette blurred by this radius (world units at scale
    /// 1), padded by the radius on every side. White, premultiplied.
    Shadow(u32),
    /// Distances from the asset's outline, for the shade a path with it
    /// throws ([`crate::path_shadows::bake_outline`]).
    Outline,
    /// How deep into the asset's outline each spot is, for the shade on the
    /// art of a path with it ([`crate::path_shadows::bake_depths`]).
    Depths,
    /// Not a texture of its own: [`TextureKind::Color`] and
    /// [`TextureKind::Depths`] together, to draw a path's art with shade on
    /// it.
    ShadedPath,
    /// The asset but for what a custom colour replaces of it
    /// ([`mappie_assets::split_red`]), premultiplied.
    Rest,
    /// How much of a custom colour goes over [`TextureKind::Rest`], in gray,
    /// premultiplied.
    Red,
    /// Not a texture of its own: those two together, to draw art in a custom
    /// colour. Kept apart, they're each averaged rightly as the art is drawn
    /// smaller.
    Recolored,
    /// Not an asset's: how dark paths' shade is, drawn over the view
    /// beforehand, by which of those textures it is.
    PathShade(usize),
    /// Not an asset's: a picture of the light given off at each spot
    /// ([`mappie_doc::mvtt::Glow`]), sRGB-encoded.
    Glow,
}

/// Shadow silhouettes are baked at most this big; they're blurry anyway.
const SHADOW_MAX_DIM: u32 = 256;

pub struct GpuTexture {
    pub size: UVec2,
    pub view: wgpu::TextureView,
    /// Low-res coverage for picking; color textures only.
    pub alpha: Option<AlphaMask>,
    /// Where it ends, if it's a roof's slope; color textures only.
    pub eaves: Option<Eaves>,
    bind_groups: [wgpu::BindGroup; 3],
}

/// A texture's alpha at low resolution, kept on the CPU so clicks on
/// transparent parts of a sprite fall through to what's beneath.
#[derive(Debug, Clone)]
pub struct AlphaMask {
    pub size: UVec2,
    pub data: Vec<u8>,
}

/// Alpha masks are taken from the first mip level at most this big.
const ALPHA_MASK_MAX_DIM: u32 = 128;

impl AlphaMask {
    /// Alpha at `uv` (0..1 across the texture), nearest texel.
    pub fn sample(&self, uv: glam::Vec2) -> u8 {
        let p = (uv * self.size.as_vec2()).floor().as_ivec2();
        let p = p
            .clamp(glam::IVec2::ZERO, self.size.as_ivec2() - 1)
            .as_uvec2();
        self.data[(p.y * self.size.x + p.x) as usize]
    }

    /// The rows from the first to the last that are opaque at least half
    /// the way across, as shares of the height: a door without the handles
    /// and hinges that stick out of it. `None` if there are none.
    pub fn solid_rows(&self) -> Option<(f32, f32)> {
        let solid = |row: &[u8]| row.iter().filter(|&&a| a >= 128).count() * 2 >= row.len();
        let mut rows = self.data.chunks_exact(self.size.x as usize);
        let first = rows.clone().position(solid)?;
        let last = rows.rposition(solid)?;
        let height = self.size.y as f32;
        Some((first as f32 / height, (last + 1) as f32 / height))
    }
}

/// The ragged lower edge of art that's one slope of a roof, solid down to
/// its eaves and see-through past them. Forgotten Adventures' roof patterns
/// are nearly all like this. Repeated as floors are they'd have a gap at the
/// end of each copy, so they're laid from the bottom up instead, overlapping
/// (`mesh::slope`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Eaves {
    /// How many rows are solid all the way across, from the top.
    pub solid: f32,
    /// How many rows there are down to the lowest tip.
    pub end: f32,
}

impl Eaves {
    /// The eaves of `img`, if it's a slope: solid for at least three
    /// quarters of its height, then see-through somewhere below that in at
    /// least half of its columns.
    fn of(img: &RgbaImage) -> Option<Eaves> {
        let (w, h) = img.dimensions();
        let row = |y: u32| {
            let start = (y * w * 4) as usize;
            img.as_raw()[start..start + (w * 4) as usize]
                .chunks_exact(4)
                .map(|p| p[3])
        };
        // The very top is often softened. Sprites stop at the next row.
        let solid = (2..h).find(|&y| row(y).any(|a| a < 128))?;
        if solid < h * 3 / 4 {
            return None;
        }
        let mut open = vec![false; w as usize];
        for y in solid..h {
            for (open, a) in open.iter_mut().zip(row(y)) {
                *open |= a < 128;
            }
        }
        if open.iter().filter(|&&o| o).count() * 2 < open.len() {
            return None;
        }
        let tip = (solid..h).rev().find(|&y| row(y).any(|a| a >= 128));
        Some(Eaves {
            solid: solid as f32,
            end: tip.map_or(solid, |y| y + 1) as f32,
        })
    }
}

impl GpuTexture {
    pub fn bind_group(&self, wrap: Wrap) -> &wgpu::BindGroup {
        &self.bind_groups[WRAPS.iter().position(|&w| w == wrap).unwrap()]
    }
}

/// CPU-side texture ready for upload: premultiplied RGBA8 sRGB, all mips
/// concatenated (largest first).
pub struct PreparedTexture {
    pub size: UVec2,
    pub mip_count: u32,
    pub data: Vec<u8>,
    pub alpha: Option<AlphaMask>,
    pub eaves: Option<Eaves>,
}

pub struct TextureCache {
    pub layout: wgpu::BindGroupLayout,
    samplers: [wgpu::Sampler; 3],
    /// By kind, then asset path, so a lookup borrows the path.
    textures: HashMap<TextureKind, HashMap<String, GpuTexture>>,
    /// Magenta checker for assets that couldn't be found or decoded.
    pub missing: GpuTexture,
    /// Mid-gray, for unused slots.
    pub neutral: GpuTexture,
    /// Textures Mappie makes itself, by their [`BUILT_IN`] names.
    built_in: Vec<(&'static str, GpuTexture)>,
    /// The outline of art that's opaque all over.
    solid: GpuTexture,
    /// The depths of it.
    solid_depths: GpuTexture,
}

/// Plain white, for areas drawn in a plain colour.
pub const WHITE: &str = "mappie:white";
/// Opaque in the middle fading to clear at v = 1 and clear before the
/// middle: a strip of it along an edge shades one side of it.
pub const EDGE_SHADE: &str = "mappie:edge-shade";

/// Every texture name that starts with this is one of Mappie's own.
pub(crate) const BUILT_IN: &str = "mappie:";

impl TextureCache {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("texture"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let samplers = WRAPS.map(|w| create_sampler(device, w));

        let checker = RgbaImage::from_fn(64, 64, |x, y| {
            if (x / 16 + y / 16) % 2 == 0 {
                image::Rgba([255, 0, 255, 255])
            } else {
                image::Rgba([40, 0, 40, 255])
            }
        });
        let gray = RgbaImage::from_pixel(4, 4, image::Rgba([128, 128, 128, 255]));
        let missing = upload(
            device,
            queue,
            &layout,
            &samplers,
            "missing",
            &prepare(checker, 64, TextureKind::Color),
        );
        let neutral = upload(
            device,
            queue,
            &layout,
            &samplers,
            "neutral",
            &prepare(gray, 4, TextureKind::Color),
        );
        let white = RgbaImage::from_pixel(4, 4, image::Rgba([255, 255, 255, 255]));
        const SHADE_HEIGHT: u32 = 64;
        let shade = RgbaImage::from_fn(4, SHADE_HEIGHT, |_, y| {
            let v = (y as f32 + 0.5) / SHADE_HEIGHT as f32;
            let t = ((1.0 - v) * 2.0).clamp(0.0, 1.0);
            let a = if v < 0.5 { 0.0 } else { t * t };
            image::Rgba([255, 255, 255, (a * 255.0).round() as u8])
        });
        let solid = upload(
            device,
            queue,
            &layout,
            &samplers,
            "solid outline",
            &prepare(RgbaImage::clone(&white), 64, TextureKind::Outline),
        );
        let solid_depths = upload(
            device,
            queue,
            &layout,
            &samplers,
            "solid depths",
            &prepare(
                RgbaImage::from_pixel(1, 64, image::Rgba([255; 4])),
                64,
                TextureKind::Depths,
            ),
        );
        let built_in = [(WHITE, white), (EDGE_SHADE, shade)]
            .into_iter()
            .map(|(name, img)| {
                let size = img.width().max(img.height());
                let tex = upload(
                    device,
                    queue,
                    &layout,
                    &samplers,
                    name,
                    &prepare(img, size, TextureKind::Color),
                );
                (name, tex)
            })
            .collect();
        Self {
            layout,
            samplers,
            textures: HashMap::new(),
            missing,
            neutral,
            built_in,
            solid,
            solid_depths,
        }
    }

    pub fn sampler(&self, wrap: Wrap) -> &wgpu::Sampler {
        &self.samplers[WRAPS.iter().position(|&w| w == wrap).unwrap()]
    }

    pub fn get(&self, kind: TextureKind, path: &str) -> Option<&GpuTexture> {
        if path.starts_with(BUILT_IN) {
            return (kind == TextureKind::Color)
                .then(|| self.built_in.iter().find(|(n, _)| *n == path))
                .flatten()
                .map(|(_, t)| t);
        }
        self.textures.get(&kind)?.get(path)
    }

    pub fn size(&self, kind: TextureKind, path: &str) -> Option<UVec2> {
        self.get(kind, path).map(|t| t.size)
    }

    /// Where `path`'s art ends, if it's loaded and a roof's slope.
    pub fn eaves(&self, path: &str) -> Option<Eaves> {
        self.get(TextureKind::Color, path)?.eaves
    }

    /// `path`'s outline, if it's loaded; otherwise, as for missing art, all
    /// of it's opaque.
    pub(crate) fn outline(&self, path: &str) -> &GpuTexture {
        self.get(TextureKind::Outline, path).unwrap_or(&self.solid)
    }

    /// `path`'s depths, in the same way.
    pub(crate) fn depths(&self, path: &str) -> &GpuTexture {
        let depths = self.get(TextureKind::Depths, path);
        depths.unwrap_or(&self.solid_depths)
    }

    /// The two textures `path` is drawn with in a custom colour, if they're
    /// loaded.
    pub(crate) fn recolored(&self, path: &str) -> Option<[&GpuTexture; 2]> {
        Some([
            self.get(TextureKind::Rest, path)?,
            self.get(TextureKind::Red, path)?,
        ])
    }

    /// Drops shadow textures baked with a different blur than `keep`.
    pub fn retain_shadows(&mut self, keep: TextureKind) {
        self.textures
            .retain(|kind, _| !matches!(kind, TextureKind::Shadow(_)) || *kind == keep);
    }

    /// Lets go of every loaded texture, so the next load reads them afresh.
    pub fn clear(&mut self) {
        self.textures.clear();
    }

    /// Keeps `img` as `name`, as if it were the art there.
    pub(crate) fn insert(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        kind: TextureKind,
        name: &str,
        img: RgbaImage,
    ) {
        let prepared = prepare(img, device.limits().max_texture_dimension_2d, kind);
        let texture = upload(device, queue, &self.layout, &self.samplers, name, &prepared);
        let kept = self.textures.entry(kind).or_default();
        kept.insert(name.to_owned(), texture);
    }

    /// Loads every path not already cached. Decoding runs on all cores.
    /// Returns the paths that failed, with the reason.
    pub fn load_all<'a>(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        assets: &AssetLibrary,
        kind: TextureKind,
        paths: impl IntoIterator<Item = &'a str>,
    ) -> Vec<(String, String)> {
        let todo: Vec<&str> = paths
            .into_iter()
            .filter(|p| self.get(kind, p).is_none())
            .collect();
        let max_dim = device.limits().max_texture_dimension_2d;
        let results = in_parallel(&todo, |&path| {
            assets
                .load_image(path)
                .map(|img| match kind {
                    TextureKind::Rest => split_red(img, assets.recolor_rule(path)).0,
                    TextureKind::Red => split_red(img, assets.recolor_rule(path)).1,
                    _ => img,
                })
                .map(|img| prepare(img, max_dim, kind))
                .map_err(|e| e.to_string())
        });

        let mut failures = Vec::new();
        for (path, result) in todo.into_iter().zip(results) {
            match result {
                Ok(prepared) => {
                    let tex = upload(device, queue, &self.layout, &self.samplers, path, &prepared);
                    self.textures
                        .entry(kind)
                        .or_default()
                        .insert(path.to_owned(), tex);
                }
                Err(e) => failures.push((path.to_owned(), e)),
            }
        }
        failures
    }
}

/// `f` of each item, on every core, in order. Nothing to do starts no
/// threads, so asking for what's already loaded costs next to nothing.
pub(crate) fn in_parallel<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    // Even asking how many cores there are takes a while.
    if items.is_empty() {
        return Vec::new();
    }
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
                    results
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push((i, result));
                }
            });
        }
    });
    let mut results = results.into_inner().unwrap_or_else(|e| e.into_inner());
    results.sort_unstable_by_key(|(i, _)| *i);
    results.into_iter().map(|(_, r)| r).collect()
}

fn create_sampler(device: &wgpu::Device, wrap: Wrap) -> wgpu::Sampler {
    let (u, v) = match wrap {
        Wrap::Clamp => (
            wgpu::AddressMode::ClampToEdge,
            wgpu::AddressMode::ClampToEdge,
        ),
        Wrap::Repeat => (wgpu::AddressMode::Repeat, wgpu::AddressMode::Repeat),
        Wrap::RepeatU => (wgpu::AddressMode::Repeat, wgpu::AddressMode::ClampToEdge),
    };
    device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("asset"),
        address_mode_u: u,
        address_mode_v: v,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        mipmap_filter: wgpu::MipmapFilterMode::Linear,
        anisotropy_clamp: 8,
        ..Default::default()
    })
}

fn upload(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    layout: &wgpu::BindGroupLayout,
    samplers: &[wgpu::Sampler; 3],
    label: &str,
    tex: &PreparedTexture,
) -> GpuTexture {
    let texture = device.create_texture_with_data(
        queue,
        &wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width: tex.size.x,
                height: tex.size.y,
                depth_or_array_layers: 1,
            },
            mip_level_count: tex.mip_count,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        },
        wgpu::util::TextureDataOrder::LayerMajor,
        &tex.data,
    );
    let view = texture.create_view(&Default::default());
    let bind_groups = samplers.each_ref().map(|sampler| {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
            ],
        })
    });
    GpuTexture {
        size: tex.size,
        view,
        alpha: tex.alpha.clone(),
        eaves: tex.eaves,
        bind_groups,
    }
}

/// Caps size at `max_dim`, premultiplies color textures, and builds the mip chain.
pub fn prepare(mut img: RgbaImage, max_dim: u32, kind: TextureKind) -> PreparedTexture {
    match kind {
        TextureKind::Shadow(radius) => img = bake_shadow(&img, radius),
        TextureKind::Outline => img = bake_outline(&img),
        TextureKind::Depths => img = bake_depths(&img),
        TextureKind::Color
        | TextureKind::Data
        | TextureKind::Rest
        | TextureKind::Red
        | TextureKind::Recolored
        | TextureKind::ShadedPath
        | TextureKind::PathShade(_)
        | TextureKind::Glow => {}
    }
    if img.width() > max_dim || img.height() > max_dim {
        let scale = max_dim as f32 / img.width().max(img.height()) as f32;
        let w = ((img.width() as f32 * scale) as u32).max(1);
        let h = ((img.height() as f32 * scale) as u32).max(1);
        img = image::imageops::resize(&img, w, h, image::imageops::FilterType::Triangle);
    }
    let eaves = (kind == TextureKind::Color)
        .then(|| Eaves::of(&img))
        .flatten();
    if !matches!(
        kind,
        TextureKind::Data | TextureKind::Outline | TextureKind::Depths
    ) {
        for p in img.pixels_mut() {
            let a = p[3] as u16;
            for c in &mut p.0[..3] {
                *c = ((*c as u16 * a + 127) / 255) as u8;
            }
        }
    }

    let size = UVec2::new(img.width(), img.height());
    let mut data = img.into_raw();
    let mut level_start = 0;
    let (mut w, mut h) = (size.x, size.y);
    let mut mip_count = 1;
    let mut alpha = None;
    loop {
        if alpha.is_none() && kind == TextureKind::Color && w.max(h) <= ALPHA_MASK_MAX_DIM {
            let texels = &data[level_start..level_start + (w * h * 4) as usize];
            alpha = Some(AlphaMask {
                size: UVec2::new(w, h),
                data: texels.chunks_exact(4).map(|t| t[3]).collect(),
            });
        }
        if w == 1 && h == 1 {
            break;
        }
        let (nw, nh) = ((w / 2).max(1), (h / 2).max(1));
        let next = downsample(&data[level_start..], w, h, nw, nh);
        level_start = data.len();
        data.extend_from_slice(&next);
        (w, h) = (nw, nh);
        mip_count += 1;
    }
    PreparedTexture {
        size,
        mip_count,
        data,
        alpha,
        eaves,
    }
}

/// White silhouette of `img`'s alpha, padded by `radius` texels on each side
/// and Gaussian-blurred so the falloff reaches about `radius`.
fn bake_shadow(img: &RgbaImage, radius: u32) -> RgbaImage {
    let (w, h) = img.dimensions();
    let full = w.max(h) + 2 * radius;
    let scale = (SHADOW_MAX_DIM as f32 / full as f32).min(1.0);
    let sw = ((w as f32 * scale) as u32).max(1);
    let sh = ((h as f32 * scale) as u32).max(1);
    let pad = (radius as f32 * scale) as u32;
    let small = image::imageops::resize(img, sw, sh, image::imageops::FilterType::Triangle);

    let (cw, ch) = ((sw + 2 * pad) as usize, (sh + 2 * pad) as usize);
    let mut alpha = vec![0.0f32; cw * ch];
    for (x, y, p) in small.enumerate_pixels() {
        alpha[(y + pad) as usize * cw + (x + pad) as usize] = p[3] as f32 / 255.0;
    }
    // Three sigma covers the visible falloff.
    let sigma = radius as f32 * scale / 3.0;
    if sigma > 0.3 {
        let reach = (sigma * 3.0).ceil() as isize;
        let kernel: Vec<f32> = (-reach..=reach)
            .map(|i| (-(i * i) as f32 / (2.0 * sigma * sigma)).exp())
            .collect();
        let total: f32 = kernel.iter().sum();
        let kernel: Vec<f32> = kernel.iter().map(|k| k / total).collect();
        let blur = |src: &[f32], stride: usize, len: usize, lines: usize, step: usize| {
            let mut out = vec![0.0f32; src.len()];
            for line in 0..lines {
                for i in 0..len {
                    let mut sum = 0.0;
                    for (k, weight) in kernel.iter().enumerate() {
                        let j = i as isize + k as isize - reach;
                        if (0..len as isize).contains(&j) {
                            sum += src[line * stride + j as usize * step] * weight;
                        }
                    }
                    out[line * stride + i * step] = sum;
                }
            }
            out
        };
        alpha = blur(&alpha, cw, cw, ch, 1); // rows
        alpha = blur(&alpha, 1, ch, cw, cw); // columns
    }
    RgbaImage::from_fn(cw as u32, ch as u32, |x, y| {
        let a = (alpha[y as usize * cw + x as usize] * 255.0).round() as u8;
        image::Rgba([255, 255, 255, a])
    })
}

/// Half as big (rounded down, but at least 1), each texel the average of just
/// what it covers: 2 texels across and down, or a little more where the size
/// is odd, so that art's last row and column count too.
fn downsample(src: &[u8], w: u32, h: u32, nw: u32, nh: u32) -> Vec<u8> {
    let (xs, across) = halved(w, nw);
    let (ys, down) = halved(h, nh);
    let share = 1.0 / (across * down) as f32;
    let stride = w as usize * 4;
    let mut out = Vec::with_capacity((nw * nh * 4) as usize);
    let mut column = vec![0u32; stride];
    for (y, weights) in ys {
        column.fill(0);
        let rows = src[y * stride..].chunks_exact(stride);
        for (row, weight) in rows.zip(weights).filter(|&(_, weight)| weight > 0) {
            for (sum, &v) in column.iter_mut().zip(row) {
                *sum += u32::from(v) * weight;
            }
        }
        for &(x, weights) in &xs {
            let mut sums = [0.0f32; 4];
            for (texel, weight) in column[x * 4..].chunks_exact(4).zip(weights) {
                for (sum, &v) in sums.iter_mut().zip(texel) {
                    *sum += v as f32 * weight as f32;
                }
            }
            out.extend(sums.map(|sum| (sum * share + 0.5) as u8));
        }
    }
    out
}

/// For each of the `half` texels that `size` shrink to, the first it covers
/// and how much of that and the next two, and what each one's shares add up
/// to.
fn halved(size: u32, half: u32) -> (Vec<(usize, [u32; 3])>, u32) {
    let covered = |i: u32| match size {
        1 => [1, 0, 0],
        _ if size.is_multiple_of(2) => [1, 1, 0],
        _ => [half - i, half, i + 1],
    };
    let texels = (0..half).map(|i| (2 * i as usize, covered(i))).collect();
    (texels, covered(0).iter().sum())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn solid_rows_leave_out_what_sticks_out() {
        // A handle, two rows of door (one with a seam), a hinge, nothing.
        let rows: [[u8; 4]; 5] = [
            [0, 255, 0, 0],
            [255, 255, 255, 255],
            [255, 0, 0, 255],
            [255, 0, 0, 0],
            [0; 4],
        ];
        let mask = |rows: &[[u8; 4]]| AlphaMask {
            size: UVec2::new(4, rows.len() as u32),
            data: rows.concat(),
        };
        assert_eq!(mask(&rows).solid_rows(), Some((0.2, 0.6)));
        assert_eq!(mask(&rows[3..]).solid_rows(), None);
    }

    #[test]
    fn a_slope_is_solid_down_to_its_eaves() {
        // Solid to row 80, then every other column goes on to row 90.
        let art = |solid: u32, end: u32, every: u32| {
            RgbaImage::from_fn(20, 100, |x, y| {
                let a = y < solid || (y < end && x % every == 0);
                image::Rgba([200, 60, 50, if a { 255 } else { 0 }])
            })
        };
        let (solid, end) = (80.0, 90.0);
        assert_eq!(Eaves::of(&art(80, 90, 2)), Some(Eaves { solid, end }));
        // Not a floor tile, nor a sprite, nor a hole near the bottom.
        assert_eq!(Eaves::of(&art(100, 100, 2)), None);
        assert_eq!(Eaves::of(&art(50, 90, 2)), None);
        let mut holed = art(100, 100, 2);
        holed.put_pixel(5, 85, image::Rgba([0; 4]));
        assert_eq!(Eaves::of(&holed), None);
    }

    #[test]
    fn shadow_is_padded_blurred_silhouette() {
        // 20x10 opaque block.
        let img = RgbaImage::from_pixel(20, 10, image::Rgba([10, 200, 30, 255]));
        let s = bake_shadow(&img, 6);
        assert_eq!(s.dimensions(), (32, 22));
        // White, soft at the edge, solid in the middle, clear in the corner.
        let center = s.get_pixel(16, 11);
        assert_eq!(center.0[..3], [255, 255, 255]);
        assert!(center[3] > 240, "{center:?}");
        let edge = s.get_pixel(6, 11)[3];
        assert!((100..160).contains(&edge), "{edge}");
        assert_eq!(s.get_pixel(0, 0)[3], 0);

        // Huge sprites are baked small.
        let big = RgbaImage::from_pixel(2048, 1024, image::Rgba([0, 0, 0, 255]));
        assert!(bake_shadow(&big, 64).width() <= SHADOW_MAX_DIM);
    }

    #[test]
    fn prepare_premultiplies_and_builds_mips() {
        let img = RgbaImage::from_fn(4, 2, |x, _| {
            if x < 2 {
                image::Rgba([200, 100, 50, 255])
            } else {
                image::Rgba([255, 255, 255, 0])
            }
        });
        let t = prepare(img, 4096, TextureKind::Color);
        assert_eq!(t.size, UVec2::new(4, 2));
        // 4x2, 2x1, 1x1
        assert_eq!(t.mip_count, 3);
        assert_eq!(t.data.len(), (8 + 2 + 1) * 4);
        // Transparent texels become black after premultiplication.
        assert_eq!(&t.data[8..12], &[0, 0, 0, 0]);
        // Mip 1 texel 0 averages the opaque half.
        assert_eq!(&t.data[32..36], &[200, 100, 50, 255]);
        // 1x1 mip is half-covered.
        assert_eq!(t.data[40 + 3], 128);
    }

    #[test]
    fn data_textures_keep_alpha() {
        let img = RgbaImage::from_pixel(2, 2, image::Rgba([200, 100, 50, 64]));
        let t = prepare(img, 4096, TextureKind::Data);
        assert_eq!(&t.data[..4], &[200, 100, 50, 64]);
    }

    #[test]
    fn every_row_and_column_counts_when_art_shrinks() {
        // One bright row (or column) of each in turn gives the same light.
        let size = 7;
        for bright in 0..size {
            let row: Vec<u8> = (0..size * size)
                .flat_map(|i| [if i / size == bright { 210 } else { 0 }; 4])
                .collect();
            let column: Vec<u8> = (0..size * size)
                .flat_map(|i| [if i % size == bright { 210 } else { 0 }; 4])
                .collect();
            for src in [row, column] {
                let small = downsample(&src, size, size, 3, 3);
                let sum: u32 = small.iter().map(|&v| u32::from(v)).sum();
                // Of 9 texels of 4, a seventh of 210 each.
                assert_eq!(sum, 9 * 4 * 30, "{bright}");
            }
        }
    }

    #[test]
    fn plain_art_stays_as_it_is_when_it_shrinks() {
        for (w, h) in [(1, 1), (1, 9), (5, 1), (2, 3), (4, 4), (1023, 17)] {
            let (nw, nh) = ((w / 2).max(1), (h / 2).max(1));
            let src = [255, 128, 1, 254].repeat((w * h) as usize);
            let plain = [255, 128, 1, 254].repeat((nw * nh) as usize);
            assert_eq!(downsample(&src, w, h, nw, nh), plain, "{w}×{h}");
        }
    }

    #[test]
    fn prepare_caps_size() {
        let t = prepare(RgbaImage::new(100, 50), 64, TextureKind::Color);
        assert_eq!(t.size, UVec2::new(64, 32));
    }
}
