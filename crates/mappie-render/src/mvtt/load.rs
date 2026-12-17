//! Drawing a level from nothing but a file.

use glam::{UVec2, Vec2};
use image::RgbaImage;
use mappie_doc::lut::Cube;
use mappie_doc::mvtt::{self, Error, File, OpeningArt, Side, Stops, TexelFormat, Texels, layout};
use mappie_doc::{Color, Transform};

use crate::lighting::{COOKIE_SIZE, LightGrid, OverheadMap, Sources};
use crate::mesh::{HeightClasses, SceneMesh};
use crate::smoke::SmokeGpu;
use crate::standing::Standing;
use crate::textures::{TextureKind, Wrap};
use crate::water::{WaterGpu, distance_texture, f16_bits};
use crate::{
    Camera, GLOW_FORMAT, GpuMesh, LevelArt, LightSees, Masks, Renderer, Scene, ViewOptions, clear,
    lighting, map_target,
};

/// World units to a cell. Any would do; this is Mappie's own.
const CELL: f32 = 256.0;
/// The file's LUT, when it's the map's only one.
const LUT: u64 = 1;
/// Lines whose ends are this close, in world units, are one.
const JOINED: f32 = 0.5;

impl Renderer {
    /// Loads and lights the level in `file`, with the doors closed that it
    /// says are, instead of the one that's loaded. Returns the picture to
    /// show behind it, if there is one.
    pub fn load_mvtt(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        file: &File,
    ) -> Result<Option<RgbaImage>, Error> {
        self.unload();
        let map = &file.map;
        let size = Vec2::new(map.size[0] as f32, map.size[1] as f32);
        let world = size * CELL;

        let mut under = SceneMesh::default();
        let mut mesh = SceneMesh::default();
        for (art, to) in std::iter::once((&map.art.ground, &mut under))
            .chain(map.art.over.as_ref().map(|o| (o, &mut mesh)))
        {
            let whole = (Vec2::ZERO, world);
            let image = picture(file, &art.picture)?;
            self.lay(
                device,
                queue,
                to,
                TextureKind::Color,
                &art.picture,
                image,
                whole,
            );
            if let Some(glow) = &art.glow {
                let image = picture(file, &glow.picture)?;
                let first = to.vertices.len();
                self.lay(
                    device,
                    queue,
                    to,
                    TextureKind::Glow,
                    &glow.picture,
                    image,
                    whole,
                );
                for v in &mut to.vertices[first..] {
                    v.glow[3] = glow.scale as f32;
                }
            }
        }
        for OpeningArt {
            picture: name,
            at,
            size,
        } in (map.openings.iter()).filter_map(|o| o.art.as_ref())
        {
            let [at, size] = [at, size].map(|p| Vec2::from(p.map(|v| v as f32)) * CELL);
            let image = picture(file, name)?;
            let kind = TextureKind::Color;
            self.lay(device, queue, &mut mesh, kind, name, image, (at, size));
        }

        let mut art = LevelArt {
            under: GpuMesh::new(device, under),
            mesh: GpuMesh::new(device, mesh),
            ..LevelArt::ground(device, None)
        };
        self.water_effects = Default::default();
        let sampler = self.textures.sampler(Wrap::Clamp);
        if let Some(w) = &map.water {
            let (water, effects) = w.settings();
            self.water_effects = effects;
            let shore = floats(device, queue, file, &w.shore, layout::SHORE)?;
            let per_cell = w.shore.texels_per_cell.round().max(1.0) as u32;
            let layout = &self.water_layout;
            art.water = Some(WaterGpu::with_shore(
                device, layout, sampler, &water, shore, per_cell,
            ));
            if let Some(s) = &w.standing {
                let distances = floats(device, queue, file, s, layout::STANDING)?;
                let covers = Vec2::new(s.size[0] as f32, s.size[1] as f32);
                let covers = covers * CELL / s.texels_per_cell as f32;
                let standing = Standing::from_map(device, &self.textures, &distances, covers, CELL);
                art.standing = Some(standing);
            }
        }
        if let Some(s) = &map.smoke {
            let painted = floats(device, queue, file, &s.painted, layout::SMOKE)?;
            let layout = &self.water_layout;
            let smoke = SmokeGpu::with_painted(device, layout, sampler, &s.settings(), painted);
            art.smoke = Some(smoke);
        }
        self.scene = Some(Scene {
            art,
            occluders: GpuMesh::new(device, SceneMesh::default()),
            roofs: None,
            above: None,
            below: None,
            map_size: world,
            cell_size: CELL,
            grid_color: map.grid.color.to_f32(),
        });
        self.geometry_generation += 1;

        self.look = map.look.settings(LUT);
        let lut = match &map.look.lut {
            None => None,
            Some(l) => {
                let wrong = || Error::Length(l.data.clone());
                let cube = Cube::from_rgba(l.side, file.part(&l.data)?).ok_or_else(wrong)?;
                Some(mappie_doc::Lut {
                    id: LUT,
                    name: l.data.clone(),
                    cube,
                })
            }
        };
        self.luts.fit(device, queue, lut.as_slice());

        if map.lighting.enabled {
            self.light_mvtt(device, queue, file, world)?;
        }
        map.art.below.as_ref().map(|b| picture(file, b)).transpose()
    }

    /// Puts `image` in `mesh`, from a corner and of a size in world units,
    /// keeping it as `name`.
    #[allow(clippy::too_many_arguments)]
    fn lay(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        mesh: &mut SceneMesh,
        kind: TextureKind,
        name: &str,
        image: RgbaImage,
        (corner, size): (Vec2, Vec2),
    ) {
        if self.textures.get(kind, name).is_none() {
            self.textures.insert(device, queue, kind, name, image);
        }
        let middle = Transform {
            position: corner + size * 0.5,
            ..Default::default()
        };
        mesh.quad(kind, name, &middle, size * 0.5, false, Color::WHITE);
    }

    fn light_mvtt(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        file: &File,
        world: Vec2,
    ) -> Result<(), Error> {
        let map = &file.map;
        let settings = map.lighting.settings(CELL);
        let texels = &map.blockers.texels;
        let texel = CELL / texels.texels_per_cell as f32;
        let grid = LightGrid::with_texel(texel, world, CELL, &settings);
        let size = UVec2::from(texels.size);
        if size.cmpgt(grid.size).any() {
            return Err(Error::Length(texels.data.clone()));
        }

        // What blocks light with the doors as they are.
        let mut blockers = file.texels(texels, layout::BLOCKERS)?.to_vec();
        for o in map.openings.iter().filter(|o| o.closed) {
            let Some(shape) = &o.shape else { continue };
            let [x, y] = shape.at;
            let [w, h] = shape.size;
            let data = file.exactly(&shape.data, w as usize * h as usize)?;
            let fits =
                |at: u32, length: u32, side| at.checked_add(length).is_some_and(|end| end <= side);
            if !fits(x, w, size.x) || !fits(y, h, size.y) {
                return Err(Error::Length(shape.data.clone()));
            }
            for (i, _) in data.iter().enumerate().filter(|(_, v)| **v > 127) {
                let (i, w) = (i as u32, w);
                let at = (y + i / w) * size.x + x + i % w;
                blockers[at as usize * 4] = 255;
            }
        }

        let target = |label, format| map_target(device, grid.size, label, format);
        let mask = target("occluder mask", lighting::MASK_FORMAT);
        let albedo = target("lighting albedo", lighting::ALBEDO_FORMAT);
        let glow = target("lighting glow", GLOW_FORMAT);
        // The grid goes on past the map, where a new texture has nothing.
        write(queue, mask.texture(), size, &blockers, 4);

        let overhead = match &map.overhead {
            None => None,
            Some(o) => {
                if o.size != texels.size {
                    return Err(Error::Length(o.data.clone()));
                }
                let per_cell = o.texels_per_cell as f32;
                let mut top = 0.0f32;
                let nothing = OverheadMap::NOTHING.r as f32;
                let whole = grid.size.x as usize * grid.size.y as usize;
                let empty = [f16_bits(nothing), 0, 0, 0];
                let mut data = empty.repeat(whole);
                for (i, texel) in file
                    .texels(o, layout::OVERHEAD)?
                    .chunks_exact(8)
                    .enumerate()
                {
                    let float = |i: usize| f32::from_le_bytes(texel[i..i + 4].try_into().unwrap());
                    let (underside, over) = (float(0) * per_cell, float(4) * per_cell);
                    if over <= 0.0 {
                        continue;
                    }
                    top = top.max(over);
                    let (x, y) = (i % size.x as usize, i / size.x as usize);
                    let at = (y * grid.size.x as usize + x) * 4;
                    data[at] = f16_bits(-underside);
                    data[at + 1] = f16_bits(over);
                }
                let texture = OverheadMap::texture(device, &grid);
                write(queue, &texture, grid.size, bytemuck::cast_slice(&data), 8);
                Some(OverheadMap { texture, top })
            }
        };

        // What light bounces off: the pictures, shrunk.
        let camera = Camera {
            center: grid.world_size() * 0.5,
            zoom: 1.0 / grid.texel,
        };
        let mut encoder = device.create_command_encoder(&Default::default());
        let Some(scene) = &self.scene else {
            return Ok(());
        };
        let globals = self.globals_for(&camera, grid.size.as_vec2(), 0.0, true);
        queue.write_buffer(&self.bake_globals, 0, bytemuck::bytes_of(&globals));
        let globals = &self.bake_globals_bind_group;
        let mut masks = Masks::default();
        let arts = std::iter::once(&scene.art);
        masks.fit(device, &self.over_view_layout, grid.size, arts);
        self.draw_masks(&mut encoder, globals, &masks, &scene.art);
        {
            let [r, g, b, _] = map.background.to_f32().map(f64::from);
            let background = wgpu::Color { r, g, b, a: 1.0 };
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("lighting albedo"),
                color_attachments: &[
                    Some(clear(&albedo, background)),
                    Some(clear(&glow, wgpu::Color::TRANSPARENT)),
                ],
                ..Default::default()
            });
            pass.set_bind_group(0, globals, &[]);
            self.draw_still(&mut pass, &scene.art, &masks);
        }

        let lights: Vec<_> = map.lights.iter().map(|l| l.settings(CELL)).collect();
        for l in &map.lights {
            let side = layout::LIGHT.bytes() * mvtt::LIGHT_SHAPE as usize;
            file.exactly(&l.shape, side * mvtt::LIGHT_SHAPE as usize)?;
        }
        let read = |name: &str| {
            let shape = file.part(name).ok()?;
            let rgba = shape.iter().flat_map(|&v| [v, v, v, 255]).collect();
            RgbaImage::from_raw(COOKIE_SIZE, COOKIE_SIZE, rgba)
        };
        let heights = map.blockers.heights.iter().map(|&h| h as f32);
        let sources = Sources {
            settings,
            ambient: map.ambient,
            sun: (map.sun.as_ref()).map_or_else(Default::default, |s| s.settings()),
            sky: (map.sky.as_ref()).map_or_else(Default::default, |s| s.settings()),
            lights: &lights,
            heights: HeightClasses::from_cells(heights, settings.wall_height),
            one_way: one_way(file),
        };
        let seen = LightSees {
            albedo,
            glow,
            mask,
            overhead,
        };
        self.bake_light(
            device,
            queue,
            encoder,
            &read,
            &sources,
            grid,
            Some(seen),
            true,
        );
        Ok(())
    }

    /// The level in `file` as `camera` sees it, lit from the file alone.
    pub fn mvtt_picture(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        file: &File,
        size: UVec2,
        options: &ViewOptions,
    ) -> Result<RgbaImage, String> {
        let under = self
            .load_mvtt(device, queue, file)
            .map_err(|e| e.to_string())?;
        let cells = UVec2::from(file.map.size).as_vec2();
        let camera = Camera {
            center: cells * CELL * 0.5,
            zoom: size.x as f32 / (cells.x * CELL),
        };
        self.render_over(device, queue, &camera, size, options, under.as_ref())
    }
}

/// The lines in `file` that stop light one way, with what closed doors add
/// between them, in world space.
fn one_way(file: &File) -> Vec<Vec<Vec2>> {
    let stops = |blocks, side| blocks == Stops::LightAndSight && side == Side::Right;
    let world = |p: &[f64; 2]| Vec2::from(p.map(|v| v as f32)) * CELL;
    let map = &file.map;
    let mut lines: Vec<Vec<Vec2>> = (map.lines.iter())
        .filter(|l| stops(l.blocks, l.side))
        .map(|l| l.points.iter().map(world).collect())
        .collect();
    for o in map.openings.iter().filter(|o| o.closed) {
        if stops(o.blocks, o.side) {
            lines.push(o.ends.iter().map(world).collect());
        }
    }
    // A wall and its closed doors are one line again: the lighting treats
    // ends and corners differently.
    joined(lines)
}

/// `lines`, those that go on where another ends made one with it.
fn joined(mut lines: Vec<Vec<Vec2>>) -> Vec<Vec<Vec2>> {
    let mut out: Vec<Vec<Vec2>> = Vec::new();
    while let Some(mut line) = lines.pop() {
        while let (Some(&first), Some(&last)) = (line.first(), line.last()) {
            if first.distance(last) < JOINED {
                break;
            }
            let after = |l: &Vec<Vec2>| l.first().is_some_and(|p| p.distance(last) < JOINED);
            let before = |l: &Vec<Vec2>| l.last().is_some_and(|p| p.distance(first) < JOINED);
            if let Some(i) = lines.iter().position(after) {
                line.extend(lines.swap_remove(i).into_iter().skip(1));
            } else if let Some(i) = lines.iter().position(before) {
                let mut joined = lines.swap_remove(i);
                joined.extend(line.into_iter().skip(1));
                line = joined;
            } else {
                break;
            }
        }
        out.push(line);
    }
    out
}

fn picture(file: &File, name: &str) -> Result<RgbaImage, Error> {
    let wrong = |e: image::ImageError| Error::Picture(name.to_owned(), e.to_string());
    let image = image::load_from_memory(file.part(name)?).map_err(wrong)?;
    Ok(image.into_rgba8())
}

/// Floats from `file`, one a texel, as half floats on the graphics card.
fn floats(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    file: &File,
    texels: &Texels,
    format: TexelFormat,
) -> Result<wgpu::TextureView, Error> {
    debug_assert_eq!(format, TexelFormat::R32Float);
    let data = file.texels(texels, format)?;
    let size = UVec2::from(texels.size);
    let most = device.limits().max_texture_dimension_2d;
    if size.min_element() == 0 || size.max_element() > most {
        return Err(Error::Length(texels.data.clone()));
    }
    let data: Vec<u16> = (data.chunks_exact(4))
        .map(|b| f16_bits(f32::from_le_bytes([b[0], b[1], b[2], b[3]])))
        .collect();
    Ok(distance_texture(device, queue, size, &data))
}

/// Puts `data`, `bytes` a texel, in the corner of `texture`.
fn write(queue: &wgpu::Queue, texture: &wgpu::Texture, size: UVec2, data: &[u8], bytes: u32) {
    queue.write_texture(
        texture.as_image_copy(),
        data,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(size.x * bytes),
            rows_per_image: None,
        },
        wgpu::Extent3d {
            width: size.x,
            height: size.y,
            depth_or_array_layers: 1,
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wall_and_its_door_are_one_line() {
        let line = |xs: &[f32]| -> Vec<Vec2> { xs.iter().map(|&x| Vec2::new(x, 0.0)).collect() };
        let parts = vec![
            line(&[40.0, 60.0]),
            line(&[0.0, 10.0, 20.0]),
            line(&[20.1, 40.0]),
            line(&[100.0, 110.0]),
        ];
        let mut made = joined(parts);
        made.sort_by(|a, b| a[0].x.total_cmp(&b[0].x));
        assert_eq!(made.len(), 2);
        let ends = |l: &[Vec2]| (l[0].x, l[l.len() - 1].x);
        assert_eq!(ends(&made[0]), (0.0, 60.0));
        assert_eq!(ends(&made[1]), (100.0, 110.0));
    }

    #[test]
    fn a_ring_is_left_closed() {
        let ring: Vec<Vec2> = [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 0.0]]
            .map(Vec2::from)
            .to_vec();
        assert_eq!(joined(vec![ring.clone()]), [ring]);
    }
}
