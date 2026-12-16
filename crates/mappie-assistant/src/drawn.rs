//! How big assets' art is. File names give the size of the image, which is
//! mostly empty around small things: a "1x1" candle is a quarter of that.

use std::collections::HashMap;
use std::sync::Mutex;

use glam::Vec2;
use mappie_assets::AssetLibrary;

/// Fainter pixels than this are shadow or glow around the art.
const SOLID: u8 = 77;

/// The box around an image's art, in pixels (which are world units).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Drawn {
    pub size: Vec2,
    /// From the middle of the image to the middle of the art.
    pub offset: Vec2,
    /// The whole image's size.
    pub image: Vec2,
}

impl Drawn {
    /// Art that fills its image.
    pub fn whole(size: Vec2) -> Self {
        Self {
            size,
            offset: Vec2::ZERO,
            image: size,
        }
    }
}

/// The sizes of assets' art, each measured once.
pub struct DrawnSizes<'a> {
    assets: &'a AssetLibrary,
    known: Mutex<HashMap<String, Option<Drawn>>>,
}

impl<'a> DrawnSizes<'a> {
    pub fn new(assets: &'a AssetLibrary) -> Self {
        Self {
            assets,
            known: Mutex::default(),
        }
    }

    /// `None` for art that's missing or can't be read.
    pub fn get(&self, path: &str) -> Option<Drawn> {
        if let Some(&d) = self.known.lock().unwrap().get(path) {
            return d;
        }
        let drawn = self.assets.load_image(path).ok().map(|img| {
            let (w, h) = img.dimensions();
            measure(w, h, |x, y| img.get_pixel(x, y)[3])
        });
        self.known.lock().unwrap().insert(path.to_owned(), drawn);
        drawn
    }
}

/// The box around what's solid in an image, or all of it if nothing is.
fn measure(w: u32, h: u32, alpha: impl Fn(u32, u32) -> u8) -> Drawn {
    let image = Vec2::new(w as f32, h as f32);
    let (mut low, mut high) = (Vec2::INFINITY, Vec2::NEG_INFINITY);
    for y in 0..h {
        for x in 0..w {
            if alpha(x, y) >= SOLID {
                let p = Vec2::new(x as f32, y as f32);
                low = low.min(p);
                high = high.max(p + 1.0);
            }
        }
    }
    if low.x > high.x {
        (low, high) = (Vec2::ZERO, image);
    }
    Drawn {
        size: high - low,
        offset: (low + high - image) * 0.5,
        image,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_solid_part_of_an_image_counts() {
        // A 2×4 block in the corner of an 8×8 image, with a faint edge.
        let alpha = |x, y| match (x, y) {
            (0..2, 0..4) => 255,
            (2, _) => 40,
            _ => 0,
        };
        let d = measure(8, 8, alpha);
        assert_eq!(d.size, Vec2::new(2.0, 4.0));
        assert_eq!(d.offset, Vec2::new(-3.0, -2.0));
        assert_eq!(measure(8, 6, |_, _| 0).size, Vec2::new(8.0, 6.0));
    }
}
