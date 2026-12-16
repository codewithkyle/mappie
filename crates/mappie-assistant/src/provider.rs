//! What the loop needs of an AI provider. Each keeps the conversation in its
//! own format, so that nothing it sent is lost or reworded on the way back.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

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

/// Tells a request to stop, from another thread. Once told, it stays told.
#[derive(Debug, Clone, Default)]
pub struct Stop(Arc<AtomicBool>);

/// What a request that was told to stop fails with.
pub const STOPPED: &str = "it was stopped";

impl Stop {
    pub fn stop(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_stopped(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }

    /// Waits for `time`, or until told to stop, which fails.
    pub(crate) fn wait(&self, time: Duration) -> Result<(), String> {
        let until = Instant::now() + time;
        while !self.is_stopped() {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(());
            }
            std::thread::sleep(left.min(Duration::from_millis(100)));
        }
        Err(STOPPED.into())
    }
}

pub trait Provider: Send {
    /// Adds `next` to the conversation and waits for the reply. If it fails,
    /// the conversation is as it was, so it can be tried again. `stop` can
    /// cut the waiting short, though not always at once.
    fn send(
        &mut self,
        system: &str,
        tools: &[Tool],
        next: Next,
        stop: &Stop,
    ) -> Result<Reply, String>;
    /// Starts over.
    fn clear(&mut self);
    /// Whether the model can look at pictures.
    fn sees(&self) -> bool {
        true
    }
}
