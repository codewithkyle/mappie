//! Water on the GPU: how far each point is from the shore, as a texture,
//! and the water's settings for `water.wgsl`.

use mappie_doc::area::Difference;
use mappie_doc::terrain::Region;
use mappie_doc::{Color, Water, WaterEffects};
use wgpu::util::DeviceExt;

/// How far from the shore distances are kept, in cells. Depth, wet edges
/// and foam reach no further.
pub const REACH: f32 = 16.0;

/// How far water at its wildest bends what's seen through it, in cells.
/// Must match water.wgsl.
pub(crate) const MAX_BEND: f32 = 0.15;

/// `Effects` in water.wgsl.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct EffectParams {
    light_size: [f32; 2],
    refraction: f32,
    caustics: f32,
    glints: f32,
    caustic_size: f32,
    lit: f32,
    see_through: f32,
}

impl EffectParams {
    /// `light_size` is the world size the light covers, if the map is lit.
    /// With `see_through`, what's empty under the water stays so.
    pub(crate) fn new(
        effects: &WaterEffects,
        light_size: Option<glam::Vec2>,
        see_through: bool,
    ) -> Self {
        Self {
            light_size: light_size.unwrap_or(glam::Vec2::ONE).into(),
            refraction: effects.refraction.clamp(0.0, 1.0),
            caustics: effects.caustics.clamp(0.0, 1.0),
            glints: effects.glints.clamp(0.0, 1.0),
            caustic_size: effects.caustic_size.max(0.05),
            lit: if light_size.is_some() { 1.0 } else { 0.0 },
            see_through: if see_through { 1.0 } else { 0.0 },
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct Params {
    deep: [f32; 4],
    shallow: [f32; 4],
    wet: [f32; 4],
    foam: [f32; 4],
    depth: f32,
    wet_width: f32,
    foam_width: f32,
    ripples: f32,
    shine: f32,
    _pad: [f32; 3],
}

impl Params {
    pub(crate) fn new(water: &Water) -> Self {
        let off = |on: bool, c: Color| {
            let [r, g, b, a] = c.to_f32();
            [r, g, b, if on { a } else { 0.0 }]
        };
        Self {
            deep: water.deep_color.to_f32(),
            shallow: water.shallow_color.to_f32(),
            wet: off(water.wet_edge, water.wet_color),
            foam: off(water.foam, water.foam_color),
            depth: water.depth.clamp(0.0, REACH),
            wet_width: water.wet_width.clamp(0.0, REACH),
            foam_width: water.foam_width.clamp(0.0, REACH),
            ripples: water.ripples.clamp(0.0, 1.0),
            shine: water.shine.clamp(0.0, 1.0),
            _pad: [0.0; 3],
        }
    }
}

/// A level's water, ready to draw.
pub(crate) struct WaterGpu {
    /// What it was made from.
    water: Water,
    pub bind_group: wgpu::BindGroup,
    /// How far each point is from the shore.
    pub shore: wgpu::TextureView,
    pub samples_per_cell: u32,
}

impl WaterGpu {
    pub(crate) fn is_of(&self, water: &Water) -> bool {
        self.water == *water
    }

    /// Gets `water` ready to draw. `last` is what was drawn before it, whose
    /// distances to the shore are used again if the shore hasn't moved:
    /// working them out for a big map takes long enough to notice while a
    /// colour or a slider is dragged.
    pub(crate) fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
        water: &Water,
        last: Option<WaterGpu>,
    ) -> Self {
        let mask = &water.area;
        let spc = mask.samples_per_cell.max(1) as f32;
        // A stroke moves the shore only where it is, so only the
        // distances it could have altered are worked out again.
        let kept = last.and_then(|l| match mask.difference(&l.water.area) {
            Difference::None => Some(l.shore),
            Difference::Within(changed) => {
                let (region, near) = mask.signed_distance_near(REACH * spc, changed);
                write_distances(queue, &l.shore, region, &in_cells(near, spc));
                Some(l.shore)
            }
            Difference::Everywhere => None,
        });
        let shore_view = kept.unwrap_or_else(|| {
            let size = glam::UVec2::new(mask.width, mask.height).max(glam::UVec2::ONE);
            distance_texture(device, queue, size, &shore(water))
        });
        let spc = mask.samples_per_cell.max(1);
        Self::with_shore(device, layout, sampler, water, shore_view, spc)
    }

    /// `water`, whose shore is as far as `shore` says, `samples_per_cell`
    /// of it to a cell.
    pub(crate) fn with_shore(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
        water: &Water,
        shore: wgpu::TextureView,
        samples_per_cell: u32,
    ) -> Self {
        let params = Params::new(water);
        Self {
            water: water.clone(),
            bind_group: painted_group(device, layout, sampler, "water", &shore, &params),
            shore,
            samples_per_cell,
        }
    }
}

/// Distances in samples, `spc` of them to a cell, as [`f16_bits`] of cells.
fn in_cells(distances: Vec<f32>, spc: f32) -> Vec<u16> {
    distances.into_iter().map(|d| f16_bits(d / spc)).collect()
}

/// How far each of its samples is from `water`'s shore, in cells, positive
/// in it, as [`f16_bits`].
pub(crate) fn shore(water: &Water) -> Vec<u16> {
    let spc = water.area.samples_per_cell.max(1) as f32;
    in_cells(water.area.signed_distance(REACH * spc), spc)
}

/// What something painted is drawn with, water and smoke alike: a texture
/// of where it is, how to read that, and its settings.
pub(crate) fn painted_group<P: bytemuck::Pod>(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    label: &str,
    painted: &wgpu::TextureView,
    params: &P,
) -> wgpu::BindGroup {
    let params = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some(label),
        contents: bytemuck::bytes_of(params),
        usage: wgpu::BufferUsages::UNIFORM,
    });
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(painted),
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
    })
}

/// What distances are kept in, on the GPU.
pub(crate) const DISTANCE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R16Float;

/// A texture of distances, as half-precision floats ([`f16_bits`]).
pub(crate) fn distance_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    size: glam::UVec2,
    distances: &[u16],
) -> wgpu::TextureView {
    device
        .create_texture_with_data(
            queue,
            &wgpu::TextureDescriptor {
                label: Some("distances"),
                size: wgpu::Extent3d {
                    width: size.x,
                    height: size.y,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: DISTANCE_FORMAT,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            bytemuck::cast_slice(distances),
        )
        .create_view(&Default::default())
}

/// Replaces the part of a [`distance_texture`] within `region` with
/// `distances`, in rows.
pub(crate) fn write_distances(
    queue: &wgpu::Queue,
    view: &wgpu::TextureView,
    region: Region,
    distances: &[u16],
) {
    let size = view.texture().size();
    let fits = region.x + region.width <= size.width && region.y + region.height <= size.height;
    if !fits || distances.len() != (region.width * region.height) as usize || distances.is_empty() {
        debug_assert!(distances.is_empty(), "distances that aren't the texture's");
        return;
    }
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: view.texture(),
            mip_level: 0,
            origin: wgpu::Origin3d {
                x: region.x,
                y: region.y,
                z: 0,
            },
            aspect: wgpu::TextureAspect::All,
        },
        bytemuck::cast_slice(distances),
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(region.width * 2),
            rows_per_image: None,
        },
        wgpu::Extent3d {
            width: region.width,
            height: region.height,
            depth_or_array_layers: 1,
        },
    );
}

/// `x` as a half-precision float, for values well within its range
/// (distances of a few hundred at most); tiny ones become zero.
pub(crate) fn f16_bits(x: f32) -> u16 {
    let bits = x.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exp = ((bits >> 23) & 0xff) as i32 - 127 + 15;
    if exp <= 0 {
        return sign;
    }
    if exp >= 31 {
        return sign | 0x7bff;
    }
    // Round to nearest on the dropped bits.
    let mantissa = bits & 0x7f_ffff;
    let half = ((exp as u32) << 10) | (mantissa >> 13);
    let rounded = half + ((mantissa >> 12) & 1);
    sign | rounded as u16
}

/// The number `bits` stand for, the other way from [`f16_bits`].
pub(crate) fn from_f16(bits: u16) -> f32 {
    let sign = if bits & 0x8000 == 0 { 1.0 } else { -1.0 };
    let (exp, mantissa) = (i32::from(bits >> 10 & 0x1f), f32::from(bits & 0x3ff));
    sign * match exp {
        0 => mantissa * 2f32.powi(-24),
        31 => f32::INFINITY,
        _ => (1.0 + mantissa / 1024.0) * 2f32.powi(exp - 15),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_floats_come_back() {
        for x in [0.0, 1.0, -2.0, 0.5, 16.0, -0.0625, 1000.0, 1.0 / 1024.0] {
            assert_eq!(from_f16(f16_bits(x)), x);
        }
        assert_eq!(from_f16(1), 2f32.powi(-24));
    }

    #[test]
    fn half_floats() {
        assert_eq!(f16_bits(0.0), 0);
        assert_eq!(f16_bits(1.0), 0x3c00);
        assert_eq!(f16_bits(-2.0), 0xc000);
        assert_eq!(f16_bits(0.5), 0x3800);
        assert_eq!(f16_bits(16.0), 0x4c00);
        assert_eq!(f16_bits(-0.0625), 0xac00);
        // 1/3 rounds to the nearest half.
        assert_eq!(f16_bits(1.0 / 3.0), 0x3555);
        assert_eq!(f16_bits(1e6), 0x7bff);
    }
}
