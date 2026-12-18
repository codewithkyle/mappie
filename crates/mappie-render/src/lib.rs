//! wgpu map renderer.
//!
//! The map is drawn into an offscreen HDR target (so lighting passes can be
//! added between drawing and display), then [`Renderer::blit`] copies it into
//! whatever pass the host UI provides.
//!
//! A level is drawn twice: into the view ([`Renderer::render`]) and, on a
//! grid over the whole map, into what light bounces off
//! ([`Renderer::relight_with`]). Both are put together from the same few
//! pieces, so something new that's drawn goes where both will have it:
//! - part of the level itself (it's there with the lights off, and light
//!   bounces off it): a field of `LevelArt`, made in `build_art` and drawn by
//!   `draw_ground` or `draw_over`;
//! - something that has to be drawn first, for the rest to read: `Masks`;
//! - something over the finished view only (smoke, the grid): a pass in
//!   `render`, started with `Offscreen::pass`, and a target `Offscreen::fit`
//!   makes if it needs one.
//!
//! What shows a pixel from somewhere other than where it is (water bends
//! what's under it) says how far in `Renderer::reach`, so big exports,
//! drawn in pieces, have no seams.

pub mod backdrop;
mod bloom;
mod clouds;
pub mod glow;
pub mod headless;
pub mod lighting;
mod luts;
pub mod mesh;
pub mod mvtt;
mod path_shadows;
mod preview;
pub mod print;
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
use mappie_doc::{Document, DropShadow, Level, Look, Lut, Tiles, WaterEffects, levels, roofs, sun};
use wgpu::util::DeviceExt;

use backdrop::Backdrop;
use bloom::{Bloom, BloomKey};
use lighting::{Baked, LightBaker, LightGrid, OverheadMap, ReadCookie, Sources, WaterLight};
use luts::Luts;
use mesh::{Batch, SceneMesh, Vertex};
use path_shadows::{PathShadows, SHADE_FORMAT};
use preview::{Defocus, Lower};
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
    /// Whether the level below shows faintly where this one is empty, if
    /// it's loaded ([`Renderer::load_below`]).
    pub show_below: bool,
    /// Shows the lower levels where this one is empty as an export does
    /// ([`backdrop::Picture::below`]), blurred this much in cells, if
    /// they're loaded ([`Renderer::load_lower`]).
    pub lower_blur: Option<f32>,
}

impl Default for ViewOptions {
    fn default() -> Self {
        Self {
            show_grid: true,
            show_lighting: true,
            time: 0.0,
            show_below: false,
            lower_blur: None,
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
    layered: u32,
    backed: u32,
    lut_strength: f32,
    backdrop_from: [f32; 2],
    backdrop_span: [f32; 2],
    background: [f32; 3],
    clipped: u32,
    /// Drifting clouds: see `Params` in blit.wgsl.
    clouds: [f32; 4],
    cloud_offset: [f32; 2],
    cloud_seed: u32,
    _pad: u32,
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
    /// The part of `view` that's bounced ([`lighting::Baked::bounced`]).
    bounced: wgpu::TextureView,
    /// Clouds that drift: they're laid over `view` as it's drawn, where
    /// they've got to by then.
    drifting: Option<Drifting>,
}

/// Clouds that drift, as [`LightMap`] keeps them.
struct Drifting {
    sun: mappie_doc::Sun,
    /// How far bounced light carries, in world units: what's bounced into
    /// a cloud's shade comes from about this far around.
    bounce_reach: f32,
    /// How much of the ground around each spot they cover
    /// ([`clouds::Around`]), and the time it was worked out for.
    around: wgpu::TextureView,
    around_at: Option<f32>,
}

/// What the lighting reads of a level, drawn over its grid
/// ([`LightBaker::bake`] explains each).
struct LightSees {
    albedo: wgpu::TextureView,
    glow: wgpu::TextureView,
    mask: wgpu::TextureView,
    overhead: Option<OverheadMap>,
}

struct TerrainGpu {
    bind_group: wgpu::BindGroup,
    /// The weights, four slots to a layer, kept to update as they're painted.
    splat: wgpu::Texture,
}

/// What's drawn of one level, from the ground up. It's kept apart from the
/// rest of the scene, and made by one function ([`Renderer::build_art`],
/// with [`Renderer::load_terrain`]) and drawn by the same few
/// ([`Renderer::draw_masks`], then [`Renderer::draw_ground`] and
/// [`Renderer::draw_over`] with the water between, or [`Renderer::draw_still`]
/// for all three), so that a second level, such as the one below shown
/// faintly, is drawn the same way rather than by a copy of this.
struct LevelArt {
    terrain: Option<TerrainGpu>,
    /// The cave's part of `under`, kept to use again.
    cave: Option<CaveArt>,
    /// The cave, floors and layers up to "Below Water", drawn under water.
    under: GpuMesh,
    /// The water, and what it was made from: finding how far everything
    /// is from the shore takes long enough to notice on a big map, and
    /// most rebuilds (an object being dragged, say) leave the water alone.
    water: Option<WaterGpu>,
    /// The objects standing in the water, if any.
    standing: Option<Standing>,
    /// The shade paths throw, if any.
    path_shadows: Option<PathShadows>,
    /// Everything over the water.
    mesh: GpuMesh,
    /// Smoke, over all of that.
    smoke: Option<SmokeGpu>,
}

/// How a level's art is to be drawn, which decides how much of it is made.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Shown {
    /// The level being edited, with everything on it.
    Fully,
    /// The level below it: [`Renderer::draw_ground`], its water lying
    /// still, and [`Renderer::draw_over`].
    Faintly,
}

/// A cave's meshes, kept with the cave they were made from for the same
/// reason as the water: tracing its outline is slow, and rarely needed.
struct CaveArt {
    cave: mappie_doc::Cave,
    floor: SceneMesh,
    occluders: SceneMesh,
}

impl LevelArt {
    /// As many of `shades` as its own paths' shade was drawn into: any
    /// past those hold another level's, or an earlier frame's.
    fn own<'a, T>(&self, shades: &'a [T]) -> &'a [T] {
        let masks = self.path_shadows.as_ref().map_or(0, PathShadows::masks);
        &shades[..masks.min(shades.len())]
    }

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

/// Roofs, or levels above, for the lighting: filled in on the occluder
/// mask, and drawn into an [`OverheadMap`] with their heights.
struct Covering {
    mesh: GpuMesh,
    /// How high the highest of it is, in cells.
    top: f32,
    /// How high walls were, in cells, when it was made.
    wall_height: f32,
}

impl Covering {
    fn new(device: &wgpu::Device, made: mesh::Overhead, wall_height: f32) -> Self {
        Self {
            mesh: GpuMesh::new(device, made.mesh),
            top: made.top,
            wall_height,
        }
    }
}

/// The level below the one being edited, drawn faintly under it.
struct Below {
    /// Which level it is: its place in the map's list, and its id.
    level: (usize, i32),
    /// The drop shadows its art was built with, and where its sun threw
    /// them.
    shadows: (DropShadow, Option<Vec2>),
    art: LevelArt,
}

impl Below {
    /// What [`Below::shadows`] should be for `level` of `doc`.
    fn shadows_of(doc: &Document, level: &Level) -> (DropShadow, Option<Vec2>) {
        let shadow = doc.object_shadows;
        let sun = level.sun.enabled;
        let cast = sun.then(|| mesh::sun_shadow_offset(&shadow, &level.sun));
        (shadow, cast)
    }

    /// Whether the map's shadow settings or the level's sun, which it can
    /// share with the one being edited, have changed since it was built.
    fn is_stale(&self, doc: &Document) -> bool {
        let level = doc.levels.get(self.level.0);
        level.is_none_or(|l| self.shadows != Self::shadows_of(doc, l))
    }
}

struct Scene {
    /// The level being edited.
    art: LevelArt,
    /// What blocks light, for the lighting's occluder mask.
    occluders: GpuMesh,
    /// What covers the level itself; made when the sun or the sky first
    /// needs it after the level changes.
    roofs: Option<Covering>,
    /// What covers it on the levels above, likewise, or after they or
    /// their heights change. Editing this level leaves it alone.
    above: Option<(Vec<(i32, f32)>, Covering)>,
    /// The level below, if it's to be shown.
    below: Option<Below>,
    map_size: Vec2,
    cell_size: f32,
    grid_color: [f32; 4],
}

/// A texture the size of a picture, and what's drawn later reads it through.
type Mask = (wgpu::TextureView, wgpu::BindGroup);

/// What a level's art needs drawn before its picture can be, each into a
/// texture of its own the size of the picture. It's the same whether the
/// picture is the view or what light bounces off, so both make theirs and
/// fill them here ([`Masks::fit`], [`Renderer::draw_masks`]): something
/// new that has to be drawn first is added to this, and both have it.
#[derive(Default)]
struct Masks {
    /// How far everything is from the objects standing in the water. Made
    /// when there are some.
    standing: Option<Mask>,
    /// How dark paths' shade is, as many as are needed.
    path_shades: Vec<Mask>,
}

impl Masks {
    /// Makes those any of `arts` needs, `size` pixels each, and lets go of
    /// the rest: each is as big as the picture, and a map with none of it
    /// shouldn't keep what the last one needed.
    fn fit<'a>(
        &mut self,
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        size: UVec2,
        arts: impl Iterator<Item = &'a LevelArt>,
    ) {
        let make = |label, format| {
            let view = map_target(device, size, label, format);
            let group = over_view_group(device, layout, &view);
            (view, group)
        };
        let (mut stands, mut shades) = (false, 0);
        for art in arts {
            stands |= art.standing.is_some();
            shades = shades.max(art.path_shadows.as_ref().map_or(0, PathShadows::masks));
        }
        if !stands {
            self.standing = None;
        } else if self.standing.is_none() {
            self.standing = Some(make("standing in water", DISTANCE_FORMAT));
        }
        self.path_shades.truncate(shades);
        for _ in self.path_shades.len()..shades {
            self.path_shades.push(make("path shade", SHADE_FORMAT));
        }
    }

    /// What `art`'s water reads what stands in it through, if anything does.
    fn standing_in(&self, art: &LevelArt) -> Option<&wgpu::BindGroup> {
        let (_, group) = self.standing.as_ref().filter(|_| art.standing.is_some())?;
        Some(group)
    }
}

/// What the view is drawn into before it's finished onto the screen
/// ([`Renderer::blit`]).
struct Offscreen {
    size: UVec2,
    view: wgpu::TextureView,
    /// What glows there.
    glow: wgpu::TextureView,
    /// What's drawn under the level's water, and what glows there, for the
    /// water to show bent. Made when there's some.
    beneath: Option<[wgpu::TextureView; 2]>,
    masks: Masks,
    /// How much of it is smoke ([`SMOKE_FORMAT`]). Made when there's some.
    smoke: Option<wgpu::TextureView>,
}

impl Offscreen {
    fn new(device: &wgpu::Device, size: UVec2) -> Self {
        Self {
            size,
            view: map_target(device, size, "map offscreen", OFFSCREEN_FORMAT),
            glow: map_target(device, size, "map glow", GLOW_FORMAT),
            beneath: None,
            masks: Masks::default(),
            smoke: None,
        }
    }

    /// Makes what's only sometimes needed, if it is (`smoke`, `beneath`,
    /// and what `arts` need drawn first), and lets go of what isn't: each
    /// is as big as the view.
    fn fit<'a>(
        &mut self,
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        smoke: bool,
        beneath: bool,
        arts: impl Iterator<Item = &'a LevelArt>,
    ) {
        let size = self.size;
        let target = |label, format| map_target(device, size, label, format);
        if !smoke {
            self.smoke = None;
        } else if self.smoke.is_none() {
            self.smoke = Some(target("map smoke", SMOKE_FORMAT));
        }
        if !beneath {
            self.beneath = None;
        } else if self.beneath.is_none() {
            self.beneath = Some([
                target("under water", OFFSCREEN_FORMAT),
                target("glow under water", GLOW_FORMAT),
            ]);
        }
        self.masks.fit(device, layout, size, arts);
    }

    /// Starts drawing into the picture and its glow with `globals` bound:
    /// from `background` all over, or over what's there. `cover`, if there
    /// is one, is drawn into as well, from nothing.
    fn pass<'e>(
        &self,
        encoder: &'e mut wgpu::CommandEncoder,
        globals: &wgpu::BindGroup,
        label: &str,
        background: Option<wgpu::Color>,
        cover: Option<&wgpu::TextureView>,
    ) -> wgpu::RenderPass<'e> {
        let into = |view, color: Option<wgpu::Color>| {
            Some(wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: color.map_or(wgpu::LoadOp::Load, wgpu::LoadOp::Clear),
                    store: wgpu::StoreOp::Store,
                },
            })
        };
        let nothing = wgpu::Color::TRANSPARENT;
        let mut attachments = vec![
            into(&self.view, background),
            into(&self.glow, background.map(|_| nothing)),
        ];
        attachments.extend(cover.map(|view| into(view, Some(nothing))));
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some(label),
            color_attachments: &attachments,
            ..Default::default()
        });
        pass.set_bind_group(0, globals, &[]);
        pass
    }
}

pub struct Renderer {
    globals: wgpu::Buffer,
    globals_bind_group: wgpu::BindGroup,
    /// Globals for rendering the map over the lighting grid.
    bake_globals: wgpu::Buffer,
    bake_globals_bind_group: wgpu::BindGroup,
    sprite_pipeline: wgpu::RenderPipeline,
    /// Sprites, for paths with shade on their own art.
    shaded_path_pipeline: wgpu::RenderPipeline,
    /// Art in a custom colour.
    recolor_pipeline: wgpu::RenderPipeline,
    /// Pictures of what glows ([`TextureKind::Glow`]).
    glow_pipeline: wgpu::RenderPipeline,
    mask_pipeline: wgpu::RenderPipeline,
    covered_pipeline: wgpu::RenderPipeline,
    overhead_pipeline: wgpu::RenderPipeline,
    /// Fades what's been drawn, for the level below.
    ghost_pipeline: wgpu::RenderPipeline,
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
    /// For water the lighting hasn't been worked out for yet: no light.
    no_water_light: wgpu::TextureView,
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
    /// The level below's, apart so neither makes the other's read again.
    below_layers: LayerCache,
    baker: LightBaker,
    bloom: Bloom,
    /// Works out what drifting clouds cover around each spot.
    cloud_around: clouds::Around,
    /// How the lit map is finished: set by relighting, and by
    /// [`Renderer::set_look`] between.
    look: Look,
    /// The map's LUTs, for looks to pick from, set like `look`.
    luts: Luts,
    /// How water plays with light, set like `look`.
    water_effects: WaterEffects,
    /// Counts rebuilds of the level's geometry and of what's over it
    /// ([`Renderer::cover`]), so the lighting knows when what blocks light
    /// may have changed and keeps what it worked out from it until then.
    geometry_generation: u64,
    light: Option<LightMap>,
    scene: Option<Scene>,
    offscreen: Option<Offscreen>,
    /// What's drawn where there's nothing, sRGB-encoded.
    background: wgpu::Color,
    /// What's shown there instead, while a picture is drawn over one.
    backdrop: Option<Backdrop>,
    /// The lower levels, while they're shown as an export does.
    lower: Option<Lower>,
    defocus: Defocus,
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
                5 => Float32x4, 6 => Float32, 7 => Float32x4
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
        let shaded_path_pipeline = pipeline(
            device,
            "shaded path",
            &[&globals_layout, &textures.layout, &textures.layout],
            &sprite_shader,
            &vertex_layout,
            ("vs_main", "fs_path"),
            &MAP_TARGETS,
            premultiplied,
        );
        let recolor_pipeline = pipeline(
            device,
            "recolored",
            &[&globals_layout, &textures.layout, &textures.layout],
            &sprite_shader,
            &vertex_layout,
            ("vs_main", "fs_recolored"),
            &MAP_TARGETS,
            premultiplied,
        );
        let glow_pipeline = pipeline(
            device,
            "glow picture",
            &[&globals_layout, &textures.layout],
            &sprite_shader,
            &vertex_layout,
            ("vs_main", "fs_glow"),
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

        // Their undersides are negated, so the lowest wins too.
        let keep_both = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::One,
            operation: wgpu::BlendOperation::Max,
        };
        let overhead_pipeline = pipeline(
            device,
            "overhead",
            &[&globals_layout, &textures.layout],
            &sprite_shader,
            &vertex_layout,
            ("vs_main", "fs_overhead"),
            &[lighting::OVERHEAD_FORMAT],
            Some(wgpu::BlendState {
                color: keep_both,
                alpha: keep_both,
            }),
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
        let ghost_pipeline = pipeline(
            device,
            "level below",
            &[&globals_layout, &over_view_layout],
            &shader("ghost", include_str!("shaders/ghost.wgsl")),
            &[],
            ("vs_map", "fs_ghost"),
            &MAP_TARGETS,
            None,
        );
        let far = [water::f16_bits(NOWHERE)];
        let far = water::distance_texture(device, queue, UVec2::ONE, &far);
        let nothing_standing = over_view_group(device, &over_view_layout, &far);
        // A single texel of nothing.
        let no_water_light = water::distance_texture(device, queue, UVec2::ONE, &[0]);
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
                texture_entry(9),
                wgpu::BindGroupLayoutEntry {
                    binding: 10,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D3,
                        multisampled: false,
                    },
                    count: None,
                },
                texture_entry(11),
                texture_entry(12),
            ],
        });
        let blit_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("blit"),
            source: wgpu::ShaderSource::Wgsl(blit_source().into()),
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
            shaded_path_pipeline,
            recolor_pipeline,
            glow_pipeline,
            mask_pipeline,
            covered_pipeline,
            overhead_pipeline,
            ghost_pipeline,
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
            no_water_light,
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
            below_layers: LayerCache::default(),
            baker: LightBaker::new(device),
            bloom: Bloom::new(device),
            cloud_around: clouds::Around::new(device),
            look: Look::default(),
            luts: Luts::new(device),
            water_effects: WaterEffects::default(),
            geometry_generation: 0,
            light: None,
            scene: None,
            offscreen: None,
            background: BACKGROUND,
            backdrop: None,
            lower: None,
            defocus: Defocus::new(device),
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
        self.luts.clear();
        self.lower = None;
        self.textures.clear();
        self.outlines.clear();
        self.terrain_layers.clear();
        self.below_layers.clear();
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
        self.lower = None;
        let Some(level) = roofs::as_lit(doc, level_index) else {
            self.scene = None;
            self.light = None;
            return LoadReport::default();
        };
        let level = level.as_ref();

        let terrain_slots = terrain_slots(level).len();
        let mut layers = std::mem::take(&mut self.terrain_layers);
        let (terrain, mut failed) =
            self.load_terrain(device, queue, doc, level, assets, &mut layers);
        self.terrain_layers = layers;

        let grid = &doc.grid;
        let [r, g, b, a] = grid.color.to_f32();
        self.scene = Some(Scene {
            art: LevelArt::ground(device, terrain),
            occluders: GpuMesh::new(device, SceneMesh::default()),
            roofs: None,
            above: None,
            below: None,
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
        self.lower = None;
        match roofs::as_lit(doc, level_index) {
            Some(level) if self.scene.is_some() => {
                let failed = self.build_geometry(device, queue, doc, &level, assets).1;
                // The level below has the same drop shadows, and often the
                // same sun, built into its art.
                let below = self.scene.as_ref().and_then(|s| s.below.as_ref());
                if below.is_some_and(|b| b.is_stale(doc)) {
                    self.load_below(device, queue, doc, level_index, assets);
                }
                failed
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
        let mut layers = std::mem::take(&mut self.terrain_layers);
        let (terrain, failed) = self.load_terrain(device, queue, doc, level, assets, &mut layers);
        self.terrain_layers = layers;
        if let Some(scene) = &mut self.scene {
            scene.art.terrain = terrain;
        }
        failed
    }

    /// Loads the level below `doc`'s level `level_index`, the one that's
    /// loaded, so [`ViewOptions::show_below`] can show it; lets go of it if
    /// there's none, or if the loaded level's ground hides all of it.
    /// Loading another level lets go of it too. Call it again when which
    /// level is below may have changed, or the loaded level's ground has
    /// come or gone: it does nothing if what it has is still right.
    /// Returns textures that failed to load.
    pub fn load_below(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        doc: &Document,
        level_index: usize,
        assets: &AssetLibrary,
    ) -> Vec<(String, String)> {
        let found = levels::below(doc, level_index).and_then(|i| Some((i, doc.levels.get(i)?)));
        // Ground covers the whole map, so nothing under it can show.
        let hidden = self.scene.as_ref().is_none_or(|s| s.art.terrain.is_some());
        let (Some((index, level)), false) = (found, hidden) else {
            self.unload_below();
            return Vec::new();
        };
        let key = (index, level.id);
        let had = self.scene.as_mut().and_then(|s| s.below.take());
        let mut failed = Vec::new();
        let mut below = match had.filter(|b| b.level == key) {
            // Nothing changes a level while another is being edited (a
            // step undone on it loads it), so it's as it was.
            Some(below) if !below.is_stale(doc) => {
                if let Some(scene) = &mut self.scene {
                    scene.below = Some(below);
                }
                return failed;
            }
            // Its ground, cave and water are still right.
            Some(below) => below,
            None => {
                let mut layers = std::mem::take(&mut self.below_layers);
                let (terrain, lost) =
                    self.load_terrain(device, queue, doc, level, assets, &mut layers);
                self.below_layers = layers;
                failed = lost;
                Below {
                    level: key,
                    shadows: Below::shadows_of(doc, level),
                    art: LevelArt::ground(device, terrain),
                }
            }
        };
        below.shadows = Below::shadows_of(doc, level);
        let more = self.build_art(
            device,
            queue,
            doc,
            level,
            assets,
            &mut below.art,
            Shown::Faintly,
        );
        failed.extend(more.1);
        if let Some(scene) = &mut self.scene {
            scene.below = Some(below);
        }
        failed
    }

    /// Lets go of the level [`Renderer::load_below`] loaded, and of its
    /// ground's textures.
    pub fn unload_below(&mut self) {
        if let Some(scene) = &mut self.scene {
            scene.below = None;
        }
        self.below_layers.clear();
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

    /// Loads a level's terrain textures, keeping them in `cache`, and makes
    /// what draws it. Also returns textures that failed to load.
    fn load_terrain(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        doc: &Document,
        level: &Level,
        assets: &AssetLibrary,
        cache: &mut LayerCache,
    ) -> (Option<TerrainGpu>, Vec<(String, String)>) {
        let Some(terrain) = level.terrain.as_ref().filter(|t| t.enabled) else {
            return (None, Vec::new());
        };
        let (layers, failed) = cache.build(device, queue, assets, &terrain.slots);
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
        let (sprites, failed) = self.build_art(
            device,
            queue,
            doc,
            level,
            assets,
            &mut scene.art,
            Shown::Fully,
        );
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
        scene.roofs = None;
        self.scene = Some(scene);
        self.geometry_generation += 1;
        (sprites, failed)
    }

    /// Loads the textures `level`'s elements are drawn with and brings
    /// `art` up to date with them: everything but its terrain, which is
    /// [`Renderer::load_terrain`]'s. What's slow to make and hasn't
    /// changed since `art` was last built is kept. Returns the number of
    /// sprite textures and the ones that failed.
    #[allow(clippy::too_many_arguments)]
    fn build_art(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        doc: &Document,
        level: &Level,
        assets: &AssetLibrary,
        art: &mut LevelArt,
        shown: Shown,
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
        for (kind, paths) in [
            (TextureKind::Outline, path_shadows::textures(level)),
            (TextureKind::Depths, path_shadows::shaded_textures(level)),
            (TextureKind::Rest, recolored_textures(level, assets)),
            (TextureKind::Red, recolored_textures(level, assets)),
        ] {
            let paths: Vec<_> = paths
                .into_iter()
                .filter(|&p| self.textures.get(TextureKind::Color, p).is_some())
                .filter(|p| !p.starts_with(textures::BUILT_IN))
                .collect();
            self.textures.load_all(device, queue, assets, kind, paths);
        }

        let size = |p: &str| self.textures.size(TextureKind::Color, p);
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
        let eaves = |p: &str| self.textures.eaves(p);
        let recolors = |p: &str| assets.recolors(p);
        let (floors, over) = mesh::build_level_parts(level, cell, shadow, size, eaves, recolors);
        under.append(floors);
        art.under = GpuMesh::new(device, under);
        art.mesh = GpuMesh::new(device, over);
        art.path_shadows = PathShadows::new(device, &self.textures, level, cell);
        let water = level
            .water
            .as_ref()
            .filter(|w| w.area.fits(&doc.grid) && !w.is_empty());
        match water {
            None => art.water = None,
            Some(w) if art.water.as_ref().is_some_and(|a| a.is_of(w)) => {}
            Some(w) => {
                let sampler = self.textures.sampler(Wrap::Clamp);
                let (layout, last) = (&self.water_layout, art.water.take());
                art.water = Some(WaterGpu::new(device, queue, layout, sampler, w, last));
            }
        }
        // The level below is drawn without what plays on its water or
        // drifts over it, so neither is made for it. (The outlines are
        // also kept for one level at a time.)
        if shown == Shown::Faintly {
            art.standing = None;
            art.smoke = None;
            return (sprites.len(), failed);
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
        if let Some(blur) = options.lower_blur
            && self.backdrop.is_none()
        {
            let lit = options.show_lighting;
            self.backdrop = self.lower_backdrop(device, queue, camera, viewport_px, blur, lit);
            let options = ViewOptions {
                show_below: options.show_below && self.backdrop.is_none(),
                lower_blur: None,
                ..*options
            };
            self.render(device, queue, encoder, camera, viewport_px, &options);
            self.backdrop = None;
            return;
        }
        if self
            .offscreen
            .as_ref()
            .is_none_or(|o| o.size != viewport_px)
        {
            self.offscreen = Some(Offscreen::new(device, viewport_px));
        }
        let art = self.scene.as_ref().map(|s| &s.art);
        let below = self.scene.as_ref().and_then(|s| s.below.as_ref());
        let below = below.filter(|_| options.show_below).map(|b| &b.art);
        // Ground hides all of it.
        let below = below.filter(|_| art.is_none_or(|a| a.terrain.is_none()));
        let wet = art.is_some_and(|a| a.water.is_some());
        let smoky = art.is_some_and(|a| a.smoke.is_some());
        // The level below is faded through what water is bent through.
        self.offscreen.as_mut().unwrap().fit(
            device,
            &self.over_view_layout,
            smoky,
            wet || below.is_some(),
            art.into_iter().chain(below),
        );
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
        if options.show_lighting
            && let Some(light) = &mut self.light
            && let Some(d) = &mut light.drifting
            && d.around_at != Some(options.time)
        {
            let offset = d.sun.cloud_offset_at(options.time) * light.cell_size;
            self.cloud_around.run(
                device,
                encoder,
                &d.around,
                &light.grid,
                light.cell_size,
                &d.sun,
                offset,
                d.bounce_reach,
            );
            d.around_at = Some(options.time);
        }
        let light = self.light.as_ref().filter(|_| options.show_lighting);
        let bloom = light
            .and_then(|l| l.bloom.as_ref())
            .filter(|_| look.has_bloom())
            .map(|(_, view)| view);
        let backdrop = self.backdrop.as_ref();
        let lut = look.lut.and_then(|id| self.luts.get(id));
        // Drifting clouds, and how far they've moved, in world units.
        let drifting = light
            .and_then(|l| l.drifting.as_ref())
            .map(|d| (d, d.sun.cloud_offset_at(options.time) * globals.cell_size));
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
            layered: u32::from(below.is_some()),
            backed: u32::from(backdrop.is_some()),
            lut_strength: lut.map_or(0.0, |_| look.lut_strength.clamp(0.0, 1.0)),
            backdrop_from: backdrop.map_or([0.0; 2], |b| b.from),
            backdrop_span: backdrop.map_or([0.0; 2], |b| b.span),
            background: [self.background.r, self.background.g, self.background.b].map(|c| c as f32),
            clipped: u32::from(backdrop.is_some_and(|b| b.clipped)),
            clouds: drifting.map_or([0.0; 4], |(d, _)| {
                [
                    d.sun.cloud_threshold(),
                    d.sun.cloud_size.max(0.1) * globals.cell_size,
                    d.sun.cloud_gap_threshold(),
                    1.0,
                ]
            }),
            cloud_offset: drifting.map_or([0.0; 2], |(_, offset)| offset.into()),
            cloud_seed: drifting.map_or(0, |(d, _)| d.sun.cloud_seed),
            _pad: 0,
        };
        queue.write_buffer(&self.blit_params, 0, bytemuck::bytes_of(&params));
        let light_view = light.map_or(&self.textures.neutral.view, |l| &l.view);
        let neutral = &self.textures.neutral.view;
        let bloom_view = bloom.unwrap_or(neutral);
        let smoke_view = offscreen.smoke.as_ref().unwrap_or(neutral);
        let soft_view = light.and_then(|l| l.soft.as_ref()).unwrap_or(neutral);
        let bounced_view = light.map_or(neutral, |l| &l.bounced);
        let around_view = drifting.map_or(neutral, |(d, _)| &d.around);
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
                wgpu::BindGroupEntry {
                    binding: 9,
                    resource: wgpu::BindingResource::TextureView(
                        backdrop.map_or(neutral, |b| &b.view),
                    ),
                },
                wgpu::BindGroupEntry {
                    binding: 10,
                    resource: wgpu::BindingResource::TextureView(lut.unwrap_or(&self.luts.none)),
                },
                wgpu::BindGroupEntry {
                    binding: 11,
                    resource: wgpu::BindingResource::TextureView(bounced_view),
                },
                wgpu::BindGroupEntry {
                    binding: 12,
                    resource: wgpu::BindingResource::TextureView(around_view),
                },
            ],
        }));

        let globals = &self.globals_bind_group;
        let masks = &offscreen.masks;
        let mut background = self.background;
        if backdrop.is_some() {
            // The picture's alpha is then how much of it is the level's,
            // and the blit puts the backdrop behind it.
            background = wgpu::Color::TRANSPARENT;
        }
        let below = below.zip(offscreen.beneath.as_ref());
        if let Some((art, [beneath, _])) = below {
            self.draw_masks(encoder, globals, masks, art);
            let mut pass = offscreen.pass(encoder, globals, "level below", Some(background), None);
            self.draw_still(&mut pass, art, masks);
            drop(pass);
            copy(encoder, &offscreen.view, beneath);
            // From here on the picture's alpha is how much of it is the
            // level itself.
            background.a = 0.0;
        }
        if let Some(scene) = &self.scene {
            self.draw_masks(encoder, globals, masks, &scene.art);
        }
        let mut pass = offscreen.pass(encoder, globals, "map", Some(background), None);
        let Some(scene) = &self.scene else { return };
        if let Some((_, [beneath, _])) = below {
            pass.set_pipeline(&self.ghost_pipeline);
            let group = over_view_group(device, &self.over_view_layout, beneath);
            pass.set_bind_group(1, &group, &[]);
            pass.draw(0..6, 0..1);
        }
        self.draw_ground(&mut pass, &scene.art, masks);
        if let (Some(water), Some(beneath)) = (&scene.art.water, &offscreen.beneath) {
            // Water shows what's drawn so far bent, so it needs a copy.
            drop(pass);
            for (from, to) in [&offscreen.view, &offscreen.glow].into_iter().zip(beneath) {
                copy(encoder, from, to);
            }
            let light_size = light.map(|l| l.world_size);
            let effects = EffectParams::new(&self.water_effects, light_size, backdrop.is_some());
            queue.write_buffer(&self.effects_params, 0, bytemuck::bytes_of(&effects));
            let group = self.effects_group(device, beneath, light.and_then(|l| l.water.as_ref()));
            pass = offscreen.pass(encoder, globals, "map from the water up", None, None);
            let standing = masks.standing_in(&scene.art);
            pass.set_pipeline(&self.water_pipeline);
            pass.set_bind_group(1, &water.bind_group, &[]);
            pass.set_bind_group(2, standing.unwrap_or(&self.nothing_standing), &[]);
            pass.set_bind_group(3, &group, &[]);
            pass.draw(0..6, 0..1);
        }
        self.draw_over(&mut pass, &scene.art, masks);
        if let (Some(smoke), Some(cover)) = (&scene.art.smoke, &offscreen.smoke) {
            // A pass of its own, as it also draws how much of it there is.
            drop(pass);
            let mut over = offscreen.pass(encoder, globals, "smoke", None, Some(cover));
            over.set_pipeline(&self.smoke_pipeline);
            over.set_bind_group(1, &smoke.bind_group, &[]);
            over.draw(0..6, 0..1);
            drop(over);
            pass = offscreen.pass(encoder, globals, "grid", None, None);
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
        // Water painted since the map was last lit (a stroke lights it
        // only once it's done) has none of its own yet, and shouldn't
        // glint as if it had: grey here sparkles in a pitch-dark room.
        let none = &self.no_water_light;
        let [first, rest, slopes] = light.map_or([none; 3], |l| [&l.first, &l.rest, &l.slopes]);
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

    /// Draws what `art` needs drawn before its picture into `masks`
    /// ([`Masks::fit`] has made them), as `globals` see it.
    fn draw_masks(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        globals: &wgpu::BindGroup,
        masks: &Masks,
        art: &LevelArt,
    ) {
        fn pass_into<'e>(
            encoder: &'e mut wgpu::CommandEncoder,
            globals: &wgpu::BindGroup,
            view: &wgpu::TextureView,
            label: &str,
            from: wgpu::Color,
        ) -> wgpu::RenderPass<'e> {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some(label),
                color_attachments: &[Some(clear(view, from))],
                ..Default::default()
            });
            pass.set_bind_group(0, globals, &[]);
            pass
        }
        if let (Some(standing), Some((view, _))) = (&art.standing, &masks.standing) {
            let far = f64::from(NOWHERE);
            let nowhere = wgpu::Color {
                r: far,
                g: far,
                b: far,
                a: far,
            };
            let mut pass = pass_into(encoder, globals, view, "standing in water", nowhere);
            pass.set_pipeline(&self.standing_pipeline);
            standing.draw(&mut pass);
        }
        if let Some(shade) = &art.path_shadows {
            let own = masks.path_shades.iter().take(shade.masks());
            for (i, (view, _)) in own.enumerate() {
                let nothing = wgpu::Color::TRANSPARENT;
                let mut pass = pass_into(encoder, globals, view, "path shade", nothing);
                pass.set_pipeline(&self.path_shade_pipeline);
                shade.draw(&mut pass, i);
            }
        }
    }

    /// Draws a level as it is with no light playing on its water and no
    /// smoke over it: what light bounces off, and how the level below
    /// shows. The globals are bound and `masks` drawn
    /// ([`Renderer::draw_masks`]), as for the two it's made of.
    fn draw_still(&self, pass: &mut wgpu::RenderPass<'_>, art: &LevelArt, masks: &Masks) {
        self.draw_ground(pass, art, masks);
        if let Some(water) = &art.water {
            // What lies under it is bent by nothing.
            let standing = masks.standing_in(art);
            pass.set_pipeline(&self.water_bake_pipeline);
            pass.set_bind_group(1, &water.bind_group, &[]);
            pass.set_bind_group(2, standing.unwrap_or(&self.nothing_standing), &[]);
            pass.draw(0..6, 0..1);
        }
        self.draw_over(pass, art, masks);
    }

    /// Draws a level's ground and what else lies under its water.
    fn draw_ground(&self, pass: &mut wgpu::RenderPass<'_>, art: &LevelArt, masks: &Masks) {
        if let Some(terrain) = &art.terrain {
            pass.set_pipeline(&self.terrain_pipeline);
            pass.set_bind_group(1, &terrain.bind_group, &[]);
            pass.draw(0..6, 0..1);
        }
        pass.set_pipeline(&self.sprite_pipeline);
        self.draw_mesh(pass, &art.under, art.own(&masks.path_shades));
    }

    /// Draws what's over a level's water, all but its smoke, which lies
    /// over whatever else is drawn and isn't what light bounces off.
    fn draw_over(&self, pass: &mut wgpu::RenderPass<'_>, art: &LevelArt, masks: &Masks) {
        pass.set_pipeline(&self.sprite_pipeline);
        self.draw_mesh(pass, &art.mesh, art.own(&masks.path_shades));
    }

    /// Draws `mesh` with the current pipeline, which is the sprites' if
    /// there are any of paths' `shades`, or paths with shade on them, in it.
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
            // Some are drawn with a second texture beside their art, by a
            // pipeline of their own.
            let (art, second) = match batch.kind {
                TextureKind::ShadedPath => (
                    self.textures.get(TextureKind::Color, &batch.texture),
                    Some((
                        &self.shaded_path_pipeline,
                        self.textures.depths(&batch.texture),
                    )),
                ),
                TextureKind::Recolored => match self.textures.recolored(&batch.texture) {
                    Some([rest, red]) => (Some(rest), Some((&self.recolor_pipeline, red))),
                    None => (None, None),
                },
                kind => (self.textures.get(kind, &batch.texture), None),
            };
            if batch.kind == TextureKind::Glow {
                if let Some(art) = art {
                    pass.set_pipeline(&self.glow_pipeline);
                    pass.set_bind_group(1, art.bind_group(batch.wrap), &[]);
                    pass.draw_indexed(batch.indices.clone(), 0, 0..1);
                    pass.set_pipeline(&self.sprite_pipeline);
                }
                continue;
            }
            let Some(art) = art.or_else(|| {
                // A missing asset shows as the checker; its shadow is just skipped.
                (!matches!(batch.kind, TextureKind::Shadow(_))).then_some(&self.textures.missing)
            }) else {
                continue;
            };
            pass.set_bind_group(1, art.bind_group(batch.wrap), &[]);
            if let Some((pipeline, texture)) = second {
                pass.set_pipeline(pipeline);
                pass.set_bind_group(2, texture.bind_group(batch.wrap), &[]);
            }
            pass.draw_indexed(batch.indices.clone(), 0, 0..1);
            if second.is_some() {
                pass.set_pipeline(&self.sprite_pipeline);
            }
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
        let Some(level) = roofs::as_lit(doc, level_index).filter(|_| self.scene.is_some()) else {
            return;
        };
        let level = level.as_ref();
        self.look = level.look;
        self.luts.fit(device, queue, &doc.luts);
        self.water_effects = doc.water_effects;
        let outdoors = sun::needs_covered(level);
        if outdoors {
            self.cover(device, queue, doc, level_index, assets);
        }
        let settings = &doc.lighting;
        let Some(scene) = self.scene.as_ref().filter(|_| settings.enabled) else {
            return;
        };
        let grid = LightGrid::new(scene.map_size, doc.grid.cell_size, settings);
        let drawn_roofs = outdoors && has_drawn_roofs(level);
        let mut encoder = device.create_command_encoder(&Default::default());
        let seen = self.draw_for_light(device, queue, &mut encoder, &grid, outdoors, drawn_roofs);
        let read = |path: &str| assets.load_image(path).ok();
        let sources = Sources::of(level, settings);
        self.bake_light(device, queue, encoder, &read, &sources, grid, seen, covered);
    }

    /// Draws what the lighting reads of the loaded level over `grid`: its
    /// art, what blocks light, and, `outdoors`, what covers it
    /// ([`Renderer::cover`]), with its heights if it has `drawn_roofs` or
    /// anything's above it.
    fn draw_for_light(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        grid: &LightGrid,
        outdoors: bool,
        drawn_roofs: bool,
    ) -> Option<LightSees> {
        let scene = self.scene.as_ref()?;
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
                        | wgpu::TextureUsages::TEXTURE_BINDING
                        | wgpu::TextureUsages::COPY_SRC
                        | wgpu::TextureUsages::COPY_DST,
                    view_formats: &[],
                })
                .create_view(&Default::default())
        };
        // The level's own roofs come first, then what's above if anything is.
        let coverings: Vec<&Covering> = (scene.roofs.iter())
            .chain(scene.above.iter().map(|(_, c)| c).filter(|c| c.top > 0.0))
            .filter(|_| outdoors)
            .collect();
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
        let mut masks = Masks::default();
        let arts = std::iter::once(&scene.art);
        masks.fit(device, &self.over_view_layout, grid.size, arts);
        let globals = &self.bake_globals_bind_group;
        self.draw_masks(encoder, globals, &masks, &scene.art);
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("lighting albedo"),
                color_attachments: &[
                    Some(clear(&albedo, BACKGROUND)),
                    Some(clear(&glow, wgpu::Color::TRANSPARENT)),
                ],
                ..Default::default()
            });
            pass.set_bind_group(0, globals, &[]);
            self.draw_still(&mut pass, &scene.art, &masks);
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
            pass.set_pipeline(&self.covered_pipeline);
            for c in &coverings {
                self.draw_mesh(&mut pass, &c.mesh, &[]);
            }
        }
        // Rooms' own roofs are all as high as their walls, so without any
        // others the mask says enough.
        let has_heights = drawn_roofs || coverings.len() > 1;
        let overhead = has_heights.then(|| {
            let texture = OverheadMap::texture(device, grid);
            let top = texture.create_view(&wgpu::TextureViewDescriptor {
                mip_level_count: Some(1),
                ..Default::default()
            });
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("overhead"),
                color_attachments: &[Some(clear(&top, OverheadMap::NOTHING))],
                ..Default::default()
            });
            pass.set_bind_group(0, &self.bake_globals_bind_group, &[]);
            pass.set_pipeline(&self.overhead_pipeline);
            for c in &coverings {
                self.draw_mesh(&mut pass, &c.mesh, &[]);
            }
            drop(pass);
            let highest = coverings.iter().map(|c| c.top).fold(0.0, f32::max);
            OverheadMap {
                texture,
                top: highest * scene.cell_size / grid.texel,
            }
        });
        Some(LightSees {
            albedo,
            glow,
            mask,
            overhead,
        })
    }

    /// Lights the loaded level from `sources` and what `seen` has of it,
    /// and submits `encoder`.
    #[allow(clippy::too_many_arguments)]
    fn bake_light(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        mut encoder: wgpu::CommandEncoder,
        read: ReadCookie,
        sources: &Sources,
        grid: LightGrid,
        seen: Option<LightSees>,
        covered: bool,
    ) {
        let (Some(scene), Some(seen)) = (&self.scene, seen) else {
            return;
        };
        let shore = scene.art.water.as_ref();
        let Baked {
            light,
            bounced,
            water,
        } = self.baker.bake(
            device,
            queue,
            &mut encoder,
            read,
            &grid,
            scene.cell_size,
            sources,
            &seen.albedo,
            &seen.glow,
            &seen.mask,
            seen.overhead.as_ref(),
            shore.map(|w| (&w.shore, w.samples_per_cell)),
            covered,
            self.geometry_generation,
        );
        queue.submit([encoder.finish()]);
        self.light = Some(LightMap {
            view: light,
            world_size: grid.world_size(),
            grid,
            cell_size: scene.cell_size,
            albedo: seen.albedo,
            glow: seen.glow,
            bloom: None,
            soft: None,
            water,
            bounced,
            drifting: sources.sun.clouds_drift().then(|| Drifting {
                sun: sources.sun,
                bounce_reach: sources.settings.bounce_reach,
                around: clouds::Around::texture(device, &grid),
                around_at: None,
            }),
        });
    }

    /// Brings what covers the loaded level from the sky up to date.
    fn cover(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        doc: &Document,
        level_index: usize,
        assets: &AssetLibrary,
    ) {
        let Some(scene) = &mut self.scene else { return };
        let level = &doc.levels[level_index];
        let (grid, wall_height) = (&doc.grid, doc.lighting.wall_height);
        let texel = LightGrid::texel_for(scene.map_size);
        let is_new = |c: &Covering| c.wall_height == wall_height;
        // What's overhead is part of what blocks light, though not part of
        // the level's own geometry: a floor above can be raised, added or
        // taken away without it.
        if !scene.roofs.as_ref().is_some_and(is_new) {
            let made = mesh::build_roofs(level, grid, texel, wall_height);
            scene.roofs = Some(Covering::new(device, made, wall_height));
            self.geometry_generation += 1;
        }
        let above = levels::above(doc, level_index);
        let key: Vec<(i32, f32)> = std::iter::once(level_index)
            .chain(above.iter().copied())
            .map(|i| (doc.levels[i].id, doc.levels[i].elevation))
            .collect();
        if (scene.above.as_ref()).is_some_and(|(k, c)| *k == key && is_new(c)) {
            return;
        }
        let mut made = mesh::Overhead::default();
        for &i in &above {
            let higher = &doc.levels[i];
            let textures: BTreeSet<&str> = mesh::blocking_textures(higher).collect();
            // One that fails to load is taken as solid; it's reported when
            // its own level is shown.
            let _ = (self.textures).load_all(device, queue, assets, TextureKind::Color, textures);
            let size = |p: &str| self.textures.size(TextureKind::Color, p);
            let base = higher.elevation - level.elevation;
            mesh::build_level_above(&mut made, higher, base, grid, texel, wall_height, size);
        }
        scene.above = Some((key, Covering::new(device, made, wall_height)));
        self.geometry_generation += 1;
    }

    /// Finishes the lit map with `look` from the next frame on, e.g. while
    /// it's being edited; relighting takes the level's own.
    pub fn set_look(&mut self, look: &Look) {
        self.look = *look;
    }

    /// Takes up the map's LUTs as they are now, like
    /// [`Renderer::set_look`].
    pub fn set_luts(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, luts: &[Lut]) {
        self.luts.fit(device, queue, luts);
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

/// The blit's shader, with the clouds it lays over the light.
fn blit_source() -> String {
    let clouds = include_str!("shaders/clouds.wgsl");
    format!("{clouds}\n{}", include_str!("shaders/blit.wgsl"))
}

/// Drawing into `view`, starting from `color` all over.
fn clear(view: &wgpu::TextureView, color: wgpu::Color) -> wgpu::RenderPassColorAttachment<'_> {
    wgpu::RenderPassColorAttachment {
        view,
        depth_slice: None,
        resolve_target: None,
        ops: wgpu::Operations {
            load: wgpu::LoadOp::Clear(color),
            store: wgpu::StoreOp::Store,
        },
    }
}

/// Copies all of `from` to `to`, which is the same size.
fn copy(encoder: &mut wgpu::CommandEncoder, from: &wgpu::TextureView, to: &wgpu::TextureView) {
    encoder.copy_texture_to_texture(
        from.texture().as_image_copy(),
        to.texture().as_image_copy(),
        to.texture().size(),
    );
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

/// Whether any of `level`'s roofs are drawn by hand, at heights of their
/// own.
fn has_drawn_roofs(level: &Level) -> bool {
    (level.roofs.iter()).any(|r| r.kind == mappie_doc::RoofKind::Roof)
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

/// The textures `level` draws in custom colours.
fn recolored_textures<'a>(level: &'a Level, assets: &AssetLibrary) -> BTreeSet<&'a str> {
    let objects = level.objects.iter().filter(|o| o.custom_color.is_some());
    let patterns = level.patterns.iter().map(|p| p.texture.as_str());
    let floors = level.tiles.iter().map(|t| t.tileset.as_str());
    let surfaces = patterns.chain(floors).filter(|p| assets.recolors(p));
    (objects.map(|o| o.texture.as_str()))
        .chain(surfaces)
        .collect()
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
                "ghost",
                format!("{common}\n{}", include_str!("shaders/ghost.wgsl")),
            ),
            (
                "smoke",
                format!("{common}\n{}", include_str!("shaders/smoke.wgsl")),
            ),
            ("blit", super::blit_source()),
            ("clouds around", crate::clouds::around_source()),
            ("bloom", include_str!("shaders/bloom.wgsl").to_owned()),
            ("defocus", include_str!("shaders/defocus.wgsl").to_owned()),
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
