//! Pictures of assets for the browsers, decoded on worker threads so
//! scrolling through thousands of them never stalls the UI.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Condvar, Mutex, mpsc};

use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions};
use glam::Vec2;
use mappie_assets::AssetLibrary;

/// Thumbnails are at most this many pixels on a side.
const THUMB: u32 = 128;
/// Previews (what's about to be placed) are at most this big.
const PREVIEW: u32 = 512;
/// The big pictures shown on hovering a cell are at most this big.
const PEEK: u32 = 768;
/// And those of long textures, such as walls.
const PEEK_LONG: u32 = 1280;
/// Strips are this many times as wide as they are tall.
pub const STRIP_ASPECT: u32 = 4;
/// Big pictures of long textures show more of their length. Past this
/// they'd be too thin to see.
const PEEK_STRIP_ASPECT: u32 = 8;
/// How much the pictures kept once they're out of view may take up on the
/// graphics card, in bytes: about 4000 thumbnails, or a hundred of the big
/// pictures hovering shows. Counting pictures instead let hovering along a
/// long list hold gigabytes.
const KEEP_BYTES: usize = 256 << 20;

/// What a picture of an asset is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Form {
    /// The pack's own small picture, cut to what's visible.
    Thumb,
    /// Like [`Form::Thumb`], made from the whole texture so it stays sharp in
    /// big cells.
    Sharp,
    Preview,
    /// [`Form::Preview`] without its red part, for showing it in a custom
    /// colour ([`mappie_assets::split_red`]).
    PreviewRest,
    /// The red part, in gray, to be drawn over the rest in that colour. It's
    /// see-through all over, so it only adds its light.
    PreviewRed,
    /// A big picture cut to what's visible, for a closer look.
    Peek,
    /// A big picture of a terrain texture, without its height map.
    PeekSwatch,
    /// A big picture of more of a long texture, without its empty edges.
    PeekStrip,
    /// The start of a long texture, such as a wall, at a readable height.
    Strip,
    /// A terrain texture, without the height map it keeps in alpha.
    Swatch,
}

impl Form {
    /// The big picture shown on hovering one of this form.
    fn up_close(self) -> Form {
        match self {
            Form::Swatch => Form::PeekSwatch,
            Form::Strip => Form::PeekStrip,
            _ => Form::Peek,
        }
    }

    /// Whether this is wanted before small pictures are: it's of the one
    /// thing being placed or looked at.
    fn comes_first(self) -> bool {
        matches!(
            self,
            Form::Preview
                | Form::PreviewRest
                | Form::PreviewRed
                | Form::Peek
                | Form::PeekSwatch
                | Form::PeekStrip
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Key {
    path: String,
    form: Form,
}

struct Picture {
    image: ColorImage,
    /// The texture's own size, when the whole texture was decoded.
    size: Option<Vec2>,
}

enum Slot {
    Ready {
        texture: TextureHandle,
        size: Option<Vec2>,
        /// Frame it was last shown.
        used: u64,
    },
    Failed,
}

#[derive(Default)]
struct Queue {
    /// Wanted now, most wanted last.
    wanted: Vec<Key>,
    /// Being decoded.
    busy: HashSet<Key>,
    stop: bool,
}

#[derive(Default)]
struct Shared {
    queue: Mutex<Queue>,
    wake: Condvar,
}

type Loaded = (Key, Result<Picture, String>);

pub struct Thumbnails {
    assets: Arc<AssetLibrary>,
    ctx: egui::Context,
    shared: Arc<Shared>,
    send: mpsc::Sender<Loaded>,
    receive: mpsc::Receiver<Loaded>,
    slots: HashMap<Key, Slot>,
    /// Asked for this frame and not loaded yet, in the order asked.
    wanted: Vec<Key>,
    frame: u64,
    started: bool,
}

impl Thumbnails {
    pub fn new(assets: Arc<AssetLibrary>, ctx: egui::Context) -> Self {
        let (send, receive) = mpsc::channel();
        Self {
            assets,
            ctx,
            shared: Arc::default(),
            send,
            receive,
            slots: HashMap::new(),
            wanted: Vec::new(),
            frame: 0,
            started: false,
        }
    }

    /// A picture of `path` as `form`, or `None` while it loads (or if it
    /// can't).
    pub fn picture(&mut self, path: &str, form: Form) -> Option<&TextureHandle> {
        self.get(path, form).map(|(t, _)| t)
    }

    /// A picture of `path` as `form`, or as `meanwhile` until that's loaded
    /// (or if it can't be).
    pub fn picture_or(
        &mut self,
        path: &str,
        form: Form,
        meanwhile: Form,
    ) -> Option<&TextureHandle> {
        let key = Key {
            path: path.to_owned(),
            form,
        };
        if matches!(self.slots.get(&key), Some(Slot::Ready { .. })) {
            return self.picture(path, form);
        }
        if !self.slots.contains_key(&key) {
            self.wanted.push(key);
        }
        self.picture(path, meanwhile)
    }

    /// A bigger picture of `path` with the texture's own size, or `None`
    /// while it loads.
    pub fn preview(&mut self, path: &str) -> Option<(&TextureHandle, Vec2)> {
        match self.get(path, Form::Preview) {
            Some((t, Some(size))) => Some((t, size)),
            _ => None,
        }
    }

    /// [`Self::preview`] in the two parts it takes to show it in a custom
    /// colour: the second goes over the first, tinted with it.
    pub fn recolorable_preview(&mut self, path: &str) -> Option<([egui::TextureId; 2], Vec2)> {
        let rest = self
            .get(path, Form::PreviewRest)
            .and_then(|(t, size)| Some((t.id(), size?)));
        let red = self.get(path, Form::PreviewRed).map(|(t, _)| t.id());
        let (rest, size) = rest?;
        Some(([rest, red?], size))
    }

    /// A big picture of `path`, whose small one is a `form`, and the size, in
    /// texture pixels, of what it shows, or `None` while it loads. Swatches
    /// keep no see-through parts and aren't cut.
    pub fn peek(&mut self, path: &str, form: Form) -> Option<(&TextureHandle, Vec2)> {
        match self.get(path, form.up_close()) {
            Some((t, Some(size))) => Some((t, size)),
            _ => None,
        }
    }

    /// Whether `path`'s picture as `form` failed to load.
    pub fn failed(&self, path: &str, form: Form) -> bool {
        let key = Key {
            path: path.to_owned(),
            form,
        };
        matches!(self.slots.get(&key), Some(Slot::Failed))
    }

    fn get(&mut self, path: &str, form: Form) -> Option<(&TextureHandle, Option<Vec2>)> {
        let key = Key {
            path: path.to_owned(),
            form,
        };
        let frame = self.frame;
        match self.slots.get_mut(&key) {
            Some(Slot::Ready {
                texture,
                size,
                used,
            }) => {
                *used = frame;
                Some((texture, *size))
            }
            Some(Slot::Failed) => None,
            None => {
                self.wanted.push(key);
                None
            }
        }
    }

    /// Takes in what the workers finished. Call before drawing.
    pub fn begin_frame(&mut self) {
        self.frame += 1;
        self.collect();
    }

    /// Hands what was asked for this frame to the workers, dropping
    /// requests for things no longer in view. Call after drawing.
    pub fn end_frame(&mut self) {
        self.collect();
        let mut wanted = std::mem::take(&mut self.wanted);
        if !wanted.is_empty() && !self.started {
            self.start();
        }
        let mut queue = self.shared.queue.lock().unwrap();
        wanted.retain(|k| !queue.busy.contains(k) && !self.slots.contains_key(k));
        // Previews first, then thumbnails top to bottom.
        wanted.sort_by_key(|k| k.form.comes_first());
        wanted.dedup();
        wanted.reverse();
        let changed = wanted != queue.wanted;
        queue.wanted = wanted;
        drop(queue);
        if changed {
            self.shared.wake.notify_all();
        }
        self.evict();
    }

    fn collect(&mut self) {
        while let Ok((key, result)) = self.receive.try_recv() {
            let slot = match result {
                Ok(p) => Slot::Ready {
                    texture: self
                        .ctx
                        .load_texture(&key.path, p.image, TextureOptions::LINEAR),
                    size: p.size,
                    used: self.frame,
                },
                Err(_) => Slot::Failed,
            };
            self.slots.insert(key, slot);
        }
    }

    /// Forgets the longest-unseen pictures once they take up too much.
    fn evict(&mut self) {
        let bytes = |s: &Slot| match s {
            Slot::Ready { texture, .. } => texture.size().iter().product::<usize>() * 4,
            Slot::Failed => 0,
        };
        let total: usize = self.slots.values().map(bytes).sum();
        if total <= KEEP_BYTES {
            return;
        }
        let mut by_age: Vec<(u64, usize)> = self
            .slots
            .values()
            .filter_map(|s| match s {
                Slot::Ready { used, .. } => Some((*used, bytes(s))),
                Slot::Failed => None,
            })
            .collect();
        by_age.sort_unstable();
        // Down to four fifths, so this isn't every frame's work.
        let mut over = total - KEEP_BYTES / 5 * 4;
        let mut cutoff = 0;
        for (used, size) in by_age {
            if over == 0 {
                break;
            }
            cutoff = used + 1;
            over = over.saturating_sub(size);
        }
        // What's on show this frame stays, whatever it takes.
        let cutoff = cutoff.min(self.frame);
        self.slots
            .retain(|_, s| !matches!(s, Slot::Ready { used, .. } if *used < cutoff));
    }

    fn start(&mut self) {
        self.started = true;
        let threads = std::thread::available_parallelism().map_or(2, |n| (n.get() / 2).clamp(1, 4));
        for _ in 0..threads {
            let (shared, assets, send, ctx) = (
                self.shared.clone(),
                self.assets.clone(),
                self.send.clone(),
                self.ctx.clone(),
            );
            std::thread::spawn(move || work(&shared, &assets, &send, &ctx));
        }
    }
}

impl Drop for Thumbnails {
    fn drop(&mut self) {
        self.shared.queue.lock().unwrap().stop = true;
        self.shared.wake.notify_all();
    }
}

fn work(shared: &Shared, assets: &AssetLibrary, send: &mpsc::Sender<Loaded>, ctx: &egui::Context) {
    loop {
        let key = {
            let mut queue = shared.queue.lock().unwrap();
            loop {
                if queue.stop {
                    return;
                }
                if let Some(key) = queue.wanted.pop() {
                    queue.busy.insert(key.clone());
                    break key;
                }
                queue = shared.wake.wait(queue).unwrap();
            }
        };
        // One picture that can't be made mustn't take the worker with it,
        // nor leave its key marked as being made for ever.
        let made = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| load(assets, &key)));
        let result = made.unwrap_or_else(|_| Err("the picture couldn't be made".to_owned()));
        if send.send((key.clone(), result)).is_err() {
            return;
        }
        shared.queue.lock().unwrap().busy.remove(&key);
        ctx.request_repaint();
    }
}

fn load(assets: &AssetLibrary, key: &Key) -> Result<Picture, String> {
    let full = || assets.load_image(&key.path).map_err(|e| e.to_string());
    let thumbnail = || {
        assets
            .thumbnail(&key.path, THUMB)
            .map_err(|e| e.to_string())
    };
    let (image, size) = match key.form {
        Form::Preview => {
            let full = full()?;
            let size = Vec2::new(full.width() as f32, full.height() as f32);
            (mappie_assets::shrink(full, PREVIEW), Some(size))
        }
        Form::PreviewRest | Form::PreviewRed => {
            let full = full()?;
            let size = Vec2::new(full.width() as f32, full.height() as f32);
            let (rest, red) = mappie_assets::split_red(full, assets.recolor_rule(&key.path));
            if key.form == Form::PreviewRed {
                return Ok(Picture {
                    image: light(&mappie_assets::shrink(red, PREVIEW)),
                    size: Some(size),
                });
            }
            (mappie_assets::shrink(rest, PREVIEW), Some(size))
        }
        // Packs' own thumbnails of long textures are too thin to see.
        Form::Strip => (mappie_assets::strip(full()?, STRIP_ASPECT, THUMB), None),
        Form::Peek => {
            let visible = mappie_assets::trim(full()?);
            let size = Vec2::new(visible.width() as f32, visible.height() as f32);
            (mappie_assets::shrink(visible, PEEK), Some(size))
        }
        Form::PeekSwatch => {
            let full = full()?;
            let size = Vec2::new(full.width() as f32, full.height() as f32);
            (opaque(mappie_assets::shrink(full, PEEK)), Some(size))
        }
        Form::PeekStrip => {
            let visible = mappie_assets::trim(full()?);
            let size = Vec2::new(visible.width() as f32, visible.height() as f32);
            let start = mappie_assets::strip(visible, PEEK_STRIP_ASPECT, PEEK_LONG);
            (start, Some(size))
        }
        Form::Swatch => (opaque(thumbnail()?), None),
        Form::Thumb => (mappie_assets::trim(thumbnail()?), None),
        Form::Sharp => (
            mappie_assets::shrink(mappie_assets::trim(full()?), THUMB),
            None,
        ),
    };
    let image = ColorImage::from_rgba_unmultiplied(
        [image.width() as usize, image.height() as usize],
        image.as_raw(),
    );
    Ok(Picture { image, size })
}

/// `img` as light to add to what's beneath it.
fn light(img: &image::RgbaImage) -> ColorImage {
    let pixels = img.pixels().map(|px| {
        let [r, g, b, a] = px.0;
        let [r, g, b] = [r, g, b].map(|v| ((u16::from(v) * u16::from(a) + 127) / 255) as u8);
        egui::Color32::from_rgba_premultiplied(r, g, b, 0)
    });
    ColorImage::new(
        [img.width() as usize, img.height() as usize],
        pixels.collect(),
    )
}

/// `img` with its alpha, which terrain uses for height, made solid.
fn opaque(mut img: image::RgbaImage) -> image::RgbaImage {
    for px in img.pixels_mut() {
        px[3] = 255;
    }
    img
}
