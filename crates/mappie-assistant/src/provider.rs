//! What the loop needs of an AI provider. Each keeps the conversation in its
//! own format, so that nothing it sent is lost or reworded on the way back.

use image::RgbaImage;
use serde_json::Value;

/// A tool the model can call.
pub struct Tool {
    pub name: &'static str,
    pub description: &'static str,
    /// The JSON Schema of its input.
    pub input: Value,
}

/// A call the model made.
#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    pub id: String,
    pub name: String,
    pub input: Value,
}

/// What a call came to.
pub struct Answer {
    pub id: String,
    /// The tool called.
    pub name: String,
    pub text: String,
    pub picture: Option<RgbaImage>,
    /// The call made no sense, rather than having a disappointing result.
    pub failed: bool,
}

/// What's sent to the model next.
pub enum Next {
    Prompt(String),
    Answers(Vec<Answer>),
}

/// What the model said. It's done if it called nothing.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Reply {
    pub text: String,
    pub calls: Vec<Call>,
    pub usage: Usage,
}

/// Tokens used.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Usage {
    /// Not counting what came from or went into the provider's cache.
    pub input: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub output: u64,
}

impl std::ops::AddAssign for Usage {
    fn add_assign(&mut self, other: Self) {
        self.input += other.input;
        self.cache_read += other.cache_read;
        self.cache_write += other.cache_write;
        self.output += other.output;
    }
}

pub trait Provider {
    /// Adds `next` to the conversation and waits for the reply. If it fails,
    /// the conversation is as it was, so it can be tried again.
    fn send(&mut self, system: &str, tools: &[Tool], next: Next) -> Result<Reply, String>;
    /// Starts over.
    fn clear(&mut self);
    /// Whether the model can look at pictures.
    fn sees(&self) -> bool {
        true
    }
}
