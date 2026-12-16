//! Talking to a provider's server.

use std::io::{BufRead, BufReader, Cursor, Read};
use std::time::Duration;

use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use image::{ImageFormat, RgbaImage};
use serde_json::{Value, json};

use crate::provider::{STOPPED, Stop};

/// How often a busy or failing server is tried again.
const RETRIES: u32 = 4;
const LONGEST_WAIT: Duration = Duration::from_secs(60);
/// The longest answer read, in bytes.
const MOST: u64 = 32 << 20;

pub struct Server {
    /// What it's called in errors.
    name: &'static str,
    agent: ureq::Agent,
    /// Sent with each request. They have the key, so they're never shown.
    headers: Vec<(&'static str, String)>,
}

impl Server {
    /// `timeout` has to last for a whole answer.
    pub fn new(
        name: &'static str,
        timeout: Duration,
        headers: Vec<(&'static str, String)>,
    ) -> Self {
        let config = ureq::Agent::config_builder()
            .timeout_global(Some(timeout))
            // Errors come with a body that says what's wrong.
            .http_status_as_error(false);
        Self {
            name,
            agent: config.build().into(),
            headers,
        }
    }

    pub fn get(&self, url: &str) -> Result<Value, String> {
        let mut request = self.agent.get(url);
        for (name, value) in &self.headers {
            request = request.header(*name, value);
        }
        let sent = request.call();
        let mut response = sent.map_err(|e| self.unreached(&e))?;
        let status = response.status().as_u16();
        self.checked(status, read(&mut response))
    }

    /// Posts `body`, and tries again if the server is busy.
    pub fn post(&self, url: &str, body: &Value, stop: &Stop) -> Result<Value, String> {
        self.send(url, body, stop, read)
    }

    /// Like [`Server::post`], for an answer that comes in parts as it's
    /// written, so `stop` can end it partway. Returns it all as one.
    pub fn post_streamed(&self, url: &str, body: &Value, stop: &Stop) -> Result<Value, String> {
        self.send(url, body, stop, |response| {
            if response.status() != 200 {
                return read(response);
            }
            joined(response.body_mut().with_config().limit(MOST).reader(), stop)
        })
    }

    fn send(
        &self,
        url: &str,
        body: &Value,
        stop: &Stop,
        read: impl Fn(&mut Response) -> Result<Value, String>,
    ) -> Result<Value, String> {
        let mut wait = Duration::from_secs(2);
        let mut tries = 0;
        loop {
            if stop.is_stopped() {
                return Err(STOPPED.into());
            }
            let mut request = self.agent.post(url);
            for (name, value) in &self.headers {
                request = request.header(*name, value);
            }
            let mut asked = None;
            let result = match request.send_json(body) {
                // Trying again would only take as long once more.
                Err(e @ ureq::Error::Timeout(_)) => return Err(self.unreached(&e)),
                Err(e) => Err(self.unreached(&e)),
                Ok(mut response) => {
                    let status = response.status().as_u16();
                    let after = response.headers().get("retry-after");
                    asked = after.and_then(|v| v.to_str().ok()?.parse().ok());
                    let value = read(&mut response);
                    // Out of credits, which waiting doesn't help.
                    let broke = value
                        .as_ref()
                        .is_ok_and(|v| v["error"]["type"] == "insufficient_quota");
                    let result = self.checked(status, value);
                    if !matches!(status, 429 | 500..) || broke {
                        return result;
                    }
                    result
                }
            };
            if tries == RETRIES {
                return result;
            }
            tries += 1;
            stop.wait(asked.map_or(wait, Duration::from_secs).min(LONGEST_WAIT))?;
            wait *= 2;
        }
    }

    fn unreached(&self, e: &ureq::Error) -> String {
        match e {
            ureq::Error::Timeout(_) => format!("{} didn't answer in time", self.name),
            e => format!("couldn't reach {}: {e}", self.name),
        }
    }

    fn checked(&self, status: u16, value: Result<Value, String>) -> Result<Value, String> {
        let name = self.name;
        match (status, value) {
            (200, Ok(value)) if value["error"].is_null() => Ok(value),
            // What they say about it can quote part of the key.
            (401, _) => Err(format!("{name} doesn't accept the API key")),
            (_, Ok(value)) => {
                // Ollama's error is only its message.
                let error = &value["error"];
                let why = error["message"].as_str().or(error.as_str());
                let why = why.unwrap_or("no reason given");
                // Anthropic has no status or type of its own for it.
                if error["type"] == "insufficient_quota" || why.contains("credit balance") {
                    return Err(format!(
                        "the {name} account is out of credits. More can be bought on {name}'s \
                         website, under Billing"
                    ));
                }
                if status == 429 {
                    return Err(format!(
                        "{name} only lets this account send so much a minute, and new accounts \
                         the least. Try again in a minute, or with a smaller model. It says: {why}"
                    ));
                }
                Err(format!("{name} said no ({status}): {why}"))
            }
            (_, Err(e)) if e == STOPPED => Err(e),
            (_, Err(e)) => Err(format!("{name}'s answer ({status}) can't be read: {e}")),
        }
    }
}

type Response = ureq::http::Response<ureq::Body>;

/// Puts an answer that came a JSON object a line back together: what its
/// message says is added up, and the rest is as the last line has it.
fn joined(body: impl Read, stop: &Stop) -> Result<Value, String> {
    let (mut text, mut thinking, mut calls) = (String::new(), String::new(), Vec::new());
    for line in BufReader::new(body).lines() {
        if stop.is_stopped() {
            return Err(STOPPED.into());
        }
        let line = line.map_err(|e| e.to_string())?;
        if line.trim().is_empty() {
            continue;
        }
        let mut part: Value = serde_json::from_str(&line).map_err(|e| e.to_string())?;
        if !part["error"].is_null() {
            return Ok(part);
        }
        let message = &mut part["message"];
        text += message["content"].as_str().unwrap_or_default();
        thinking += message["thinking"].as_str().unwrap_or_default();
        if let Some(more) = message["tool_calls"].as_array_mut() {
            calls.append(more);
        }
        if part["done"] == true {
            let mut message = json!({"role": "assistant", "content": text});
            if !thinking.is_empty() {
                message["thinking"] = thinking.into();
            }
            if !calls.is_empty() {
                message["tool_calls"] = calls.into();
            }
            part["message"] = message;
            return Ok(part);
        }
    }
    Err("it ended partway".into())
}

fn read(response: &mut Response) -> Result<Value, String> {
    let body = response.body_mut().with_config().limit(MOST);
    body.read_json().map_err(|e| e.to_string())
}

/// `picture` as a PNG in base64, as they all take them.
pub fn png(picture: &RgbaImage) -> Result<String, String> {
    let mut out = Cursor::new(Vec::new());
    picture
        .write_to(&mut out, ImageFormat::Png)
        .map_err(|e| format!("a picture couldn't be packed: {e}"))?;
    Ok(BASE64_STANDARD.encode(out.into_inner()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_say_why_but_never_quote_the_key() {
        let server = Server::new("OpenAI", Duration::from_secs(1), Vec::new());
        let said = |status, v| server.checked(status, Ok(v)).unwrap_err();
        let key = json!({"error": {"message": "Incorrect API key provided: sk-12***89"}});
        assert_eq!(said(401, key), "OpenAI doesn't accept the API key");
        let e = said(400, json!({"error": {"message": "no such model"}}));
        assert_eq!(e, "OpenAI said no (400): no such model");
        let e = said(404, json!({"error": "model 'x' not found"}));
        assert!(e.ends_with("model 'x' not found"));
        let low = "Your credit balance is too low to access the API";
        let e = said(400, json!({"error": {"message": low}}));
        assert!(e.contains("out of credits"), "{e}");
        let e = said(
            429,
            json!({"error": {"message": "Limit 10000", "type": "tokens"}}),
        );
        assert!(e.contains("a minute") && e.ends_with("Limit 10000"), "{e}");
    }

    #[test]
    fn answers_in_parts_come_out_whole() {
        let lines = concat!(
            r#"{"message": {"content": "", "thinking": "Hm"}, "done": false}"#,
            "\n",
            r#"{"message": {"content": "Do", "thinking": "m."}, "done": false}"#,
            "\n",
            r#"{"message": {"content": "ne", "tool_calls": [{"function": 1}]}, "done": false}"#,
            "\n",
            r#"{"message": {"content": ""}, "done": true, "eval_count": 8}"#,
            "\n",
        );
        let stop = Stop::default();
        let all = joined(lines.as_bytes(), &stop).unwrap();
        assert_eq!(all["message"]["content"], "Done");
        assert_eq!(all["message"]["thinking"], "Hmm.");
        assert_eq!(all["message"]["tool_calls"][0]["function"], 1);
        assert_eq!(all["eval_count"], 8);
        // Cut off, failed and stopped.
        let first = lines.lines().next().unwrap();
        assert!(joined(first.as_bytes(), &stop).is_err());
        let failed = joined(r#"{"error": "out of memory"}"#.as_bytes(), &stop);
        assert_eq!(failed.unwrap()["error"], "out of memory");
        stop.stop();
        assert_eq!(joined(lines.as_bytes(), &stop).unwrap_err(), STOPPED);
        assert!(stop.wait(Duration::from_secs(60)).is_err());
    }
}
