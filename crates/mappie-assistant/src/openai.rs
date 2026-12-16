//! GPT, through OpenAI's Responses API.

use std::time::Duration;

use serde_json::{Value, json};

use crate::http::{Server, png};
use crate::provider::{Answer, Call, Next, Provider, Reply, Stop, Tool, Usage};

const URL: &str = "https://api.openai.com/v1/responses";
/// Room for thinking and a long batch of placements.
const MAX_TOKENS: u32 = 16_000;
const TIMEOUT: Duration = Duration::from_secs(300);

pub struct OpenAi {
    server: Server,
    model: String,
    /// How hard it thinks: "low", "medium" or "high".
    effort: String,
    /// The conversation: messages, thinking, calls and their results.
    items: Vec<Value>,
}

impl OpenAi {
    pub fn new(key: &str, model: impl Into<String>, effort: &str) -> Self {
        let headers = vec![("authorization", format!("Bearer {key}"))];
        Self {
            server: Server::new("OpenAI", TIMEOUT, headers),
            model: model.into(),
            effort: effort.into(),
            items: Vec::new(),
        }
    }

    fn body(&self, system: &str, tools: &[Tool], items: &[Value]) -> Value {
        let tools: Vec<Value> = tools
            .iter()
            .map(|t| {
                json!({
                    "type": "function",
                    "name": t.name,
                    "description": t.description,
                    "parameters": t.input,
                    // It would have every field filled in.
                    "strict": false,
                })
            })
            .collect();
        json!({
            "model": self.model,
            "instructions": system,
            "input": items,
            "tools": tools,
            "reasoning": {"effort": self.effort},
            "max_output_tokens": MAX_TOKENS,
            // Nothing is kept there; all of it is sent each time.
            "store": false,
        })
    }
}

impl Provider for OpenAi {
    fn send(
        &mut self,
        system: &str,
        tools: &[Tool],
        next: Next,
        stop: &Stop,
    ) -> Result<Reply, String> {
        let mut items = self.items.clone();
        match next {
            Next::Prompt(text) => items.push(json!({"role": "user", "content": text})),
            Next::Answers(answers) => {
                for a in &answers {
                    items.push(result(a)?);
                }
            }
        }
        let response = self
            .server
            .post(URL, &self.body(system, tools, &items), stop)?;
        let reply = read(&response)?;
        // Sent back as they came, thinking included.
        items.extend(response["output"].as_array().into_iter().flatten().cloned());
        self.items = items;
        Ok(reply)
    }

    fn clear(&mut self) {
        self.items.clear();
    }
}

/// A call's answer as the API takes it.
fn result(a: &Answer) -> Result<Value, String> {
    let mut output = vec![json!({"type": "input_text", "text": a.text})];
    if let Some(p) = &a.picture {
        let url = format!("data:image/png;base64,{}", png(p)?);
        output.push(json!({"type": "input_image", "image_url": url}));
    }
    Ok(json!({"type": "function_call_output", "call_id": a.id, "output": output}))
}

fn read(response: &Value) -> Result<Reply, String> {
    if response["status"] == "incomplete" {
        return Err(match response["incomplete_details"]["reason"].as_str() {
            Some("max_output_tokens") => "GPT's answer was cut off for being too long".into(),
            why => format!("GPT stopped early: {}", why.unwrap_or("no reason given")),
        });
    }
    if let Some(why) = response["error"]["message"].as_str() {
        return Err(format!("GPT failed: {why}"));
    }
    let mut reply = Reply::default();
    for item in response["output"].as_array().into_iter().flatten() {
        match item["type"].as_str() {
            Some("message") => {
                for part in item["content"].as_array().into_iter().flatten() {
                    if part["type"] == "refusal" {
                        return Err("GPT declined this request".into());
                    }
                    reply.text += part["text"].as_str().unwrap_or_default();
                }
            }
            Some("function_call") => reply.calls.push(Call {
                id: item["call_id"].as_str().unwrap_or_default().into(),
                name: item["name"].as_str().unwrap_or_default().into(),
                // If it isn't JSON, the tool says it makes no sense.
                input: item["arguments"]
                    .as_str()
                    .and_then(|a| serde_json::from_str(a).ok())
                    .unwrap_or_default(),
            }),
            _ => {}
        }
    }
    let usage = &response["usage"];
    let of_input = |what: &str| usage["input_tokens_details"][what].as_u64().unwrap_or(0);
    let (cache_read, cache_write) = (of_input("cached_tokens"), of_input("cache_write_tokens"));
    let input = usage["input_tokens"].as_u64().unwrap_or(0);
    reply.usage = Usage {
        input: input.saturating_sub(cache_read + cache_write),
        cache_read,
        cache_write,
        output: usage["output_tokens"].as_u64().unwrap_or(0),
    };
    Ok(reply)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::RgbaImage;

    #[test]
    fn replies_are_read_by_what_their_items_are() {
        let r = json!({
            "status": "completed",
            "error": null,
            "output": [
                {"type": "reasoning", "id": "r", "summary": [], "encrypted_content": "x"},
                {"type": "message", "content": [{"type": "output_text", "text": "Looking."}]},
                {"type": "function_call", "id": "f", "call_id": "c1", "name": "search_assets",
                 "arguments": "{\"queries\": [\"bed\"]}"},
                {"type": "function_call", "call_id": "c2", "name": "place", "arguments": "{oops"},
            ],
            "usage": {
                "input_tokens": 1000,
                "input_tokens_details": {"cached_tokens": 700, "cache_write_tokens": 200},
                "output_tokens": 7,
            },
        });
        let reply = read(&r).unwrap();
        assert_eq!(reply.text, "Looking.");
        assert_eq!(reply.calls[0].id, "c1");
        assert_eq!(reply.calls[0].input["queries"][0], "bed");
        assert_eq!(reply.calls[1].input, Value::Null);
        let u = reply.usage;
        assert_eq!((u.input, u.cache_read, u.cache_write), (100, 700, 200));
        let cut = json!({"status": "incomplete",
            "incomplete_details": {"reason": "max_output_tokens"}});
        assert!(read(&cut).unwrap_err().contains("too long"));
    }

    #[test]
    fn answers_carry_pictures() {
        let answer = Answer {
            id: "c1".into(),
            name: "see_assets".into(),
            text: "1 = 2/3".into(),
            picture: Some(RgbaImage::new(2, 2)),
            failed: false,
        };
        let r = result(&answer).unwrap();
        assert_eq!(r["call_id"], "c1");
        let url = r["output"][1]["image_url"].as_str().unwrap();
        assert!(url.starts_with("data:image/png;base64,"));
    }
}
