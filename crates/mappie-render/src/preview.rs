//! The lower levels as an export shows them ([`crate::backdrop`]), under
//! the level in the window: for choosing their blur by eye.
//!
//! They're kept loaded beside the level that's shown, and drawn and blurred
//! again on the graphics card whenever the view or the blur changes, so
//! both can be dragged. Only what's in view is drawn, as finely as the
//! blur lets it be seen. The export's own blur, on the processor, is the
//! one to match.

use glam::{IVec2, UVec2, Vec2};
use mappie_assets::AssetLibrary;
use mappie_doc::{Document, Look, levels};
use wgpu::util::DeviceExt;

use crate::backdrop::{BLUR_PIXELS, Backdrop, MAX_BLUR};
use crate::{
    Camera, GLOW_FORMAT, LightMap, Offscreen, Renderer, Scene, ViewOptions, clear, pipeline,
};

/// What blurred pictures are kept in: sRGB-encoded, as levels are blended.
const BLURRED_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
/// What they're kept in between the rows and the columns, as light.
const HALFWAY_FORMAT: wgpu::TextureFormat = GLOW_FORMAT;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Params {
    first: [i32; 2],
    last: [i32; 2],
    sigma: f32,
    reach: i32,
    encoded: u32,
    _pad: u32,
}

/// Blurs pictures (defocus.wgsl).
pub(crate) struct Defocus {
    layout: wgpu::BindGroupLayout,
    across: wgpu::RenderPipeline,
    down: wgpu::RenderPipeline,
}

impl Defocus {
    pub(crate) fn new(device: &wgpu::Device) -> Self {
        let entry = |binding, ty| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty,
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("defocus"),
            entries: &[
                entry(
                    0,
                    wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                ),
                entry(
                    1,
                    wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                ),
            ],
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("defocus"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/defocus.wgsl").into()),
        });
        let make = |entry, format| {
            pipeline(
                device,
                "defocus",
                &[&layout],
                &shader,
                &[],
                ("vs_main", entry),
                &[format],
                None,
            )
        };
        Self {
            across: make("fs_across", HALFWAY_FORMAT),
            down: make("fs_down", BLURRED_FORMAT),
            layout,
        }
    }

    /// Encodes what blurs `from`, and returns it blurred.
    fn run(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        from: &wgpu::TextureView,
        params: &Params,
    ) -> wgpu::TextureView {
        let uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("defocus"),
            contents: bytemuck::bytes_of(params),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let size = from.texture().size();
        let size = UVec2::new(size.width, size.height);
        let mut pass = |from: &wgpu::TextureView, pipeline, format| {
            let to = target(device, size, "defocus", format);
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("defocus"),
                layout: &self.layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(from),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: uniform.as_entire_binding(),
                    },
                ],
            });
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("defocus"),
                color_attachments: &[Some(clear(&to, wgpu::Color::BLACK))],
                ..Default::default()
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.draw(0..3, 0..1);
            drop(pass);
            to
        };
        let halfway = pass(from, &self.across, HALFWAY_FORMAT);
        pass(&halfway, &self.down, BLURRED_FORMAT)
    }
}

fn target(
    device: &wgpu::Device,
    size: UVec2,
    label: &str,
    format: wgpu::TextureFormat,
) -> wgpu::TextureView {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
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
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    texture.create_view(&Default::default())
}

/// What's loaded of one level, to change places with what's loaded of the
/// level that's shown while it's drawn.
struct Loaded {
    scene: Option<Scene>,
    light: Option<LightMap>,
    look: Look,
}

/// The lower levels, for [`ViewOptions::lower_blur`].
pub(crate) struct Lower {
    /// The level they're under.
    level: usize,
    /// From the lowest up.
    levels: Vec<Loaded>,
    offscreen: Option<Offscreen>,
    /// What was last made of them, and for what.
    made: Option<(View, Backdrop)>,
}

/// What a picture of the lower levels depends on besides them.
#[derive(Clone, Copy, PartialEq)]
struct View {
    camera: Camera,
    size: UVec2,
    blur: f32,
    lit: bool,
}

impl Renderer {
    /// Loads the levels seen under `doc`'s level `level`, the one that's
    /// loaded, for [`ViewOptions::lower_blur`] to show. Does nothing if
    /// they are already: they're taken not to change until that level does,
    /// which lets go of them.
    pub fn load_lower(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        doc: &Document,
        level: usize,
        assets: &AssetLibrary,
    ) {
        if self.lower.as_ref().is_some_and(|l| l.level == level) {
            return;
        }
        let mut lower = Lower {
            level,
            levels: Vec::new(),
            offscreen: None,
            made: None,
        };
        let seen = levels::seen_below(doc, level);
        if !seen.is_empty() {
            let mut shown = Loaded {
                scene: None,
                light: None,
                look: self.look,
            };
            self.swap(&mut shown);
            let layers = std::mem::take(&mut self.terrain_layers);
            let outlines = std::mem::take(&mut self.outlines);
            for i in seen {
                self.load_level(device, queue, doc, i, assets);
                lower.levels.push(Loaded {
                    scene: self.scene.take(),
                    light: self.light.take(),
                    look: self.look,
                });
            }
            self.terrain_layers = layers;
            self.outlines = outlines;
            self.swap(&mut shown);
            // What the lighting last worked out is of another level.
            self.geometry_generation += 1;
        }
        self.lower = Some(lower);
    }

    /// Lets go of what [`Renderer::load_lower`] loaded.
    pub fn unload_lower(&mut self) {
        self.lower = None;
    }

    /// Changes places between what's loaded and `other`.
    fn swap(&mut self, other: &mut Loaded) {
        std::mem::swap(&mut self.scene, &mut other.scene);
        std::mem::swap(&mut self.light, &mut other.light);
        std::mem::swap(&mut self.look, &mut other.look);
    }

    /// The lower levels as `camera` sees them, blurred by `blur` cells, to
    /// go behind a view of `size`. `None` if there aren't any loaded.
    pub(crate) fn lower_backdrop(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        camera: &Camera,
        size: UVec2,
        blur: f32,
        lit: bool,
    ) -> Option<Backdrop> {
        let mut lower = self.lower.take_if(|l| !l.levels.is_empty())?;
        let view = View {
            camera: *camera,
            size,
            blur,
            lit,
        };
        if lower.made.as_ref().is_none_or(|(v, _)| *v != view) {
            let made = self.draw_lower(device, queue, &mut lower, view);
            lower.made = Some((view, made));
        }
        let made = lower.made.as_ref().map(|(_, backdrop)| backdrop.clone());
        self.lower = Some(lower);
        made
    }

    /// Draws `lower` for [`Renderer::lower_backdrop`]. Each level is its own
    /// submission, as they're all drawn with the same buffers.
    fn draw_lower(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        lower: &mut Lower,
        view: View,
    ) -> Backdrop {
        let (map_size, cell) = (lower.levels.iter().find_map(|l| l.scene.as_ref()))
            .map_or((Vec2::ZERO, 256.0), |s| (s.map_size, s.cell_size));
        // As fine as `Renderer::picture` draws them.
        let blur = view.blur.clamp(0.0, MAX_BLUR) * cell * view.camera.zoom;
        let scale = (BLUR_PIXELS / blur).min(1.0);
        let sigma = blur * scale;
        // With as much around the view as is blurred into it.
        let reach = (sigma * 3.0).ceil();
        let most = device.limits().max_texture_dimension_2d;
        let seen = view.size.as_vec2() * scale;
        let around = reach * lower.levels.len() as f32;
        let zoom = view.camera.zoom * scale;
        // Where the view starts, in these pixels from the map's corner.
        // With fewer of them than the view's they're kept where they are on
        // the map, as an export's are, or edges would wobble as it's moved.
        let start = view.camera.center * zoom - seen * 0.5;
        let off = if scale < 1.0 {
            start - start.floor()
        } else {
            Vec2::ZERO
        };
        let size = ((seen + off).ceil() + 2.0 * around)
            .as_uvec2()
            .clamp(UVec2::ONE, UVec2::splat(most));
        let camera = Camera {
            center: (start - off - around + size.as_vec2() * 0.5) / zoom,
            zoom,
        };
        let options = ViewOptions {
            show_grid: false,
            show_lighting: view.lit,
            ..Default::default()
        };
        // The pixels whose middles are on the map, as far as there are any.
        let end = size.as_ivec2() - 1;
        let corner = |world| camera.world_to_screen(world, size.as_vec2());
        let first = (corner(Vec2::ZERO) - 0.5).ceil().as_ivec2();
        let last = (corner(map_size) - 0.5).floor().as_ivec2();
        let first = first.clamp(IVec2::ZERO, end);
        let params = Params {
            first: first.into(),
            last: last.clamp(first, end).into(),
            // Less than this changes nothing, and none can't be divided by.
            sigma: sigma.max(0.1),
            reach: reach as i32,
            encoded: u32::from(self.encode_srgb),
            _pad: 0,
        };

        let drawn = target(device, size, "lower level", self.target_format);
        let mut under = None;
        std::mem::swap(&mut self.offscreen, &mut lower.offscreen);
        for level in &mut lower.levels {
            self.swap(level);
            self.backdrop = under.take();
            let mut encoder = device.create_command_encoder(&Default::default());
            self.render(device, queue, &mut encoder, &camera, size, &options);
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("lower level"),
                    color_attachments: &[Some(clear(&drawn, wgpu::Color::BLACK))],
                    ..Default::default()
                });
                self.blit(&mut pass);
            }
            let blurred = self.defocus.run(device, &mut encoder, &drawn, &params);
            queue.submit([encoder.finish()]);
            under = Some(Backdrop {
                view: blurred,
                from: [0.0; 2],
                span: [1.0; 2],
                clipped: false,
            });
            self.swap(level);
        }
        self.backdrop = None;
        std::mem::swap(&mut self.offscreen, &mut lower.offscreen);

        Backdrop {
            view: under.expect("there's a level to draw").view,
            from: ((off + around) / size.as_vec2()).into(),
            span: (seen / size.as_vec2()).into(),
            clipped: true,
        }
    }
}
