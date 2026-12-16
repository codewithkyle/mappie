//! Claude, through Anthropic's Messages API.

use std::io::Cursor;
use std::time::Duration;

use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use image::{ImageFormat, RgbaImage};
use serde_json::{Value, json};

use crate::provider::{Answer, Call, Next, Provider, Reply, Tool, Usage};

const URL: &str = "https://api.anthropic.com/v1/messages";
const VERSION: &str = "2026-10-21";
/// Room for thinking and a long batch of placements.
const MAX_TOKENS: u32 = 16_000;
/// A long answer takes minutes, as it isn't streamed.
const TIMEOUT: Duration = Duration::from_secs(300);
/// How often a busy or failing server is tried again.
const RETRIES: u32 = 4;

pub struct Anthropic {
    key: String,
    model: String,
    /// How hard it thinks: "low", "medium" or "high".
    effort: String,
    messages: Vec<Value>,
    agent: ureq::Agent,
}

impl Anthropic {
    pub fn new(key: impl Into<String>, model: impl Into<String>, effort: &str) -> Self {
        let config = ureq::Agent::config_builder()
            .timeout_global(Some(TIMEOUT))
            // Errors come with a body that says what's wrong.
            .http_status_as_error(false);
        Self {
            key: key.into(),
            model: model.into(),
            effort: effort.into(),
            messages: Vec::new(),
            agent: config.build().into(),
        }
    }

    fn body(&self, system: &str, tools: &[Tool], messages: &[Value]) -> Value {
        let tools: Vec<Value> = tools
            .iter()
            .map(|t| json!({"name": t.name, "description": t.description, "input_schema": t.input}))
            .collect();
        json!({
            "model": self.model,
            "max_tokens": MAX_TOKENS,
            "output_config": {"effort": self.effort},
            // The tools and instructions are the same every time, and the
            // conversation only grows, so both are worth caching.
            "system": [{
                "type": "text",
                "text": system,
                "cache_control": {"type": "ephemeral"},
            }],
            "cache_control": {"type": "ephemeral"},
            "tools": tools,
            "messages": messages,
        })
    }

    fn post(&self, body: &Value) -> Result<Value, String> {
        let mut wait = Duration::from_secs(2);
        for attempt in 0.. {
            let sent = self
                .agent
                .post(URL)
                .header("x-api-key", &self.key)
                .header("anthropic-version", VERSION)
                .send_json(body);
            let mut response = match sent {
                Ok(r) => r,
                // Never shown with the request, which has the key.
                Err(_) if attempt < RETRIES => {
                    std::thread::sleep(wait);
                    wait *= 2;
                    continue;
                }
                Err(e) => return Err(format!("couldn't reach Anthropic: {e}")),
            };
            let status = response.status().as_u16();
            let after = response.headers().get("retry-after");
            let after = after.and_then(|v| v.to_str().ok()?.parse().ok());
            if matches!(status, 429 | 500..) && attempt < RETRIES {
                std::thread::sleep(
                    after
                        .map_or(wait, Duration::from_secs)
                        .min(Duration::from_secs(60)),
                );
                wait *= 2;
                continue;
            }
            let value: Value = response
                .body_mut()
                .with_config()
                .limit(32 << 20)
                .read_json()
                .map_err(|e| format!("Anthropic's answer ({status}) can't be read: {e}"))?;
            if status != 200 {
                let why = value["error"]["message"]
                    .as_str()
                    .unwrap_or("no reason given");
                return Err(format!("Anthropic said no ({status}): {why}"));
            }
            return Ok(value);
        }
        unreachable!("the last attempt returns")
    }
}

impl Provider for Anthropic {
    fn send(&mut self, system: &str, tools: &[Tool], next: Next) -> Result<Reply, String> {
        let content = match next {
            Next::Prompt(text) => json!(text),
            Next::Answers(answers) => answers.iter().map(result).collect::<Result<_, _>>()?,
        };
        let mut messages = self.messages.clone();
        messages.push(json!({"role": "user", "content": content}));
        let response = self.post(&self.body(system, tools, &messages))?;
        let reply = read(&response)?;
        // Sent back as it came: thinking in it can't be changed or left out.
        messages.push(json!({"role": "assistant", "content": response["content"]}));
        self.messages = messages;
        Ok(reply)
    }

    fn clear(&mut self) {
        self.messages.clear();
    }
}

/// A call's answer as the API takes it.
fn result(a: &Answer) -> Result<Value, String> {
    let mut content = vec![json!({"type": "text", "text": a.text})];
    if let Some(p) = &a.picture {
        content.push(json!({
            "type": "image",
            "source": {"type": "base64", "media_type": "image/png", "data": png(p)?},
        }));
    }
    Ok(json!({
        "type": "tool_result",
        "tool_use_id": a.id,
        "content": content,
        "is_error": a.failed,
    }))
}

fn png(picture: &RgbaImage) -> Result<String, String> {
    let mut out = Cursor::new(Vec::new());
    picture
        .write_to(&mut out, ImageFormat::Png)
        .map_err(|e| format!("a picture couldn't be packed: {e}"))?;
    Ok(BASE64_STANDARD.encode(out.into_inner()))
}

fn read(response: &Value) -> Result<Reply, String> {
    match response["stop_reason"].as_str() {
        Some("refusal") => return Err("Claude declined this request".into()),
        Some("max_tokens") => return Err("Claude's answer was cut off for being too long".into()),
        _ => {}
    }
    let mut reply = Reply::default();
    let blocks = response["content"]
        .as_array()
        .map_or(&[][..], Vec::as_slice);
    for b in blocks {
        match b["type"].as_str() {
            Some("text") => reply.text += b["text"].as_str().unwrap_or_default(),
            Some("tool_use") => reply.calls.push(Call {
                id: b["id"].as_str().unwrap_or_default().into(),
                name: b["name"].as_str().unwrap_or_default().into(),
                input: b["input"].clone(),
            }),
            _ => {}
        }
    }
    let used = |what: &str| response["usage"][what].as_u64().unwrap_or(0);
    reply.usage = Usage {
        input: used("input_tokens"),
        cache_read: used("cache_read_input_tokens"),
        cache_write: used("cache_creation_input_tokens"),
        output: used("output_tokens"),
    };
    Ok(reply)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replies_are_read_by_what_their_blocks_are() {
        let r = json!({
            "stop_reason": "tool_use",
            "content": [
                {"type": "thinking", "thinking": "", "signature": "x"},
                {"type": "text", "text": "Looking."},
                {"type": "tool_use", "id": "t1", "name": "search_assets", "input": {"queries": ["bed"]}},
            ],
            "usage": {"input_tokens": 5, "output_tokens": 7, "cache_read_input_tokens": 900},
        });
        let reply = read(&r).unwrap();
        assert_eq!(reply.text, "Looking.");
        assert_eq!(reply.calls[0].name, "search_assets");
        assert_eq!(reply.usage.cache_read, 900);
        assert_eq!(reply.usage.output, 7);
        assert!(read(&json!({"stop_reason": "refusal", "content": []})).is_err());
    }

    #[test]
    fn requests_carry_no_key_and_answers_carry_pictures() {
        let a = Anthropic::new("secret-key", "claude-haiku-5-5", "medium");
        let body = a.body("Be good.", &[], &[]).to_string();
        assert!(!body.contains("secret-key"));
        let answer = Answer {
            id: "t1".into(),
            text: "1 = 2/3".into(),
            picture: Some(RgbaImage::new(2, 2)),
            failed: false,
        };
        let r = result(&answer).unwrap();
        assert_eq!(r["tool_use_id"], "t1");
        assert_eq!(r["content"][1]["source"]["media_type"], "image/png");
    }
}
