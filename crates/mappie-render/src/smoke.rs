//! Smoke on the GPU: how much is painted where, as a texture, and the
//! smoke's settings for `smoke.wgsl`.

use mappie_doc::area::Mask;
use mappie_doc::{Smoke, smoke};
use wgpu::util::DeviceExt;

use crate::water::f16_bits;

/// How many times longer than wide the longest streaks are.
const LONGEST: f32 = 6.0;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Params {
    color: [f32; 4],
    offset: [f32; 2],
    blows: [f32; 2],
    everywhere: f32,
    patchiness: f32,
    size: f32,
    stretch: f32,
    drift: f32,
    seed: u32,
    _pad: [f32; 2],
}

impl Params {
    fn new(smoke: &Smoke) -> Self {
        let [r, g, b, _] = smoke.color.to_f32();
        let share = |v: f32| v.clamp(0.0, 1.0);
        Self {
            color: [r, g, b, share(smoke.thickness)],
            offset: smoke.offset.into(),
            blows: smoke.blows().into(),
            everywhere: share(smoke.everywhere),
            patchiness: share(smoke.patchiness),
            size: smoke.size,
            stretch: LONGEST.powf(share(smoke.streaks)),
            drift: smoke.drift,
            seed: smoke.seed,
            _pad: [0.0; 2],
        }
    }
}

/// A level's smoke, ready to draw.
pub(crate) struct SmokeGpu {
    /// What it was made from.
    smoke: Smoke,
    painted: wgpu::TextureView,
    pub bind_group: wgpu::BindGroup,
}

impl SmokeGpu {
    pub(crate) fn is_of(&self, smoke: &Smoke) -> bool {
        self.smoke == *smoke
    }

    /// Gets `smoke` ready to draw. `last` is what was drawn before it, whose
    /// blurred paint is used again if it's still right: blurring a big map's
    /// takes long enough to notice while a slider is dragged.
    pub(crate) fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
        smoke: &Smoke,
        last: Option<SmokeGpu>,
    ) -> Self {
        let painted = last
            .filter(|l| l.smoke.edge == smoke.edge && l.smoke.area == smoke.area)
            .map(|l| l.painted)
            .unwrap_or_else(|| painted(device, queue, &smoke.area, smoke.edge));
        let params = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("smoke params"),
            contents: bytemuck::bytes_of(&Params::new(smoke)),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("smoke"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&painted),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: params.as_entire_binding(),
                },
            ],
        });
        Self {
            smoke: smoke.clone(),
            painted,
            bind_group,
        }
    }
}

/// How much is painted in `area`, 0..1, fading out over `edge` cells.
fn painted(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    area: &Mask,
    edge: f32,
) -> wgpu::TextureView {
    let edge = edge.clamp(0.0, smoke::MAX_EDGE) * area.samples_per_cell as f32;
    // Half floats, as 256 levels would show as bands in a wide, dark fade.
    let amounts: Vec<u16> = area.blurred(edge).into_iter().map(f16_bits).collect();
    device
        .create_texture_with_data(
            queue,
            &wgpu::TextureDescriptor {
                label: Some("smoke painted"),
                size: wgpu::Extent3d {
                    width: area.width.max(1),
                    height: area.height.max(1),
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::R16Float,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            bytemuck::cast_slice(&amounts),
        )
        .create_view(&Default::default())
}
