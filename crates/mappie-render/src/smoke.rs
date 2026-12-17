//! Smoke on the GPU: how much is painted where, as a texture, and the
//! smoke's settings for `smoke.wgsl`.

use mappie_doc::area::Difference;
use mappie_doc::{Smoke, smoke};

use crate::water::{distance_texture, f16_bits, painted_group, write_distances};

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
        // A stroke changes the paint only where it is, so only what of
        // the blur it could have altered is worked out again.
        let kept = last.filter(|l| l.smoke.edge == smoke.edge).and_then(|l| {
            match smoke.area.difference(&l.smoke.area) {
                Difference::None => Some(l.painted),
                Difference::Within(changed) => {
                    let (region, near) = smoke.area.blurred_near(edge(smoke), changed);
                    let near: Vec<u16> = near.into_iter().map(f16_bits).collect();
                    write_distances(queue, &l.painted, region, &near);
                    Some(l.painted)
                }
                Difference::Everywhere => None,
            }
        });
        let painted = kept.unwrap_or_else(|| {
            let area = &smoke.area;
            let size = glam::UVec2::new(area.width, area.height).max(glam::UVec2::ONE);
            distance_texture(device, queue, size, &self::painted(smoke))
        });
        Self::with_painted(device, layout, sampler, smoke, painted)
    }

    /// `smoke`, as much of it as `painted` says.
    pub(crate) fn with_painted(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
        smoke: &Smoke,
        painted: wgpu::TextureView,
    ) -> Self {
        let bind_group = painted_group(
            device,
            layout,
            sampler,
            "smoke",
            &painted,
            &Params::new(smoke),
        );
        Self {
            smoke: smoke.clone(),
            painted,
            bind_group,
        }
    }
}

/// How wide the fade at the edge of `smoke`'s paint is, in samples.
fn edge(smoke: &Smoke) -> f32 {
    smoke.edge.clamp(0.0, smoke::MAX_EDGE) * smoke.area.samples_per_cell as f32
}

/// How much of `smoke` is painted where, 0..1, fading out at its edge, as
/// [`f16_bits`].
pub(crate) fn painted(smoke: &Smoke) -> Vec<u16> {
    // Half floats, as 256 levels would show as bands in a wide, dark fade.
    (smoke.area.blurred(edge(smoke)).into_iter())
        .map(f16_bits)
        .collect()
}
