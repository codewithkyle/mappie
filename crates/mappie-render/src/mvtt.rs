//! A level as Mappie's own tabletop file ([`mappie_doc::mvtt`]): making one
//! ([`Renderer::save_mvtt`]), and drawing a level from nothing but one
//! ([`Renderer::load_mvtt`]).
//!
//! The second is there to check the first: the file's level is lit and
//! drawn by the same code as one being edited, so where the two pictures
//! differ, the file is missing something. It's also an example, for an app
//! that reads these files, of what each part of one is for.

mod load;
mod save;

use glam::Vec2;

pub use save::Options;

#[cfg(doc)]
use crate::Renderer;

/// Where the parts of a file are in its zip.
mod names {
    pub const GROUND: &str = "ground";
    pub const OVER: &str = "over";
    pub const BELOW: &str = "below";
    pub const PREVIEW: &str = "preview";
    pub const BLOCKERS: &str = "blockers.bin";
    pub const OVERHEAD: &str = "overhead.bin";
    pub const SHORE: &str = "shore.bin";
    pub const STANDING: &str = "standing.bin";
    pub const SMOKE: &str = "smoke.bin";
    pub const LUT: &str = "lut.bin";
}

/// The corners of `points`' bounds, if there are any.
fn bounds(points: impl Iterator<Item = Vec2>) -> Option<(Vec2, Vec2)> {
    points.fold(None, |b, p| {
        let (lo, hi) = b.unwrap_or((p, p));
        Some((lo.min(p), hi.max(p)))
    })
}
