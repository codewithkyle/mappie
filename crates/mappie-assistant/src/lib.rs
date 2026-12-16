//! The AI assistant: what it's told about a room, and what it can do there.
//!
//! The model decides what goes in a room and how things relate; Mappie
//! works out exactly where. So nothing here gives it coordinates.

pub mod drawn;
pub mod names;
pub mod place;
pub mod room;
pub mod search;
pub mod shape;
pub mod sheet;

pub use drawn::{Drawn, DrawnSizes};
pub use place::{Change, Placement, Report, change, place};
pub use room::Room;
pub use search::{Assets, Style};
pub use shape::Block;
