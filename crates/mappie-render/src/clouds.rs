//! Clouds that drift. Their shade is laid over the light as the map is
//! drawn (blit.wgsl) rather than lit into it, so they move without the map
//! being lit again. What they take from bounced light depends on how much
//! of the ground around they cover; that's worked out here, once a frame,
//! over the map at a quarter of the light's resolution (clouds_around.wgsl).

use glam::{UVec2, Vec2};
use mappie_doc::Sun;
use wgpu::util::DeviceExt;

use crate::lighting::{LIGHT_FORMAT, LightGrid, Pass, Res};

/// The shader, with the cloud pattern it reads.
pub(crate) fn around_source() -> String {
    let clouds = include_str!("shaders/clouds.wgsl");
    format!("{clouds}\n{}", include_str!("shaders/clouds_around.wgsl"))
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Params {
    offset: [f32; 2],
    texel: f32,
    size: f32,
    threshold: f32,
    gaps: f32,
    reach: f32,
    seed: u32,
}

pub(crate) struct Around {
    pass: Pass,
}

impl Around {
    pub(crate) fn new(device: &wgpu::Device) -> Self {
        use Res::*;
        Self {
            pass: Pass::new(
                device,
                "clouds around",
                &around_source(),
                &[Uniform, StorageTexture],
                &["main"],
            ),
        }
    }

    /// A texture for it over the same part of the map as `grid`.
    pub(crate) fn texture(device: &wgpu::Device, grid: &LightGrid) -> wgpu::TextureView {
        let size = (grid.size / 4).max(UVec2::ONE);
        device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("clouds around"),
                size: wgpu::Extent3d {
                    width: size.x,
                    height: size.y,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: LIGHT_FORMAT,
                usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
            .create_view(&Default::default())
    }

    /// Encodes working out into `target` ([`Around::texture`] for `grid`)
    /// how much of the ground around each spot `sun`'s clouds cover, moved
    /// `offset` world units, where bounced light carries `reach`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn run(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        grid: &LightGrid,
        cell_size: f32,
        sun: &Sun,
        offset: Vec2,
        reach: f32,
    ) {
        let size = (grid.size / 4).max(UVec2::ONE);
        let params = Params {
            offset: offset.into(),
            texel: grid.texel * 4.0,
            size: sun.cloud_size.max(0.1) * cell_size,
            threshold: sun.cloud_threshold(),
            gaps: sun.cloud_gap_threshold(),
            reach,
            seed: sun.cloud_seed,
        };
        let uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("clouds around"),
            contents: bytemuck::bytes_of(&params),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let group = self.pass.bind(
            device,
            &[
                uniform.as_entire_binding(),
                wgpu::BindingResource::TextureView(target),
            ],
        );
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("clouds around"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&self.pass.pipelines[0]);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups(size.x.div_ceil(8), size.y.div_ceil(8), 1);
    }
}
