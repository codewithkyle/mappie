//! The AI assistant: what it's told about a room, and what it can do there.
//!
//! The model decides what goes in a room and how things relate; Mappie
//! works out exactly where. So nothing here gives it coordinates.

pub mod drawn;
pub mod names;
pub mod place;
pub mod room;
pub mod shape;

pub use drawn::{Drawn, DrawnSizes};
pub use place::{Placement, Report, place};
pub use room::Room;
pub use shape::Block;
