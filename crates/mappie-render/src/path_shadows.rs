//! The shade paths throw on what's beneath them ([`PathShadow`]), for the
//! look of height.
//!
//! It starts at the art's own outline, however ragged, which is kept as a
//! small texture of distances to it that runs along the path as the art
//! does. How dark each spot is goes into a texture over the view first, the
//! darkest winning, and that's laid under the paths in one go: so where
//! paths meet or cross, or one bends back on itself, the shade joins up
//! instead of piling up.
//!
//! The art itself is shaded as it's drawn (sprite.wgsl's `fs_path`), as far
//! in from its outline as the shade beside it reaches out.

use std::collections::BTreeSet;
use std::ops::Range;

use glam::Vec2;
use image::RgbaImage;
use mappie_doc::area::Mask;
use mappie_doc::{Level, PathElement, PathShadow, ShadowSide};
use wgpu::util::DeviceExt;

use crate::mesh::{self, MISSING_SIZE};
use crate::textures::{TextureCache, TextureKind, Wrap};

/// How dark each spot is, for four stacks of paths, one to a channel.
pub(crate) const SHADE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const CHANNELS: usize = 4;
/// The most textures over the view that shade is drawn into.
const MOST_MASKS: usize = 4;

/// Paths whose shade is laid down together, under them all: ones next to
/// each other in a layer, so they don't shade each other, as objects in a
/// layer don't. A path without any between two of them starts a new stack,
/// as the upper's shade falls on it.
#[derive(Debug)]
pub(crate) struct Stack<'a> {
    pub paths: Vec<&'a PathElement>,
    /// Where its shade can reach.
    pub lo: Vec2,
    pub hi: Vec2,
    /// Which channel of which mask it's drawn into.
    pub slot: usize,
}

impl Stack<'_> {
    pub fn mask(&self) -> usize {
        self.slot / CHANNELS
    }

    /// 1 in its channel, 0 in the others.
    pub fn channel(&self) -> [f32; 4] {
        std::array::from_fn(|i| f32::from(u8::from(i == self.slot % CHANNELS)))
    }

    fn overlaps(&self, other: &Stack) -> bool {
        self.lo.cmple(other.hi).all() && other.lo.cmple(self.hi).all()
    }
}

/// `p`'s shade, if it has any that shows.
fn shade(p: &PathElement) -> Option<PathShadow> {
    p.shadow.filter(|s| s.strength > 0.0 && s.reach > 0.0)
}

/// How far from its art `shadow` reaches, in world units.
fn reach(shadow: &PathShadow, cell: f32) -> f32 {
    shadow.reach.clamp(0.0, PathShadow::MAX_REACH) * cell
}

/// The textures of paths that throw shade.
pub(crate) fn textures(level: &Level) -> BTreeSet<&str> {
    let throwing = level.paths.iter().filter(|p| shade(p).is_some());
    throwing.map(|p| p.texture.as_str()).collect()
}

/// The shade on `p`'s own art, as `fs_path` takes it: -1 for only from the
/// left, 1 for only from the right or 0 for both; how far in it reaches, in
/// heights of the art; and how dark it is. `None` if it has none.
pub(crate) fn on_art(p: &PathElement, cell: f32) -> Option<[f32; 4]> {
    let shadow = p.shadow.filter(|s| s.on_art > 0.0 && s.reach > 0.0)?;
    let reach = reach(&shadow, cell) / p.width.max(1e-3);
    Some([side(shadow.side), reach, shadow.on_art.min(1.0), 0.0])
}

/// The textures of paths with shade on their own art.
pub(crate) fn shaded_textures(level: &Level) -> BTreeSet<&str> {
    let shaded = level.paths.iter().filter(|p| on_art(p, 1.0).is_some());
    shaded.map(|p| p.texture.as_str()).collect()
}

/// Which side that is for the shaders.
fn side(side: ShadowSide) -> f32 {
    match side {
        ShadowSide::Both => 0.0,
        ShadowSide::Left => -1.0,
        ShadowSide::Right => 1.0,
    }
}

/// The level's stacks of paths that throw shade, in draw order. Stacks far
/// from each other share a slot. Should there still be more than there are
/// slots for, the extra ones' shade goes under the stack before.
pub(crate) fn stacks(level: &Level, cell: f32) -> Vec<Stack<'_>> {
    if level.paths.iter().all(|p| shade(p).is_none()) {
        return Vec::new();
    }
    let mut paths: Vec<&PathElement> = level.paths.iter().collect();
    // As they're drawn (`mesh::build_level_parts`).
    paths.sort_by_key(|p| p.layer);
    let mut stacks: Vec<Stack> = Vec::new();
    for together in
        paths.chunk_by(|a, b| a.layer == b.layer && shade(a).is_some() && shade(b).is_some())
    {
        let mut stack = Stack {
            paths: Vec::new(),
            lo: Vec2::INFINITY,
            hi: Vec2::NEG_INFINITY,
            slot: 0,
        };
        for p in together {
            let Some(shadow) = shade(p) else { continue };
            let out = Vec2::splat((p.width * 0.5 + reach(&shadow, cell)) * (SHARPEST + 1.0));
            for at in mesh::path_centerline(p) {
                stack.lo = stack.lo.min(at - out);
                stack.hi = stack.hi.max(at + out);
            }
            stack.paths.push(p);
        }
        if stack.paths.is_empty() {
            continue;
        }
        let free = (0..CHANNELS * MOST_MASKS)
            .find(|&slot| !stacks.iter().any(|s| s.slot == slot && s.overlaps(&stack)));
        // With no slot left it joins the nearest stack before it that it
        // overlaps (there's one in every slot), not just the one before:
        // that may be far off, and would then be laid here as well.
        let before = stacks.iter_mut().rev().find(|s| s.overlaps(&stack));
        match (free, before) {
            (None, Some(last)) => {
                last.paths.append(&mut stack.paths);
                last.lo = last.lo.min(stack.lo);
                last.hi = last.hi.max(stack.hi);
            }
            (slot, _) => {
                stack.slot = slot.unwrap_or(0);
                stacks.push(stack);
            }
        }
    }
    stacks
}

#[repr(C)]
#[derive(Debug, Default, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct Vertex {
    pos: [f32; 2],
    /// Where that is along the segment it's drawn for and across it, right
    /// positive, in world units.
    at: [f32; 2],
    /// How long the segment is, and how far along the path it starts.
    length: f32,
    from: f32,
    /// How far along the art repeats, and how far across it is.
    repeat: f32,
    width: f32,
    /// What's past the segment's start and its end: [`FREE`], or how far a
    /// corner there sticks out for each unit across (in, if negative).
    corner: [f32; 2],
    reach: f32,
    /// -1 for only the left, 1 for only the right, 0 for both.
    side: f32,
    /// How dark it is, in its stack's channel.
    strength: [f32; 4],
}

impl Vertex {
    pub(crate) const ATTRIBUTES: [wgpu::VertexAttribute; 5] = wgpu::vertex_attr_array![
        0 => Float32x2, 1 => Float32x2, 2 => Float32x4, 3 => Float32x4, 4 => Float32x4
    ];
}

/// Nothing: the path ends there. Must match path_shadows.wgsl.
const FREE: f32 = 1e6;
/// The most a corner sticks out, as the art's do (`SceneMesh::strip`).
/// Must match path_shadows.wgsl.
const SHARPEST: f32 = 4.0;

/// The level's shade, ready to draw.
pub(crate) struct PathShadows {
    vertices: wgpu::Buffer,
    /// What's drawn into each mask.
    masks: Vec<Vec<(wgpu::BindGroup, Range<u32>)>>,
}

impl PathShadows {
    /// The shade in `level`, or `None` if there isn't any. Needs the
    /// textures of [`textures`] loaded as [`TextureKind::Outline`].
    pub(crate) fn new(
        device: &wgpu::Device,
        textures: &TextureCache,
        level: &Level,
        cell: f32,
    ) -> Option<Self> {
        let stacks = stacks(level, cell);
        let count = stacks.iter().map(|s| s.mask() + 1).max()?;
        let mut vertices = Vec::new();
        let mut masks: Vec<Vec<(wgpu::BindGroup, Range<u32>)>> = Vec::new();
        for mask in 0..count {
            let mut batches = Vec::new();
            for stack in stacks.iter().filter(|s| s.mask() == mask) {
                let size = |p: &str| {
                    let size = textures.size(TextureKind::Color, p);
                    size.unwrap_or(MISSING_SIZE).as_vec2()
                };
                for (texture, shape) in shapes(stack, cell, size) {
                    let first = vertices.len() as u32;
                    vertices.extend(shape);
                    let outline = textures.outline(texture).bind_group(Wrap::RepeatU);
                    batches.push((outline.clone(), first..vertices.len() as u32));
                }
            }
            masks.push(batches);
        }
        if vertices.is_empty() {
            return None;
        }
        Some(Self {
            vertices: device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("path shadows"),
                contents: bytemuck::cast_slice(&vertices),
                usage: wgpu::BufferUsages::VERTEX,
            }),
            masks,
        })
    }

    /// How many masks it takes.
    pub(crate) fn masks(&self) -> usize {
        self.masks.len()
    }

    /// Draws mask `i` with the current pipeline, globals bound.
    pub(crate) fn draw(&self, pass: &mut wgpu::RenderPass<'_>, i: usize) {
        pass.set_vertex_buffer(0, self.vertices.slice(..));
        for (group, range) in &self.masks[i] {
            pass.set_bind_group(1, group, &[]);
            pass.draw(range.clone(), 0..1);
        }
    }
}

/// How a path's shade ends at an open end of it.
#[derive(Debug, Clone, Copy, PartialEq)]
enum End {
    /// Nothing's there: it fades out round the end.
    Free,
    /// Another path in the stack starts or ends there, and goes on to this
    /// point, as round a corner.
    Joined(Vec2),
    /// It runs into the side of another, whose shade is past it.
    Against,
}

/// How near a path's end has to be to another's to go on into it, in cells.
const JOIN: f32 = 0.15;

/// How path `i` of the stack's `lines` (and whether each is closed, and
/// half its width) ends at its `first` point or its last.
fn end_of(lines: &[(Vec<Vec2>, bool, f32)], i: usize, first: bool, cell: f32) -> End {
    let at = |line: &[Vec2], first: bool| line[if first { 0 } else { line.len() - 1 }];
    let here = at(&lines[i].0, first);
    let mut end = End::Free;
    for (j, (line, closed, half)) in lines.iter().enumerate() {
        if line.len() < 2 {
            continue;
        }
        if !closed {
            for other in [true, false] {
                let same = j == i && other == first;
                if same || at(line, other).distance(here) > JOIN * cell {
                    continue;
                }
                let mut on = line.iter();
                let next = |p: &&Vec2| p.distance(here) > JOIN * cell;
                let next = if other { on.find(next) } else { on.rfind(next) };
                if let Some(&next) = next {
                    return End::Joined(next);
                }
            }
        }
        let close = |a: Vec2, b: Vec2| mappie_doc::geom::distance_to_segment(here, a, b) < *half;
        let wraps = *closed && close(line[line.len() - 1], line[0]);
        if j != i && (wraps || line.windows(2).any(|s| close(s[0], s[1]))) {
            end = End::Against;
        }
    }
    end
}

/// The shade of each of a stack's paths: its texture and its triangles.
fn shapes<'a>(
    stack: &Stack<'a>,
    cell: f32,
    size: impl Fn(&str) -> Vec2,
) -> Vec<(&'a str, Vec<Vertex>)> {
    let lines: Vec<(Vec<Vec2>, bool, f32)> = stack
        .paths
        .iter()
        .map(|p| (mesh::path_centerline(p), p.closed, p.width * 0.5))
        .collect();
    let mut out = Vec::new();
    for (i, p) in stack.paths.iter().enumerate() {
        let (line, closed, _) = &lines[i];
        let Some(shadow) = shade(p).filter(|_| line.len() > 1) else {
            continue;
        };
        let ends = if *closed {
            [End::Against; 2]
        } else {
            [true, false].map(|first| end_of(&lines, i, first, cell))
        };
        let size = size(&p.texture);
        let like = Vertex {
            width: p.width,
            repeat: (size.x * p.width / size.y.max(1.0)).max(1e-3),
            reach: reach(&shadow, cell),
            side: side(shadow.side),
            strength: stack.channel().map(|c| c * shadow.strength.clamp(0.0, 1.0)),
            ..Vertex::default()
        };
        out.push((p.texture.as_str(), shape(line, *closed, ends, like)));
    }
    out
}

/// The tangent of half the sharpest turn that's part of a curve, rather
/// than a corner: about 28 degrees.
const SHARP: f32 = 0.25;

/// How a path goes on past one end of a segment.
#[derive(Debug, Clone, Copy)]
enum Joint {
    Free,
    /// It turns this much: the tangent of half the angle, right positive.
    Turn(f32),
    /// The same, but too sharply ([`SHARP`]) for the outline to follow it
    /// round, or into another path, whose outline won't line up: both sides
    /// of the corner reach into the other's, and the darkest wins.
    Meet(f32),
    /// That, but nearly straight.
    Straight,
    Stop,
}

impl Joint {
    fn between(a: Vec2, b: Vec2) -> Self {
        Joint::Turn(a.perp_dot(b) / (1.0 + a.dot(b)).max(1e-3))
    }
}

/// The triangles around `line` that shade can reach, each vertex `like` the
/// one given. Each segment measures how far what's beside it is, up to the
/// line halfway round the corner to the next. Around the outside of a
/// corner both measure to its tip.
fn shape(line: &[Vec2], closed: bool, ends: [End; 2], like: Vertex) -> Vec<Vertex> {
    let mut pts = line.to_vec();
    pts.dedup_by(|a, b| a.distance_squared(*b) < 1e-4);
    if closed && pts.len() > 2 && pts[0].distance_squared(pts[pts.len() - 1]) > 1e-4 {
        pts.push(pts[0]);
    }
    if pts.len() < 2 {
        return Vec::new();
    }
    let dirs: Vec<Vec2> = pts
        .windows(2)
        .map(|s| (s[1] - s[0]).normalize_or(Vec2::X))
        .collect();
    let last = dirs.len() - 1;
    let end = |end: End, here: Vec2, dir: Vec2| match end {
        End::Free => Joint::Free,
        End::Against => Joint::Stop,
        End::Joined(next) => {
            // As if it came from there, or went on to there.
            let away = (next - here).normalize_or(dir);
            match Joint::between(dir, away) {
                Joint::Turn(t) if t.abs() < 0.4 => Joint::Straight,
                Joint::Turn(t) => Joint::Meet(t),
                other => other,
            }
        }
    };
    let bend = |a: Vec2, b: Vec2| match Joint::between(a, b) {
        Joint::Turn(t) if t.abs() > SHARP => Joint::Meet(t),
        turn => turn,
    };
    let joints: Vec<Joint> = (0..pts.len())
        .map(|i| match i {
            _ if i > 0 && i <= last => bend(dirs[i - 1], dirs[i]),
            _ if closed && last > 1 => bend(dirs[last], dirs[0]),
            // The turn it makes backwards is the same one the other way.
            0 => match end(ends[0], pts[0], -dirs[0]) {
                Joint::Meet(t) => Joint::Meet(-t),
                other => other,
            },
            _ => end(ends[1], pts[i], dirs[last]),
        })
        .collect();

    let half = like.width * 0.5 + like.reach;
    let mut out = Vec::with_capacity(dirs.len() * 12);
    let mut from = 0.0;
    for (i, &dir) in dirs.iter().enumerate() {
        let length = pts[i].distance(pts[i + 1]);
        for side in [-1.0, 1.0] {
            // How far past each end, for each unit across: less on the
            // inside of a corner, to halfway round it, or if there's another
            // path past it, to the middle of that.
            let past = [joints[i], joints[i + 1]].map(|j| match j {
                Joint::Meet(t) if t * side > 0.0 => ((1.0 - t * t) / (2.0 * t * side)).min(0.0),
                Joint::Turn(t) | Joint::Meet(t) => -t * side,
                Joint::Free | Joint::Straight | Joint::Stop => 0.0,
            });
            let corner = [joints[i], joints[i + 1]].map(|j| match j {
                Joint::Free => FREE,
                Joint::Turn(t) => (-t * side).min(SHARPEST),
                Joint::Meet(t) => (-t * side).clamp(0.0, SHARPEST),
                Joint::Straight | Joint::Stop => 0.0,
            });
            let vertex = |along: f32, across: f32| Vertex {
                pos: (pts[i] + dir * along + dir.perp() * across * side).into(),
                at: [along, across * side],
                length,
                from,
                corner,
                ..like
            };
            let quad = |[a, b, c, d]: [Vertex; 4]| [a, b, c, a, c, d];
            // As far across as the corners' insides leave room for.
            let shut = -(past[0].min(0.0) + past[1].min(0.0));
            let across = if shut * half > length {
                length / shut
            } else {
                half
            };
            let at = past.map(|p| p.min(0.0) * across);
            out.extend(quad([
                vertex(0.0, 0.0),
                vertex(length, 0.0),
                vertex(length + at[1], across),
                vertex(-at[0], across),
            ]));
            // And past the ends.
            for (k, joint) in [joints[i], joints[i + 1]].into_iter().enumerate() {
                let way = |past: f32| if k == 0 { -past } else { length + past };
                match joint {
                    // The other half reaches here too, and the darkest
                    // wins, so there's no line between them.
                    Joint::Meet(_) | Joint::Turn(_)
                        if past[k] > SHARPEST * 0.5
                            || (past[k] > 0.0 && matches!(joint, Joint::Meet(_))) =>
                    {
                        let far = half * past[k].clamp(1.0, SHARPEST);
                        out.extend(quad([
                            vertex(way(0.0), 0.0),
                            vertex(way(far), 0.0),
                            vertex(way(far), half),
                            vertex(way(0.0), half),
                        ]));
                    }
                    Joint::Turn(_) if past[k] > 0.0 => out.extend([
                        vertex(way(0.0), 0.0),
                        vertex(way(past[k] * half), half),
                        vertex(way(0.0), half),
                    ]),
                    Joint::Free | Joint::Straight => out.extend(quad([
                        vertex(way(0.0), 0.0),
                        vertex(way(like.reach), 0.0),
                        vertex(way(like.reach), half),
                        vertex(way(0.0), half),
                    ])),
                    Joint::Turn(_) | Joint::Meet(_) | Joint::Stop => {}
                }
            }
        }
        from += length;
    }
    out
}

/// An outline texture ([`bake_outline`]) has this much of the art's height
/// over and under it. Must match path_shadows.wgsl, as the next two.
const PAD: f32 = 0.5;
/// The furthest distance it holds, in heights of the art.
const FURTHEST: f32 = 1.25;
/// How much the far shade of a bumpy outline evens out: over this much of
/// its distance to either side.
const EVEN: f32 = 0.6;
/// Outline textures have at most this many rows of art, and this many
/// columns: shade is soft, and long art with fewer rows is thin anyway.
const ROWS: f32 = 96.0;
const COLUMNS: f32 = 1024.0;

/// How far everything in and around a path's art is from what's opaque of
/// it (alpha, and a 255th of green), and how far across from its middle that is (red): nothing is
/// a height of the art to the left, all a height to the right. It repeats
/// along, as the art does.
pub(crate) fn bake_outline(img: &RgbaImage) -> RgbaImage {
    let small = Solid::new(img);
    let Solid { cols, rows, .. } = small;
    let solid = |x: u32, y: u32| small.at(x, y);

    // Its middle is where half of what there is of it is on either side.
    let sums: Vec<u64> = (0..rows)
        .map(|y| (0..cols).map(|x| u64::from(solid(x, y))).sum())
        .collect();
    let total: u64 = sums.iter().sum();
    let mut so_far = 0;
    let mut middle = rows as f32 * 0.5;
    for (y, &sum) in sums.iter().enumerate() {
        if sum > 0 && (so_far + sum) * 2 >= total {
            middle = y as f32 + (total as f32 * 0.5 - so_far as f32) / sum as f32;
            break;
        }
        so_far += sum;
    }

    // With enough of its neighbours along it that the ends match up.
    let pad = (rows as f32 * PAD).round() as u32;
    let beside = (rows as f32 * FURTHEST).ceil() as u32;
    let mut mask = Mask {
        samples_per_cell: 1,
        width: cols + 2 * beside,
        height: rows + 2 * pad,
        data: Vec::new(),
    };
    mask.data = (0..mask.width * mask.height)
        .map(|i| {
            let (x, y) = (i % mask.width, i / mask.width);
            // The same column, counted from where the art starts.
            let x = (x + cols * beside.div_ceil(cols) - beside) % cols;
            if total == 0 || y < pad || y >= pad + rows {
                return 0;
            }
            solid(x, y - pad)
        })
        .collect();
    let furthest = rows as f32 * FURTHEST;
    let mut distances = mask.signed_distance(furthest);
    for row in distances.chunks_exact_mut(mask.width as usize) {
        for d in row.iter_mut() {
            *d = (-*d).max(0.0);
        }
        // Twice, as once leaves corners.
        even_out(row);
        even_out(row);
    }
    RgbaImage::from_fn(cols, mask.height, |x, y| {
        let d = distances[(y * mask.width + x + beside) as usize];
        let off = y as f32 + 0.5 - pad as f32 - middle;
        let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        let across = byte(0.5 + off / rows as f32 * 0.5);
        // In 256 steps of 256, or the steps show as bands from close up.
        // Blending texels keeps the two parts' sum right.
        let steps = (d / furthest).clamp(0.0, 1.0) * 255.0;
        image::Rgba([across, byte(steps.fract()), 0, steps as u8])
    })
}

/// How solid a path's art is, as small as shade needs.
struct Solid {
    cols: u32,
    rows: u32,
    data: Vec<u8>,
}

impl Solid {
    fn new(img: &RgbaImage) -> Self {
        let (w, h) = (img.width().max(1) as f32, img.height().max(1) as f32);
        let shrink = (ROWS / h).min(COLUMNS / w).min(1.0);
        let cols = ((w * shrink).round() as u32).max(1);
        let rows = ((h * shrink).round() as u32).max(1);
        let filter = image::imageops::FilterType::Triangle;
        let small = image::imageops::resize(img, cols, rows, filter);
        // Faint art is as good as opaque where it's at its most.
        let most = small.pixels().map(|p| p[3]).max().unwrap_or(0).max(1);
        let solid = |a: u8| (u32::from(a) * 255 / u32::from(most)) as u8;
        Self {
            cols,
            rows,
            data: small.pixels().map(|p| solid(p[3])).collect(),
        }
    }

    fn at(&self, x: u32, y: u32) -> u8 {
        self.data[(y * self.cols + x) as usize]
    }
}

/// How deep into a path's art each spot is from its left edge (red) and
/// from its right (green), in 255ths of the art's height. Gaps in the art
/// aren't edges. It's as big as the art, and repeats along it as it does.
pub(crate) fn bake_depths(img: &RgbaImage) -> RgbaImage {
    let small = Solid::new(img);
    let Solid { cols, rows, .. } = small;
    // As far as the art is across, so that the ends match up, and a row
    // past it on either side.
    let beside = rows;
    let width = cols + 2 * beside;
    let depths = |right: bool| {
        let row = |y: u32| if right { rows - 1 - y } else { y };
        let mut data = vec![255; (width * (rows + 2)) as usize];
        for x in 0..width {
            let from = (x + cols * beside.div_ceil(cols) - beside) % cols;
            let edge = (0..rows).find(|&y| small.at(from, row(y)) >= 128);
            // Nothing there: to the middle, as what's beside it has an edge
            // somewhere.
            let edge = edge.unwrap_or(rows / 2);
            for y in 0..=edge {
                let outside = 255 - small.at(from, row(y));
                let outside = if y < edge { outside.max(128) } else { outside };
                data[((y + 1) * width + x) as usize] = outside;
            }
            for y in edge + 1..=rows {
                data[((y + 1) * width + x) as usize] = 0;
            }
        }
        let mask = Mask {
            samples_per_cell: 1,
            width,
            height: rows + 2,
            data,
        };
        let mut distances = mask.signed_distance(rows as f32);
        for line in distances.chunks_exact_mut(width as usize) {
            for d in line.iter_mut() {
                *d = (-*d).max(0.0);
            }
            even_out(line);
            even_out(line);
        }
        distances
    };
    let (left, right) = (depths(false), depths(true));
    RgbaImage::from_fn(cols, rows, |x, y| {
        let byte = |from: &[f32], y: u32| {
            let d = from[((y + 1) * width + x + beside) as usize];
            (d / rows as f32 * 255.0).round().min(255.0) as u8
        };
        image::Rgba([byte(&left, y), byte(&right, rows - 1 - y), 0, 255])
    })
}

/// Averages each distance in `row` with those beside it, over more of them
/// the further it is ([`EVEN`]). Distances to a bumpy line are creased
/// where what's nearest changes from one bump to the next, which shows as
/// streaks across the shade; light from all round softens those away.
fn even_out(row: &mut [f32]) {
    let mut sums = Vec::with_capacity(row.len() + 1);
    let mut sum = 0.0f64;
    sums.push(sum);
    for &d in row.iter() {
        sum += f64::from(d);
        sums.push(sum);
    }
    // The sum up to a spot between samples.
    let up_to = |x: f32| {
        let x = x.clamp(0.0, row.len() as f32);
        let i = (x as usize).min(row.len() - 1);
        sums[i] + (sums[i + 1] - sums[i]) * f64::from(x - i as f32)
    };
    let evened: Vec<f32> = row
        .iter()
        .enumerate()
        .map(|(i, &d)| {
            let middle = i as f32 + 0.5;
            let out = (0.5 + d * EVEN).min(middle).min(row.len() as f32 - middle);
            ((up_to(middle + out) - up_to(middle - out)) / f64::from(2.0 * out)) as f32
        })
        .collect();
    row.copy_from_slice(&evened);
}

#[cfg(test)]
mod tests {
    use super::*;
    use mappie_doc::{Document, Transform};

    const CELL: f32 = 256.0;

    /// A straight path between two spots, in cells, throwing shade.
    fn path(id: u64, from: [f32; 2], to: [f32; 2]) -> PathElement {
        let from = Vec2::from(from) * CELL;
        PathElement {
            shadow: Some(PathShadow::default()),
            glow: None,
            id,
            transform: Transform {
                position: from,
                ..Transform::default()
            },
            points: vec![Vec2::ZERO, Vec2::from(to) * CELL - from],
            closed: false,
            smoothness: 0.0,
            texture: "res://textures/paths/nowhere.png".to_owned(),
            width: CELL,
            layer: 100,
            fade_in: false,
            fade_out: false,
            grow: false,
            shrink: false,
            blocks: Default::default(),
            blocked_side: Default::default(),
            height: Default::default(),
        }
    }

    fn level(paths: Vec<PathElement>) -> Level {
        let mut level = Document::new(40, 30).levels.remove(0);
        level.paths = paths;
        level
    }

    /// The paths' ids in each stack, and its slot.
    fn stacked(level: &Level) -> Vec<(Vec<u64>, usize)> {
        stacks(level, CELL)
            .iter()
            .map(|s| (s.paths.iter().map(|p| p.id).collect(), s.slot))
            .collect()
    }

    #[test]
    fn paths_next_to_each_other_in_a_layer_dont_shade_each_other() {
        let across = |id| path(id, [5.0, 5.0], [9.0, 5.0]);
        let mut road = across(3);
        road.shadow = None;
        let upper = PathElement {
            layer: 300,
            ..across(1)
        };
        let faint = PathElement {
            shadow: Some(PathShadow {
                strength: 0.0,
                ..PathShadow::default()
            }),
            ..across(6)
        };
        let level = level(vec![
            upper,
            across(2),
            across(5),
            road,
            across(4),
            faint,
            path(7, [30.0, 25.0], [34.0, 25.0]),
        ]);
        // By layer; split by the road, and by one that only might as well
        // not have any. The last is far enough away to share a slot.
        assert_eq!(
            stacked(&level),
            [(vec![2, 5], 0), (vec![4], 1), (vec![7], 0), (vec![1], 2)]
        );
        let none = Level {
            paths: vec![level.paths[3].clone()],
            ..level
        };
        assert!(stacked(&none).is_empty());
    }

    #[test]
    fn stacks_past_the_last_slot_join_the_one_before() {
        let mut paths = Vec::new();
        for i in 0..30 {
            let mut p = path(i, [5.0, 5.0], [9.0, 5.0]);
            p.layer = 100 + i as i32;
            paths.push(p);
        }
        let level = level(paths);
        let stacks = stacked(&level);
        let most = CHANNELS * MOST_MASKS;
        assert_eq!(stacks.len(), most);
        assert!(stacks.iter().enumerate().all(|(i, (_, slot))| *slot == i));
        assert_eq!(stacks[most - 1].0.len(), 30 - most + 1);
    }

    #[test]
    fn ends_know_what_they_run_into() {
        let paths = [
            path(1, [0.0, 0.0], [4.0, 0.0]),
            // On from its end, round a corner, and drawn towards it.
            path(2, [4.0, 5.0], [4.0, 0.05]),
            // Into the side of that.
            path(3, [8.0, 3.0], [4.2, 3.0]),
        ];
        let lines: Vec<(Vec<Vec2>, bool, f32)> = paths
            .iter()
            .map(|p| (mesh::path_centerline(p), false, p.width * 0.5))
            .collect();
        let end = |i, first| end_of(&lines, i, first, CELL);
        assert_eq!(end(0, true), End::Free);
        assert_eq!(end(0, false), End::Joined(Vec2::new(4.0, 5.0) * CELL));
        assert_eq!(end(1, true), End::Free);
        assert_eq!(end(1, false), End::Joined(Vec2::ZERO));
        assert_eq!(end(2, true), End::Free);
        assert_eq!(end(2, false), End::Against);
    }

    /// Opaque in rows 8 to 24 of 64, with a bump down to 32 where it
    /// repeats.
    #[test]
    fn outlines_hold_distances_that_match_up_where_the_art_repeats() {
        let (w, h) = (128, 64);
        let img = RgbaImage::from_fn(w, h, |x, y| {
            let bottom = if !(8..w - 8).contains(&x) { 32 } else { 24 };
            let a = if (8..bottom).contains(&y) { 200 } else { 0 };
            image::Rgba([90, 90, 90, a])
        });
        let out = bake_outline(&img);
        assert_eq!(out.dimensions(), (w, h * 2));
        let at = |x: u32, y: f32| {
            let p = out.get_pixel(x, (y + h as f32 * PAD) as u32);
            let steps = f32::from(p[3]) + f32::from(p[1]) / 255.0;
            let distance = steps / 255.0 * FURTHEST * h as f32;
            let across = (f32::from(p[0]) / 255.0 * 2.0 - 1.0) * h as f32;
            (distance, across)
        };
        assert_eq!(at(64, 16.0).0, 0.0);
        for (y, want) in [(34.0, 10.0), (44.0, 20.0), (-12.0, 20.0)] {
            let got = at(64, y).0;
            assert!((got - want).abs() < 1.5, "{y}: {got} {want}");
        }
        // Nearer over the bump, which goes round the end.
        for x in [0, w - 1] {
            let got = at(x, 42.0).0;
            assert!((got - 10.0).abs() < 2.5, "{x}: {got}");
        }
        // Its middle is the art's, not the picture's.
        assert!(at(64, 10.0).1 < 0.0 && at(64, 24.0).1 > 0.0);

        // Nothing at all throws nothing.
        let clear = bake_outline(&RgbaImage::new(64, 64));
        assert!(clear.pixels().all(|p| p[3] == 255));
    }

    #[test]
    fn depths_are_from_each_edge_and_go_past_gaps() {
        // Art from 8 to 40 with a gap in it, and on to 48 from x = 96.
        let (w, h) = (128, 64);
        let img = RgbaImage::from_fn(w, h, |x, y| {
            let bottom = if x < 96 { 40 } else { 48 };
            let gap = (20..28).contains(&y) && (40..56).contains(&x);
            let a = if (8..bottom).contains(&y) && !gap {
                255
            } else {
                0
            };
            image::Rgba([90, 90, 90, a])
        });
        let out = bake_depths(&img);
        assert_eq!(out.dimensions(), (w, h));
        let at = |x: u32, y: u32| {
            let p = out.get_pixel(x, y);
            [p[0], p[1]].map(|d| f32::from(d) / 255.0 * h as f32)
        };
        for (x, y, left, right) in [
            (48, 10, 2.5, 29.5),
            (48, 24, 16.5, 15.5),
            (48, 38, 30.5, 1.5),
            (112, 46, 38.5, 1.5),
        ] {
            let got = at(x, y);
            let near = (got[0] - left).abs() < 1.5 && (got[1] - right).abs() < 1.5;
            assert!(near, "{x},{y}: {got:?}, not {left} {right}");
        }
        // None past the edges.
        assert_eq!(at(48, 4)[0], 0.0);
        assert_eq!(at(48, 50)[1], 0.0);
    }
}
