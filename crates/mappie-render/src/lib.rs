//! wgpu map renderer.
//!
//! The map is drawn into an offscreen HDR target (so lighting passes can be
//! added between drawing and display), then [`Renderer::blit`] copies it into
//! whatever pass the host UI provides.

mod bloom;
pub mod glow;
pub mod headless;
pub mod lighting;
pub mod mesh;
mod path_shadows;
mod smoke;
mod standing;
pub mod terrain;
pub mod textures;
pub mod vtt;
pub mod water;

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use glam::{Mat4, UVec2, Vec2};
use mappie_assets::AssetLibrary;
use mappie_doc::terrain::Region;
use mappie_doc::{Document, Level, Look, Tiles, WaterEffects};
use wgpu::util::DeviceExt;

use bloom::{Bloom, BloomKey};
use lighting::{Baked, LightBaker, LightGrid, WaterLight};
use mesh::{Batch, SceneMesh, Vertex};
use path_shadows::{PathShadows, SHADE_FORMAT};
use smoke::SmokeGpu;
use standing::{NOWHERE, Outlines, Standing};
use terrain::LayerCache;
pub use textures::AlphaMask;
use textures::{GpuTexture, TextureCache, TextureKind, Wrap};
use water::{DISTANCE_FORMAT, EffectParams, WaterGpu};

const OFFSCREEN_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// What glows, drawn alongside the map (`MapOut` in common.wgsl).
const GLOW_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// The map's shaders draw its colours and what glows.
const MAP_TARGETS: [wgpu::TextureFormat; 2] = [OFFSCREEN_FORMAT, GLOW_FORMAT];
/// How much of what's seen is smoke, for lighting it.
const SMOKE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R8Unorm;

/// Color behind and around the map, sRGB-encoded like the rest of the scene.
const BACKGROUND: wgpu::Color = wgpu::Color {
    r: 0.112,
    g: 0.112,
    b: 0.123,
    a: 1.0,
};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Camera {
    /// World point at the center of the viewport.
    pub center: Vec2,
    /// Physical pixels per world unit.
    pub zoom: f32,
}

impl Camera {
    /// Frames `world_size` inside `viewport_px` with a small margin.
    pub fn fit(world_size: Vec2, viewport_px: Vec2) -> Self {
        let zoom = (viewport_px / world_size.max(Vec2::ONE)).min_element() * 0.95;
        Self {
            center: world_size * 0.5,
            zoom: zoom.max(1e-4),
        }
    }

    /// Inverse of [`Camera::screen_to_world`].
    pub fn world_to_screen(&self, world: Vec2, viewport_px: Vec2) -> Vec2 {
        (world - self.center) * self.zoom + viewport_px * 0.5
    }

    /// `screen_px` is relative to the viewport's top-left corner.
    pub fn screen_to_world(&self, screen_px: Vec2, viewport_px: Vec2) -> Vec2 {
        self.center + (screen_px - viewport_px * 0.5) / self.zoom
    }

    /// Zooms by `factor`, keeping the world point under `screen_px` fixed.
    pub fn zoom_at(&mut self, factor: f32, screen_px: Vec2, viewport_px: Vec2) {
        let anchor = self.screen_to_world(screen_px, viewport_px);
        self.zoom = (self.zoom * factor).clamp(1e-3, 64.0);
        self.center = anchor - (screen_px - viewport_px * 0.5) / self.zoom;
    }

    /// World -> clip space. y grows downward in world space and upward in clip space.
    fn view_proj(&self, viewport_px: Vec2) -> Mat4 {
        let scale = Vec2::new(2.0, -2.0) * self.zoom / viewport_px;
        Mat4::from_cols(
            glam::Vec4::new(scale.x, 0.0, 0.0, 0.0),
            glam::Vec4::new(0.0, scale.y, 0.0, 0.0),
            glam::Vec4::new(0.0, 0.0, 1.0, 0.0),
            (-self.center * scale).extend(0.0).extend(1.0),
        )
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ViewOptions {
    pub show_grid: bool,
    /// Whether the map's lighting, if it has any, is drawn.
    pub show_lighting: bool,
    /// Seconds, to move water's ripples and smoke; 0 holds them still.
    pub time: f32,
}

impl Default for ViewOptions {
    fn default() -> Self {
        Self {
            show_grid: true,
            show_lighting: true,
            time: 0.0,
        }
    }
}

#[derive(Debug, Default)]
pub struct LoadReport {
    pub textures: usize,
    /// (asset path, reason)
    pub failed: Vec<(String, String)>,
    pub elapsed: Duration,
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Globals {
    view_proj: [[f32; 4]; 4],
    map_size: [f32; 2],
    cell_size: f32,
    zoom: f32,
    grid_color: [f32; 4],
    viewport: [f32; 2],
    time: f32,
    /// 1 while drawing the colours the lighting bounces.
    bake: f32,
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct BlitParams {
    encode_srgb: u32,
    lit: u32,
    zoom: f32,
    exposure: f32,
    center: [f32; 2],
    viewport: [f32; 2],
    map_size: [f32; 2],
    light_size: [f32; 2],
    white: [f32; 3],
    contrast: f32,
    shadow_tint: [f32; 3],
    saturation: f32,
    light_tint: [f32; 3],
    bloom_strength: f32,
    smoky: u32,
    _pad: [u32; 3],
}

/// How strongly the look's tints colour what they tint: a fully
/// saturated tint keeps this much of the other channels.
const TINT_STRENGTH: f32 = 0.6;
/// How far warmth 1 moves the white balance: red up and blue down by this.
const WARMTH: f32 = 0.25;

/// What a tint (sRGB colour) multiplies light by: its hue at
/// [`TINT_STRENGTH`], never brighter than as lit.
fn tint(c: mappie_doc::Color) -> [f32; 3] {
    let [r, g, b, _] = c.to_f32();
    let most = r.max(g).max(b);
    if most <= 0.0 {
        return [1.0 - TINT_STRENGTH; 3];
    }
    [r, g, b].map(|v| 1.0 - TINT_STRENGTH * (1.0 - v / most))
}

/// The white balance for `warmth` (−1 cool to 1 warm), keeping brightness.
fn white_balance(warmth: f32) -> [f32; 3] {
    let w = warmth.clamp(-1.0, 1.0) * WARMTH;
    let c = [1.0 + w, 1.0, 1.0 - w];
    let y = 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
    c.map(|v| v / y)
}

/// A mesh uploaded to the GPU.
struct GpuMesh {
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    batches: Vec<Batch>,
}

impl GpuMesh {
    fn new(device: &wgpu::Device, mesh: SceneMesh) -> Self {
        // wgpu rejects zero-sized buffers; keep one dummy element.
        let vertices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("mesh vertices"),
            contents: if mesh.vertices.is_empty() {
                &[0; size_of::<Vertex>()]
            } else {
                bytemuck::cast_slice(&mesh.vertices)
            },
            usage: wgpu::BufferUsages::VERTEX,
        });
        let indices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("mesh indices"),
            contents: if mesh.indices.is_empty() {
                &[0; 4]
            } else {
                bytemuck::cast_slice(&mesh.indices)
            },
            usage: wgpu::BufferUsages::INDEX,
        });
        Self {
            vertices,
            indices,
            batches: mesh.batches,
        }
    }
}

/// The level's light, multiplied into the map on display.
struct LightMap {
    view: wgpu::TextureView,
    /// World size the texture covers, from (0, 0).
    world_size: Vec2,
    grid: LightGrid,
    cell_size: f32,
    /// The map's colours and what glows over the grid, kept for blooming.
    albedo: wgpu::TextureView,
    glow: wgpu::TextureView,
    /// The bloom last made from this light, and what it was made with.
    bloom: Option<(BloomKey, wgpu::TextureView)>,
    /// `view`, blurred: what lights smoke. Made when there's some to light.
    soft: Option<wgpu::TextureView>,
    /// What lights the level's water, if it has any.
    water: Option<WaterLight>,
}

struct TerrainGpu {
    bind_group: wgpu::BindGroup,
    /// The weights, four slots to a layer, kept to update as they're painted.
    splat: wgpu::Texture,
}

/// What's drawn of one level, from the ground up. It's kept apart from the
/// rest of the scene, and made by one function ([`Renderer::build_art`],
/// with [`Renderer::load_terrain`]) and drawn by the same few
/// ([`Renderer::draw_ground`] and [`Renderer::draw_over`], with the water
/// between), so that a second level, such as the one below
/// shown faintly, is drawn the same way rather than by a copy of this.
struct LevelArt {
    terrain: Option<TerrainGpu>,
    /// The cave's part of `under`, kept to use again.
    cave: Option<CaveArt>,
    /// The cave, floors and layers up to "Below Water", drawn under water.
    under: GpuMesh,
    /// The water, and what it was made from: finding how far everything
    /// is from the shore takes long enough to notice on a big map, and
    /// most rebuilds (an object being dragged, say) leave the water alone.
    water: Option<(mappie_doc::Water, WaterGpu)>,
    /// The objects standing in the water, if any.
    standing: Option<Standing>,
    /// The shade paths throw, if any.
    path_shadows: Option<PathShadows>,
    /// Everything over the water.
    mesh: GpuMesh,
    /// Smoke, over all of that.
    smoke: Option<SmokeGpu>,
}

/// A cave's meshes, kept with the cave they were made from for the same
/// reason as the water: tracing its outline is slow, and rarely needed.
struct CaveArt {
    cave: mappie_doc::Cave,
    floor: SceneMesh,
    occluders: SceneMesh,
}

impl LevelArt {
    /// Only the ground, until the rest is built.
    fn ground(device: &wgpu::Device, terrain: Option<TerrainGpu>) -> Self {
        Self {
            terrain,
            cave: None,
            under: GpuMesh::new(device, SceneMesh::default()),
            water: None,
            standing: None,
            path_shadows: None,
            mesh: GpuMesh::new(device, SceneMesh::default()),
            smoke: None,
        }
    }
}

struct Scene {
    /// The level being edited.
    art: LevelArt,
    /// What blocks light, for the lighting's occluder mask.
    occluders: GpuMesh,
    /// Where the sky is covered, also for the occluder mask; made when the
    /// sun first needs it after the level changes.
    covered: Option<GpuMesh>,
    map_size: Vec2,
    cell_size: f32,
    grid_color: [f32; 4],
}

struct Offscreen {
    size: UVec2,
    view: wgpu::TextureView,
    /// What glows there.
    glow: wgpu::TextureView,
    /// What's drawn under the level's water, and what glows there, for the
    /// water to show bent. Made when there's some.
    beneath: Option<[wgpu::TextureView; 2]>,
    /// How far everything is from the objects standing in the water, and
    /// what water reads it through. Made when there are some.
    standing: Option<(wgpu::TextureView, wgpu::BindGroup)>,
    /// How dark paths' shade is, as many as have been needed.
    path_shadows: Vec<(wgpu::TextureView, wgpu::BindGroup)>,
    /// How much of it is smoke ([`SMOKE_FORMAT`]). Made when there's some.
    smoke: Option<wgpu::TextureView>,
}

pub struct Renderer {
    globals: wgpu::Buffer,
    globals_bind_group: wgpu::BindGroup,
    /// Globals for rendering the map over the lighting grid.
    bake_globals: wgpu::Buffer,
    bake_globals_bind_group: wgpu::BindGroup,
    sprite_pipeline: wgpu::RenderPipeline,
    mask_pipeline: wgpu::RenderPipeline,
    covered_pipeline: wgpu::RenderPipeline,
    terrain_pipeline: wgpu::RenderPipeline,
    terrain_layout: wgpu::BindGroupLayout,
    water_pipeline: wgpu::RenderPipeline,
    /// Water as light bounces off it.
    water_bake_pipeline: wgpu::RenderPipeline,
    water_layout: wgpu::BindGroupLayout,
    /// What water plays with light with: how, what's beneath it, and what
    /// lights it.
    effects_layout: wgpu::BindGroupLayout,
    effects_params: wgpu::Buffer,
    /// Draws how far everything is from what stands in the water.
    standing_pipeline: wgpu::RenderPipeline,
    /// A texture over the view, to read pixel for pixel.
    over_view_layout: wgpu::BindGroupLayout,
    /// For water that nothing stands in.
    nothing_standing: wgpu::BindGroup,
    outlines: Outlines,
    /// Draws how dark paths' shade is.
    path_shade_pipeline: wgpu::RenderPipeline,
    /// Lays that shade over the map.
    path_shadow_pipeline: wgpu::RenderPipeline,
    /// Binds the same things as `water_layout`.
    smoke_pipeline: wgpu::RenderPipeline,
    grid_pipeline: wgpu::RenderPipeline,
    blit_pipeline: wgpu::RenderPipeline,
    blit_layout: wgpu::BindGroupLayout,
    blit_sampler: wgpu::Sampler,
    blit_params: wgpu::Buffer,
    blit_bind_group: Option<wgpu::BindGroup>,
    target_format: wgpu::TextureFormat,
    encode_srgb: bool,
    textures: TextureCache,
    terrain_layers: LayerCache,
    baker: LightBaker,
    bloom: Bloom,
    /// How the lit map is finished: set by relighting, and by
    /// [`Renderer::set_look`] between.
    look: Look,
    /// How water plays with light, set like `look`.
    water_effects: WaterEffects,
    /// Counts geometry rebuilds, so the lighting knows when what blocks
    /// light may have changed.
    geometry_generation: u64,
    light: Option<LightMap>,
    scene: Option<Scene>,
    offscreen: Option<Offscreen>,
    /// What's drawn where there's nothing, sRGB-encoded.
    background: wgpu::Color,
}

impl Renderer {
    /// `target_format` is the format of the pass [`Renderer::blit`] draws into.
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target_format: wgpu::TextureFormat,
    ) -> Self {
        let textures = TextureCache::new(device, queue);

        let globals = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("globals"),
            size: size_of::<Globals>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let globals_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("globals"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let globals_group = |buffer: &wgpu::Buffer| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("globals"),
                layout: &globals_layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: buffer.as_entire_binding(),
                }],
            })
        };
        let globals_bind_group = globals_group(&globals);
        let bake_globals = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("bake globals"),
            size: size_of::<Globals>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bake_globals_bind_group = globals_group(&bake_globals);

        let common = include_str!("shaders/common.wgsl");
        let shader = |name: &str, src: &str| {
            device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(name),
                source: wgpu::ShaderSource::Wgsl(format!("{common}\n{src}").into()),
            })
        };
        let premultiplied = Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING);

        let sprite_shader = shader("sprite", include_str!("shaders/sprite.wgsl"));
        let vertex_layout = [Some(wgpu::VertexBufferLayout {
            array_stride: size_of::<Vertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &wgpu::vertex_attr_array![
                0 => Float32x2, 1 => Float32x2, 2 => Float32x4, 3 => Float32x4, 4 => Float32x4,
                5 => Float32x4, 6 => Float32
            ],
        })];
        let sprite_pipeline = pipeline(
            device,
            "sprite",
            &[&globals_layout, &textures.layout],
            &sprite_shader,
            &vertex_layout,
            ("vs_main", "fs_main"),
            &MAP_TARGETS,
            premultiplied,
        );
        // The tallest occluder wins where they overlap, and covered areas
        // (green) add to occluders (red).
        let keep_most = Some(wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::One,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Max,
            },
            alpha: wgpu::BlendComponent::REPLACE,
        });
        let mask_pipeline = pipeline(
            device,
            "occluder mask",
            &[&globals_layout, &textures.layout],
            &sprite_shader,
            &vertex_layout,
            ("vs_main", "fs_mask"),
            &[lighting::MASK_FORMAT],
            keep_most,
        );
        let covered_pipeline = pipeline(
            device,
            "covered areas",
            &[&globals_layout, &textures.layout],
            &sprite_shader,
            &vertex_layout,
            ("vs_main", "fs_covered"),
            &[lighting::MASK_FORMAT],
            keep_most,
        );

        let texture_entry = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let array_entry = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2Array,
                multisampled: false,
            },
            count: None,
        };
        let sampler_entry = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
            count: None,
        };
        let terrain_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("terrain"),
            entries: &[
                array_entry(0),
                array_entry(1),
                sampler_entry(2),
                sampler_entry(3),
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let terrain_shader = shader("terrain", include_str!("shaders/terrain.wgsl"));
        let terrain_pipeline = pipeline(
            device,
            "terrain",
            &[&globals_layout, &terrain_layout],
            &terrain_shader,
            &[],
            ("vs_map", "fs_main"),
            &MAP_TARGETS,
            None,
        );

        let water_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("water"),
            entries: &[
                texture_entry(0),
                sampler_entry(1),
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let water_shader = shader("water", include_str!("shaders/water.wgsl"));
        let over_view_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("over the view"),
            entries: &[texture_entry(0)],
        });
        let far = [water::f16_bits(NOWHERE)];
        let far = water::distance_texture(device, queue, UVec2::ONE, &far);
        let nothing_standing = over_view_group(device, &over_view_layout, &far);
        // The nearest of them wins.
        let keep_least = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::One,
            operation: wgpu::BlendOperation::Min,
        };
        let standing_pipeline = pipeline(
            device,
            "distance from what stands in water",
            &[&globals_layout, &textures.layout],
            &shader("standing", include_str!("shaders/standing.wgsl")),
            &[Some(wgpu::VertexBufferLayout {
                array_stride: size_of::<standing::Vertex>() as u64,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &standing::Vertex::ATTRIBUTES,
            })],
            ("vs_standing", "fs_standing"),
            &[DISTANCE_FORMAT],
            Some(wgpu::BlendState {
                color: keep_least,
                alpha: keep_least,
            }),
        );
        let path_shadows_shader = shader("path shadows", include_str!("shaders/path_shadows.wgsl"));
        // The darkest of a stack's paths wins.
        let keep_darkest = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::One,
            operation: wgpu::BlendOperation::Max,
        };
        let path_shade_pipeline = pipeline(
            device,
            "path shade",
            &[&globals_layout, &textures.layout],
            &path_shadows_shader,
            &[Some(wgpu::VertexBufferLayout {
                array_stride: size_of::<path_shadows::Vertex>() as u64,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &path_shadows::Vertex::ATTRIBUTES,
            })],
            ("vs_shade", "fs_shade"),
            &[SHADE_FORMAT],
            Some(wgpu::BlendState {
                color: keep_darkest,
                alpha: keep_darkest,
            }),
        );
        let path_shadow_pipeline = pipeline(
            device,
            "path shadows",
            &[&globals_layout, &over_view_layout],
            &path_shadows_shader,
            &vertex_layout,
            ("vs_lay", "fs_lay"),
            &MAP_TARGETS,
            premultiplied,
        );
        let water_bake_pipeline = pipeline(
            device,
            "water for bouncing light",
            &[&globals_layout, &water_layout, &over_view_layout],
            &water_shader,
            &[],
            ("vs_map", "fs_bake"),
            &MAP_TARGETS,
            premultiplied,
        );
        let effects_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("water effects"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                texture_entry(1),
                texture_entry(2),
                texture_entry(3),
                texture_entry(4),
                texture_entry(5),
                sampler_entry(6),
            ],
        });
        let water_pipeline = pipeline(
            device,
            "water",
            &[
                &globals_layout,
                &water_layout,
                &over_view_layout,
                &effects_layout,
            ],
            &water_shader,
            &[],
            ("vs_map", "fs_water"),
            &MAP_TARGETS,
            premultiplied,
        );
        let effects_params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("water effects"),
            size: size_of::<EffectParams>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        // Smoke is made of the same kinds of things as water: how much is
        // where, and its settings.
        let smoke_shader = shader("smoke", include_str!("shaders/smoke.wgsl"));
        let smoke_pipeline = pipeline(
            device,
            "smoke",
            &[&globals_layout, &water_layout],
            &smoke_shader,
            &[],
            ("vs_map", "fs_smoke"),
            &[OFFSCREEN_FORMAT, GLOW_FORMAT, SMOKE_FORMAT],
            premultiplied,
        );

        let grid_shader = shader("grid", include_str!("shaders/grid.wgsl"));
        let grid_pipeline = pipeline(
            device,
            "grid",
            &[&globals_layout],
            &grid_shader,
            &[],
            ("vs_map", "fs_main"),
            &MAP_TARGETS,
            premultiplied,
        );

        let blit_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("blit"),
            entries: &[
                texture_entry(0),
                sampler_entry(1),
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                texture_entry(3),
                sampler_entry(4),
                texture_entry(5),
                texture_entry(6),
                texture_entry(7),
                texture_entry(8),
            ],
        });
        let blit_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("blit"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/blit.wgsl").into()),
        });
        let blit_pipeline = pipeline(
            device,
            "blit",
            &[&blit_layout],
            &blit_shader,
            &[],
            ("vs_main", "fs_main"),
            &[target_format],
            None,
        );
        let blit_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("blit"),
            ..Default::default()
        });
        let blit_params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("blit params"),
            size: size_of::<BlitParams>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        Self {
            globals,
            globals_bind_group,
            bake_globals,
            bake_globals_bind_group,
            sprite_pipeline,
            mask_pipeline,
            covered_pipeline,
            terrain_pipeline,
            terrain_layout,
            water_pipeline,
            water_bake_pipeline,
            water_layout,
            effects_layout,
            effects_params,
            standing_pipeline,
            over_view_layout,
            nothing_standing,
            outlines: Outlines::default(),
            path_shade_pipeline,
            path_shadow_pipeline,
            smoke_pipeline,
            grid_pipeline,
            blit_pipeline,
            blit_layout,
            blit_sampler,
            blit_params,
            blit_bind_group: None,
            target_format,
            encode_srgb: !target_format.is_srgb(),
            textures,
            terrain_layers: LayerCache::default(),
            baker: LightBaker::new(device),
            bloom: Bloom::new(device),
            look: Look::default(),
            water_effects: WaterEffects::default(),
            geometry_generation: 0,
            light: None,
            scene: None,
            offscreen: None,
            background: BACKGROUND,
        }
    }

    /// Draws `rgb` (sRGB-encoded, 0..1) where there's nothing instead of the
    /// usual dark gray, or the usual again if `None`. Drawing over black and
    /// then white tells how see-through each pixel is.
    pub fn set_background(&mut self, rgb: Option<[f64; 3]>) {
        self.background = rgb.map_or(BACKGROUND, |[r, g, b]| wgpu::Color { r, g, b, a: 1.0 });
    }

    /// Lets go of every loaded texture, because the asset packs changed or
    /// another map is about to be shown: textures are kept for as long as
    /// they might be drawn again, which is until then. Load a level again
    /// afterwards.
    pub fn forget_textures(&mut self) {
        self.textures.clear();
        self.outlines.clear();
        self.terrain_layers.clear();
        self.baker.forget_textures();
    }

    /// Lets go of the level and everything loaded for it, for a renderer
    /// that's done until it's given another.
    pub fn unload(&mut self) {
        self.scene = None;
        self.light = None;
        self.forget_textures();
    }

    /// Loads the textures a level needs and builds its geometry.
    pub fn load_level(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        doc: &Document,
        level_index: usize,
        assets: &AssetLibrary,
    ) -> LoadReport {
        let start = Instant::now();
        let Some(level) = doc.levels.get(level_index) else {
            self.scene = None;
            self.light = None;
            return LoadReport::default();
        };

        let terrain_slots = terrain_slots(level).len();
        let (terrain, mut failed) = self.load_terrain(device, queue, doc, level, assets);

        let grid = &doc.grid;
        let [r, g, b, a] = grid.color.to_f32();
        self.scene = Some(Scene {
            art: LevelArt::ground(device, terrain),
            occluders: GpuMesh::new(device, SceneMesh::default()),
            covered: None,
            map_size: grid.world_size(),
            cell_size: grid.cell_size,
            grid_color: [r, g, b, a],
        });
        let (sprites, sprite_failures) = self.build_geometry(device, queue, doc, level, assets);
        failed.extend(sprite_failures);
        self.relight(device, queue, doc, level_index, assets);
        LoadReport {
            textures: sprites + terrain_slots,
            failed,
            elapsed: start.elapsed(),
        }
    }

    /// Rebuilds the loaded level's sprites, walls and occluders after its
    /// elements change, loading any new textures. Terrain and lighting are
    /// left as they are; call [`Renderer::relight`] if lighting should
    /// follow. Returns textures that failed to load.
    pub fn update_level(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        doc: &Document,
        level_index: usize,
        assets: &AssetLibrary,
    ) -> Vec<(String, String)> {
        match doc.levels.get(level_index) {
            Some(level) if self.scene.is_some() => {
                self.build_geometry(device, queue, doc, level, assets).1
            }
            _ => {
                self.load_level(device, queue, doc, level_index, assets)
                    .failed
            }
        }
    }

    /// Rebuilds the loaded level's terrain after its textures or settings
    /// change, loading any new textures. Returns textures that failed to load.
    pub fn update_terrain(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        doc: &Document,
        level_index: usize,
        assets: &AssetLibrary,
    ) -> Vec<(String, String)> {
        let Some(level) = doc.levels.get(level_index) else {
            return Vec::new();
        };
        let (terrain, failed) = self.load_terrain(device, queue, doc, level, assets);
        if let Some(scene) = &mut self.scene {
            scene.art.terrain = terrain;
        }
        failed
    }

    /// Shows newly painted terrain weights in `region`.
    pub fn paint_terrain(
        &self,
        queue: &wgpu::Queue,
        doc: &Document,
        level_index: usize,
        region: Region,
    ) {
        let terrain = doc.levels.get(level_index).and_then(|l| l.terrain.as_ref());
        let gpu = self.scene.as_ref().and_then(|s| s.art.terrain.as_ref());
        let (Some(terrain), Some(gpu)) = (terrain, gpu) else {
            return;
        };
        let groups = terrain
            .groups()
            .min(gpu.splat.depth_or_array_layers() as usize);
        for group in 0..groups {
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &gpu.splat,
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: region.x,
                        y: region.y,
                        z: group as u32,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                &terrain.rgba(&doc.grid, region, group),
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(region.width * 4),
                    rows_per_image: None,
                },
                wgpu::Extent3d {
                    width: region.width,
                    height: region.height,
                    depth_or_array_layers: 1,
                },
            );
        }
    }

    /// Loads a level's terrain textures and makes what draws it. Also
    /// returns textures that failed to load.
    fn load_terrain(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        doc: &Document,
        level: &Level,
        assets: &AssetLibrary,
    ) -> (Option<TerrainGpu>, Vec<(String, String)>) {
        let Some(terrain) = level.terrain.as_ref().filter(|t| t.enabled) else {
            return (None, Vec::new());
        };
        let (layers, failed) = self
            .terrain_layers
            .build(device, queue, assets, &terrain.slots);
        let gpu = self.terrain_gpu(device, queue, doc, terrain, &layers);
        (Some(gpu), failed)
    }

    /// Loads sprite textures and rebuilds the scene's meshes. Returns the
    /// number of sprite textures and the ones that failed.
    fn build_geometry(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        doc: &Document,
        level: &Level,
        assets: &AssetLibrary,
    ) -> (usize, Vec<(String, String)>) {
        // Out of `self` while it's worked on, since building needs the
        // texture cache too.
        let Some(mut scene) = self.scene.take() else {
            return (0, Vec::new());
        };
        let (sprites, failed) = self.build_art(device, queue, doc, level, assets, &mut scene.art);
        let size = |p: &str| self.textures.size(TextureKind::Color, p);
        let solid_rows = |p: &str| {
            let texture = self.textures.get(TextureKind::Color, p)?;
            texture.alpha.as_ref()?.solid_rows()
        };
        let texel = LightGrid::texel_for(scene.map_size);
        let mut occluders = mesh::build_occluders(level, texel, size, solid_rows);
        if let Some(cave) = &scene.art.cave {
            occluders.append(cave.occluders.clone());
        }
        scene.occluders = GpuMesh::new(device, occluders);
        scene.covered = None;
        self.scene = Some(scene);
        self.geometry_generation += 1;
        (sprites, failed)
    }

    /// Loads the textures `level`'s elements are drawn with and brings
    /// `art` up to date with them: everything but its terrain, which is
    /// [`Renderer::load_terrain`]'s. What's slow to make and hasn't
    /// changed since `art` was last built is kept. Returns the number of
    /// sprite textures and the ones that failed.
    fn build_art(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        doc: &Document,
        level: &Level,
        assets: &AssetLibrary,
        art: &mut LevelArt,
    ) -> (usize, Vec<(String, String)>) {
        let sprites = sprite_textures(level);
        let failed = self.textures.load_all(
            device,
            queue,
            assets,
            TextureKind::Color,
            sprites.iter().copied(),
        );
        // Shadows bake from the same assets, so their failures are already reported.
        let shadow = &doc.object_shadows;
        let shadow_kind = mesh::shadow_kind(shadow);
        self.textures.retain_shadows(shadow_kind);
        let casters: BTreeSet<&str> = mesh::shadow_casters(level, shadow)
            .map(|o| o.texture.as_str())
            .filter(|&p| self.textures.get(TextureKind::Color, p).is_some())
            .collect();
        self.textures
            .load_all(device, queue, assets, shadow_kind, casters);

        // Art that failed to load, or is our own, is taken as solid.
        let outlines = path_shadows::textures(level)
            .into_iter()
            .filter(|&p| self.textures.get(TextureKind::Color, p).is_some())
            .filter(|p| !p.starts_with(textures::BUILT_IN))
            .collect::<Vec<_>>();
        self.textures
            .load_all(device, queue, assets, TextureKind::Outline, outlines);

        let size = |p: &str| self.textures.size(TextureKind::Color, p);
        let rule = |p: &str| assets.recolor_rule(p);
        let cell = doc.grid.cell_size;
        let cave = level.cave.as_ref().filter(|c| c.area.fits(&doc.grid));
        if art.cave.as_ref().map(|a| &a.cave) != cave {
            art.cave = cave.map(|c| CaveArt {
                cave: c.clone(),
                floor: mesh::build_cave(c, cell, size),
                occluders: mesh::build_cave_occluders(c, cell, size),
            });
        }
        let mut under = art
            .cave
            .as_ref()
            .map(|c| c.floor.clone())
            .unwrap_or_default();
        let (floors, over) = mesh::build_level_parts(level, cell, shadow, size, rule);
        under.append(floors);
        art.under = GpuMesh::new(device, under);
        art.mesh = GpuMesh::new(device, over);
        art.path_shadows = PathShadows::new(device, &self.textures, level, cell);
        let water = level
            .water
            .as_ref()
            .filter(|w| w.area.fits(&doc.grid) && !w.is_empty());
        if art.water.as_ref().map(|(w, _)| w) != water {
            art.water = water.map(|w| {
                let sampler = self.textures.sampler(Wrap::Clamp);
                let gpu = WaterGpu::new(device, queue, &self.water_layout, sampler, w);
                (w.clone(), gpu)
            });
        }
        art.standing = water.and_then(|w| {
            let (outlines, textures) = (&mut self.outlines, &self.textures);
            outlines.standing(device, queue, textures, &level.objects, w, cell)
        });
        let smoke = level
            .smoke
            .as_ref()
            .filter(|s| s.area.fits(&doc.grid) && !s.is_empty());
        match smoke {
            None => art.smoke = None,
            Some(s) if art.smoke.as_ref().is_some_and(|a| a.is_of(s)) => {}
            Some(s) => {
                let sampler = self.textures.sampler(Wrap::Clamp);
                let (layout, last) = (&self.water_layout, art.smoke.take());
                art.smoke = Some(SmokeGpu::new(device, queue, layout, sampler, s, last));
            }
        }
        (sprites.len(), failed)
    }

    /// A loaded sprite texture: its size and alpha mask, for picking.
    pub fn sprite(&self, path: &str) -> Option<&GpuTexture> {
        self.textures.get(TextureKind::Color, path)
    }

    fn terrain_gpu(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        doc: &Document,
        terrain: &mappie_doc::Terrain,
        layers: &terrain::Layers,
    ) -> TerrainGpu {
        let spc = terrain.samples_per_cell;
        let (w, h) = (doc.grid.width * spc, doc.grid.height * spc);
        let whole = terrain.whole(&doc.grid);
        let groups = terrain.groups();
        let weights: Vec<u8> = (0..groups)
            .flat_map(|g| terrain.rgba(&doc.grid, whole, g))
            .collect();
        let splat = device.create_texture_with_data(
            queue,
            &wgpu::TextureDescriptor {
                label: Some("terrain splat"),
                size: wgpu::Extent3d {
                    width: w,
                    height: h,
                    depth_or_array_layers: groups as u32,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            &weights,
        );
        let splat_view = splat.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..Default::default()
        });
        let glows: Vec<Option<mappie_doc::Glow>> = terrain
            .slots
            .iter()
            .map(|s| s.as_ref().and_then(|t| terrain.glow.get(t)).copied())
            .collect();
        let params = terrain::Params::new(terrain.smooth_blending, &layers.sizes, &glows);
        let params = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("terrain params"),
            contents: bytemuck::bytes_of(&params),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("terrain"),
            layout: &self.terrain_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&splat_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&layers.view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(self.textures.sampler(Wrap::Clamp)),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(self.textures.sampler(Wrap::Repeat)),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: params.as_entire_binding(),
                },
            ],
        });
        TerrainGpu { bind_group, splat }
    }

    /// Draws the map into the offscreen target. Call before [`Renderer::blit`].
    pub fn render(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        camera: &Camera,
        viewport_px: UVec2,
        options: &ViewOptions,
    ) {
        let viewport_px = viewport_px.max(UVec2::ONE);
        if self
            .offscreen
            .as_ref()
            .is_none_or(|o| o.size != viewport_px)
        {
            let target = |label, format| map_target(device, viewport_px, label, format);
            self.offscreen = Some(Offscreen {
                size: viewport_px,
                view: target("map offscreen", OFFSCREEN_FORMAT),
                glow: target("map glow", GLOW_FORMAT),
                beneath: None,
                standing: None,
                path_shadows: Vec::new(),
                smoke: None,
            });
        }
        let wet = self.scene.as_ref().is_some_and(|s| s.art.water.is_some());
        let smoky = self.scene.as_ref().is_some_and(|s| s.art.smoke.is_some());
        let offscreen = self.offscreen.as_mut().unwrap();
        if smoky && offscreen.smoke.is_none() {
            offscreen.smoke = Some(map_target(device, viewport_px, "map smoke", SMOKE_FORMAT));
        }
        if wet && offscreen.beneath.is_none() {
            let target = |label, format| map_target(device, viewport_px, label, format);
            offscreen.beneath = Some([
                target("under water", OFFSCREEN_FORMAT),
                target("glow under water", GLOW_FORMAT),
            ]);
        }
        let stands = self
            .scene
            .as_ref()
            .is_some_and(|s| s.art.standing.is_some());
        if stands && offscreen.standing.is_none() {
            let view = map_target(device, viewport_px, "standing in water", DISTANCE_FORMAT);
            let group = over_view_group(device, &self.over_view_layout, &view);
            offscreen.standing = Some((view, group));
        }
        let shades = self
            .scene
            .as_ref()
            .and_then(|s| s.art.path_shadows.as_ref());
        for _ in offscreen.path_shadows.len()..shades.map_or(0, PathShadows::masks) {
            let view = map_target(device, viewport_px, "path shade", SHADE_FORMAT);
            let group = over_view_group(device, &self.over_view_layout, &view);
            offscreen.path_shadows.push((view, group));
        }
        let offscreen = self.offscreen.as_ref().unwrap();

        let viewport = viewport_px.as_vec2();
        let globals = self.globals_for(camera, viewport, options.time, false);
        queue.write_buffer(&self.globals, 0, bytemuck::bytes_of(&globals));

        let look = self.look;
        if options.show_lighting
            && look.has_bloom()
            && let Some(light) = &mut self.light
        {
            let key = BloomKey::of(&look);
            if light.bloom.as_ref().is_none_or(|(k, _)| *k != key) {
                let view = self.bloom.run(
                    device,
                    encoder,
                    &light.grid,
                    light.cell_size,
                    &light.albedo,
                    &light.glow,
                    &light.view,
                    &look,
                );
                light.bloom = Some((key, view));
            }
        }
        if options.show_lighting
            && smoky
            && let Some(light) = &mut self.light
            && light.soft.is_none()
        {
            let soft =
                self.bloom
                    .soften(device, encoder, &light.grid, light.cell_size, &light.view);
            light.soft = Some(soft);
        }
        let light = self.light.as_ref().filter(|_| options.show_lighting);
        let bloom = light
            .and_then(|l| l.bloom.as_ref())
            .filter(|_| look.has_bloom())
            .map(|(_, view)| view);
        let params = BlitParams {
            encode_srgb: u32::from(self.encode_srgb),
            lit: u32::from(light.is_some()),
            zoom: camera.zoom,
            exposure: 2f32.powf(look.exposure),
            center: camera.center.into(),
            viewport: viewport.into(),
            map_size: globals.map_size,
            light_size: light.map_or([1.0; 2], |l| l.world_size.into()),
            white: white_balance(look.warmth),
            contrast: look.contrast.max(0.0),
            shadow_tint: tint(look.shadow_tint),
            saturation: look.saturation.max(0.0),
            light_tint: tint(look.light_tint),
            bloom_strength: if bloom.is_some() { look.bloom } else { 0.0 },
            smoky: u32::from(smoky),
            _pad: [0; 3],
        };
        queue.write_buffer(&self.blit_params, 0, bytemuck::bytes_of(&params));
        let light_view = light.map_or(&self.textures.neutral.view, |l| &l.view);
        let neutral = &self.textures.neutral.view;
        let bloom_view = bloom.unwrap_or(neutral);
        let smoke_view = offscreen.smoke.as_ref().unwrap_or(neutral);
        let soft_view = light.and_then(|l| l.soft.as_ref()).unwrap_or(neutral);
        self.blit_bind_group = Some(device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("blit"),
            layout: &self.blit_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&offscreen.view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.blit_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: self.blit_params.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(light_view),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::Sampler(self.textures.sampler(Wrap::Clamp)),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::TextureView(&offscreen.glow),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: wgpu::BindingResource::TextureView(bloom_view),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: wgpu::BindingResource::TextureView(smoke_view),
                },
                wgpu::BindGroupEntry {
                    binding: 8,
                    resource: wgpu::BindingResource::TextureView(soft_view),
                },
            ],
        }));

        let attachment = |view, load| {
            Some(wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load,
                    store: wgpu::StoreOp::Store,
                },
            })
        };
        let clear = wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT);
        let standing = match (&self.scene, &offscreen.standing) {
            (Some(scene), Some((view, group))) if scene.art.standing.is_some() => {
                self.draw_standing(encoder, &self.globals_bind_group, view, &scene.art);
                group
            }
            _ => &self.nothing_standing,
        };
        let shades = &offscreen.path_shadows;
        if let Some(scene) = &self.scene {
            self.draw_path_shade(encoder, &self.globals_bind_group, shades, &scene.art);
        }
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("map"),
            color_attachments: &[
                attachment(&offscreen.view, wgpu::LoadOp::Clear(self.background)),
                attachment(&offscreen.glow, clear),
            ],
            ..Default::default()
        });
        let Some(scene) = &self.scene else { return };
        pass.set_bind_group(0, &self.globals_bind_group, &[]);
        self.draw_ground(&mut pass, &scene.art, shades);
        if let (Some((_, water)), Some(beneath)) = (&scene.art.water, &offscreen.beneath) {
            // Water shows what's drawn so far bent, so it needs a copy.
            drop(pass);
            for (from, to) in [&offscreen.view, &offscreen.glow].into_iter().zip(beneath) {
                encoder.copy_texture_to_texture(
                    from.texture().as_image_copy(),
                    to.texture().as_image_copy(),
                    to.texture().size(),
                );
            }
            let effects = EffectParams::new(&self.water_effects, light.map(|l| l.world_size));
            queue.write_buffer(&self.effects_params, 0, bytemuck::bytes_of(&effects));
            let group = self.effects_group(device, beneath, light.and_then(|l| l.water.as_ref()));
            pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("map from the water up"),
                color_attachments: &[
                    attachment(&offscreen.view, wgpu::LoadOp::Load),
                    attachment(&offscreen.glow, wgpu::LoadOp::Load),
                ],
                ..Default::default()
            });
            pass.set_bind_group(0, &self.globals_bind_group, &[]);
            pass.set_pipeline(&self.water_pipeline);
            pass.set_bind_group(1, &water.bind_group, &[]);
            pass.set_bind_group(2, standing, &[]);
            pass.set_bind_group(3, &group, &[]);
            pass.draw(0..6, 0..1);
        }
        self.draw_over(&mut pass, &scene.art, shades);
        if let (Some(smoke), Some(cover)) = (&scene.art.smoke, &offscreen.smoke) {
            // A pass of its own, as it also draws how much of it there is.
            drop(pass);
            let mut over = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("smoke"),
                color_attachments: &[
                    attachment(&offscreen.view, wgpu::LoadOp::Load),
                    attachment(&offscreen.glow, wgpu::LoadOp::Load),
                    attachment(cover, clear),
                ],
                ..Default::default()
            });
            over.set_pipeline(&self.smoke_pipeline);
            over.set_bind_group(0, &self.globals_bind_group, &[]);
            over.set_bind_group(1, &smoke.bind_group, &[]);
            over.draw(0..6, 0..1);
            drop(over);
            pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("grid"),
                color_attachments: &[
                    attachment(&offscreen.view, wgpu::LoadOp::Load),
                    attachment(&offscreen.glow, wgpu::LoadOp::Load),
                ],
                ..Default::default()
            });
            pass.set_bind_group(0, &self.globals_bind_group, &[]);
        }
        // Over the smoke too, so squares can still be counted in it.
        if options.show_grid {
            pass.set_pipeline(&self.grid_pipeline);
            pass.draw(0..6, 0..1);
        }
    }

    fn globals_for(&self, camera: &Camera, viewport: Vec2, time: f32, bake: bool) -> Globals {
        Globals {
            view_proj: camera.view_proj(viewport).to_cols_array_2d(),
            map_size: self.scene.as_ref().map_or([0.0; 2], |s| s.map_size.into()),
            cell_size: self.scene.as_ref().map_or(256.0, |s| s.cell_size),
            zoom: camera.zoom,
            grid_color: self.scene.as_ref().map_or([0.0; 4], |s| s.grid_color),
            viewport: viewport.into(),
            time,
            bake: if bake { 1.0 } else { 0.0 },
        }
    }

    /// What [`Renderer::water_pipeline`] needs besides the water: `beneath`
    /// as in [`Offscreen`], and its light if the map is lit.
    fn effects_group(
        &self,
        device: &wgpu::Device,
        [color, glow]: &[wgpu::TextureView; 2],
        light: Option<&WaterLight>,
    ) -> wgpu::BindGroup {
        let neutral = &self.textures.neutral.view;
        let [first, rest, slopes] = light.map_or([neutral; 3], |l| [&l.first, &l.rest, &l.slopes]);
        let texture = |binding, view| wgpu::BindGroupEntry {
            binding,
            resource: wgpu::BindingResource::TextureView(view),
        };
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("water effects"),
            layout: &self.effects_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.effects_params.as_entire_binding(),
                },
                texture(1, color),
                texture(2, glow),
                texture(3, first),
                texture(4, rest),
                texture(5, slopes),
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: wgpu::BindingResource::Sampler(self.textures.sampler(Wrap::Clamp)),
                },
            ],
        })
    }

    /// Draws how far everything is from what stands in the water into
    /// `view`, as `globals` see it.
    fn draw_standing(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        globals: &wgpu::BindGroup,
        view: &wgpu::TextureView,
        art: &LevelArt,
    ) {
        let Some(standing) = &art.standing else {
            return;
        };
        let far = f64::from(NOWHERE);
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("standing in water"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color {
                        r: far,
                        g: far,
                        b: far,
                        a: far,
                    }),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        pass.set_pipeline(&self.standing_pipeline);
        pass.set_bind_group(0, globals, &[]);
        standing.draw(&mut pass);
    }

    /// Draws how dark the shade of `art`'s paths is into `masks`, as
    /// `globals` see it.
    fn draw_path_shade(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        globals: &wgpu::BindGroup,
        masks: &[(wgpu::TextureView, wgpu::BindGroup)],
        art: &LevelArt,
    ) {
        let Some(shade) = &art.path_shadows else {
            return;
        };
        for (i, (view, _)) in masks.iter().enumerate().take(shade.masks()) {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("path shade"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            pass.set_pipeline(&self.path_shade_pipeline);
            pass.set_bind_group(0, globals, &[]);
            shade.draw(&mut pass, i);
        }
    }

    /// Draws a level's ground and what else lies under its water. The
    /// globals are already bound, as for the rest, and `shades` drawn
    /// ([`Renderer::draw_path_shade`]).
    fn draw_ground(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        art: &LevelArt,
        shades: &[(wgpu::TextureView, wgpu::BindGroup)],
    ) {
        if let Some(terrain) = &art.terrain {
            pass.set_pipeline(&self.terrain_pipeline);
            pass.set_bind_group(1, &terrain.bind_group, &[]);
            pass.draw(0..6, 0..1);
        }
        pass.set_pipeline(&self.sprite_pipeline);
        self.draw_mesh(pass, &art.under, shades);
    }

    /// Draws what's over a level's water, all but its smoke, which lies
    /// over whatever else is drawn and isn't what light bounces off.
    fn draw_over(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        art: &LevelArt,
        shades: &[(wgpu::TextureView, wgpu::BindGroup)],
    ) {
        pass.set_pipeline(&self.sprite_pipeline);
        self.draw_mesh(pass, &art.mesh, shades);
    }

    /// Draws `mesh` with the current pipeline, which is the sprites' if
    /// there are any of paths' `shades` in it.
    fn draw_mesh(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        mesh: &GpuMesh,
        shades: &[(wgpu::TextureView, wgpu::BindGroup)],
    ) {
        pass.set_vertex_buffer(0, mesh.vertices.slice(..));
        pass.set_index_buffer(mesh.indices.slice(..), wgpu::IndexFormat::Uint32);
        for batch in &mesh.batches {
            if let TextureKind::PathShade(mask) = batch.kind {
                if let Some((_, group)) = shades.get(mask) {
                    pass.set_pipeline(&self.path_shadow_pipeline);
                    pass.set_bind_group(1, group, &[]);
                    pass.draw_indexed(batch.indices.clone(), 0, 0..1);
                    pass.set_pipeline(&self.sprite_pipeline);
                }
                continue;
            }
            let Some(tex) = self.textures.get(batch.kind, &batch.texture).or_else(|| {
                // A missing asset shows as the checker; its shadow is just skipped.
                (batch.kind == TextureKind::Color).then_some(&self.textures.missing)
            }) else {
                continue;
            };
            pass.set_bind_group(1, tex.bind_group(batch.wrap), &[]);
            pass.draw_indexed(batch.indices.clone(), 0, 0..1);
        }
    }

    /// Recomputes the loaded level's lighting, e.g. after its lights or the
    /// lighting settings change.
    pub fn relight(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        doc: &Document,
        level_index: usize,
        assets: &AssetLibrary,
    ) {
        self.relight_with(device, queue, doc, level_index, assets, true);
    }

    /// [`Renderer::relight`], but unless `covered`, where the sky is
    /// covered is as bright as sunlit ground instead of getting no sun: for
    /// a tabletop picture ([`vtt::picture_lighting`]), where the app's own
    /// lights can't brighten what's darker in the picture.
    pub fn relight_with(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        doc: &Document,
        level_index: usize,
        assets: &AssetLibrary,
        covered: bool,
    ) {
        self.light = None;
        let (Some(scene), Some(level)) = (&mut self.scene, doc.levels.get(level_index)) else {
            return;
        };
        self.look = level.look;
        self.water_effects = doc.water_effects;
        if mappie_doc::sun::needs_covered(level) && scene.covered.is_none() {
            let covered = mappie_doc::sun::covered(level, &doc.grid);
            let mesh = mesh::build_covered(&covered, doc.grid.cell_size);
            scene.covered = Some(GpuMesh::new(device, mesh));
        }
        let Some(scene) = &self.scene else { return };
        let settings = &doc.lighting;
        if !settings.enabled {
            return;
        }
        let grid = LightGrid::new(scene.map_size, doc.grid.cell_size, settings);
        let target = |label, format| {
            device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: wgpu::Extent3d {
                        width: grid.size.x,
                        height: grid.size.y,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                        | wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                })
                .create_view(&Default::default())
        };
        let albedo = target("lighting albedo", lighting::ALBEDO_FORMAT);
        let glow = target("lighting glow", GLOW_FORMAT);
        let mask = target("occluder mask", lighting::MASK_FORMAT);

        // Draw the map and its occluders over the lighting grid.
        let world = grid.world_size();
        let camera = Camera {
            center: world * 0.5,
            zoom: 1.0 / grid.texel,
        };
        let globals = self.globals_for(&camera, grid.size.as_vec2(), 0.0, true);
        queue.write_buffer(&self.bake_globals, 0, bytemuck::bytes_of(&globals));
        let mut encoder = device.create_command_encoder(&Default::default());
        let clear = |view, color| wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(color),
                store: wgpu::StoreOp::Store,
            },
        };
        let standing = scene.art.standing.as_ref().map(|_| {
            let view = target("standing in water for lighting", DISTANCE_FORMAT);
            self.draw_standing(
                &mut encoder,
                &self.bake_globals_bind_group,
                &view,
                &scene.art,
            );
            over_view_group(device, &self.over_view_layout, &view)
        });
        let shades = scene.art.path_shadows.as_ref();
        let shades: Vec<_> = (0..shades.map_or(0, PathShadows::masks))
            .map(|_| {
                let view = target("path shade for lighting", SHADE_FORMAT);
                let group = over_view_group(device, &self.over_view_layout, &view);
                (view, group)
            })
            .collect();
        let globals = &self.bake_globals_bind_group;
        self.draw_path_shade(&mut encoder, globals, &shades, &scene.art);
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("lighting albedo"),
                color_attachments: &[
                    Some(clear(&albedo, BACKGROUND)),
                    Some(clear(&glow, wgpu::Color::TRANSPARENT)),
                ],
                ..Default::default()
            });
            pass.set_bind_group(0, &self.bake_globals_bind_group, &[]);
            self.draw_ground(&mut pass, &scene.art, &shades);
            if let Some((_, water)) = &scene.art.water {
                pass.set_pipeline(&self.water_bake_pipeline);
                pass.set_bind_group(1, &water.bind_group, &[]);
                let standing = standing.as_ref().unwrap_or(&self.nothing_standing);
                pass.set_bind_group(2, standing, &[]);
                pass.draw(0..6, 0..1);
            }
            self.draw_over(&mut pass, &scene.art, &shades);
        }
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("occluder mask"),
                color_attachments: &[Some(clear(&mask, wgpu::Color::TRANSPARENT))],
                ..Default::default()
            });
            pass.set_bind_group(0, &self.bake_globals_bind_group, &[]);
            pass.set_pipeline(&self.mask_pipeline);
            self.draw_mesh(&mut pass, &scene.occluders, &[]);
            if let Some(mesh) = scene
                .covered
                .as_ref()
                .filter(|_| mappie_doc::sun::needs_covered(level))
            {
                pass.set_pipeline(&self.covered_pipeline);
                self.draw_mesh(&mut pass, mesh, &[]);
            }
        }
        let shore = scene.art.water.as_ref();
        let Baked { light, water } = self.baker.bake(
            device,
            queue,
            &mut encoder,
            assets,
            &grid,
            doc.grid.cell_size,
            level,
            settings,
            &albedo,
            &glow,
            &mask,
            shore.map(|(_, w)| (&w.shore, w.samples_per_cell)),
            covered,
            self.geometry_generation,
        );
        queue.submit([encoder.finish()]);
        self.light = Some(LightMap {
            view: light,
            world_size: world,
            grid,
            cell_size: doc.grid.cell_size,
            albedo,
            glow,
            bloom: None,
            soft: None,
            water,
        });
    }

    /// Finishes the lit map with `look` from the next frame on, e.g. while
    /// it's being edited; relighting takes the level's own.
    pub fn set_look(&mut self, look: &Look) {
        self.look = *look;
    }

    /// Has water play with light as `effects` says from the next frame on,
    /// like [`Renderer::set_look`].
    pub fn set_water_effects(&mut self, effects: &WaterEffects) {
        self.water_effects = *effects;
    }

    /// How far around itself a pixel shows things from, in pixels at
    /// `zoom`: water bends what's beneath it.
    fn reach(&self, zoom: f32) -> f32 {
        match &self.scene {
            Some(s) if s.art.water.is_some() && self.water_effects.refraction > 0.0 => {
                water::MAX_BEND * s.cell_size * zoom
            }
            _ => 0.0,
        }
    }

    /// Copies the last [`Renderer::render`] output into `pass`'s viewport.
    pub fn blit(&self, pass: &mut wgpu::RenderPass<'_>) {
        let Some(group) = &self.blit_bind_group else {
            return;
        };
        pass.set_pipeline(&self.blit_pipeline);
        pass.set_bind_group(0, group, &[]);
        pass.draw(0..3, 0..1);
    }
}

/// What a shader reads `view`, a texture over the view, through.
fn over_view_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    view: &wgpu::TextureView,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("over the view"),
        layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::TextureView(view),
        }],
    })
}

/// A texture over the view, to draw a part of the map's picture into.
fn map_target(
    device: &wgpu::Device,
    size: UVec2,
    label: &str,
    format: wgpu::TextureFormat,
) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width: size.x,
                height: size.y,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        })
        .create_view(&Default::default())
}

/// The textures a level's terrain blends.
fn terrain_slots(level: &Level) -> BTreeSet<&str> {
    level
        .terrain
        .iter()
        .flat_map(|t| t.slots.iter().flatten().map(String::as_str))
        .collect()
}

/// Every texture a level draws as a sprite (everything but terrain).
fn sprite_textures(level: &Level) -> BTreeSet<&str> {
    let mut out = BTreeSet::new();
    out.extend(level.patterns.iter().map(|p| p.texture.as_str()));
    out.extend(level.paths.iter().map(|p| p.texture.as_str()));
    out.extend(level.objects.iter().map(|o| o.texture.as_str()));
    out.extend(level.walls.iter().map(|w| w.texture.as_str()));
    out.extend(level.portals.iter().map(|p| p.texture.as_str()));
    if let Some(cave) = &level.cave {
        out.extend(cave.texture.as_deref());
        out.extend(cave.wall_texture.as_deref());
    }
    out.extend(
        level
            .tiles
            .iter()
            .map(|t| t.tileset.as_str())
            .filter(|p| !Tiles::is_smart(p)),
    );
    out
}

#[allow(clippy::too_many_arguments)]
fn pipeline(
    device: &wgpu::Device,
    label: &str,
    layouts: &[&wgpu::BindGroupLayout],
    shader: &wgpu::ShaderModule,
    buffers: &[Option<wgpu::VertexBufferLayout>],
    (vs_entry, fs_entry): (&str, &str),
    formats: &[wgpu::TextureFormat],
    blend: Option<wgpu::BlendState>,
) -> wgpu::RenderPipeline {
    let targets: Vec<Option<wgpu::ColorTargetState>> = formats
        .iter()
        .map(|&format| {
            Some(wgpu::ColorTargetState {
                format,
                blend,
                write_mask: wgpu::ColorWrites::ALL,
            })
        })
        .collect();
    let layouts: Vec<Option<&wgpu::BindGroupLayout>> = layouts.iter().copied().map(Some).collect();
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(label),
        bind_group_layouts: &layouts,
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some(vs_entry),
            compilation_options: Default::default(),
            buffers,
        },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(fs_entry),
            compilation_options: Default::default(),
            targets: &targets,
        }),
        multiview_mask: None,
        cache: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn camera_round_trips_and_zooms_around_cursor() {
        let viewport = Vec2::new(800.0, 600.0);
        let mut cam = Camera::fit(Vec2::new(10240.0, 5120.0), viewport);
        assert_eq!(cam.center, Vec2::new(5120.0, 2560.0));
        assert_eq!(cam.screen_to_world(viewport * 0.5, viewport), cam.center);

        let cursor = Vec2::new(100.0, 50.0);
        let before = cam.screen_to_world(cursor, viewport);
        cam.zoom_at(2.0, cursor, viewport);
        let after = cam.screen_to_world(cursor, viewport);
        assert!(before.distance(after) < 1e-2, "{before} vs {after}");
    }

    #[test]
    fn view_proj_maps_corners() {
        let cam = Camera {
            center: Vec2::new(100.0, 100.0),
            zoom: 1.0,
        };
        let m = cam.view_proj(Vec2::new(200.0, 100.0));
        // World top-left of the view -> NDC (-1, +1).
        let tl = m.project_point3(glam::Vec3::new(0.0, 50.0, 0.0));
        assert!(
            (tl.x + 1.0).abs() < 1e-5 && (tl.y - 1.0).abs() < 1e-5,
            "{tl}"
        );
    }
}

#[cfg(test)]
mod shader_tests {
    /// Parses and validates every shader without needing a GPU.
    #[test]
    fn shaders_validate() {
        let common = include_str!("shaders/common.wgsl");
        let shaders = [
            (
                "sprite",
                format!("{common}\n{}", include_str!("shaders/sprite.wgsl")),
            ),
            (
                "terrain",
                format!("{common}\n{}", include_str!("shaders/terrain.wgsl")),
            ),
            (
                "grid",
                format!("{common}\n{}", include_str!("shaders/grid.wgsl")),
            ),
            (
                "water",
                format!("{common}\n{}", include_str!("shaders/water.wgsl")),
            ),
            (
                "standing",
                format!("{common}\n{}", include_str!("shaders/standing.wgsl")),
            ),
            (
                "path shadows",
                format!("{common}\n{}", include_str!("shaders/path_shadows.wgsl")),
            ),
            (
                "smoke",
                format!("{common}\n{}", include_str!("shaders/smoke.wgsl")),
            ),
            ("blit", include_str!("shaders/blit.wgsl").to_owned()),
            ("bloom", include_str!("shaders/bloom.wgsl").to_owned()),
        ];
        for (name, src) in shaders.into_iter().chain(crate::lighting::shader_sources()) {
            let module = naga::front::wgsl::parse_str(&src)
                .unwrap_or_else(|e| panic!("{name}: {}", e.emit_to_string(&src)));
            naga::valid::Validator::new(
                naga::valid::ValidationFlags::all(),
                naga::valid::Capabilities::empty(),
            )
            .validate(&module)
            .unwrap_or_else(|e| panic!("{name}: {}", e.emit_to_string(&src)));
        }
    }
}
