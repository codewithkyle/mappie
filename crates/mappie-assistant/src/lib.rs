//! The AI assistant: what it's told about a room, and what it can do there.
//!
//! The model decides what goes in a room and how things relate; Mappie
//! works out exactly where. So nothing here gives it coordinates.

pub mod anthropic;
pub mod assistant;
pub mod drawn;
mod http;
pub mod names;
pub mod ollama;
pub mod openai;
pub mod place;
pub mod provider;
pub mod room;
pub mod search;
pub mod shape;
pub mod sheet;
pub mod tools;

pub use anthropic::Anthropic;
pub use assistant::{Assistant, Event, Outcome};
pub use drawn::{Drawn, DrawnSizes};
pub use ollama::Ollama;
pub use openai::OpenAi;
pub use place::{Change, Placement, Report, change, place};
pub use provider::{Provider, Stop, Usage};
pub use room::Room;
pub use search::{Assets, Style};
pub use shape::Block;
