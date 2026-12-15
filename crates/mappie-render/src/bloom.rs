//! Bloom ([`mappie_doc::Look::bloom`]): light brighter than a threshold
//! spilling around it, worked out over the lighting grid (bloom.wgsl). As
//! it's in map space, it's the same at any zoom or export size, and pieces
//! of a big export join without seams.

use glam::UVec2;
use mappie_doc::Look;
use wgpu::util::DeviceExt;

use crate::lighting::{LightGrid, Pass, Res};

/// How much of each wider blur is taken against the narrower one: the
/// spill is strongest near what blooms and has a long, faint tail.
const SPREAD: f32 = 0.6;
/// How gradually light starts to bloom around the threshold, as a share
/// of it.
const KNEE: f32 = 0.5;

/// What a bloom depends on besides the light it's made from.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct BloomKey {
    exposure: f32,
    threshold: f32,
    size: f32,
}

impl BloomKey {
    pub(crate) fn of(look: &Look) -> Self {
        Self {
            exposure: look.exposure,
            threshold: look.bloom_threshold,
            size: look.bloom_size,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Params {
    size: [u32; 2],
    exposure: f32,
    threshold: f32,
    knee: f32,
    wide: f32,
    _pad: [f32; 2],
}

/// How far light is blurred for what lights smoke, in cells.
const SOFT_LIGHT: f32 = 2.0;

pub(crate) struct Bloom {
    pass: Pass,
    sampler: wgpu::Sampler,
}

/// What's blurred.
enum Source<'a> {
    /// What's brightest of the lit map.
    Bright {
        /// Its colours, what glows, and the light on it.
        albedo: &'a wgpu::TextureView,
        glow: &'a wgpu::TextureView,
        light: &'a wgpu::TextureView,
        look: &'a Look,
    },
    /// All of the light.
    Light(&'a wgpu::TextureView),
}

/// How many times the bloom halves the half-size grid to spill about
/// `radius` texels of the grid, given room for `levels` at most, and how
/// much of the widest it takes (0 to 1), so the size changes smoothly.
fn levels(radius: f32, most: u32) -> (u32, f32) {
    let most = most.max(1);
    // Each halving doubles how far it spills; the half-size grid's first
    // blur reaches about 2 texels of the grid.
    let l = (radius / 2.0).max(1e-3).log2();
    let n = (l.ceil().max(1.0) as u32).min(most);
    let frac = if l.ceil() as u32 > most {
        1.0
    } else {
        (l - (n as f32 - 1.0)).clamp(0.25, 1.0)
    };
    (n, frac)
}

impl Bloom {
    pub(crate) fn new(device: &wgpu::Device) -> Self {
        use Res::*;
        Self {
            pass: Pass::new(
                device,
                "bloom",
                include_str!("shaders/bloom.wgsl"),
                &[Uniform, Texture, Sampler, StorageTexture, Texture, Texture],
                &["bright", "down", "up"],
            ),
            sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("bloom"),
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            }),
        }
    }

    /// Encodes the passes that bloom the lit map, from its colours
    /// (`albedo`), what glows and the light over `grid`; returns the bloom,
    /// half the grid's size over the same part of the map.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn run(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        grid: &LightGrid,
        cell_size: f32,
        albedo: &wgpu::TextureView,
        glow: &wgpu::TextureView,
        light: &wgpu::TextureView,
        look: &Look,
    ) -> wgpu::TextureView {
        let source = Source::Bright {
            albedo,
            glow,
            light,
            look,
        };
        let radius = look.bloom_size * cell_size / grid.texel;
        self.blur(device, encoder, grid, source, radius, SPREAD)
    }

    /// Encodes the passes that blur `light` for what lights smoke
    /// ([`SOFT_LIGHT`]); returns it, half the grid's size over the same part
    /// of the map.
    pub(crate) fn soften(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        grid: &LightGrid,
        cell_size: f32,
        light: &wgpu::TextureView,
    ) -> wgpu::TextureView {
        let radius = SOFT_LIGHT * cell_size / grid.texel;
        // Only the widest blur of it, with nothing sharp left in.
        self.blur(device, encoder, grid, Source::Light(light), radius, 1.0)
    }

    /// Blurs `source` over about `radius` texels of `grid`, taking `spread`
    /// of each wider blur against the narrower one.
    fn blur(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        grid: &LightGrid,
        source: Source,
        radius: f32,
        spread: f32,
    ) -> wgpu::TextureView {
        let base = (grid.size / 2).max(UVec2::ONE);
        let most = base.min_element().max(2).ilog2().saturating_sub(1);
        let (n, frac) = levels(radius, most);
        let texture = |label, mips| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: base.x,
                    height: base.y,
                    depth_or_array_layers: 1,
                },
                mip_level_count: mips,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba16Float,
                usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
        };
        let downs = texture("bloom down", n + 1);
        let ups = texture("bloom up", n);
        let mip = |t: &wgpu::Texture, level: u32| {
            t.create_view(&wgpu::TextureViewDescriptor {
                base_mip_level: level,
                mip_level_count: Some(1),
                ..Default::default()
            })
        };
        let size_of = |level: u32| (base >> level).max(UVec2::ONE);
        let (exposure, threshold) = match &source {
            Source::Bright { look, .. } => {
                (2f32.powf(look.exposure), look.bloom_threshold.max(0.0))
            }
            Source::Light(_) => (1.0, 0.0),
        };
        let params = |level: u32, wide: f32| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("bloom"),
                contents: bytemuck::bytes_of(&Params {
                    size: size_of(level).into(),
                    exposure,
                    threshold,
                    knee: (threshold * KNEE).max(0.05),
                    wide,
                    _pad: [0.0; 2],
                }),
                usage: wgpu::BufferUsages::UNIFORM,
            })
        };

        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("bloom"),
            timestamp_writes: None,
        });
        let mut run = |entry: usize,
                       level: u32,
                       wide: f32,
                       src: &wgpu::TextureView,
                       out: &wgpu::TextureView,
                       extra: &wgpu::TextureView,
                       light: &wgpu::TextureView| {
            let u = params(level, wide);
            let group = self.pass.bind(
                device,
                &[
                    u.as_entire_binding(),
                    wgpu::BindingResource::TextureView(src),
                    wgpu::BindingResource::Sampler(&self.sampler),
                    wgpu::BindingResource::TextureView(out),
                    wgpu::BindingResource::TextureView(extra),
                    wgpu::BindingResource::TextureView(light),
                ],
            );
            pass.set_pipeline(&self.pass.pipelines[entry]);
            pass.set_bind_group(0, &group, &[]);
            let s = size_of(level);
            pass.dispatch_workgroups(s.x.div_ceil(8), s.y.div_ceil(8), 1);
        };

        let down_views: Vec<wgpu::TextureView> = (0..=n).map(|l| mip(&downs, l)).collect();
        let up_views: Vec<wgpu::TextureView> = (0..n).map(|l| mip(&ups, l)).collect();
        match source {
            Source::Bright {
                albedo,
                glow,
                light,
                ..
            } => run(0, 0, 0.0, albedo, &down_views[0], glow, light),
            Source::Light(light) => run(1, 0, 0.0, light, &down_views[0], light, light),
        }
        for l in 1..=n {
            let src = &down_views[l as usize - 1];
            run(1, l, 0.0, src, &down_views[l as usize], src, src);
        }
        for l in (0..n).rev() {
            let wider = if l + 1 == n {
                &down_views[n as usize]
            } else {
                &up_views[l as usize + 1]
            };
            let wide = if l + 1 == n { spread * frac } else { spread };
            let here = &down_views[l as usize];
            run(2, l, wide, wider, &up_views[l as usize], here, here);
        }
        drop(pass);
        mip(&ups, 0)
    }
}

#[cfg(test)]
mod tests {
    use super::levels;

    #[test]
    fn wider_blooms_halve_more_and_grow_smoothly() {
        // A cell is 32 texels on most maps: 1.5 cells is 48.
        let (n, frac) = levels(48.0, 8);
        assert_eq!(n, 5);
        assert!(frac > 0.5 && frac <= 1.0, "{frac}");
        let mut last = 0.0;
        for r in [4.0, 8.0, 16.0, 30.0, 32.0, 34.0, 64.0, 100.0] {
            let (n, frac) = levels(r, 8);
            let reach = n as f32 - 1.0 + frac;
            assert!(reach >= last, "{r}: {reach} < {last}");
            last = reach;
        }
        // No more than there's room for.
        assert_eq!(levels(10_000.0, 4), (4, 1.0));
    }
}
