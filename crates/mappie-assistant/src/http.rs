//! Talking to a provider's server.

use std::io::Cursor;
use std::time::Duration;

use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use image::{ImageFormat, RgbaImage};
use serde_json::Value;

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
    /// Answers aren't streamed, so `timeout` has to last for a whole one.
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
    pub fn post(&self, url: &str, body: &Value) -> Result<Value, String> {
        let mut wait = Duration::from_secs(2);
        let mut tries = 0;
        loop {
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
            std::thread::sleep(asked.map_or(wait, Duration::from_secs).min(LONGEST_WAIT));
            wait *= 2;
        }
    }

    fn unreached(&self, e: &ureq::Error) -> String {
        format!("couldn't reach {}: {e}", self.name)
    }

    fn checked(&self, status: u16, value: Result<Value, String>) -> Result<Value, String> {
        let name = self.name;
        match (status, value) {
            (200, Ok(value)) => Ok(value),
            // What they say about it can quote part of the key.
            (401, _) => Err(format!("{name} doesn't accept the API key")),
            (_, Ok(value)) => {
                // Ollama's error is only its message.
                let error = &value["error"];
                let why = error["message"].as_str().or(error.as_str());
                let why = why.unwrap_or("no reason given");
                Err(format!("{name} said no ({status}): {why}"))
            }
            (_, Err(e)) => Err(format!("{name}'s answer ({status}) can't be read: {e}")),
        }
    }
}

fn read(response: &mut ureq::http::Response<ureq::Body>) -> Result<Value, String> {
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
    use serde_json::json;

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
    }
}
