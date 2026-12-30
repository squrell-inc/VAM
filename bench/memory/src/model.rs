//! The chat model behind one trait (MBM-R13, MBM-R19). `OpenAiChat` talks to an OpenAI-compatible
//! `/chat/completions` at an explicit base URL, with the key read from an environment variable only;
//! `ScriptedChat` answers from a closure in tests.

use std::fmt;
#[cfg(test)]
use std::sync::atomic::{AtomicUsize, Ordering};

/// One completion and what it cost.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chat {
    pub text: String,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
}

/// A model that answers one prompt. Temperature 0 and the token cap are the caller's fixed choice.
pub trait ChatModel: Send + Sync {
    fn complete(&self, model: &str, prompt: &str, max_tokens: u32) -> Result<Chat, String>;
}

/// One message of a conversation in chat/completions form.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Turn {
    pub role: &'static str,
    pub content: String,
}

/// A call that gave no answer. `billed` says whether the provider may have charged for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallFail {
    pub message: String,
    pub billed: bool,
}

/// A model that answers a conversation, with no tools, no temperature and no reasoning asked for.
pub trait Converse: Send + Sync {
    fn converse(&self, model: &str, turns: &[Turn], max_tokens: u32) -> Result<Chat, CallFail>;
}

/// The waits before a request the endpoint refused for its rate is sent again.
const RATE_WAITS_SECS: [u64; 3] = [2, 4, 8];

/// The real endpoint. The key lives only in this struct; `Debug` hides it and nothing writes it.
pub struct OpenAiChat {
    base_url: String,
    key: String,
}

impl fmt::Debug for OpenAiChat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OpenAiChat")
            .field("base_url", &self.base_url)
            .field("key", &"<hidden>")
            .finish()
    }
}

/// The key is sent as a bearer token, so plain `http://` is refused unless the host is loopback.
pub fn check_base_url(base_url: &str) -> Result<(), String> {
    if base_url.starts_with("https://") {
        return Ok(());
    }
    if let Some(rest) = base_url.strip_prefix("http://") {
        let host = rest.split(['/', '?']).next().unwrap_or("");
        let host = if host.starts_with('[') {
            host.split(']')
                .next()
                .map(|h| format!("{h}]"))
                .unwrap_or_default()
        } else {
            host.rsplit_once(':')
                .map(|(h, _)| h.to_string())
                .unwrap_or_else(|| host.to_string())
        };
        if matches!(host.as_str(), "localhost" | "127.0.0.1" | "[::1]") {
            return Ok(());
        }
    }
    Err(format!(
        "--base-url must be https:// (plain http:// only for localhost): {base_url}"
    ))
}

impl OpenAiChat {
    /// Reads the key from `key_env`. The error names the variable, never a value.
    pub fn from_env(base_url: &str, key_env: &str) -> Result<Self, String> {
        check_base_url(base_url)?;
        let key = std::env::var(key_env)
            .ok()
            .filter(|k| !k.trim().is_empty())
            .ok_or_else(|| format!("the API key is not set: export {key_env}"))?;
        Ok(Self {
            base_url: base_url.trim_end_matches('/').to_string(),
            key: key.trim().to_string(),
        })
    }

    pub fn request_body(model: &str, prompt: &str, max_tokens: u32) -> String {
        serde_json::json!({
            "model": model,
            "messages": [{"role": "user", "content": prompt}],
            "temperature": 0,
            "max_tokens": max_tokens,
        })
        .to_string()
    }

    /// Reads `choices[0].message.content` and `usage` from a response body.
    pub fn parse_response(body: &str) -> Result<Chat, String> {
        let v: serde_json::Value =
            serde_json::from_str(body).map_err(|_| "the response is not JSON".to_string())?;
        let text = v["choices"][0]["message"]["content"]
            .as_str()
            .ok_or("the response has no message content")?
            .to_string();
        Ok(Chat {
            text,
            prompt_tokens: v["usage"]["prompt_tokens"].as_u64().unwrap_or(0),
            completion_tokens: v["usage"]["completion_tokens"].as_u64().unwrap_or(0),
        })
    }
}

impl OpenAiChat {
    /// One request with the key: the status and the body. The error holds no URL or key.
    fn send(&self, path: &str, body: Option<&str>) -> Result<(u16, String), String> {
        use vam_security::tls_roots::BundledRoots;
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| e.to_string())?;
        let url = format!("{}/{path}", self.base_url);
        rt.block_on(async {
            let client = reqwest::Client::builder()
                .bundled_roots()
                .timeout(std::time::Duration::from_secs(120))
                .build()
                .map_err(|e| e.to_string())?;
            let request = match body {
                Some(body) => client
                    .post(&url)
                    .header("content-type", "application/json")
                    .body(body.to_string()),
                None => client.get(&url),
            };
            let resp = request
                .bearer_auth(&self.key)
                .send()
                .await
                .map_err(|e| format!("{path}: {}", e.without_url()))?;
            let status = resp.status().as_u16();
            let text = resp.text().await.map_err(|e| e.without_url().to_string())?;
            Ok((status, text))
        })
    }

    /// The balances of `GET <base>/credits`, when it answers. Never the key.
    pub fn credits(&self) -> Option<String> {
        let (status, body) = self.send("credits", None).ok()?;
        let v: serde_json::Value = serde_json::from_str(&body).ok()?;
        let shown: Vec<String> = ["balance", "total_used"]
            .iter()
            .filter_map(|name| {
                let value = v.get(*name)?;
                let text = value
                    .as_str()
                    .map_or_else(|| value.to_string(), str::to_string);
                // Numbers only: nothing else of the body is shown.
                text.parse::<f64>().ok().map(|n| format!("{name} {n}"))
            })
            .collect();
        (status == 200 && !shown.is_empty()).then(|| shown.join(", "))
    }
}

impl ChatModel for OpenAiChat {
    fn complete(&self, model: &str, prompt: &str, max_tokens: u32) -> Result<Chat, String> {
        let body = Self::request_body(model, prompt, max_tokens);
        let (status, text) = self.send("chat/completions", Some(&body))?;
        if !(200..300).contains(&status) {
            return Err(format!("POST chat/completions: HTTP {status}"));
        }
        Self::parse_response(&text)
    }
}

impl Converse for OpenAiChat {
    fn converse(&self, model: &str, turns: &[Turn], max_tokens: u32) -> Result<Chat, CallFail> {
        let body = serde_json::json!({
            "model": model,
            "messages": turns,
            "max_tokens": max_tokens,
        })
        .to_string();
        let mut waits = RATE_WAITS_SECS.iter();
        loop {
            let (status, text) = self
                .send("chat/completions", Some(&body))
                .map_err(|message| CallFail {
                    message,
                    billed: true,
                })?;
            if (200..300).contains(&status) {
                return Self::parse_response(&text).map_err(|message| CallFail {
                    message,
                    billed: true,
                });
            }
            match waits.next().filter(|_| status == 429) {
                Some(secs) => std::thread::sleep(std::time::Duration::from_secs(*secs)),
                None => {
                    return Err(CallFail {
                        message: format!("HTTP {status}"),
                        billed: status >= 500,
                    })
                }
            }
        }
    }
}

#[cfg(test)]
type Script = dyn Fn(&str, &str) -> Result<Chat, String> + Send + Sync;

/// A scripted model for tests: the closure sees `(model, prompt)`. Counts calls, keeps prompts.
#[cfg(test)]
pub struct ScriptedChat {
    script: Box<Script>,
    calls: AtomicUsize,
}

#[cfg(test)]
impl ScriptedChat {
    pub fn new(
        script: impl Fn(&str, &str) -> Result<Chat, String> + Send + Sync + 'static,
    ) -> Self {
        Self {
            script: Box::new(script),
            calls: AtomicUsize::new(0),
        }
    }

    pub fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

#[cfg(test)]
impl ChatModel for ScriptedChat {
    fn complete(&self, model: &str, prompt: &str, _max_tokens: u32) -> Result<Chat, String> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        (self.script)(model, prompt)
    }
}

/// The script sees the turns as `role: content` blocks.
#[cfg(test)]
impl Converse for ScriptedChat {
    fn converse(&self, model: &str, turns: &[Turn], max_tokens: u32) -> Result<Chat, CallFail> {
        let prompt: Vec<String> = turns
            .iter()
            .map(|t| format!("{}: {}", t.role, t.content))
            .collect();
        self.complete(model, &prompt.join("\n\n"), max_tokens)
            .map_err(|message| CallFail {
                message,
                billed: true,
            })
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn plain_http_is_refused_unless_loopback() {
        assert!(super::check_base_url("https://api.example.invalid/v1").is_ok());
        assert!(super::check_base_url("http://localhost:8080/v1").is_ok());
        assert!(super::check_base_url("http://127.0.0.1/v1").is_ok());
        assert!(super::check_base_url("http://[::1]:9/v1").is_ok());
        assert!(super::check_base_url("http://api.example.invalid/v1").is_err());
        assert!(super::check_base_url("http://localhost.example.invalid/v1").is_err());
        assert!(super::check_base_url("ftp://x").is_err());
    }

    use super::*;

    #[test]
    fn the_response_and_usage_parse() {
        let body = r#"{"choices":[{"message":{"content":"hi"}}],"usage":{"prompt_tokens":7,"completion_tokens":2}}"#;
        let c = OpenAiChat::parse_response(body).unwrap();
        assert_eq!(
            (c.text.as_str(), c.prompt_tokens, c.completion_tokens),
            ("hi", 7, 2)
        );
        assert!(OpenAiChat::parse_response("{}").is_err());
        let b: serde_json::Value =
            serde_json::from_str(&OpenAiChat::request_body("m", "p", 64)).unwrap();
        assert_eq!(b["temperature"], 0);
        assert_eq!(b["max_tokens"], 64);
    }
}
