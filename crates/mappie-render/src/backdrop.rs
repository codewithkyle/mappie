//! Pictures of a level with the lower ones showing where it's empty, as if
//! looking down at it: each is drawn in its own light, the lowest first,
//! and blurred before the next goes over it.
//!
//! The lower levels are drawn only as finely as their blur lets them be
//! seen, so a wide blur costs less than none.

use glam::UVec2;
use image::RgbaImage;
use mappie_assets::AssetLibrary;
use mappie_doc::{Document, levels};
use wgpu::util::DeviceExt;

use crate::{Camera, Renderer, ViewOptions, vtt};

/// The widest blur, in cells.
pub const MAX_BLUR: f32 = 0.5;
/// How wide a blur is in the pixels it's drawn at, at most: wider ones are
/// drawn with fewer pixels instead. Stretching a picture this soft back
/// out doesn't show.
pub(crate) const BLUR_PIXELS: f32 = 4.0;

/// A picture of a level, for [`Renderer::picture`].
pub struct Picture<'a> {
    pub doc: &'a Document,
    /// The level it's of, which has to be loaded.
    pub level: usize,
    pub assets: &'a AssetLibrary,
    pub camera: Camera,
    pub size: UVec2,
    pub options: ViewOptions,
    /// For the picture in a tabletop file: these say how it's lit
    /// ([`vtt::picture_lighting`]) instead of
    /// [`ViewOptions::show_lighting`].
    pub tabletop: Option<&'a vtt::Options>,
    /// Shows the lower levels where this one is empty, blurred this much
    /// (a Gaussian's standard deviation, in cells).
    pub below: Option<f32>,
}

/// What a piece of a picture is drawn over.
#[derive(Clone)]
pub(crate) struct Backdrop {
    pub view: wgpu::TextureView,
    /// Where the piece's top-left corner is on `view`, and how much of it
    /// the piece covers, as texture coordinates.
    pub from: [f32; 2],
    pub span: [f32; 2],
    /// Shows only on the map, with the usual background around it, for a
    /// view that goes past the map's edges.
    pub clipped: bool,
}

impl Backdrop {
    /// The part of `whole` behind the piece of a picture of `size` that
    /// starts at `corner` (which may be off it) and is `piece` big. `whole`
    /// shows the same as the picture, in as many pixels as it likes.
    pub(crate) fn behind(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        whole: &RgbaImage,
        size: UVec2,
        corner: glam::IVec2,
        piece: UVec2,
    ) -> Self {
        let pixels = UVec2::new(whole.width(), whole.height()).as_vec2();
        let scale = pixels / size.as_vec2();
        let (start, end) = (
            corner.as_vec2() * scale,
            (corner.as_vec2() + piece.as_vec2()) * scale,
        );
        // With what's read beside it to smooth it.
        let last = pixels - 1.0;
        let lo = (start.floor() - 1.0).clamp(glam::Vec2::ZERO, last);
        let hi = (end.ceil() + 1.0).clamp(lo + 1.0, pixels);
        let part = (hi - lo).as_uvec2();
        let (x, y) = (lo.x as usize, lo.y as usize);
        let stride = whole.width() as usize * 4;
        let bytes: Vec<u8> = whole
            .as_raw()
            .chunks_exact(stride)
            .skip(y)
            .take(part.y as usize)
            .flat_map(|row| &row[x * 4..(x + part.x as usize) * 4])
            .copied()
            .collect();
        let texture = device.create_texture_with_data(
            queue,
            &wgpu::TextureDescriptor {
                label: Some("backdrop"),
                size: wgpu::Extent3d {
                    width: part.x,
                    height: part.y,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                // Left encoded, as levels are blended.
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            &bytes,
        );
        Self {
            view: texture.create_view(&Default::default()),
            from: ((start - lo) / (hi - lo)).into(),
            span: ((end - start) / (hi - lo)).into(),
            clipped: false,
        }
    }
}

impl Renderer {
    /// Draws `picture`. Its level is loaded and lit as it was afterwards,
    /// but if lower ones were drawn, the one [`Renderer::load_below`]
    /// loaded isn't.
    pub fn picture(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        picture: &Picture,
    ) -> Result<RgbaImage, String> {
        let &Picture {
            level,
            camera,
            size,
            options,
            ..
        } = picture;
        let under = self.lower_picture(device, queue, picture)?;
        self.level_picture(
            device,
            queue,
            picture,
            level,
            &camera,
            size,
            options,
            under.as_ref(),
        )
    }

    /// What of `picture` the lower levels are, if they're to show and any
    /// can, in as few pixels as their blur lets it be. The level it's of is
    /// loaded again afterwards.
    pub(crate) fn lower_picture(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        picture: &Picture,
    ) -> Result<Option<RgbaImage>, String> {
        let &Picture {
            doc,
            level,
            assets,
            camera,
            size,
            options,
            ..
        } = picture;
        let lower = match picture.below {
            Some(_) => levels::seen_below(doc, level),
            None => Vec::new(),
        };
        if lower.is_empty() {
            return Ok(None);
        }

        let cell = doc.grid.cell_size * camera.zoom;
        let blur = picture.below.unwrap_or(0.0).clamp(0.0, MAX_BLUR) * cell;
        let scale = (BLUR_PIXELS / blur).min(1.0);
        let lower_size = (size.as_vec2() * scale).round().as_uvec2().max(UVec2::ONE);
        let shrunk = lower_size.as_vec2() / size.as_vec2();
        let lower_camera = Camera {
            center: camera.center,
            // Never a sliver of what's past the picture's edge.
            zoom: camera.zoom * shrunk.max_element(),
        };
        let lower_options = ViewOptions {
            show_grid: false,
            ..options
        };
        let mut under: Result<Option<RgbaImage>, String> = Ok(None);
        for i in lower {
            self.load_level(device, queue, doc, i, assets);
            let drawn = self.level_picture(
                device,
                queue,
                picture,
                i,
                &lower_camera,
                lower_size,
                lower_options,
                under.as_ref().ok().and_then(Option::as_ref),
            );
            under = drawn.map(|image| Some(blurred(image, blur * scale)));
            if under.is_err() {
                break;
            }
        }
        // Even if that failed, as something else may be showing it.
        self.load_level(device, queue, doc, level, assets);
        under
    }

    /// Draws `level`, which is loaded, over `under`, lit as `picture` is.
    #[allow(clippy::too_many_arguments)]
    fn level_picture(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        picture: &Picture,
        level: usize,
        camera: &Camera,
        size: UVec2,
        mut options: ViewOptions,
        under: Option<&RgbaImage>,
    ) -> Result<RgbaImage, String> {
        // Not baked, a tabletop picture still has the sun in it, lit apart
        // from the map as it's shown.
        let mut relit = false;
        if let Some(tabletop) = picture.tabletop {
            let lit = vtt::picture_lighting(picture.doc, level, tabletop);
            options.show_lighting = lit.is_some();
            if let Some(std::borrow::Cow::Owned(doc)) = &lit {
                self.relight_with(device, queue, doc, level, picture.assets, false);
                relit = true;
            }
        }
        let drawn = self.render_over(device, queue, camera, size, &options, under);
        if relit {
            self.relight(device, queue, picture.doc, level, picture.assets);
        }
        drawn
    }
}

/// `image`, opaque, out of focus: each pixel's light spread `sigma` pixels
/// around. Edges go on as they end.
fn blurred(image: RgbaImage, sigma: f32) -> RgbaImage {
    // Less than this changes nothing.
    if sigma < 0.2 {
        return image;
    }
    let reach = (sigma * 3.0).ceil() as usize;
    let mut weights: Vec<f32> = (0..=2 * reach)
        .map(|i| (-0.5 * ((i as f32 - reach as f32) / sigma).powi(2)).exp())
        .collect();
    let sum: f32 = weights.iter().sum();
    weights.iter_mut().for_each(|w| *w /= sum);

    let light = Light::new();
    let (width, height) = (image.width() as usize, image.height() as usize);
    let stride = width * 4;
    // Along the rows, then down the columns.
    let mut across = RgbaImage::new(image.width(), image.height());
    each_row(&mut across, |y, out| {
        let row = &image.as_raw()[y * stride..][..stride];
        // The row as light, with room beside it for the blur to read.
        let mut padded = vec![[0.0f32; 3]; width + 2 * reach];
        for (i, to) in padded.iter_mut().enumerate() {
            let x = i.saturating_sub(reach).min(width - 1);
            *to = [0, 1, 2].map(|c| light.of[row[x * 4 + c] as usize]);
        }
        for (x, (out, near)) in out
            .chunks_exact_mut(4)
            .zip(padded.windows(weights.len()))
            .enumerate()
        {
            let mut sum = [0.0; 3];
            for (p, w) in near.iter().zip(&weights) {
                for c in 0..3 {
                    sum[c] += p[c] * w;
                }
            }
            for c in 0..3 {
                out[c] = light.encode(sum[c], grain(x, y, c));
            }
            out[3] = 255;
        }
    });
    drop(image);
    let mut down = RgbaImage::new(across.width(), across.height());
    each_row(&mut down, |y, out| {
        let mut sum = vec![0.0f32; stride];
        for (i, w) in weights.iter().enumerate() {
            let from = (y + i).saturating_sub(reach).min(height - 1);
            let row = &across.as_raw()[from * stride..][..stride];
            for (s, &b) in sum.iter_mut().zip(row) {
                *s += light.of[b as usize] * w;
            }
        }
        for (i, (out, s)) in out.iter_mut().zip(sum).enumerate() {
            *out = if i % 4 == 3 {
                255
            } else {
                light.encode(s, grain(i / 4, y, i % 4 + 3))
            };
        }
    });
    down
}

/// Runs `f` on every row of `image` and its number, sharing them out among
/// the processor's cores.
pub(crate) fn each_row(image: &mut RgbaImage, f: impl Fn(usize, &mut [u8]) + Sync) {
    let stride = image.width() as usize * 4;
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    let rows = (image.height() as usize).div_ceil(threads).max(1);
    let f = &f;
    std::thread::scope(|s| {
        for (i, part) in image.chunks_mut(stride * rows).enumerate() {
            s.spawn(move || {
                for (j, row) in part.chunks_exact_mut(stride).enumerate() {
                    f(i * rows + j, row);
                }
            });
        }
    });
}

/// Between a picture's bytes (sRGB) and the light they stand for.
struct Light {
    of: [f32; 256],
    /// The byte for each of evenly spaced amounts of light, unrounded.
    bytes: Vec<f32>,
}

impl Light {
    fn new() -> Self {
        let linear = |c: f32| {
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        let encoded = |c: f32| {
            if c <= 0.0031308 {
                c * 12.92
            } else {
                1.055 * c.powf(1.0 / 2.4) - 0.055
            }
        };
        Self {
            of: std::array::from_fn(|i| linear(i as f32 / 255.0)),
            bytes: (0..=u16::MAX)
                .map(|i| encoded(f32::from(i) / f32::from(u16::MAX)) * 255.0)
                .collect(),
        }
    }

    /// The byte for `light`, with `grain` (within half of one) added
    /// before it's rounded, so smooth gradients don't band.
    fn encode(&self, light: f32, grain: f32) -> u8 {
        let at = (light * f32::from(u16::MAX)).round() as usize;
        let byte = self.bytes[at.min(self.bytes.len() - 1)];
        // A little less of it, so an even colour keeps its byte.
        (byte + grain * 0.95).round() as u8
    }
}

/// Noise from -0.5 to 0.5.
fn grain(x: usize, y: usize, seed: usize) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x8da6_b343)
        ^ (y as u32).wrapping_mul(0xd816_3841)
        ^ (seed as u32).wrapping_mul(0xcb1a_b31f);
    h = (h ^ (h >> 15)).wrapping_mul(0x2c1b_3c6d);
    h = (h ^ (h >> 12)).wrapping_mul(0x297a_2d39);
    h ^= h >> 15;
    h as f32 / u32::MAX as f32 - 0.5
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn blurring_leaves_even_colours_alone_up_to_the_edges() {
        for c in [[0, 1, 2, 255], [29, 29, 31, 255], [255, 128, 254, 255]] {
            let image = RgbaImage::from_pixel(40, 7, Rgba(c));
            assert_eq!(blurred(image.clone(), 3.7), image);
        }
    }

    #[test]
    fn blurring_spreads_light_evenly_and_loses_none() {
        let mut image = RgbaImage::from_pixel(61, 61, Rgba([0, 0, 0, 255]));
        for y in 28..33 {
            for x in 28..33 {
                image.put_pixel(x, y, Rgba([255, 255, 255, 255]));
            }
        }
        let light = Light::new();
        let total = |i: &RgbaImage| i.pixels().map(|p| light.of[p[0] as usize]).sum::<f32>();
        let out = blurred(image.clone(), 4.0);
        let (before, after) = (total(&image), total(&out));
        assert!((after / before - 1.0).abs() < 0.05, "{before} {after}");
        assert!(out.get_pixel(30, 30)[0] < 180);
        for (a, b) in [((30, 22), (22, 30)), ((30, 22), (30, 38))] {
            let (a, b) = (out.get_pixel(a.0, a.1)[0], out.get_pixel(b.0, b.1)[0]);
            assert!(a > 20 && a.abs_diff(b) <= 3, "{a} {b}");
        }
        assert!(out.pixels().all(|p| p[3] == 255));
        // None, or next to none, changes nothing.
        assert_eq!(blurred(image.clone(), 0.0), image);
    }
}
