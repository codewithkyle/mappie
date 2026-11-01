//! Readers for Dungeondraft's on-disk formats: Godot `.pck` archives (the
//! app's own data and `.dungeondraft_pack` asset packs), the textures inside
//! them, and `.dungeondraft_map` files.

pub mod map;
pub mod pck;
pub mod stex;
pub mod texture;
pub mod variant;

pub use map::DdMap;
pub use pck::Pck;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Image(#[from] image::ImageError),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error("bad magic, expected {expected:?}")]
    BadMagic { expected: &'static str },
    #[error("unsupported pack version {0} (only Godot 3 v1 packs are supported)")]
    UnsupportedPackVersion(u32),
    #[error("unsupported: {0}")]
    Unsupported(String),
    #[error("corrupt data: {0}")]
    Corrupt(String),
    #[error("not found: {0}")]
    NotFound(String),
}
