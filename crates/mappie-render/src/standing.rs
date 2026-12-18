//! What stands in the water: how far the water around such objects is from
//! their outlines, so `water.wgsl` can stop at them and ripple and foam
//! around them.
//!
//! Each object's art gives its outline, kept as a small texture of
//! distances to it. Those are drawn where the objects are, the nearest
//! winning, into a texture over the view. So moving an object costs no more
//! than drawing it, however big the map, and outlines are as sharp as the
//! view.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use glam::{IVec2, UVec2, Vec2};
use mappie_doc::area::Mask;
use mappie_doc::{Object, Water};
use wgpu::util::DeviceExt;

use crate::mesh::{self, MISSING_SIZE};
use crate::textures::{AlphaMask, TextureCache, TextureKind, Wrap, in_parallel};
#[cfg(doc)]
use crate::water::DISTANCE_FORMAT;
use crate::water::{distance_texture, f16_bits};

/// Further from any object than water ever asks, in cells.
pub(crate) const NOWHERE: f32 = 100.0;

/// How far ripples and shallows reach around objects, in cells. Must match
/// water.wgsl.
const RINGS: f32 = 1.0;
/// The widest foam around objects goes by, in cells, and how many times
/// its width it reaches. Must match `foam_around` in water.wgsl.
const MOST_FOAM: f32 = 1.5;
const FOAM_REACH: f32 = 2.5;

/// Outlines are made for scales this many steps to a doubling, and
/// stretched to fit those between.
const SCALE_STEPS: f32 = 4.0;

/// Which outline an object has.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Key {
    texture: String,
    /// Its scale each way, in steps.
    scale: IVec2,
    /// How far around it distances are kept, in half cells.
    reach: u32,
}

impl Key {
    /// The scales outlines are made between; past them they're stretched.
    const SMALLEST: f32 = 1e-3;
    const BIGGEST: f32 = 1e3;

    fn new(object: &Object, reach: u32) -> Self {
        // Kept to scales an outline can be made at: one from a damaged map
        // could be anything, and a texture with no size stops the program.
        let steps = |s: f32| {
            let s = if s.is_finite() { s.abs() } else { 1.0 };
            (s.clamp(Self::SMALLEST, Self::BIGGEST).log2() * SCALE_STEPS).round() as i32
        };
        let scale = object.transform.scale;
        Self {
            texture: object.texture.clone(),
            scale: IVec2::new(steps(scale.x), steps(scale.y)),
            reach,
        }
    }

    fn scale(&self) -> Vec2 {
        let s = self.scale.as_vec2() / SCALE_STEPS;
        Vec2::new(s.x.exp2(), s.y.exp2())
    }
}

/// How far around objects distances are needed, in half cells, for water
/// like `water`.
fn reach_for(water: &Water) -> u32 {
    let foam = if water.foam { water.foam_width } else { 0.0 };
    let foam = foam.clamp(0.0, MOST_FOAM) * FOAM_REACH;
    (foam.max(RINGS) * 2.0).ceil() as u32
}

/// Distances to an outline, on the CPU.
struct Distances {
    size: UVec2,
    /// World units, positive outside, as half-precision floats.
    data: Vec<u16>,
    /// Half the size of what it covers, in world units.
    half: Vec2,
}

impl Distances {
    /// The distances within `reach` of the outline of `alpha`'s opaque
    /// parts, drawn `size` big (all world units).
    fn new(alpha: &AlphaMask, size: Vec2, reach: f32, cell: f32) -> Self {
        // Fine enough for foam, without growing huge for big art.
        let longest = size.max_element();
        let texel = (longest / 64.0)
            .clamp(cell / 64.0, cell / 32.0)
            .max((longest + 2.0 * reach) / 512.0);
        // The art in the middle of square texels, whatever its shape.
        let pad = (reach / texel).ceil() + 1.0;
        let whole = ((size / texel).ceil() + 2.0 * pad).as_uvec2();
        let covers = whole.as_vec2() * texel;
        let corner = (covers - size) * 0.5;
        let mut mask = Mask {
            samples_per_cell: 1,
            width: whole.x,
            height: whole.y,
            data: vec![0; (whole.x * whole.y) as usize],
        };
        let per_unit = alpha.size.as_vec2() / size;
        // Enough spots in each texel to miss none of the art's.
        let spots = (per_unit * texel)
            .ceil()
            .as_uvec2()
            .clamp(UVec2::splat(2), UVec2::splat(4));
        let first = (corner / texel).floor().as_uvec2();
        for y in first.y..whole.y - first.y {
            for x in first.x..whole.x - first.x {
                let mut sum = 0.0;
                for j in 0..spots.y {
                    for i in 0..spots.x {
                        let within = (UVec2::new(i, j).as_vec2() + 0.5) / spots.as_vec2();
                        let at = (UVec2::new(x, y).as_vec2() + within) * texel - corner;
                        if at.cmpge(Vec2::ZERO).all() && at.cmplt(size).all() {
                            sum += smooth(alpha, at * per_unit);
                        }
                    }
                }
                let v = sum / (spots.x * spots.y) as f32;
                mask.data[(y * whole.x + x) as usize] = v.round() as u8;
            }
        }
        let data = mask
            .signed_distance(reach / texel + 1.0)
            .into_iter()
            .map(|d| f16_bits(-d * texel))
            .collect();
        Self {
            size: whole,
            data,
            half: covers * 0.5,
        }
    }
}

/// `alpha` at `p` (its own texels), blended between its texels.
fn smooth(alpha: &AlphaMask, p: Vec2) -> f32 {
    let p = p - 0.5;
    let (i, f) = (p.floor().as_ivec2(), p - p.floor());
    let at = |dx, dy| {
        let q = (i + IVec2::new(dx, dy)).clamp(IVec2::ZERO, alpha.size.as_ivec2() - 1);
        f32::from(alpha.data[(q.y * alpha.size.x as i32 + q.x) as usize])
    };
    let top = at(0, 0) + (at(1, 0) - at(0, 0)) * f.x;
    let bottom = at(0, 1) + (at(1, 1) - at(0, 1)) * f.x;
    top + (bottom - top) * f.y
}

struct Outline {
    bind_group: wgpu::BindGroup,
    half: Vec2,
}

/// The outlines of what stands in the water.
#[derive(Default)]
pub(crate) struct Outlines {
    made: HashMap<Key, Outline>,
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct Vertex {
    pos: [f32; 2],
    uv: [f32; 2],
    /// What the outline's distances are stretched by.
    stretch: f32,
}

impl Vertex {
    pub(crate) const ATTRIBUTES: [wgpu::VertexAttribute; 3] =
        wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2, 2 => Float32];
}

/// Everything standing in a level's water, ready to draw.
pub(crate) struct Standing {
    vertices: wgpu::Buffer,
    batches: Vec<(wgpu::BindGroup, Range<u32>)>,
}

impl Outlines {
    pub(crate) fn clear(&mut self) {
        self.made.clear();
    }

    /// What of `objects` stands in `water`, or `None` if nothing does.
    /// Outlines no longer needed are dropped.
    pub(crate) fn standing(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        textures: &TextureCache,
        objects: &[Object],
        water: &Water,
        cell: f32,
    ) -> Option<Standing> {
        let reach = reach_for(water);
        let mut objects: Vec<(Key, &Object)> = objects
            .iter()
            .filter(|o| o.in_water)
            .map(|o| (Key::new(o, reach), o))
            .collect();
        let used: HashSet<&Key> = objects.iter().map(|(k, _)| k).collect();
        self.made.retain(|k, _| used.contains(k));
        let todo: Vec<&Key> = used
            .into_iter()
            .filter(|k| !self.made.contains_key(k))
            .collect();
        let found = in_parallel(&todo, |key| {
            let texture = textures.get(TextureKind::Color, &key.texture);
            // Missing art shows as a checker of its own size.
            let size = texture.map_or(MISSING_SIZE, |t| t.size);
            let alpha = texture.unwrap_or(&textures.missing).alpha.as_ref()?;
            // Stretching it to a scale between steps can only bring the
            // edges half a step nearer.
            let spare = (0.5 / SCALE_STEPS).exp2();
            let reach = key.reach as f32 * 0.5 * cell * spare;
            let size = size.as_vec2() * key.scale();
            Some(Distances::new(alpha, size, reach, cell))
        });
        let found: Vec<(Key, Distances)> = todo
            .into_iter()
            .cloned()
            .zip(found)
            .filter_map(|(k, d)| Some((k, d?)))
            .collect();
        for (key, distances) in found {
            let outline = upload(device, queue, textures, &distances);
            self.made.insert(key, outline);
        }
        if objects.is_empty() {
            return None;
        }

        // Those with the same outline are drawn together.
        objects.sort_by(|(a, _), (b, _)| {
            (&a.texture, a.scale.to_array()).cmp(&(&b.texture, b.scale.to_array()))
        });
        let mut vertices = Vec::with_capacity(objects.len() * 6);
        let mut batches: Vec<(&Key, Range<u32>)> = Vec::new();
        for (key, object) in &objects {
            let Some(outline) = self.made.get(key) else {
                continue;
            };
            // What's left of its scale, which turns it over if negative.
            let mut t = object.transform;
            t.scale /= key.scale();
            let stretch = (t.scale.x * t.scale.y).abs().sqrt();
            let first = vertices.len() as u32;
            for [x, y] in [[0, 0], [1, 0], [1, 1], [0, 0], [1, 1], [0, 1]] {
                let uv = Vec2::new(x as f32, y as f32);
                let pos = mesh::apply(&t, (uv * 2.0 - 1.0) * outline.half);
                let u = if object.mirror { 1.0 - uv.x } else { uv.x };
                vertices.push(Vertex {
                    pos: pos.into(),
                    uv: [u, uv.y],
                    stretch,
                });
            }
            let end = vertices.len() as u32;
            match batches.last_mut() {
                Some((k, range)) if *k == key => range.end = end,
                _ => batches.push((key, first..end)),
            }
        }
        if vertices.is_empty() {
            return None;
        }
        Some(Standing {
            vertices: device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("standing in water"),
                contents: bytemuck::cast_slice(&vertices),
                usage: wgpu::BufferUsages::VERTEX,
            }),
            batches: batches
                .into_iter()
                .map(|(k, range)| (self.made[k].bind_group.clone(), range))
                .collect(),
        })
    }
}

fn upload(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    textures: &TextureCache,
    distances: &Distances,
) -> Outline {
    let view = distance_texture(device, queue, distances.size, &distances.data);
    Outline {
        bind_group: bind(device, textures, &view),
        half: distances.half,
    }
}

/// What distances are drawn through.
fn bind(
    device: &wgpu::Device,
    textures: &TextureCache,
    distances: &wgpu::TextureView,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("outline in water"),
        layout: &textures.layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(distances),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(textures.sampler(Wrap::Clamp)),
            },
        ],
    })
}

impl Standing {
    /// Distances over the whole map, `map` world units big, in cells `cell`
    /// world units across, as a texture of [`DISTANCE_FORMAT`] holds them.
    pub(crate) fn from_map(
        device: &wgpu::Device,
        textures: &TextureCache,
        distances: &wgpu::TextureView,
        map: Vec2,
        cell: f32,
    ) -> Self {
        let corners = [
            [0.0, 0.0],
            [1.0, 0.0],
            [1.0, 1.0],
            [0.0, 0.0],
            [1.0, 1.0],
            [0.0, 1.0],
        ];
        let vertices = corners.map(|uv| Vertex {
            pos: (Vec2::from(uv) * map).into(),
            uv,
            stretch: cell,
        });
        Self {
            vertices: device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("standing in water"),
                contents: bytemuck::cast_slice(&vertices),
                usage: wgpu::BufferUsages::VERTEX,
            }),
            batches: vec![(bind(device, textures, distances), 0..6)],
        }
    }

    /// Draws the distances with the current pipeline, globals bound.
    pub(crate) fn draw(&self, pass: &mut wgpu::RenderPass<'_>) {
        pass.set_vertex_buffer(0, self.vertices.slice(..));
        for (group, range) in &self.batches {
            pass.set_bind_group(1, group, &[]);
            pass.draw(range.clone(), 0..1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CELL: f32 = 256.0;

    /// Distance at `p`, world units from the art's middle.
    fn at(d: &Distances, p: Vec2) -> f32 {
        let q = (p / d.half * 0.5 + 0.5) * d.size.as_vec2();
        let q = q.floor().as_uvec2().min(d.size - 1);
        let bits = d.data[(q.y * d.size.x + q.x) as usize];
        let (sign, exp, frac) = (bits >> 15, (bits >> 10) & 31, bits & 1023);
        let v = (1.0 + f32::from(frac) / 1024.0) * 2f32.powi(i32::from(exp) - 15);
        match (exp, sign) {
            (0, _) => 0.0,
            (_, 0) => v,
            _ => -v,
        }
    }

    #[test]
    fn distances_run_from_the_opaque_part_at_any_stretch() {
        // Opaque in the middle half each way.
        let n = 64;
        let inside = |i: u32| (16..48).contains(&i);
        let alpha = AlphaMask {
            size: UVec2::splat(n),
            data: (0..n * n)
                .map(|i| {
                    if inside(i % n) && inside(i / n) {
                        255
                    } else {
                        0
                    }
                })
                .collect(),
        };
        for size in [
            Vec2::splat(256.0),
            Vec2::new(900.0, 60.0),
            Vec2::splat(6000.0),
        ] {
            let d = Distances::new(&alpha, size, CELL, CELL);
            assert!(d.size.max_element() <= 700, "{}", d.size);
            let edge = size * 0.25;
            let near = 2.0 + size.max_element() / 300.0;
            for out in [20.0, 100.0, 200.0] {
                let (x, y) = (
                    at(&d, Vec2::new(edge.x + out, 0.0)),
                    at(&d, Vec2::new(0.0, -edge.y - out)),
                );
                assert!((x - out).abs() < near + 4.0, "{size} {out} {x}");
                assert!((y - out).abs() < near + 4.0, "{size} {out} {y}");
            }
            // Inside too, as far as they're kept.
            let deep = (edge.min_element() * 0.5).min(CELL * 0.9);
            assert!(at(&d, Vec2::ZERO) < -deep);
        }
    }

    #[test]
    fn nearly_equal_scales_share_an_outline() {
        let key = |x: f32, y: f32| {
            let object = Object {
                id: 0,
                transform: mappie_doc::Transform {
                    scale: Vec2::new(x, y),
                    ..Default::default()
                },
                mirror: false,
                texture: "a".to_owned(),
                layer: 100,
                shadow: false,
                blocks: mappie_doc::Blocks::None,
                custom_color: None,
                height: Default::default(),
                glow: None,
                in_water: true,
                wiggle: 0.0,
            };
            Key::new(&object, 2)
        };
        assert_eq!(key(1.0, 1.0), key(1.05, -0.95));
        assert_ne!(key(1.0, 1.0), key(1.3, 1.0));
        for s in [0.1, 0.37, 1.0, 1.09, 7.0] {
            let left = s / key(s, s).scale().x;
            assert!((0.91..1.1).contains(&left), "{s} {left}");
        }
        // No scale at all is no trouble, nor one from a damaged map: the
        // outline still has a size a texture can be.
        assert!(key(0.0, 0.0).scale().x > 0.0);
        for s in [3.0e38, -3.0e38, f32::INFINITY, f32::NAN] {
            let scale = key(s, 1.0).scale();
            assert!(scale.is_finite() && scale.x > 0.0, "{s} {scale}");
        }
    }
}
