//! Models on the user's own computer, or another of theirs, through Ollama.

use std::time::Duration;

use serde_json::{Value, json};

use crate::http::{Server, png};
use crate::provider::{Answer, Call, Next, Provider, Reply, Stop, Tool, Usage};

pub const ADDRESS: &str = "http://localhost:11434";
/// It's as fast as the computer it's on, and first has to load the model.
const TIMEOUT: Duration = Duration::from_secs(1800);
const LIST_TIMEOUT: Duration = Duration::from_secs(10);
/// How much of a conversation the model can have in mind, in tokens. Ollama
/// silently forgets the start of a longer one, and its own default of 4096
/// doesn't hold even one request. More takes more memory.
const CONTEXT: u64 = 32_768;

/// A model Ollama has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Model {
    pub name: String,
    /// It can call tools, without which it's of no use here.
    pub tools: bool,
    pub sees: bool,
    /// It runs on this server of someone else's, not locally.
    pub remote: Option<String>,
    /// The longest conversation it can have in mind, in tokens.
    context: Option<u64>,
}

/// `address` in full: people give it as Ollama's own OLLAMA_HOST takes it,
/// which can be just "192.168.1.50".
fn full(address: &str) -> String {
    let address = address.trim().trim_end_matches('/');
    if address.contains("://") {
        return address.into();
    }
    match address.rsplit_once(':') {
        Some((_, port)) if port.parse::<u16>().is_ok() => format!("http://{address}"),
        _ => format!("http://{address}:11434"),
    }
}

/// The models the Ollama at `address` has.
pub fn models(address: &str) -> Result<Vec<Model>, String> {
    let server = Server::new("Ollama", LIST_TIMEOUT, Vec::new());
    let address = full(address);
    let list = server.get(&format!("{address}/api/tags"))?;
    let list = list["models"].as_array().into_iter().flatten();
    list.filter_map(|m| Some((m, m["name"].as_str()?)))
        .map(|(m, name)| {
            let url = format!("{address}/api/show");
            let more = server.post(&url, &json!({"model": name}), &Stop::default())?;
            Ok(model(name, m, &more))
        })
        .collect()
}

/// What the list and the model's own details say of it.
fn model(name: &str, listed: &Value, more: &Value) -> Model {
    let can = |what: &str| {
        let all = more["capabilities"].as_array();
        all.is_some_and(|c| c.iter().any(|c| c == what))
    };
    let info = more["model_info"].as_object();
    let context = info.and_then(|i| i.iter().find(|(k, _)| k.ends_with(".context_length")));
    let remote = listed["remote_host"].as_str().filter(|h| !h.is_empty());
    Model {
        name: name.into(),
        tools: can("tools"),
        sees: can("vision"),
        remote: remote.map(Into::into),
        context: context.and_then(|(_, n)| n.as_u64()),
    }
}

pub struct Ollama {
    server: Server,
    address: String,
    model: Model,
    messages: Vec<Value>,
}

impl Ollama {
    pub fn new(address: &str, model: Model) -> Self {
        Self {
            server: Server::new("Ollama", TIMEOUT, Vec::new()),
            address: full(address),
            model,
            messages: Vec::new(),
        }
    }

    fn body(&self, system: &str, tools: &[Tool], messages: &[Value]) -> Value {
        // Not all models are shown what's in a list by how Ollama words it for
        // them (gpt-oss isn't), so the description says it all too.
        let tools: Vec<Value> = tools
            .iter()
            .map(|t| {
                json!({"type": "function", "function": {
                    "name": t.name,
                    "description": format!("{}\nIts input: {}", t.description, t.input),
                    "parameters": t.input,
                }})
            })
            .collect();
        let mut all = vec![json!({"role": "system", "content": system})];
        all.extend_from_slice(messages);
        json!({
            "model": self.model.name,
            "messages": all,
            "tools": tools,
            // So that it can be stopped, and the computer it's on left alone.
            "stream": true,
            "options": {"num_ctx": self.model.context.unwrap_or(CONTEXT).min(CONTEXT)},
        })
    }
}

impl Provider for Ollama {
    fn send(
        &mut self,
        system: &str,
        tools: &[Tool],
        next: Next,
        stop: &Stop,
    ) -> Result<Reply, String> {
        let mut messages = self.messages.clone();
        match next {
            Next::Prompt(text) => messages.push(json!({"role": "user", "content": text})),
            Next::Answers(answers) => messages.extend(results(&answers)?),
        }
        let url = format!("{}/api/chat", self.address);
        let response =
            self.server
                .post_streamed(&url, &self.body(system, tools, &messages), stop)?;
        let reply = read(&response)?;
        messages.push(response["message"].clone());
        self.messages = messages;
        Ok(reply)
    }

    fn clear(&mut self) {
        self.messages.clear();
    }

    fn sees(&self) -> bool {
        self.model.sees
    }
}

/// Calls' answers as the API takes them. Its docs only have pictures in the
/// user's messages, so they follow in one.
fn results(answers: &[Answer]) -> Result<Vec<Value>, String> {
    let mut out: Vec<Value> = answers
        .iter()
        .map(|a| json!({"role": "tool", "tool_name": a.name, "content": a.text}))
        .collect();
    let pictures = answers.iter().filter_map(|a| a.picture.as_ref());
    let pictures = pictures.map(png).collect::<Result<Vec<_>, _>>()?;
    if !pictures.is_empty() {
        out.push(json!({
            "role": "user",
            "content": "The pictures see_assets shows:",
            "images": pictures,
        }));
    }
    Ok(out)
}

fn read(response: &Value) -> Result<Reply, String> {
    if response["done_reason"] == "length" {
        return Err("the model ran out of room for its answer".into());
    }
    let message = &response["message"];
    let calls = message["tool_calls"].as_array().into_iter().flatten();
    let used = |what: &str| response[what].as_u64().unwrap_or(0);
    let cache_read = used("prompt_eval_cached_count");
    Ok(Reply {
        text: message["content"].as_str().unwrap_or_default().into(),
        calls: calls
            .map(|c| Call {
                // It goes by their order.
                id: String::new(),
                name: c["function"]["name"].as_str().unwrap_or_default().into(),
                input: c["function"]["arguments"].clone(),
            })
            .collect(),
        usage: Usage {
            input: used("prompt_eval_count").saturating_sub(cache_read),
            cache_read,
            cache_write: 0,
            output: used("eval_count"),
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::RgbaImage;

    #[test]
    fn models_say_what_they_can_do() {
        let more = json!({
            "capabilities": ["completion", "tools", "vision"],
            "model_info": {"gemma4.block_count": 5, "gemma4.context_length": 8192},
        });
        let m = model("gemma4:12b", &json!({"name": "gemma4:12b"}), &more);
        assert!(m.tools && m.sees && m.remote.is_none());
        let o = Ollama::new("http://pc:11434/", m);
        assert_eq!(o.address, "http://pc:11434");
        assert_eq!(full("192.168.1.50"), "http://192.168.1.50:11434");
        assert_eq!(full("pc:8080"), "http://pc:8080");
        assert_eq!(full("https://pc/ollama"), "https://pc/ollama");
        // No more than it can do.
        let body = o.body("", &[], &[]);
        assert_eq!(body["options"]["num_ctx"], 8192);
        let cloud = json!({"remote_host": "https://ollama.com"});
        let m = model("big", &cloud, &json!({"capabilities": ["completion"]}));
        assert!(!m.tools && !m.sees);
        assert_eq!(m.remote.as_deref(), Some("https://ollama.com"));
    }

    #[test]
    fn calls_are_answered_in_order_and_pictures_follow() {
        let r = json!({
            "message": {"role": "assistant", "content": "", "tool_calls": [
                {"function": {"name": "see_assets", "arguments": {"ids": ["1"]}}},
            ]},
            "done_reason": "stop", "prompt_eval_count": 90, "eval_count": 8,
        });
        let reply = read(&r).unwrap();
        assert_eq!(reply.calls[0].input["ids"][0], "1");
        assert_eq!((reply.usage.input, reply.usage.output), (90, 8));
        let answer = Answer {
            id: String::new(),
            name: "see_assets".into(),
            text: "1 = 1/1".into(),
            picture: Some(RgbaImage::new(2, 2)),
            failed: false,
        };
        let sent = results(&[answer]).unwrap();
        assert_eq!(sent[0]["tool_name"], "see_assets");
        assert_eq!(sent[1]["role"], "user");
        assert_eq!(sent[1]["images"].as_array().unwrap().len(), 1);
    }

    /// Reads a request, then answers it a line at a time, as Ollama does.
    /// Returns how many lines it got to send.
    fn serve(lines: usize) -> (String, std::thread::JoinHandle<usize>) {
        use std::io::{BufRead, BufReader, Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let served = std::thread::spawn(move || {
            let (mut out, _) = listener.accept().unwrap();
            let mut from = BufReader::new(out.try_clone().unwrap());
            let (mut line, mut length) = (String::new(), 0);
            while from.read_line(&mut line).unwrap() > 2 {
                let lower = line.to_lowercase();
                if let Some(n) = lower.strip_prefix("content-length:") {
                    length = n.trim().parse().unwrap();
                }
                line.clear();
            }
            from.read_exact(&mut vec![0; length]).unwrap();
            let head = "HTTP/1.1 200 OK\r\nContent-Type: application/x-ndjson\r\n\
                        Connection: close\r\n\r\n";
            out.write_all(head.as_bytes()).unwrap();
            for i in 1..=lines {
                let part = json!({"message": {"content": "a"}, "done": i == lines});
                if writeln!(out, "{part}").is_err() {
                    return i - 1;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            lines
        });
        (address, served)
    }

    #[test]
    fn it_can_be_stopped_partway_through_an_answer() {
        let m = model("m", &json!({}), &json!({}));
        let (address, served) = serve(5);
        let mut o = Ollama::new(&address, m.clone());
        let stop = Stop::default();
        let reply = o.send("", &[], Next::Prompt("hi".into()), &stop);
        assert_eq!(reply.unwrap().text, "aaaaa");
        assert_eq!(o.messages.len(), 2);
        assert_eq!(served.join().unwrap(), 5);

        let (address, served) = serve(1000);
        let mut o = Ollama::new(&address, m);
        let told = stop.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            told.stop();
        });
        let reply = o.send("", &[], Next::Prompt("hi".into()), &stop);
        assert_eq!(reply.unwrap_err(), crate::provider::STOPPED);
        // Hanging up is what makes Ollama stop.
        assert!(served.join().unwrap() < 1000);
    }
}
