//! Map lighting: every light's direct contribution with soft shadows, the
//! sun, the sky (with what comes in under roofs through openings), and
//! light bounced off lit surfaces. Radiance cascades gather the last two.
//! It's computed on a grid over the map, only when the level or lighting
//! settings change, and multiplied into the map when it's displayed.

use std::collections::HashMap;

use glam::{UVec2, Vec2};
use image::RgbaImage;
use mappie_doc::{Color, Level, Light, Lighting, Sky, Sun};
use wgpu::util::DeviceExt;

use crate::mesh::HeightClasses;

/// Smallest lighting texel, in world units (a grid cell is 256).
const MIN_TEXEL: f32 = 8.0;
/// Largest lighting grid side; big maps get coarser texels instead.
const MAX_GRID_DIM: f32 = 1536.0;
/// Light textures are resampled to this size.
pub(crate) const COOKIE_SIZE: u32 = 256;
const MAX_CASCADES: u32 = 7;
/// Must match `BASE_INTERVAL` in light_cascade.wgsl.
const BASE_INTERVAL: f32 = 2.0;
/// Bounced light is traced this many `bounce_reach`es before it's ignored.
const REACH_MULTIPLE: f32 = 6.0;
/// Daylight is traced this many cells in under a roof, at least: further
/// in than that an opening lights too little to show.
const DAYLIGHT_REACH: f32 = 16.0;

pub(crate) const LIGHT_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// Format of the map-space images the bake reads: the map's colors
/// ([`LightGrid`]-sized, `LIGHT_FORMAT`) and its occluder mask.
pub const MASK_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
pub const ALBEDO_FORMAT: wgpu::TextureFormat = LIGHT_FORMAT;
/// Format of how much of the sun reaches each texel (light_sun.wgsl): as
/// exact as it's worked out, so keeping it changes nothing in the picture.
const REACH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rg32Float;
/// Format of [`OverheadMap`]s. Two channels would do, but the passes that
/// make mips write this one.
pub const OVERHEAD_FORMAT: wgpu::TextureFormat = LIGHT_FORMAT;

/// What lights a level, and what stands in the light's way that isn't in
/// the occluder mask. It's the whole of what the bake reads besides
/// pictures of the level.
pub struct Sources<'a> {
    pub settings: Lighting,
    pub ambient: Color,
    pub sun: Sun,
    pub sky: Sky,
    pub lights: &'a [Light],
    /// The heights in the mask's blue.
    pub heights: HeightClasses,
    /// [`crate::mesh::one_way_occluders`]
    pub one_way: Vec<Vec<Vec2>>,
}

impl<'a> Sources<'a> {
    pub fn of(level: &'a Level, settings: &Lighting) -> Self {
        Self {
            settings: *settings,
            ambient: level.ambient_light,
            sun: level.sun,
            sky: level.sky,
            lights: &level.lights,
            heights: HeightClasses::of(level, settings.wall_height),
            one_way: crate::mesh::one_way_occluders(level),
        }
    }
}

/// Reads a light's picture by its name, if it's there.
pub type ReadCookie<'a> = &'a dyn Fn(&str) -> Option<RgbaImage>;

/// Placement of the lighting grid: texel (0, 0) starts at world (0, 0).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LightGrid {
    pub size: UVec2,
    /// World units per texel.
    pub texel: f32,
    /// How many cascades gather bounced light.
    pub cascades: u32,
    /// How many gather the daylight that comes in under roofs.
    pub daylight_cascades: u32,
}

impl LightGrid {
    /// World units per texel on a map this big (in world units).
    pub fn texel_for(map_size: Vec2) -> f32 {
        (map_size.max_element() / MAX_GRID_DIM).max(MIN_TEXEL)
    }

    pub fn new(map_size: Vec2, cell_size: f32, settings: &Lighting) -> Self {
        Self::with_texel(Self::texel_for(map_size), map_size, cell_size, settings)
    }

    /// The same, `texel` world units to a texel.
    pub fn with_texel(texel: f32, map_size: Vec2, cell_size: f32, settings: &Lighting) -> Self {
        let texels = (map_size / texel).ceil().max(Vec2::ONE);
        // Enough cascades to cover the map, or as far as the light gets.
        let cascades_for = |reach: f32| {
            let reach = (reach / texel).min(texels.length());
            (2..MAX_CASCADES)
                .find(|&n| interval_start(n) >= reach)
                .unwrap_or(MAX_CASCADES)
        };
        let cascades = cascades_for(settings.bounce_reach * REACH_MULTIPLE);
        let daylight_cascades = cascades_for(DAYLIGHT_REACH * cell_size);
        // The top cascade's probes are 2^cascades texels apart and must tile the grid.
        let align = 1 << cascades.max(daylight_cascades);
        let size = texels.as_uvec2().map(|v| v.next_multiple_of(align));
        Self {
            size,
            texel,
            cascades,
            daylight_cascades,
        }
    }

    /// World size covered by the grid (at least the map).
    pub fn world_size(&self) -> Vec2 {
        self.size.as_vec2() * self.texel
    }
}

fn interval_start(i: u32) -> f32 {
    BASE_INTERVAL * (4f32.powi(i as i32) - 1.0) / 3.0
}

#[repr(C)]
#[derive(Debug, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct GridUniform {
    size: [u32; 2],
    texel: f32,
    light_count: u32,
    ambient: [f32; 3],
    light_radius: f32,
    extinction: f32,
    bounce: f32,
    pass_arg: u32,
    cascade_count: u32,
    cell: f32,
    low_count: u32,
    wall_height: f32,
    sun_on: u32,
    sun_dir: [f32; 2],
    sun_slope: f32,
    sun_soft: f32,
    sun_color: [f32; 3],
    sun_step: f32,
    sun_covered: f32,
    sky_on: u32,
    tall_count: u32,
    overhead_top: f32,
    sky_color: [f32; 3],
    _pad2: u32,
    /// After the walls' field, the heights of the others, in texels
    /// (light_trace.wgsl).
    class_heights: [[f32; 4]; 3],
    /// Cloud shade on the sun (`cloud_light` in light_reach.wgsl): the
    /// pattern's threshold, texels per pattern unit, how much shade a
    /// cloud gives (0 for no clouds), the gaps' threshold.
    clouds: [f32; 4],
    /// How far the cloud pattern is moved, in texels; then 1 if the clouds
    /// drift, so they're left to the blit, then unused.
    cloud_offset: [f32; 4],
    /// The cloud pattern's seed, then unused.
    cloud_seed: [u32; 4],
}

/// The heights of the distance fields after the walls' (lower ones, then
/// taller ones; see [`crate::mesh::HeightClasses`]), in texels, as
/// `GridUniform::class_heights` holds them.
fn class_heights(classes: &HeightClasses, texels_per_cell: f32) -> [[f32; 4]; 3] {
    let mut out = [[0.0; 4]; 3];
    for (i, h) in classes.low.iter().chain(&classes.tall).enumerate() {
        out[i / 4][i % 4] = h * texels_per_cell;
    }
    out
}

/// The longest jump when flooding the distance fields of heights other
/// than the walls': they find what's within about twice this many texels,
/// and further than that is as good as nowhere. Rays step at most 32
/// texels, and penumbras are seldom that wide.
const HEIGHT_REACH: u32 = 128;

const _: () = assert!(
    crate::mesh::MAX_LOW_HEIGHTS + crate::mesh::MAX_TALL_HEIGHTS <= 12,
    "class_heights holds 12"
);

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
struct GpuLight {
    pos: [f32; 2],
    radius: f32,
    rotation: f32,
    color: [f32; 3],
    layer: u32,
    shadows: u32,
    height: f32,
    _pad: [u32; 2],
}

/// A segment of a wall or path that stops light one way
/// (light_one_way.wgsl), in texels.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
struct GpuOneWay {
    a: [f32; 2],
    b: [f32; 2],
    /// The segments joined at `a` and `b`, or -1.
    prev: i32,
    next: i32,
}

/// How far a one-way line may move when its points are thinned, in texels.
const ONE_WAY_SIMPLIFY: f32 = 0.25;

/// Lines that stop light one way (in world space,
/// [`crate::mesh::one_way_occluders`]), as segments for the shaders; one
/// that joins nothing if there are none, as the buffer can't be empty.
fn one_way_segments(lines: &[Vec<Vec2>], texel: f32) -> Vec<GpuOneWay> {
    let mut out = Vec::new();
    for line in lines {
        let line: Vec<Vec2> = line.iter().map(|&p| p / texel).collect();
        let mut line = crate::vtt::simplify_line(&line, ONE_WAY_SIMPLIFY);
        line.dedup();
        if line.len() < 2 {
            continue;
        }
        let first = out.len() as i32;
        let n = line.len() as i32 - 1;
        let closed = line.first() == line.last() && n > 1;
        for (i, s) in line.windows(2).enumerate() {
            let i = i as i32;
            let at = |j: i32| first + j;
            out.push(GpuOneWay {
                a: s[0].into(),
                b: s[1].into(),
                prev: match i {
                    0 if closed => at(n - 1),
                    0 => -1,
                    _ => at(i - 1),
                },
                next: match i {
                    _ if i == n - 1 && closed => at(0),
                    _ if i == n - 1 => -1,
                    _ => at(i + 1),
                },
            });
        }
    }
    if out.is_empty() {
        out.push(GpuOneWay {
            a: [0.0; 2],
            b: [0.0; 2],
            prev: -1,
            next: -1,
        });
    }
    out
}

/// Shader resource kinds, for building bind group layouts.
#[derive(Clone, Copy)]
pub(crate) enum Res {
    Uniform,
    Storage {
        read_only: bool,
    },
    Texture,
    TextureArray,
    Sampler,
    StorageTexture,
    /// A texture that's only loaded from, never sampled: [`REACH_FORMAT`]
    /// can't be.
    Loaded,
    /// A [`REACH_FORMAT`] texture to write.
    Reach,
    /// Nothing: a binding the shader's source has that this pass doesn't
    /// use. Passes with any are bound with [`Pass::bind_at`].
    Unused,
}

pub(crate) struct Pass {
    layout: wgpu::BindGroupLayout,
    pub(crate) pipelines: Vec<wgpu::ComputePipeline>,
}

impl Pass {
    pub(crate) fn new(
        device: &wgpu::Device,
        label: &str,
        src: &str,
        resources: &[Res],
        entry_points: &[&str],
    ) -> Self {
        let storage = |format| wgpu::BindingType::StorageTexture {
            access: wgpu::StorageTextureAccess::WriteOnly,
            format,
            view_dimension: wgpu::TextureViewDimension::D2,
        };
        let entries: Vec<wgpu::BindGroupLayoutEntry> = resources
            .iter()
            .enumerate()
            .filter(|(_, r)| !matches!(r, Res::Unused))
            .map(|(i, r)| wgpu::BindGroupLayoutEntry {
                binding: i as u32,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: match *r {
                    Res::Uniform => wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    Res::Storage { read_only } => wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    Res::Texture | Res::TextureArray => wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: if matches!(r, Res::TextureArray) {
                            wgpu::TextureViewDimension::D2Array
                        } else {
                            wgpu::TextureViewDimension::D2
                        },
                        multisampled: false,
                    },
                    Res::Sampler => wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    Res::StorageTexture => storage(LIGHT_FORMAT),
                    Res::Reach => storage(REACH_FORMAT),
                    Res::Loaded => wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    Res::Unused => unreachable!("left out above"),
                },
                count: None,
            })
            .collect();
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some(label),
            entries: &entries,
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some(label),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some(label),
            source: wgpu::ShaderSource::Wgsl(src.into()),
        });
        let pipelines = entry_points
            .iter()
            .map(|entry| {
                device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                    label: Some(label),
                    layout: Some(&pipeline_layout),
                    module: &module,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    cache: None,
                })
            })
            .collect();
        Self { layout, pipelines }
    }

    pub(crate) fn bind(
        &self,
        device: &wgpu::Device,
        resources: &[wgpu::BindingResource],
    ) -> wgpu::BindGroup {
        let numbered: Vec<_> = (0..).zip(resources.iter().cloned()).collect();
        self.bind_at(device, &numbered)
    }

    /// [`Pass::bind`] for a pass that leaves some bindings out
    /// ([`Res::Unused`]): each resource with its binding.
    pub(crate) fn bind_at(
        &self,
        device: &wgpu::Device,
        resources: &[(u32, wgpu::BindingResource)],
    ) -> wgpu::BindGroup {
        let entries: Vec<wgpu::BindGroupEntry> = resources
            .iter()
            .map(|(binding, r)| wgpu::BindGroupEntry {
                binding: *binding,
                resource: r.clone(),
            })
            .collect();
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &self.layout,
            entries: &entries,
        })
    }
}

/// Every lighting shader, with the sources they're assembled from.
pub(crate) fn shader_sources() -> [(&'static str, String); 11] {
    let common = include_str!("shaders/light_common.wgsl");
    let trace = include_str!("shaders/light_trace.wgsl");
    let one_way = include_str!("shaders/light_one_way.wgsl");
    let gather = include_str!("shaders/light_gather.wgsl");
    let overhead = include_str!("shaders/light_overhead.wgsl");
    let reach = include_str!("shaders/light_reach.wgsl");
    let clouds = include_str!("shaders/clouds.wgsl");
    let reach = format!("{overhead}\n{clouds}\n{reach}");
    [
        (
            "light_sdf",
            format!("{common}\n{}", include_str!("shaders/light_sdf.wgsl")),
        ),
        (
            "light_sky",
            format!(
                "{common}\n{trace}\n{overhead}\n{}",
                include_str!("shaders/light_sky.wgsl")
            ),
        ),
        (
            "light_sun",
            format!(
                "{common}\n{trace}\n{one_way}\n{reach}\n{}",
                include_str!("shaders/light_sun.wgsl")
            ),
        ),
        (
            "light_direct",
            format!(
                "{common}\n{trace}\n{one_way}\n{reach}\n{}",
                include_str!("shaders/light_direct.wgsl")
            ),
        ),
        (
            "light_water",
            format!(
                "{common}\n{trace}\n{one_way}\n{reach}\n{}",
                include_str!("shaders/light_water.wgsl")
            ),
        ),
        (
            "light_emit",
            format!(
                "{common}\n{trace}\n{}",
                include_str!("shaders/light_emit.wgsl")
            ),
        ),
        (
            "light_mip",
            include_str!("shaders/light_mip.wgsl").to_owned(),
        ),
        (
            "light_cascade",
            format!(
                "{common}\n{trace}\n{one_way}\n{gather}\n{}",
                include_str!("shaders/light_cascade.wgsl")
            ),
        ),
        (
            "light_daylight",
            format!(
                "{common}\n{trace}\n{one_way}\n{gather}\n{overhead}\n{}",
                include_str!("shaders/light_daylight.wgsl")
            ),
        ),
        (
            "light_resolve",
            format!("{common}\n{}", include_str!("shaders/light_resolve.wgsl")),
        ),
        (
            "light_combine",
            format!("{common}\n{}", include_str!("shaders/light_combine.wgsl")),
        ),
    ]
}

/// What the light on a level's water comes from (light_water.wgsl), over
/// the same part of the map as its light.
pub struct WaterLight {
    /// The strongest light at each spot.
    pub first: wgpu::TextureView,
    /// All the others together.
    pub rest: wgpu::TextureView,
    /// Which way they come from.
    pub slopes: wgpu::TextureView,
}

/// What [`LightBaker::bake`] makes.
pub struct Baked {
    /// The light to multiply the map by. Its alpha is the share of it
    /// that a drifting cloud's full shade takes from the light that comes
    /// straight to each spot.
    pub light: wgpu::TextureView,
    /// The part of `light` that's bounced, at half its size. Its alpha is
    /// how much of it (its luma) a drifting cloud's full shade takes away.
    pub bounced: wgpu::TextureView,
    /// For the glints and caustics on the level's water, if it has any.
    pub water: Option<WaterLight>,
}

pub struct LightBaker {
    sdf: Pass,
    sky_heights: Pass,
    sky: Pass,
    sun: Pass,
    direct: Pass,
    water: Pass,
    emit: Pass,
    mip: Pass,
    cascade: Pass,
    daylight: Pass,
    resolve: Pass,
    combine: Pass,
    sampler: wgpu::Sampler,
    /// Stands in for an [`OverheadMap`] when there's none; it's never read.
    nothing_overhead: wgpu::TextureView,
    /// Light textures resampled to `COOKIE_SIZE`, by asset path.
    cookies: HashMap<String, RgbaImage>,
    /// The array last made of them and the paths in it, layer by layer:
    /// most relights use the same shapes as the one before.
    cookie_array: Option<(Vec<String>, wgpu::TextureView)>,
    /// How open the sky is, from the last bake that had sky light: it only
    /// changes with what blocks light, not with lights or the sun.
    sky_cache: Option<(SkyKey, wgpu::Texture)>,
    /// Stands in for the sun's reach when there's no sun; it's never read.
    no_sun: wgpu::TextureView,
    /// How much of the sun reaches each texel, from the last bake that had
    /// a sun: finding out is most of what a sun under roofs and upper
    /// floors costs, and moving a light or recolouring the sun changes
    /// none of it.
    sun_cache: Option<(SunKey, wgpu::Texture)>,
}

/// What how much of the sun reaches each texel depends on.
#[derive(Debug, Clone, PartialEq)]
struct SunKey {
    /// The `geometry` passed to [`LightBaker::bake`]: the occluder mask
    /// and what's overhead.
    geometry: u64,
    /// Whether there was an [`OverheadMap`].
    overhead: bool,
    /// [`GridUniform`] as light_sun.wgsl gets it, byte for byte, but for
    /// what [`SunKey::new`] leaves out.
    grid: Vec<u8>,
    one_way: Vec<GpuOneWay>,
}

impl SunKey {
    /// Everything in `grid` counts unless it's named here as something the
    /// sun's reach doesn't read (`sun_visibility` in light_reach.wgsl and
    /// what it calls), so a setting added later is taken to matter until
    /// it's known not to.
    fn new(geometry: u64, overhead: bool, grid: &GridUniform, one_way: &[GpuOneWay]) -> Self {
        let read = GridUniform {
            // Lights and what they bounce off.
            light_count: 0,
            ambient: [0.0; 3],
            extinction: 0.0,
            bounce: 0.0,
            cascade_count: 0,
            // Which pass of several, where there are several.
            pass_arg: 0,
            // How bright the sun and the sky are, and the clouds: all
            // multiplied in afterwards (light_direct.wgsl).
            sun_color: [0.0; 3],
            sky_on: 0,
            sky_color: [0.0; 3],
            clouds: [0.0; 4],
            cloud_offset: [0.0; 4],
            cloud_seed: [0; 4],
            ..*grid
        };
        Self {
            geometry,
            overhead,
            grid: bytemuck::bytes_of(&read).to_vec(),
            one_way: one_way.to_vec(),
        }
    }
}

/// A texture for how much of the sun reaches each texel of a grid `size`
/// across.
fn reach_texture(device: &wgpu::Device, size: UVec2) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("sun's reach"),
        size: wgpu::Extent3d {
            width: size.x,
            height: size.y,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: REACH_FORMAT,
        usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    })
}

/// What how open the sky is depends on.
#[derive(Debug, Clone, Copy, PartialEq)]
struct SkyKey {
    /// The `geometry` passed to [`LightBaker::bake`].
    geometry: u64,
    size: UVec2,
    texel: f32,
    wall_height: f32,
    overhead_top: f32,
    covered: bool,
}

/// What's over the level being lit: its own drawn roofs, and the levels
/// above it.
pub struct OverheadMap {
    /// How high the underside (negated) and the top of it are, in texels
    /// (light_overhead.wgsl), drawn over the lighting grid in
    /// [`OVERHEAD_FORMAT`] ([`OverheadMap::texture`]). The bake fills in
    /// the mips.
    pub texture: wgpu::Texture,
    /// How high the highest of it is, in texels.
    pub top: f32,
}

impl OverheadMap {
    /// A texture to draw it into, cleared to [`OverheadMap::NOTHING`].
    pub fn texture(device: &wgpu::Device, grid: &LightGrid) -> wgpu::Texture {
        // Each mip's texels must cover whole ones of the last.
        let mips = grid
            .size
            .x
            .trailing_zeros()
            .min(grid.size.y.trailing_zeros())
            + 1;
        Self::texture_of(device, grid.size, mips)
    }

    fn texture_of(device: &wgpu::Device, size: UVec2, mips: u32) -> wgpu::Texture {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some("overhead"),
            size: wgpu::Extent3d {
                width: size.x,
                height: size.y,
                depth_or_array_layers: 1,
            },
            mip_level_count: mips,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: OVERHEAD_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::STORAGE_BINDING
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        })
    }

    /// What it holds where nothing's overhead. Must match `NOTHING` in
    /// light_overhead.wgsl.
    pub const NOTHING: wgpu::Color = wgpu::Color {
        r: -30000.0,
        g: 0.0,
        b: 0.0,
        a: 0.0,
    };
}

impl LightBaker {
    pub fn new(device: &wgpu::Device) -> Self {
        use Res::*;
        let [
            sdf,
            sky,
            sun,
            direct,
            water,
            emit,
            mip,
            cascade,
            daylight,
            resolve,
            combine,
        ] = shader_sources();
        let rw = Storage { read_only: false };
        let ro = Storage { read_only: true };
        Self {
            sdf: Pass::new(
                device,
                sdf.0,
                &sdf.1,
                &[Uniform, Texture, ro, rw, rw],
                &["init", "flood", "finish"],
            ),
            sky_heights: Pass::new(
                device,
                sky.0,
                &sky.1,
                &[Uniform, ro, Texture, StorageTexture, Texture, Texture],
                &["heights"],
            ),
            sky: Pass::new(
                device,
                sky.0,
                &sky.1,
                &[Uniform, ro, Texture, StorageTexture, Texture],
                &["main"],
            ),
            // The bindings of light_reach.wgsl, less those for lights.
            sun: Pass::new(
                device,
                sun.0,
                &sun.1,
                &[
                    Uniform, ro, Unused, Unused, Unused, Reach, Unused, ro, Texture, Texture,
                ],
                &["main"],
            ),
            direct: Pass::new(
                device,
                direct.0,
                &direct.1,
                &[
                    Uniform,
                    ro,
                    ro,
                    TextureArray,
                    Sampler,
                    StorageTexture,
                    StorageTexture,
                    ro,
                    Texture,
                    Texture,
                    Texture,
                    Loaded,
                ],
                &["main"],
            ),
            water: Pass::new(
                device,
                water.0,
                &water.1,
                &[
                    Uniform,
                    ro,
                    ro,
                    TextureArray,
                    Sampler,
                    StorageTexture,
                    StorageTexture,
                    ro,
                    Texture,
                    Texture,
                    StorageTexture,
                    Texture,
                ],
                &["main"],
            ),
            emit: Pass::new(
                device,
                emit.0,
                &emit.1,
                &[Uniform, ro, Texture, Texture, StorageTexture, Texture],
                &["main"],
            ),
            mip: Pass::new(
                device,
                mip.0,
                &mip.1,
                &[Texture, StorageTexture],
                &["main", "max_main"],
            ),
            cascade: Pass::new(
                device,
                cascade.0,
                &cascade.1,
                &[
                    Uniform,
                    ro,
                    Texture,
                    StorageTexture,
                    ro,
                    Texture,
                    Sampler,
                    Texture,
                    Texture,
                    Texture,
                ],
                &["main"],
            ),
            daylight: Pass::new(
                device,
                daylight.0,
                &daylight.1,
                &[
                    Uniform,
                    ro,
                    Texture,
                    StorageTexture,
                    ro,
                    Texture,
                    Texture,
                    Texture,
                ],
                &["main", "finish"],
            ),
            resolve: Pass::new(
                device,
                resolve.0,
                &resolve.1,
                &[Uniform, Texture, StorageTexture, Texture],
                &["main"],
            ),
            combine: Pass::new(
                device,
                combine.0,
                &combine.1,
                &[Uniform, Texture, Texture, Sampler, StorageTexture],
                &["main"],
            ),
            sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("lighting"),
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                mipmap_filter: wgpu::MipmapFilterMode::Linear,
                ..Default::default()
            }),
            nothing_overhead: OverheadMap::texture_of(device, UVec2::ONE, 1)
                .create_view(&Default::default()),
            no_sun: reach_texture(device, UVec2::ONE).create_view(&Default::default()),
            cookies: HashMap::new(),
            cookie_array: None,
            sky_cache: None,
            sun_cache: None,
        }
    }

    /// Lets go of the light textures read so far because the asset packs
    /// changed: one that couldn't be found before may be there now.
    pub fn forget_textures(&mut self) {
        self.cookies.clear();
        self.cookie_array = None;
    }

    /// The picture of a light's falloff called `path`, [`COOKIE_SIZE`]
    /// square, from `read` the first time.
    pub(crate) fn cookie(&mut self, path: &str, read: ReadCookie) -> &RgbaImage {
        if !self.cookies.contains_key(path) {
            let side = COOKIE_SIZE;
            let img = match read(path) {
                Some(img) if img.dimensions() == (side, side) => img,
                Some(img) => {
                    let filter = image::imageops::FilterType::Triangle;
                    image::imageops::resize(&img, side, side, filter)
                }
                None => radial_falloff(),
            };
            self.cookies.insert(path.to_owned(), img);
        }
        &self.cookies[path]
    }

    /// Light textures for `lights` as array layers, and each light's layer.
    fn cookies(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        read: ReadCookie,
        lights: &[Light],
    ) -> (wgpu::TextureView, Vec<u32>) {
        let mut paths: Vec<&str> = lights.iter().map(|l| l.texture.as_str()).collect();
        paths.sort_unstable();
        paths.dedup();
        for &path in &paths {
            self.cookie(path, read);
        }
        let layers = lights
            .iter()
            .map(|l| paths.binary_search(&l.texture.as_str()).unwrap_or(0) as u32)
            .collect();
        if let Some((made_of, view)) = &self.cookie_array
            && made_of.iter().map(String::as_str).eq(paths.iter().copied())
        {
            return (view.clone(), layers);
        }
        let mut data = Vec::new();
        for path in &paths {
            data.extend_from_slice(self.cookies[*path].as_raw());
        }
        if paths.is_empty() {
            data.extend_from_slice(radial_falloff().as_raw());
        }
        let texture = device.create_texture_with_data(
            queue,
            &wgpu::TextureDescriptor {
                label: Some("light cookies"),
                size: wgpu::Extent3d {
                    width: COOKIE_SIZE,
                    height: COOKIE_SIZE,
                    depth_or_array_layers: paths.len().max(1) as u32,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                // Falloff is added up in sRGB terms, like light colors.
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            &data,
        );
        let view = texture.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });
        let made_of = paths.iter().map(|&p| p.to_owned()).collect();
        self.cookie_array = Some((made_of, view.clone()));
        (view, layers)
    }

    /// Encodes the passes that light a level from `sources`. `albedo` is the
    /// map's colors, `glow` what glows there (linear light), and `mask` its
    /// occluders (red > 0.5) and where the sky is covered (green > 0.5), all
    /// rendered over `grid`. Covered, there's no sun,
    /// or all of it unless `covered`. `overhead` is what's over the level,
    /// if there's more than the mask's green tells (rooms' own roofs, all
    /// as high as their walls). `shore` is how far everything is from
    /// the level's water, and its samples a cell. `geometry` changes whenever what blocks light might
    /// have (anything but lights and lighting settings), so what doesn't
    /// depend on lights is only worked out again then.
    #[allow(clippy::too_many_arguments)]
    pub fn bake(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        read: ReadCookie,
        grid: &LightGrid,
        cell_size: f32,
        sources: &Sources,
        albedo: &wgpu::TextureView,
        glow: &wgpu::TextureView,
        mask: &wgpu::TextureView,
        overhead: Option<&OverheadMap>,
        shore: Option<(&wgpu::TextureView, u32)>,
        covered: bool,
        geometry: u64,
    ) -> Baked {
        let settings = &sources.settings;
        let (cookies, layers) = self.cookies(device, queue, read, sources.lights);
        let mut lights: Vec<GpuLight> = sources
            .lights
            .iter()
            .zip(layers)
            .map(|(l, layer)| {
                let [r, g, b, _] = l.color.to_f32();
                let strength = l.intensity * settings.brightness;
                GpuLight {
                    pos: (l.position / grid.texel).into(),
                    radius: l.range * cell_size / grid.texel,
                    rotation: l.rotation,
                    color: [r, g, b].map(|c| c * strength),
                    layer,
                    shadows: u32::from(l.shadows),
                    height: settings.height_of(l) * cell_size / grid.texel,
                    _pad: [0; 2],
                }
            })
            .collect();
        let light_count = lights.len() as u32;
        if lights.is_empty() {
            lights.push(bytemuck::Zeroable::zeroed());
        }
        let classes = &sources.heights;
        let [ar, ag, ab, _] = sources.ambient.to_f32();
        let sun = &sources.sun;
        let [sr, sg, sb, _] = sun.color.to_f32();
        let sky = &sources.sky;
        let [kr, kg, kb, _] = sky.color.to_f32();
        let base = GridUniform {
            size: grid.size.into(),
            texel: grid.texel,
            light_count,
            ambient: [ar, ag, ab],
            light_radius: settings.light_size / grid.texel,
            extinction: grid.texel / settings.bounce_reach.max(1.0),
            bounce: settings.bounce,
            pass_arg: 0,
            cascade_count: grid.cascades,
            cell: cell_size / grid.texel,
            low_count: classes.low.len() as u32,
            wall_height: settings.wall_height * cell_size / grid.texel,
            sun_on: u32::from(sun.enabled && sun.intensity > 0.0),
            sun_dir: sun.toward().into(),
            // Straight up, rays clear everything at once.
            sun_slope: sun.elevation().tan().min(1e4),
            sun_soft: sun.softness.clamp(0.0, 45.0).to_radians().tan(),
            sun_color: [sr, sg, sb].map(|c| c * sun.intensity),
            sun_step: sun.elevation().cos(),
            sun_covered: if covered { 0.0 } else { 1.0 },
            sky_on: u32::from(sky.is_on()),
            tall_count: classes.tall.len() as u32,
            overhead_top: overhead.map_or(0.0, |o| o.top),
            sky_color: [kr, kg, kb].map(|c| c * sky.intensity),
            _pad2: 0,
            class_heights: class_heights(classes, cell_size / grid.texel),
            clouds: [
                sun.cloud_threshold(),
                sun.cloud_size.max(0.1) * cell_size / grid.texel,
                if sun.has_clouds() {
                    mappie_doc::sun::CLOUD_SHADE
                } else {
                    0.0
                },
                sun.cloud_gap_threshold(),
            ],
            cloud_offset: [
                sun.cloud_offset.x * cell_size / grid.texel,
                sun.cloud_offset.y * cell_size / grid.texel,
                if sun.clouds_drift() { 1.0 } else { 0.0 },
                0.0,
            ],
            cloud_seed: [sun.cloud_seed, 0, 0, 0],
        };
        let uniform_of = |grid: GridUniform| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("light grid"),
                contents: bytemuck::bytes_of(&grid),
                usage: wgpu::BufferUsages::UNIFORM,
            })
        };
        let uniform = |pass_arg: u32| uniform_of(GridUniform { pass_arg, ..base });
        let size = grid.size;
        let texels = u64::from(size.x * size.y);
        let storage = |label, values: u64| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: values * 4,
                usage: wgpu::BufferUsages::STORAGE,
                mapped_at_creation: false,
            })
        };
        let texture = |label, size: UVec2, mips: u32, sampled_after: bool| {
            let mut usage = wgpu::TextureUsages::STORAGE_BINDING;
            if sampled_after {
                usage |= wgpu::TextureUsages::TEXTURE_BINDING;
            }
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: size.x,
                    height: size.y,
                    depth_or_array_layers: 1,
                },
                mip_level_count: mips,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: LIGHT_FORMAT,
                usage,
                view_formats: &[],
            })
        };
        let view = |t: &wgpu::Texture| t.create_view(&Default::default());
        let mip_view = |t: &wgpu::Texture, level: u32| {
            t.create_view(&wgpu::TextureViewDescriptor {
                base_mip_level: level,
                mip_level_count: Some(1),
                ..Default::default()
            })
        };
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("lighting"),
            timestamp_writes: None,
        });
        let groups = |s: UVec2| (s.x.div_ceil(8), s.y.div_ceil(8), 1);
        let (gx, gy, gz) = groups(size);

        let overhead_view = match overhead {
            None => self.nothing_overhead.clone(),
            Some(o) => {
                pass.set_pipeline(&self.mip.pipelines[1]);
                for level in 1..o.texture.mip_level_count() {
                    let [from, to] = [level - 1, level].map(|l| mip_view(&o.texture, l));
                    let group = self.mip.bind(
                        device,
                        &[
                            wgpu::BindingResource::TextureView(&from),
                            wgpu::BindingResource::TextureView(&to),
                        ],
                    );
                    pass.set_bind_group(0, &group, &[]);
                    let (x, y, z) = groups((size >> level).max(UVec2::ONE));
                    pass.dispatch_workgroups(x, y, z);
                }
                view(&o.texture)
            }
        };

        // Occluder distance fields: the walls', and one per other height.
        let fields = 1 + base.low_count + base.tall_count;
        let seeds = [storage("seeds a", texels), storage("seeds b", texels)];
        let sdf = storage("sdf", texels * u64::from(fields));
        let sdf_group = |u: &wgpu::Buffer, from: usize| {
            self.sdf.bind(
                device,
                &[
                    u.as_entire_binding(),
                    wgpu::BindingResource::TextureView(mask),
                    seeds[from].as_entire_binding(),
                    seeds[1 - from].as_entire_binding(),
                    sdf.as_entire_binding(),
                ],
            )
        };
        let u = uniform(0);
        // Jumps halve from half the grid down to 1, plus a final 1 to fix stragglers.
        let mut jumps = Vec::new();
        let mut jump = size.max_element().next_power_of_two() / 2;
        while jump >= 1 {
            jumps.push(jump);
            jump /= 2;
        }
        jumps.push(1);
        let jump_groups: Vec<[wgpu::BindGroup; 2]> = jumps
            .iter()
            .map(|&jump| {
                let u = uniform(jump);
                [sdf_group(&u, 0), sdf_group(&u, 1)]
            })
            .collect();
        for class in 0..fields {
            let u = uniform(class);
            pass.set_pipeline(&self.sdf.pipelines[0]);
            pass.set_bind_group(0, &sdf_group(&u, 1), &[]);
            pass.dispatch_workgroups(gx, gy, gz);
            let mut current = 0; // seeds[current] holds the latest result
            pass.set_pipeline(&self.sdf.pipelines[1]);
            // Distances to what's lower or taller than the walls only
            // matter near them (see `HEIGHT_REACH`).
            let skip = if class == 0 {
                0
            } else {
                jumps.iter().take_while(|&&j| j > HEIGHT_REACH).count()
            };
            for groups in &jump_groups[skip..] {
                pass.set_bind_group(0, &groups[current], &[]);
                pass.dispatch_workgroups(gx, gy, gz);
                current = 1 - current;
            }
            pass.set_pipeline(&self.sdf.pipelines[2]);
            pass.set_bind_group(0, &sdf_group(&u, current), &[]);
            pass.dispatch_workgroups(gx, gy, gz);
        }

        // What the cascades work in, for daylight and then bounced light.
        let one_way = one_way_segments(&sources.one_way, grid.texel);
        let one_way_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("one-way lines"),
            contents: bytemuck::cast_slice(&one_way),
            usage: wgpu::BufferUsages::STORAGE,
        });
        let cascades = [
            texture("cascade a", size, 1, true),
            texture("cascade b", size, 1, true),
        ];
        let cascade_views = cascades.each_ref().map(view);
        let cascade_uniforms = |count: u32| -> Vec<wgpu::Buffer> {
            (0..count)
                .map(|i| {
                    uniform_of(GridUniform {
                        pass_arg: i,
                        cascade_count: count,
                        ..base
                    })
                })
                .collect()
        };

        // How open the sky is: heights with max-mips, then every other
        // texel looks around. Without sky light it's never read.
        let sky_key = SkyKey {
            geometry,
            size,
            texel: grid.texel,
            wall_height: base.wall_height,
            overhead_top: base.overhead_top,
            covered,
        };
        let cached = match &self.sky_cache {
            Some((key, texture)) if base.sky_on != 0 && *key == sky_key => Some(texture.clone()),
            _ => None,
        };
        let sky_size = if base.sky_on != 0 {
            size / 2
        } else {
            UVec2::ONE
        };
        let sky_open = cached.unwrap_or_else(|| texture("sky light", sky_size, 1, true));
        // Under roofs the sky's light is what comes in through openings.
        let daylight = covered;
        if base.sky_on != 0
            && self
                .sky_cache
                .as_ref()
                .is_none_or(|(key, _)| *key != sky_key)
        {
            let height_mips = size.min_element().ilog2() + 1;
            let heights = texture("heights", size, height_mips, true);
            pass.set_pipeline(&self.sky_heights.pipelines[0]);
            pass.set_bind_group(
                0,
                &self.sky_heights.bind(
                    device,
                    &[
                        u.as_entire_binding(),
                        sdf.as_entire_binding(),
                        wgpu::BindingResource::TextureView(mask),
                        wgpu::BindingResource::TextureView(&mip_view(&heights, 0)),
                        // Where the shader has what the next pass reads.
                        wgpu::BindingResource::TextureView(&overhead_view),
                        wgpu::BindingResource::TextureView(&overhead_view),
                    ],
                ),
                &[],
            );
            pass.dispatch_workgroups(gx, gy, gz);
            pass.set_pipeline(&self.mip.pipelines[1]);
            for level in 1..height_mips {
                pass.set_bind_group(
                    0,
                    &self.mip.bind(
                        device,
                        &[
                            wgpu::BindingResource::TextureView(&mip_view(&heights, level - 1)),
                            wgpu::BindingResource::TextureView(&mip_view(&heights, level)),
                        ],
                    ),
                    &[],
                );
                let (x, y, z) = groups((size >> level).max(UVec2::ONE));
                pass.dispatch_workgroups(x, y, z);
            }
            let outdoors = if daylight {
                texture("open sky", sky_size, 1, true)
            } else {
                sky_open.clone()
            };
            let outdoors_view = view(&outdoors);
            pass.set_pipeline(&self.sky.pipelines[0]);
            pass.set_bind_group(
                0,
                &self.sky.bind(
                    device,
                    &[
                        u.as_entire_binding(),
                        sdf.as_entire_binding(),
                        wgpu::BindingResource::TextureView(mask),
                        wgpu::BindingResource::TextureView(&outdoors_view),
                        wgpu::BindingResource::TextureView(&view(&heights)),
                    ],
                ),
                &[],
            );
            let (x, y, z) = groups(sky_size);
            pass.dispatch_workgroups(x, y, z);
            if daylight {
                // Cascades, top down, each merging the one above; then
                // cascade 0 fills in the covered spots.
                let bind = |u: &wgpu::Buffer, upper, out| {
                    self.daylight.bind(
                        device,
                        &[
                            u.as_entire_binding(),
                            sdf.as_entire_binding(),
                            wgpu::BindingResource::TextureView(upper),
                            wgpu::BindingResource::TextureView(out),
                            one_way_buf.as_entire_binding(),
                            wgpu::BindingResource::TextureView(mask),
                            wgpu::BindingResource::TextureView(&outdoors_view),
                            wgpu::BindingResource::TextureView(&overhead_view),
                        ],
                    )
                };
                let uniforms = cascade_uniforms(grid.daylight_cascades);
                pass.set_pipeline(&self.daylight.pipelines[0]);
                for i in (0..grid.daylight_cascades).rev() {
                    let out = i as usize % 2;
                    let group = bind(
                        &uniforms[i as usize],
                        &cascade_views[1 - out],
                        &cascade_views[out],
                    );
                    pass.set_bind_group(0, &group, &[]);
                    pass.dispatch_workgroups(gx, gy, gz);
                }
                pass.set_pipeline(&self.daylight.pipelines[1]);
                pass.set_bind_group(0, &bind(&u, &cascade_views[0], &view(&sky_open)), &[]);
                pass.dispatch_workgroups(x, y, z);
            }
            self.sky_cache = Some((sky_key, sky_open.clone()));
        }

        // How much of the sun gets to each texel: as last time, unless
        // something it depends on changed.
        let sun_reach = if base.sun_on == 0 {
            self.no_sun.clone()
        } else {
            let key = SunKey::new(geometry, overhead.is_some(), &base, &one_way);
            let kept = (self.sun_cache.take()).filter(|(last, _)| *last == key);
            let (key, reach) = kept.unwrap_or_else(|| {
                let reach = reach_texture(device, size);
                pass.set_pipeline(&self.sun.pipelines[0]);
                let group = self.sun.bind_at(
                    device,
                    &[
                        (0, u.as_entire_binding()),
                        (1, sdf.as_entire_binding()),
                        (5, wgpu::BindingResource::TextureView(&view(&reach))),
                        (7, one_way_buf.as_entire_binding()),
                        (8, wgpu::BindingResource::TextureView(mask)),
                        (9, wgpu::BindingResource::TextureView(&overhead_view)),
                    ],
                );
                pass.set_bind_group(0, &group, &[]);
                pass.dispatch_workgroups(gx, gy, gz);
                (key, reach)
            });
            let reach_view = view(&reach);
            self.sun_cache = Some((key, reach));
            reach_view
        };

        // Direct light.
        let light_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("lights"),
            contents: bytemuck::cast_slice(&lights),
            usage: wgpu::BufferUsages::STORAGE,
        });
        let direct = texture("direct light", size, 1, true);
        let surface = texture("surface light", size, 1, true);
        pass.set_pipeline(&self.direct.pipelines[0]);
        pass.set_bind_group(
            0,
            &self.direct.bind(
                device,
                &[
                    u.as_entire_binding(),
                    sdf.as_entire_binding(),
                    light_buf.as_entire_binding(),
                    wgpu::BindingResource::TextureView(&cookies),
                    wgpu::BindingResource::Sampler(&self.sampler),
                    wgpu::BindingResource::TextureView(&view(&direct)),
                    wgpu::BindingResource::TextureView(&view(&surface)),
                    one_way_buf.as_entire_binding(),
                    wgpu::BindingResource::TextureView(mask),
                    wgpu::BindingResource::TextureView(&overhead_view),
                    wgpu::BindingResource::TextureView(&view(&sky_open)),
                    wgpu::BindingResource::TextureView(&sun_reach),
                ],
            ),
            &[],
        );
        pass.dispatch_workgroups(gx, gy, gz);

        let water = shore.map(|(shore, samples_per_cell)| {
            let target = |label| view(&texture(label, size / 2, 1, true));
            let out = WaterLight {
                first: target("water's strongest light"),
                rest: target("water's other light"),
                slopes: target("water's light directions"),
            };
            pass.set_pipeline(&self.water.pipelines[0]);
            let group = self.water.bind(
                device,
                &[
                    uniform(samples_per_cell).as_entire_binding(),
                    sdf.as_entire_binding(),
                    light_buf.as_entire_binding(),
                    wgpu::BindingResource::TextureView(&cookies),
                    wgpu::BindingResource::Sampler(&self.sampler),
                    wgpu::BindingResource::TextureView(&out.first),
                    wgpu::BindingResource::TextureView(&out.rest),
                    one_way_buf.as_entire_binding(),
                    wgpu::BindingResource::TextureView(mask),
                    wgpu::BindingResource::TextureView(&overhead_view),
                    wgpu::BindingResource::TextureView(&out.slopes),
                    wgpu::BindingResource::TextureView(shore),
                ],
            );
            pass.set_bind_group(0, &group, &[]);
            let (x, y, z) = groups(size / 2);
            pass.dispatch_workgroups(x, y, z);
            out
        });

        // What the lit floor reflects, with mips for tracing far away.
        let mips = (size.min_element().ilog2() + 1).min(8);
        let emission = texture("bounce emission", size, mips, true);
        let surface_view = view(&surface);
        pass.set_pipeline(&self.emit.pipelines[0]);
        pass.set_bind_group(
            0,
            &self.emit.bind(
                device,
                &[
                    u.as_entire_binding(),
                    sdf.as_entire_binding(),
                    wgpu::BindingResource::TextureView(albedo),
                    wgpu::BindingResource::TextureView(&surface_view),
                    wgpu::BindingResource::TextureView(&mip_view(&emission, 0)),
                    wgpu::BindingResource::TextureView(glow),
                ],
            ),
            &[],
        );
        pass.dispatch_workgroups(gx, gy, gz);
        pass.set_pipeline(&self.mip.pipelines[0]);
        for level in 1..mips {
            pass.set_bind_group(
                0,
                &self.mip.bind(
                    device,
                    &[
                        wgpu::BindingResource::TextureView(&mip_view(&emission, level - 1)),
                        wgpu::BindingResource::TextureView(&mip_view(&emission, level)),
                    ],
                ),
                &[],
            );
            let (x, y, z) = groups(size >> level);
            pass.dispatch_workgroups(x, y, z);
        }

        // Cascades, top down, each merging the one above.
        let emission_view = view(&emission);
        let uniforms = cascade_uniforms(grid.cascades);
        pass.set_pipeline(&self.cascade.pipelines[0]);
        for i in (0..grid.cascades).rev() {
            let out = i as usize % 2;
            pass.set_bind_group(
                0,
                &self.cascade.bind(
                    device,
                    &[
                        uniforms[i as usize].as_entire_binding(),
                        sdf.as_entire_binding(),
                        wgpu::BindingResource::TextureView(&cascade_views[1 - out]),
                        wgpu::BindingResource::TextureView(&cascade_views[out]),
                        one_way_buf.as_entire_binding(),
                        wgpu::BindingResource::TextureView(&emission_view),
                        wgpu::BindingResource::Sampler(&self.sampler),
                        wgpu::BindingResource::TextureView(albedo),
                        wgpu::BindingResource::TextureView(&surface_view),
                        wgpu::BindingResource::TextureView(glow),
                    ],
                ),
                &[],
            );
            pass.dispatch_workgroups(gx, gy, gz);
        }

        // Cascade 0 -> bounced light per probe -> total light.
        let indirect = texture("bounced light", size / 2, 1, true);
        pass.set_pipeline(&self.resolve.pipelines[0]);
        pass.set_bind_group(
            0,
            &self.resolve.bind(
                device,
                &[
                    u.as_entire_binding(),
                    wgpu::BindingResource::TextureView(&cascade_views[0]),
                    wgpu::BindingResource::TextureView(&view(&indirect)),
                    wgpu::BindingResource::TextureView(&surface_view),
                ],
            ),
            &[],
        );
        let (x, y, z) = groups(size / 2);
        pass.dispatch_workgroups(x, y, z);

        let light = texture("light", size, 1, true);
        let light_view = view(&light);
        pass.set_pipeline(&self.combine.pipelines[0]);
        pass.set_bind_group(
            0,
            &self.combine.bind(
                device,
                &[
                    u.as_entire_binding(),
                    wgpu::BindingResource::TextureView(&view(&direct)),
                    wgpu::BindingResource::TextureView(&view(&indirect)),
                    wgpu::BindingResource::Sampler(&self.sampler),
                    wgpu::BindingResource::TextureView(&light_view),
                ],
            ),
            &[],
        );
        pass.dispatch_workgroups(gx, gy, gz);
        Baked {
            light: light_view,
            bounced: view(&indirect),
            water,
        }
    }
}

/// Stand-in for a light texture that couldn't be loaded.
fn radial_falloff() -> RgbaImage {
    let half = COOKIE_SIZE as f32 / 2.0;
    RgbaImage::from_fn(COOKIE_SIZE, COOKIE_SIZE, |x, y| {
        let d = Vec2::new(x as f32 + 0.5 - half, y as f32 + 0.5 - half).length() / half;
        let v = ((1.0 - d).max(0.0).powi(2) * 255.0) as u8;
        image::Rgba([v, v, v, 255])
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_covers_map_in_whole_top_cascade_blocks() {
        let settings = Lighting::default();
        let g = LightGrid::new(Vec2::new(10240.0, 5120.0), 256.0, &settings);
        assert_eq!(g.texel, 8.0);
        // Reach 384 * 6 / 8 = 288 texels; cascade 5 starts at 682.
        assert_eq!(g.cascades, 5);
        assert_eq!(g.size, UVec2::new(1280, 640));

        let big = LightGrid::new(Vec2::new(30000.0, 1000.0), 256.0, &settings);
        assert!(big.size.x <= MAX_GRID_DIM as u32 + (1 << big.cascades));
        assert_eq!(big.size % (1 << big.cascades), UVec2::ZERO);
        assert!(big.world_size().cmpge(Vec2::new(30000.0, 1000.0)).all());
    }
}
