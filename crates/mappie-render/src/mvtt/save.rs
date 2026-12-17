//! Making a file from a level.

use std::collections::BTreeMap;

use glam::{UVec2, Vec2};
use image::RgbaImage;
use mappie_assets::AssetLibrary;
use mappie_doc::mvtt::{
    self, Art, Blockers, File, Glow, Grid, LevelInfo, Light, Lighting, Line, Look, Lut, Map,
    Opening, OpeningArt, Patch, Picture, Side, Sky, Smoke, Stops, Sun, Texels, Water,
};
use mappie_doc::{
    BlockedSide, Blocks, Document, ElementId, Level, Portal, PortalKind, Transform, roofs,
};
use wgpu::util::DeviceExt;

use super::{bounds, names};
use crate::backdrop::{self, each_row};
use crate::headless::{TILE_SIZE, tiles};
use crate::lighting::{COOKIE_SIZE, LightGrid, MASK_FORMAT};
use crate::mesh::{self, HeightClasses, SceneMesh, WALL_LAYER};
use crate::standing::NOWHERE;
use crate::vtt::{self, MAX_WEBP_SIDE, PictureFormat, encode_picture};
use crate::water::{DISTANCE_FORMAT, from_f16};
use crate::{
    BACKGROUND, Camera, GpuMesh, LevelArt, Offscreen, Renderer, Shown, ViewOptions, clear,
    has_drawn_roofs, map_target,
};

// A light's shape goes in the file as the lighting has it.
const _: () = assert!(COOKIE_SIZE == mvtt::LIGHT_SHAPE);

/// How finely distances to what stands in the water are kept, in texels a
/// cell, and the longest side they can have.
const STANDING_PER_CELL: f32 = 32.0;
const STANDING_MAX: f32 = 8192.0;
/// The longest side of the small picture of the whole level.
const PREVIEW_SIDE: f32 = 512.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Options {
    pub pixels_per_cell: u32,
    /// Puts in what shows of the lower levels where this one is empty,
    /// blurred this many cells.
    pub below: Option<f32>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            pixels_per_cell: 140,
            below: None,
        }
    }
}

/// Which of a level's art to draw.
#[derive(Clone, Copy)]
struct Parts {
    /// What's under its water.
    ground: bool,
    /// What's over it.
    over: bool,
}

/// Colours (sRGB-encoded) and light given off, premultiplied, as the map's
/// pictures are drawn: half floats, four to a pixel.
struct Drawn {
    color: Vec<u8>,
    glow: Vec<u8>,
}

/// Four half floats of `data`, the `i`th four.
fn four(data: &[u8], i: usize) -> [f32; 4] {
    let at = &data[i * 8..i * 8 + 8];
    std::array::from_fn(|c| from_f16(u16::from_le_bytes([at[c * 2], at[c * 2 + 1]])))
}

/// A colour with `c`'s alpha taken out of it, as bytes.
fn straight(c: [f32; 4]) -> [u8; 4] {
    let a = c[3].clamp(0.0, 1.0);
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    if byte(a) == 0 {
        return [0; 4];
    }
    [byte(c[0] / a), byte(c[1] / a), byte(c[2] / a), byte(a)]
}

fn encoded(linear: f32) -> f32 {
    if linear <= 0.0031308 {
        linear * 12.92
    } else {
        1.055 * linear.powf(1.0 / 2.4) - 0.055
    }
}

/// A texture's texels on their way back from the graphics card.
struct Reading {
    buffer: wgpu::Buffer,
    row: usize,
    padded: usize,
}

impl Reading {
    /// Has `encoder` copy the first mip of `texture`, from its corner to
    /// `size`.
    fn start(
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        texture: &wgpu::Texture,
        size: UVec2,
    ) -> Self {
        let bytes = texture.format().block_copy_size(None).unwrap_or(4);
        let row = size.x * bytes;
        let padded = row.next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("readback"),
            size: u64::from(padded) * u64::from(size.y),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded),
                    rows_per_image: None,
                },
            },
            wgpu::Extent3d {
                width: size.x,
                height: size.y,
                depth_or_array_layers: 1,
            },
        );
        Self {
            buffer,
            row: row as usize,
            padded: padded as usize,
        }
    }
}

/// Submits `encoder` and waits for all of `readings`' texels, row by row
/// without gaps.
fn finish(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    encoder: wgpu::CommandEncoder,
    readings: &[Reading],
) -> Result<Vec<Vec<u8>>, String> {
    queue.submit([encoder.finish()]);
    for r in readings {
        // If it fails, so does getting what it mapped.
        r.buffer.map_async(wgpu::MapMode::Read, .., |_| {});
    }
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .map_err(|e| e.to_string())?;
    (readings.iter())
        .map(|r| {
            let data = r.buffer.get_mapped_range(..).map_err(|e| e.to_string())?;
            let rows = data.chunks_exact(r.padded);
            Ok(rows.flat_map(|row| &row[..r.row]).copied().collect())
        })
        .collect()
}

impl Renderer {
    /// `doc`'s level `level` as a file for a tabletop app that lights it
    /// itself. The level is loaded and lit as it was afterwards, but the one
    /// [`Renderer::load_below`] loaded isn't.
    pub fn save_mvtt(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        doc: &Document,
        level: usize,
        assets: &AssetLibrary,
        options: &Options,
    ) -> Result<File, String> {
        let file = self.make_mvtt(device, queue, doc, level, assets, options);
        // Even if that failed, as something else may be showing it.
        self.load_level(device, queue, doc, level, assets);
        let mut file = file?;

        let size = doc.grid.world_size();
        let zoom = PREVIEW_SIDE / size.max_element();
        let preview = self.picture(
            device,
            queue,
            &backdrop::Picture {
                doc,
                level,
                assets,
                camera: Camera {
                    center: size * 0.5,
                    zoom,
                },
                size: (size * zoom).round().as_uvec2().max(UVec2::ONE),
                options: ViewOptions {
                    show_grid: false,
                    ..Default::default()
                },
                tabletop: None,
                below: options.below,
            },
        )?;
        add_picture(&mut file.parts, names::PREVIEW, &preview)?;
        Ok(file)
    }

    fn make_mvtt(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        doc: &Document,
        index: usize,
        assets: &AssetLibrary,
        options: &Options,
    ) -> Result<File, String> {
        let level = roofs::as_lit(doc, index).ok_or("there's no such level")?;
        let level = level.as_ref();
        let grid = &doc.grid;
        let (cell, map) = (grid.cell_size, grid.world_size());
        let ppc = options.pixels_per_cell;
        let camera = Camera {
            center: map * 0.5,
            zoom: ppc as f32 / cell,
        };
        let size = UVec2::new(grid.width, grid.height) * ppc;
        let mut parts = BTreeMap::new();

        let below = self.lower_picture(
            device,
            queue,
            &backdrop::Picture {
                doc,
                level: index,
                assets,
                camera,
                size,
                options: ViewOptions {
                    show_grid: false,
                    ..Default::default()
                },
                tabletop: None,
                below: options.below,
            },
        )?;
        let below = below
            .map(|b| add_picture(&mut parts, names::BELOW, &b))
            .transpose()?;

        // The rest is drawn with every door open, and none of them drawn.
        let mut open = doc.clone();
        open.levels[index] = without_doors(level);
        // Missing art shows as a checker, as it does on the map.
        self.load_level(device, queue, &open, index, assets);

        let scale = strongest_glow(level);
        let (has_water, has_smoke, stands) = match &self.scene {
            Some(s) => (
                s.art.water.is_some(),
                s.art.smoke.is_some(),
                s.art.standing.is_some(),
            ),
            None => return Err("the level couldn't be loaded".into()),
        };
        let picture = |parts: &mut _, name, which| -> Result<Picture, String> {
            let (image, glow) = self.art_picture(device, queue, &camera, size, which, scale)?;
            let glow = match glow {
                None => None,
                Some(g) => Some(Glow {
                    picture: add_picture(parts, &format!("{name}-glow"), &g)?,
                    scale: mvtt::round(scale),
                }),
            };
            Ok(Picture {
                picture: add_picture(parts, name, &image)?,
                glow,
            })
        };
        let ground = Parts {
            ground: true,
            over: !has_water,
        };
        let ground = picture(&mut parts, names::GROUND, ground)?;
        let over = Parts {
            ground: false,
            over: true,
        };
        let over = has_water
            .then(|| picture(&mut parts, names::OVER, over))
            .transpose()?;

        let light_grid = LightGrid::new(map, cell, &doc.lighting);
        let (blockers, overhead) =
            self.blockers_and_overhead(device, queue, &open, index, assets, &light_grid, map)?;
        let per_cell = f64::from(cell) / f64::from(light_grid.texel);
        let texels = |name: &str, size: UVec2, texels_per_cell| Texels {
            data: name.to_owned(),
            size: size.into(),
            texels_per_cell,
        };
        let light_size = light_texels(map, light_grid.texel);

        let openings = self.openings(
            device,
            queue,
            doc,
            level,
            assets,
            &camera,
            size,
            &light_grid,
            &blockers,
            &mut parts,
        )?;

        let painted = |name, area: &mappie_doc::area::Mask| {
            let size = UVec2::new(area.width, area.height);
            let per_cell = f64::from(area.samples_per_cell);
            texels(name, size, per_cell)
        };
        let standing = match stands {
            false => None,
            true => {
                let per_cell = STANDING_PER_CELL.min(STANDING_MAX * cell / map.max_element());
                let (size, data) = self.standing_texels(device, queue, per_cell, map, cell)?;
                parts.insert(names::STANDING.to_owned(), data);
                let per_cell = f64::from(per_cell);
                Some(texels(names::STANDING, size, per_cell))
            }
        };
        let water = level.water.as_ref().filter(|_| has_water).map(|w| {
            let shore = floats(&crate::water::shore(w));
            parts.insert(names::SHORE.to_owned(), shore);
            let shore = painted(names::SHORE, &w.area);
            Water::of(w, &doc.water_effects, shore, standing)
        });
        let smoke = level.smoke.as_ref().filter(|_| has_smoke).map(|s| {
            let amounts = floats(&crate::smoke::painted(s));
            parts.insert(names::SMOKE.to_owned(), amounts);
            Smoke::of(s, painted(names::SMOKE, &s.area))
        });
        let look = &level.look;
        let lut = look.lut.and_then(|id| doc.lut(id)).map(|lut| {
            parts.insert(names::LUT.to_owned(), lut.cube.rgba());
            Lut {
                data: names::LUT.to_owned(),
                side: lut.cube.side(),
                strength: mvtt::round(look.lut_strength),
            }
        });
        let read = |path: &str| assets.load_image(path).ok();
        let mut lights = Vec::new();
        for (i, l) in level.lights.iter().enumerate() {
            let shape = self.baker.cookie(&l.texture, &read);
            debug_assert_eq!(shape.width(), COOKIE_SIZE);
            // Its red is all that's ever used.
            let shape = shape.pixels().map(|p| p[0]).collect();
            let shape = File::add(&mut parts, format!("lights/{i}.bin"), shape);
            lights.push(Light::of(l, &doc.lighting, cell, shape));
        }

        let wall_height = doc.lighting.wall_height;
        let classes = HeightClasses::of(level, wall_height);
        let heights = classes.low.iter().chain(&classes.tall);
        let blockers = Blockers {
            texels: {
                parts.insert(names::BLOCKERS.to_owned(), blockers);
                texels(names::BLOCKERS, light_size, per_cell)
            },
            heights: heights.map(|&h| f64::from(h)).collect(),
        };
        let overhead = overhead.map(|data| {
            parts.insert(names::OVERHEAD.to_owned(), data);
            texels(names::OVERHEAD, light_size, per_cell)
        });
        let byte = |v: f64| (v * 255.0).round() as u8;
        let map = Map {
            format: mvtt::FORMAT.to_owned(),
            version: mvtt::VERSION,
            made_with: format!("Mappie {}", env!("CARGO_PKG_VERSION")),
            level: LevelInfo {
                id: level.id,
                name: level.name.clone(),
                elevation: mvtt::round(level.elevation),
            },
            size: [grid.width, grid.height],
            pixels_per_cell: ppc,
            background: mappie_doc::Color::rgba(
                byte(BACKGROUND.r),
                byte(BACKGROUND.g),
                byte(BACKGROUND.b),
                255,
            ),
            grid: Grid { color: grid.color },
            art: Art {
                ground,
                over,
                below,
            },
            lighting: Lighting::of(&doc.lighting, cell),
            ambient: level.ambient_light,
            sun: Sun::of(&level.sun),
            sky: Sky::of(&level.sky),
            blockers,
            overhead,
            lines: self.lines(level, cell, map, wall_height),
            openings,
            lights,
            water,
            smoke,
            look: Look::of(look, lut),
        };
        Ok(File { map, parts })
    }

    /// What blocks sight on `level`, its loose ends closed.
    fn lines(&self, level: &Level, cell: f32, map: Vec2, wall_height: f32) -> Vec<Line> {
        let wanted = |_, blocks| blocks != Blocks::None;
        let found = vtt::blockers(level, cell, wanted, |p| self.vtt_sprite(p));
        let (mut pieces, about): (Vec<_>, Vec<_>) = (found.into_iter())
            .map(|b| (b.piece, (b.id, b.kind, b.blocks, b.side, b.height)))
            .unzip();
        let openings = (level.portals.iter()).filter_map(|p| vtt::opening(p, level, |_| true));
        let ends: Vec<Vec2> = openings.flat_map(|o| o.ends()).collect();
        vtt::seal(&mut pieces, &ends, map, cell);
        (pieces.into_iter().zip(about))
            .map(|(piece, (id, kind, blocks, side, height))| {
                let points = mesh::blocked_on_right(piece.points, side);
                let mut points: Vec<_> = points.iter().map(|&p| mvtt::cells(p, cell)).collect();
                points.dedup();
                Line {
                    id,
                    kind,
                    blocks: blocks.into(),
                    side: side_of(side),
                    height: mvtt::round(height.cells_with(wall_height)),
                    points,
                }
            })
            .filter(|l| l.points.len() >= 2)
            .collect()
    }

    /// Starts drawing `parts` of `art` as `camera` sees it, from nothing.
    fn draw_parts(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        art: &LevelArt,
        camera: &Camera,
        size: UVec2,
        parts: Parts,
    ) -> [Reading; 2] {
        let globals = self.globals_group(device, camera, size, false);
        let mut offscreen = Offscreen::new(device, size);
        let arts = std::iter::once(art);
        offscreen.fit(device, &self.over_view_layout, false, false, arts);
        self.draw_masks(encoder, &globals, &offscreen.masks, art);
        {
            let nothing = Some(wgpu::Color::TRANSPARENT);
            let mut pass = offscreen.pass(encoder, &globals, "art", nothing, None);
            if parts.ground {
                self.draw_ground(&mut pass, art, &offscreen.masks);
            }
            if parts.over {
                self.draw_over(&mut pass, art, &offscreen.masks);
            }
        }
        [&offscreen.view, &offscreen.glow]
            .map(|view| Reading::start(device, encoder, view.texture(), size))
    }

    /// Globals of their own for drawing as `camera` sees the map, so that
    /// several drawings can be submitted together.
    fn globals_group(
        &self,
        device: &wgpu::Device,
        camera: &Camera,
        size: UVec2,
        bake: bool,
    ) -> wgpu::BindGroup {
        let globals = self.globals_for(camera, size.as_vec2(), 0.0, bake);
        let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("globals"),
            contents: bytemuck::bytes_of(&globals),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("globals"),
            layout: &self.sprite_pipeline.get_bind_group_layout(0),
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: buffer.as_entire_binding(),
            }],
        })
    }

    /// The loaded level's art as a picture with straight alpha, and what
    /// glows in it as one whose colours stand for up to `scale`, if
    /// anything does.
    fn art_picture(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        camera: &Camera,
        size: UVec2,
        parts: Parts,
        scale: f32,
    ) -> Result<(RgbaImage, Option<RgbaImage>), String> {
        let scene = self.scene.as_ref().ok_or("no level is loaded")?;
        let mut color = RgbaImage::new(size.x, size.y);
        let mut glow = (scale > 0.0).then(|| RgbaImage::new(size.x, size.y));
        let side = device.limits().max_texture_dimension_2d.min(TILE_SIZE);
        for (corner, part) in tiles(size, side) {
            let middle = corner.as_vec2() + part.as_vec2() * 0.5 - size.as_vec2() * 0.5;
            let camera = Camera {
                center: camera.center + middle / camera.zoom,
                zoom: camera.zoom,
            };
            let mut encoder = device.create_command_encoder(&Default::default());
            let readings = self.draw_parts(device, &mut encoder, &scene.art, &camera, part, parts);
            let mut drawn = finish(device, queue, encoder, &readings)?.into_iter();
            let drawn = Drawn {
                color: drawn.next().unwrap_or_default(),
                glow: drawn.next().unwrap_or_default(),
            };
            fill(&mut color, corner, part, |i| {
                straight(four(&drawn.color, i))
            });
            if let Some(glow) = &mut glow {
                fill(glow, corner, part, |i| {
                    let [r, g, b, _] = four(&drawn.glow, i);
                    let byte =
                        |v: f32| (encoded((v / scale).clamp(0.0, 1.0)) * 255.0).round() as u8;
                    [byte(r), byte(g), byte(b), 255]
                });
            }
        }
        let glows = |g: &RgbaImage| g.pixels().any(|p| p.0 != [0, 0, 0, 255]);
        Ok((color, glow.filter(glows)))
    }

    /// The loaded level's occluder mask and, if there's more over it than
    /// the mask tells, how high that is, over the map.
    #[allow(clippy::too_many_arguments)]
    fn blockers_and_overhead(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        doc: &Document,
        index: usize,
        assets: &AssetLibrary,
        grid: &LightGrid,
        map: Vec2,
    ) -> Result<(Vec<u8>, Option<Vec<u8>>), String> {
        // Whether or not the sun shines now: an app may turn it on.
        self.cover(device, queue, doc, index, assets);
        let drawn_roofs = has_drawn_roofs(&doc.levels[index]);
        let mut encoder = device.create_command_encoder(&Default::default());
        let seen = self
            .draw_for_light(device, queue, &mut encoder, grid, true, drawn_roofs)
            .ok_or("no level is loaded")?;
        let size = light_texels(map, grid.texel);
        let mut readings = vec![Reading::start(
            device,
            &mut encoder,
            seen.mask.texture(),
            size,
        )];
        if let Some(o) = &seen.overhead {
            readings.push(Reading::start(device, &mut encoder, &o.texture, size));
        }
        let mut read = finish(device, queue, encoder, &readings)?.into_iter();
        let blockers = read.next().unwrap_or_default();
        let per_texel = grid.texel / doc.grid.cell_size;
        let overhead = read.next().map(|data| {
            let texels = data.len() / 8;
            let mut out = Vec::with_capacity(texels * 8);
            for i in 0..texels {
                let [underside, top, ..] = four(&data, i);
                let heights = match top > 0.0 {
                    true => [-underside * per_texel, top * per_texel],
                    false => [0.0; 2],
                };
                out.extend(heights.into_iter().flat_map(f32::to_le_bytes));
            }
            out
        });
        Ok((blockers, overhead))
    }

    /// How far everything is from what stands in the loaded level's water,
    /// `per_cell` texels to a cell.
    fn standing_texels(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        per_cell: f32,
        map: Vec2,
        cell: f32,
    ) -> Result<(UVec2, Vec<u8>), String> {
        let scene = self.scene.as_ref().ok_or("no level is loaded")?;
        let zoom = per_cell / cell;
        let size = (map * zoom).ceil().as_uvec2().max(UVec2::ONE);
        // The first texel starts at the map's corner, whatever the last does.
        let camera = Camera {
            center: size.as_vec2() * 0.5 / zoom,
            zoom,
        };
        let globals = self.globals_group(device, &camera, size, false);
        let view = map_target(device, size, "standing in water", DISTANCE_FORMAT);
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let far = f64::from(NOWHERE);
            let nowhere = wgpu::Color {
                r: far,
                g: far,
                b: far,
                a: far,
            };
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("standing in water"),
                color_attachments: &[Some(clear(&view, nowhere))],
                ..Default::default()
            });
            pass.set_bind_group(0, &globals, &[]);
            if let Some(standing) = &scene.art.standing {
                pass.set_pipeline(&self.standing_pipeline);
                standing.draw(&mut pass);
            }
        }
        let reading = Reading::start(device, &mut encoder, view.texture(), size);
        let read = finish(device, queue, encoder, &[reading])?;
        let halves = read.into_iter().next().unwrap_or_default();
        let halves: Vec<u16> = (halves.chunks_exact(2))
            .map(|b| u16::from_le_bytes([b[0], b[1]]))
            .collect();
        Ok((size, floats(&halves)))
    }

    /// `level`'s doors and windows, as they are on the map. `blockers` are
    /// the level's with all of them open. Parts they need go in `parts`.
    #[allow(clippy::too_many_arguments)]
    fn openings(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        doc: &Document,
        level: &Level,
        assets: &AssetLibrary,
        camera: &Camera,
        picture: UVec2,
        grid: &LightGrid,
        blockers: &[u8],
        parts: &mut BTreeMap<String, Vec<u8>>,
    ) -> Result<Vec<Opening>, String> {
        let cell = doc.grid.cell_size;
        // What lies over doors goes over their pictures too.
        let higher = above_doors(level);
        let mut above = None;
        if !(higher.patterns.is_empty() && higher.paths.is_empty() && higher.objects.is_empty()) {
            let mut art = LevelArt::ground(device, None);
            let shown = Shown::Faintly;
            self.build_art(device, queue, doc, &higher, assets, &mut art, shown);
            above = Some(art);
        }

        let mut encoder = device.create_command_encoder(&Default::default());
        let mut readings = Vec::new();
        let light_size = light_texels(doc.grid.world_size(), grid.texel);
        let everything = Parts {
            ground: true,
            over: true,
        };
        let mut made = Vec::new();
        for p in level.portals.iter().filter(|p| is_opening(p)) {
            let Some(opening) = vtt::opening(p, level, |_| true) else {
                continue;
            };
            let wall = p
                .wall
                .and_then(|at| level.walls.iter().find(|w| w.id == at.wall));
            let (blocks, side) = match wall {
                Some(w) => (w.blocks, w.blocked_side),
                None => (Blocks::LightAndVision, BlockedSide::Both),
            };
            let mut mesh = SceneMesh::default();
            mesh::portal(&mut mesh, p, self.sprite_size(&p.texture));
            let drawn = bounds(mesh.vertices.iter().map(|v| v.pos.into()));
            let ends = opening.ends();

            let art =
                drawn.and_then(|(lo, hi)| within(lo * camera.zoom, hi * camera.zoom, picture));
            if let Some((at, size)) = art {
                let art = LevelArt {
                    mesh: GpuMesh::new(device, mesh),
                    ..LevelArt::ground(device, None)
                };
                let camera = Camera {
                    center: (at.as_vec2() + size.as_vec2() * 0.5) / camera.zoom,
                    zoom: camera.zoom,
                };
                for art in std::iter::once(&art).chain(&above) {
                    let [color, _] =
                        self.draw_parts(device, &mut encoder, art, &camera, size, everything);
                    readings.push(color);
                }
            }

            let mut shape = None;
            if blocks.light() && !side.one_way() {
                let thick = wall.map_or(0.0, |w| self.sprite_size(&w.texture).y);
                let reach = Vec2::splat(thick * 0.5);
                let points = (ends.iter().flat_map(|&e| [e - reach, e + reach]))
                    .chain(drawn.into_iter().flat_map(|(lo, hi)| [lo, hi]));
                shape = bounds(points).and_then(|(lo, hi)| {
                    within(lo / grid.texel - 1.0, hi / grid.texel + 1.0, light_size)
                });
            }
            if let Some((at, size)) = shape {
                let mask = self.mask_when_closed(device, &mut encoder, level, p, grid, at, size);
                readings.push(Reading::start(device, &mut encoder, &mask, size));
            }
            made.push((p, blocks, side, ends, art, shape));
        }

        let mut read = finish(device, queue, encoder, &readings)?.into_iter();
        let mut out = Vec::new();
        for (p, blocks, side, ends, art, shape) in made {
            let art = match art {
                None => None,
                Some((at, size)) => {
                    let door = read.next().unwrap_or_default();
                    let over = above.as_ref().and_then(|_| read.next());
                    let name = format!("doors/{}", p.id);
                    let image = door_picture(size, &door, over.as_deref());
                    let in_cells = |v: UVec2| {
                        let ppc = f64::from(camera.zoom) * f64::from(cell);
                        v.to_array()
                            .map(|v| mappie_doc::vtt::round(f64::from(v) / ppc))
                    };
                    Some(OpeningArt {
                        picture: add_picture(parts, &name, &image)?,
                        at: in_cells(at),
                        size: in_cells(size),
                    })
                }
            };
            let shape = shape.and_then(|(at, size)| {
                let closed = read.next().unwrap_or_default();
                let (at, size, data) = added(&closed, at, size, blockers, light_size)?;
                Some(Patch {
                    data: File::add(parts, format!("shapes/{}.bin", p.id), data),
                    at: at.into(),
                    size: size.into(),
                })
            });
            let ends = mesh::blocked_on_right(ends.to_vec(), side);
            out.push(Opening {
                id: p.id,
                kind: p.kind(),
                closed: p.closed,
                secret: false,
                blocks: Stops::from(blocks),
                side: side_of(side),
                ends: [ends[0], ends[1]].map(|e| mvtt::cells(e, cell)),
                shape,
                art,
            });
        }
        Ok(out)
    }

    fn sprite_size(&self, path: &str) -> Vec2 {
        let size = self.sprite(path).map_or(mesh::MISSING_SIZE, |t| t.size);
        size.as_vec2()
    }

    /// Draws the occluder mask around `p`, as it is with `p` closed and
    /// `level`'s other doors open: `size` texels from `at`.
    #[allow(clippy::too_many_arguments)]
    fn mask_when_closed(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        level: &Level,
        p: &Portal,
        grid: &LightGrid,
        at: UVec2,
        size: UVec2,
    ) -> wgpu::Texture {
        let its_wall = |id: ElementId| p.wall.is_some_and(|at| at.wall == id);
        let alone = Level {
            walls: (level.walls.iter())
                .filter(|w| its_wall(w.id))
                .cloned()
                .collect(),
            portals: (level.portals.iter())
                .filter(|q| q.id == p.id || q.wall.is_some_and(|at| its_wall(at.wall)))
                .cloned()
                .map(|q| Portal {
                    closed: q.id == p.id,
                    ..q
                })
                .collect(),
            ..Default::default()
        };
        let solid_rows = |path: &str| self.sprite(path)?.alpha.as_ref()?.solid_rows();
        let texture_size = |path: &str| self.sprite(path).map(|t| t.size);
        let mesh = mesh::build_occluders(&alone, grid.texel, texture_size, solid_rows);
        let mesh = GpuMesh::new(device, mesh);
        let camera = Camera {
            center: (at.as_vec2() + size.as_vec2() * 0.5) * grid.texel,
            zoom: 1.0 / grid.texel,
        };
        let globals = self.globals_group(device, &camera, size, true);
        let view = map_target(device, size, "closed door", MASK_FORMAT);
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("closed door"),
            color_attachments: &[Some(clear(&view, wgpu::Color::TRANSPARENT))],
            ..Default::default()
        });
        pass.set_bind_group(0, &globals, &[]);
        pass.set_pipeline(&self.mask_pipeline);
        self.draw_mesh(&mut pass, &mesh, &[]);
        drop(pass);
        view.texture().clone()
    }
}

/// Whether `p` is written as something that opens and closes. An open
/// archway is only part of the art.
fn is_opening(p: &Portal) -> bool {
    p.closed || p.kind() != PortalKind::Archway
}

/// `level` with every door open and taken out of the art. Walls still have
/// gaps for them.
fn without_doors(level: &Level) -> Level {
    let mut level = level.clone();
    for p in level.portals.iter_mut().filter(|p| is_opening(p)) {
        p.closed = false;
        // Drawn this small it covers no pixel.
        p.transform = Transform {
            scale: Vec2::ZERO,
            ..p.transform
        };
    }
    level
}

/// What of `level` is drawn over its doors.
fn above_doors(level: &Level) -> Level {
    let over = |layer: i32| layer > WALL_LAYER;
    let (patterns, paths) = (level.patterns.iter(), level.paths.iter());
    Level {
        patterns: patterns.filter(|p| over(p.layer)).cloned().collect(),
        paths: paths.filter(|p| over(p.layer)).cloned().collect(),
        objects: (level.objects.iter())
            .filter(|o| over(o.layer))
            .cloned()
            .collect(),
        sun: level.sun,
        ..Default::default()
    }
}

fn side_of(side: BlockedSide) -> Side {
    if side.one_way() {
        Side::Right
    } else {
        Side::Both
    }
}

/// How brightly the strongest of `level`'s glows glows; 0 if none do.
fn strongest_glow(level: &Level) -> f32 {
    let glows = (level.terrain.iter())
        .filter(|t| t.enabled)
        .flat_map(|t| t.glow.values())
        .chain(level.patterns.iter().filter_map(|p| p.glow.as_ref()))
        .chain(level.paths.iter().filter_map(|p| p.glow.as_ref()))
        .chain(level.objects.iter().filter_map(|o| o.glow.as_ref()));
    glows
        .map(|g| g.strength.clamp(0.0, mappie_doc::Glow::MAX_STRENGTH))
        .fold(0.0, f32::max)
}

/// How many lighting texels of `texel` world units there are over `map`.
fn light_texels(map: Vec2, texel: f32) -> UVec2 {
    (map / texel).ceil().as_uvec2().max(UVec2::ONE)
}

/// The whole pixels from `lo` to `hi` that are on a picture of `size`: the
/// first, and how many. `None` if there are none.
fn within(lo: Vec2, hi: Vec2, size: UVec2) -> Option<(UVec2, UVec2)> {
    let lo = lo.floor().max(Vec2::ZERO).as_uvec2();
    let hi = hi.ceil().max(Vec2::ZERO).as_uvec2().min(size);
    hi.cmpgt(lo).all().then(|| (lo, hi - lo))
}

/// What closing a door adds: the mask with it `closed` (`size` texels from
/// `at`), less what's in `open`, which is `whole` texels, and cut down to
/// what's left. `None` if that's nothing.
fn added(
    closed: &[u8],
    at: UVec2,
    size: UVec2,
    open: &[u8],
    whole: UVec2,
) -> Option<(UVec2, UVec2, Vec<u8>)> {
    let red = |data: &[u8], p: UVec2, width: u32| data[((p.y * width + p.x) * 4) as usize] > 127;
    let new = |p: UVec2| red(closed, p, size.x) && !red(open, at + p, whole.x);
    let texels = (0..size.y).flat_map(|y| (0..size.x).map(move |x| UVec2::new(x, y)));
    let (lo, hi) = (texels.filter(|&p| new(p))).fold(None, |b: Option<(UVec2, UVec2)>, p| {
        let (lo, hi) = b.unwrap_or((p, p));
        Some((lo.min(p), hi.max(p)))
    })?;
    let part = hi - lo + 1;
    let data = (0..part.y)
        .flat_map(|y| (0..part.x).map(move |x| lo + UVec2::new(x, y)))
        .map(|p| if new(p) { 255 } else { 0 })
        .collect();
    Some((at + lo, part, data))
}

/// A door's picture from how it's drawn, with what's `over` it, if
/// anything, drawn on it too, only as far as the door goes.
fn door_picture(size: UVec2, door: &[u8], over: Option<&[u8]>) -> RgbaImage {
    let mut image = RgbaImage::new(size.x, size.y);
    fill(&mut image, UVec2::ZERO, size, |i| {
        let mut c = four(door, i);
        if let Some(over) = over {
            let o = four(over, i);
            for k in 0..3 {
                c[k] = c[k] * (1.0 - o[3]) + o[k] * c[3];
            }
        }
        straight(c)
    });
    image
}

/// Sets the pixels of `image` in the `part` at `corner` to `color` of each
/// one's number, in rows.
fn fill(
    image: &mut RgbaImage,
    corner: UVec2,
    part: UVec2,
    color: impl Fn(usize) -> [u8; 4] + Sync,
) {
    let (left, width) = (corner.x as usize, part.x as usize);
    let rows = corner.y as usize..(corner.y + part.y) as usize;
    each_row(image, |y, row| {
        if !rows.contains(&y) {
            return;
        }
        let first = (y - rows.start) * width;
        let pixels = row[left * 4..(left + width) * 4].chunks_exact_mut(4);
        for (x, pixel) in pixels.enumerate() {
            pixel.copy_from_slice(&color(first + x));
        }
    });
}

/// Half floats as the file has them: 32-bit floats.
fn floats(halves: &[u16]) -> Vec<u8> {
    (halves.iter())
        .flat_map(|&h| from_f16(h).to_le_bytes())
        .collect()
}

/// Adds `image` as `name`, with the ending for what it's saved as: WebP, or
/// PNG if it's too big for that. Returns its name.
fn add_picture(
    parts: &mut BTreeMap<String, Vec<u8>>,
    name: &str,
    image: &RgbaImage,
) -> Result<String, String> {
    let (format, ending) = match image.width().max(image.height()) > MAX_WEBP_SIDE {
        false => (PictureFormat::WebP, "webp"),
        true => (PictureFormat::Png, "png"),
    };
    let data = encode_picture(image, format)?;
    Ok(File::add(parts, format!("{name}.{ending}"), data))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::water::f16_bits;

    #[test]
    fn a_colour_loses_its_alpha() {
        assert_eq!(straight([0.25, 0.5, 0.0, 0.5]), [128, 255, 0, 128]);
        assert_eq!(straight([0.0; 4]), [0; 4]);
        // Too faint to see, so it has no colour either.
        assert_eq!(straight([0.001, 0.001, 0.001, 0.001]), [0; 4]);
        assert_eq!(straight([1.5, 1.0, 1.0, 1.0]), [255; 4]);
    }

    #[test]
    fn pixels_are_kept_on_the_picture() {
        let size = UVec2::new(10, 10);
        let of = |lo: [f32; 2], hi: [f32; 2]| within(lo.into(), hi.into(), size);
        let part = |x, y, w, h| Some((UVec2::new(x, y), UVec2::new(w, h)));
        assert_eq!(of([1.5, 2.0], [3.1, 4.0]), part(1, 2, 3, 2));
        assert_eq!(of([-5.0, 8.0], [2.0, 99.0]), part(0, 8, 2, 2));
        assert_eq!(of([-5.0, 1.0], [-1.0, 2.0]), None);
        assert_eq!(of([12.0, 1.0], [15.0, 2.0]), None);
    }

    #[test]
    fn a_door_adds_only_what_was_open() {
        let mask = |rows: &[&str]| -> Vec<u8> {
            let texels = rows.iter().flat_map(|r| r.bytes());
            texels
                .flat_map(|t| [if t == b'#' { 255 } else { 0 }, 0, 0, 255])
                .collect()
        };
        let open = mask(&["......", "##..##", "......"]);
        let closed = mask(&["####", "...."]);
        let (at, size) = (UVec2::new(1, 1), UVec2::new(4, 2));
        let whole = UVec2::new(6, 3);
        let (at, size, data) = added(&closed, at, size, &open, whole).unwrap();
        assert_eq!((at, size), (UVec2::new(2, 1), UVec2::new(2, 1)));
        assert_eq!(data, [255, 255]);
        let shut = mask(&["......", "######", "......"]);
        let (at, size) = (UVec2::new(1, 1), UVec2::new(4, 2));
        assert!(added(&closed, at, size, &shut, whole).is_none());
    }

    #[test]
    fn what_lies_over_a_door_shows_only_on_it() {
        let halves = |c: [f32; 4]| -> Vec<u8> {
            c.into_iter()
                .flat_map(|v| f16_bits(v).to_le_bytes())
                .collect()
        };
        let door = [halves([0.0, 0.0, 1.0, 1.0]), halves([0.0; 4])].concat();
        let over = halves([0.5, 0.0, 0.0, 0.5]).repeat(2);
        let picture = door_picture(UVec2::new(2, 1), &door, Some(&over));
        assert_eq!(picture.get_pixel(0, 0).0, [128, 0, 128, 255]);
        assert_eq!(picture.get_pixel(1, 0).0, [0; 4]);
    }
}
