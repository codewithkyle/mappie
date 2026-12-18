//! Rendering to images instead of a window, for export, the CLI and visual
//! tests.

use glam::{IVec2, UVec2};
use image::RgbaImage;
use mappie_assets::AssetLibrary;
use mappie_doc::Document;
use mappie_doc::mvtt::File;

use crate::backdrop::{Backdrop, Picture};
use crate::{Camera, LoadReport, Renderer, ViewOptions, mvtt};

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;
/// The most drawn at once. Bigger images are made of pieces, so their size
/// isn't limited by the GPU and they don't need one huge render target.
pub(crate) const TILE_SIZE: u32 = 4096;

pub struct Headless {
    device: wgpu::Device,
    queue: wgpu::Queue,
    renderer: Renderer,
}

impl Headless {
    pub fn new() -> Result<Self, String> {
        let instance =
            wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        }))
        .map_err(|e| format!("no GPU adapter: {e}"))?;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("headless"),
            required_limits: adapter.limits(),
            ..Default::default()
        }))
        .map_err(|e| format!("no GPU device: {e}"))?;
        let renderer = Renderer::new(&device, &queue, FORMAT);
        Ok(Self {
            device,
            queue,
            renderer,
        })
    }

    pub fn load_level(
        &mut self,
        doc: &Document,
        level: usize,
        assets: &AssetLibrary,
    ) -> LoadReport {
        self.renderer
            .load_level(&self.device, &self.queue, doc, level, assets)
    }

    /// [`Renderer::load_below`]
    pub fn load_below(
        &mut self,
        doc: &Document,
        level: usize,
        assets: &AssetLibrary,
    ) -> Vec<(String, String)> {
        self.renderer
            .load_below(&self.device, &self.queue, doc, level, assets)
    }

    /// [`Renderer::load_lower`]
    pub fn load_lower(&mut self, doc: &Document, level: usize, assets: &AssetLibrary) {
        self.renderer
            .load_lower(&self.device, &self.queue, doc, level, assets);
    }

    /// Relights the loaded level and waits for the GPU to finish, e.g. to
    /// time it.
    pub fn relight(&mut self, doc: &Document, level: usize, assets: &AssetLibrary) {
        self.relight_with(doc, level, assets, true);
    }

    /// [`Renderer::relight_with`], waiting for the GPU.
    pub fn relight_with(
        &mut self,
        doc: &Document,
        level: usize,
        assets: &AssetLibrary,
        covered: bool,
    ) {
        self.renderer
            .relight_with(&self.device, &self.queue, doc, level, assets, covered);
        let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
    }

    /// How long a relight takes on the GPU, averaged over `count` of them
    /// queued together and waited for once. One at a time, the wait itself
    /// comes in steps of several milliseconds, which hides small changes.
    pub fn time_relights(
        &mut self,
        doc: &Document,
        level: usize,
        assets: &AssetLibrary,
        count: u32,
    ) -> std::time::Duration {
        let count = count.max(1);
        let start = std::time::Instant::now();
        for _ in 0..count {
            self.renderer
                .relight(&self.device, &self.queue, doc, level, assets);
        }
        let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
        start.elapsed() / count
    }

    /// How long rebuilding the level's geometry (meshes and occluders, as
    /// after any edit) takes on the CPU, averaged over `count` rebuilds.
    pub fn time_rebuilds(
        &mut self,
        doc: &Document,
        level: usize,
        assets: &AssetLibrary,
        count: u32,
    ) -> std::time::Duration {
        let count = count.max(1);
        let start = std::time::Instant::now();
        for _ in 0..count {
            self.renderer
                .update_level(&self.device, &self.queue, doc, level, assets);
        }
        let elapsed = start.elapsed() / count;
        let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
        elapsed
    }

    pub fn renderer(&self) -> &Renderer {
        &self.renderer
    }

    pub fn render(&mut self, camera: &Camera, size: UVec2, options: &ViewOptions) -> RgbaImage {
        self.renderer
            .render_image(&self.device, &self.queue, camera, size, options)
            .expect("the headless format can be read back")
    }

    /// [`Renderer::save_mvtt`]
    pub fn save_mvtt(
        &mut self,
        doc: &Document,
        level: usize,
        assets: &AssetLibrary,
        options: &mvtt::Options,
    ) -> Result<File, String> {
        self.renderer
            .save_mvtt(&self.device, &self.queue, doc, level, assets, options)
    }

    /// [`Renderer::mvtt_picture`]
    pub fn mvtt_picture(
        &mut self,
        file: &File,
        size: UVec2,
        options: &ViewOptions,
    ) -> Result<RgbaImage, String> {
        self.renderer
            .mvtt_picture(&self.device, &self.queue, file, size, options)
    }

    /// [`Renderer::print`]
    pub fn print(
        &mut self,
        doc: &Document,
        level: usize,
        assets: &AssetLibrary,
        options: &crate::print::Options,
    ) -> RgbaImage {
        self.renderer
            .print(&self.device, &self.queue, doc, level, assets, options)
            .expect("the headless format can be read back")
    }

    /// [`Renderer::picture`]
    pub fn picture(&mut self, picture: &Picture) -> RgbaImage {
        self.renderer
            .picture(&self.device, &self.queue, picture)
            .expect("the headless format can be read back")
    }
}

impl Renderer {
    /// Draws what `camera` sees into a new image of any size. Whatever is
    /// using the renderer for a window redraws as usual on its next frame.
    pub fn render_image(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        camera: &Camera,
        size: UVec2,
        options: &ViewOptions,
    ) -> Result<RgbaImage, String> {
        self.render_over(device, queue, camera, size, options, None)
    }

    /// [`Renderer::render_image`], over `under` where there's nothing: a
    /// picture of the same place, of any size.
    pub(crate) fn render_over(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        camera: &Camera,
        size: UVec2,
        options: &ViewOptions,
        under: Option<&RgbaImage>,
    ) -> Result<RgbaImage, String> {
        let swap_red_blue = match self.target_format {
            wgpu::TextureFormat::Rgba8Unorm | wgpu::TextureFormat::Rgba8UnormSrgb => false,
            wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb => true,
            other => return Err(format!("can't read back {other:?} images")),
        };
        let mut image = RgbaImage::new(size.x, size.y);
        let side = device.limits().max_texture_dimension_2d.min(TILE_SIZE);
        // What's bent near a piece's edge may come from past it, so pieces
        // are drawn with some of their surroundings. A single one has the
        // picture's own edges.
        let margin = if size.max_element() > side {
            (self.reach(camera.zoom).ceil() as u32).min(side / 4)
        } else {
            0
        };
        for (corner, part) in tiles(size, side - 2 * margin) {
            let middle = corner.as_vec2() + part.as_vec2() * 0.5 - size.as_vec2() * 0.5;
            let tile_camera = Camera {
                center: camera.center + middle / camera.zoom,
                zoom: camera.zoom,
            };
            self.backdrop = under.map(|under| {
                let from = corner.as_ivec2() - IVec2::splat(margin as i32);
                Backdrop::behind(device, queue, under, size, from, part + 2 * margin)
            });
            let mut pixels = self.render_tile(device, queue, &tile_camera, part, margin, options);
            self.backdrop = None;
            if swap_red_blue {
                pixels.chunks_exact_mut(4).for_each(|p| p.swap(0, 2));
            }
            let row_bytes = part.x as usize * 4;
            let stride = size.x as usize * 4;
            let first = corner.y as usize * stride + corner.x as usize * 4;
            let whole: &mut [u8] = &mut image;
            let rows = whole[first..].chunks_mut(stride);
            for (to, from) in rows.zip(pixels.chunks_exact(row_bytes)) {
                to[..row_bytes].copy_from_slice(from);
            }
        }
        Ok(image)
    }

    /// Draws one piece, with `margin` pixels more all around that are then
    /// cut off, and waits for its pixels, row by row from the top.
    fn render_tile(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        camera: &Camera,
        size: UVec2,
        margin: u32,
        options: &ViewOptions,
    ) -> Vec<u8> {
        let drawn = size + 2 * margin;
        let target = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("image target"),
            size: wgpu::Extent3d {
                width: drawn.x,
                height: drawn.y,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.target_format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = target.create_view(&Default::default());
        let mut encoder = device.create_command_encoder(&Default::default());
        self.render(device, queue, &mut encoder, camera, drawn, options);
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("image blit"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            self.blit(&mut pass);
        }

        let row_bytes = size.x * 4;
        let padded_row = row_bytes.next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("readback"),
            size: (padded_row * size.y) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                origin: wgpu::Origin3d {
                    x: margin,
                    y: margin,
                    z: 0,
                },
                ..target.as_image_copy()
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded_row),
                    rows_per_image: None,
                },
            },
            wgpu::Extent3d {
                width: size.x,
                height: size.y,
                depth_or_array_layers: 1,
            },
        );
        queue.submit([encoder.finish()]);

        readback.map_async(wgpu::MapMode::Read, .., |r| r.expect("map readback"));
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("poll");
        let data = readback.get_mapped_range(..).expect("mapped range");
        let mut pixels = Vec::with_capacity((row_bytes * size.y) as usize);
        for row in data.chunks_exact(padded_row as usize) {
            pixels.extend_from_slice(&row[..row_bytes as usize]);
        }
        pixels
    }
}

/// Cuts an image of `size` into pieces at most `side` across, as (top-left
/// corner, size).
pub(crate) fn tiles(size: UVec2, side: u32) -> Vec<(UVec2, UVec2)> {
    let starts = |length: u32| (0..length).step_by(side as usize);
    let mut pieces = Vec::new();
    for y in starts(size.y) {
        for x in starts(size.x) {
            let corner = UVec2::new(x, y);
            pieces.push((corner, (size - corner).min(UVec2::splat(side))));
        }
    }
    pieces
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiles_cover_the_image_once() {
        let size = UVec2::new(10, 7);
        let mut covered = [[0; 10]; 7];
        for (corner, part) in tiles(size, 4) {
            assert!(part.x <= 4 && part.y <= 4);
            for y in corner.y..corner.y + part.y {
                for x in corner.x..corner.x + part.x {
                    covered[y as usize][x as usize] += 1;
                }
            }
        }
        assert_eq!(covered, [[1; 10]; 7]);
    }

    #[test]
    fn an_image_that_fits_is_one_tile() {
        let size = UVec2::new(4096, 2048);
        assert_eq!(tiles(size, 4096), [(UVec2::ZERO, size)]);
    }
}
