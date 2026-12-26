//! A pretend VAM for `vam node copies` that keeps every request, and a scripted terminal.
#![allow(dead_code)]

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};

pub struct PretendNode {
    pub url: String,
    pub state: Arc<Mutex<NodeState>>,
}

pub struct NodeState {
    /// What `GET /v1/node/copies` answers.
    pub settings: Value,
    /// Every request, as it came.
    pub requests: Vec<String>,
    /// Status and body for the next `PUT /v1/node/copies`, instead of taking it.
    pub refuse: Option<(u16, Value)>,
    /// How many times the settings can still be read. `None` is always.
    pub reads: Option<usize>,
}

pub fn no_settings() -> Value {
    json!({
        "enabled": false, "state": "off", "stateSince": null, "lastCopyAt": null, "appsCopied": 0,
        "appsWaiting": 0, "deletionsWaiting": 0, "lastError": null, "problems": [],
        "storageKeepsOldFiles": false, "storage": null, "key": null, "olderCopies": [],
        "updatedAt": null,
    })
}

pub fn working_settings() -> Value {
    json!({
        "enabled": true, "state": "working", "stateSince": "2026-12-24T18:02:11Z",
        "lastCopyAt": "2026-12-24T18:07:11Z", "appsCopied": 14, "appsWaiting": 0,
        "deletionsWaiting": 0, "lastError": null, "problems": [], "storageKeepsOldFiles": false,
        "storage": {
            "endpoint": "https://storage.example", "region": "auto", "bucket": "acme-vam",
            "folder": "vam", "accessKeyId": "AK123", "secretKeyRef": "copies/storage-password",
        },
        "key": { "recipient": "age1old" }, "olderCopies": [],
        "updatedAt": "2026-12-24T17:00:00Z",
    })
}

impl NodeState {
    fn answer(&mut self, line: &str, body: &str) -> (u16, Value) {
        let missing = (
            404,
            json!({ "code": "NotFound", "message": "not here", "retryable": false }),
        );
        if line.starts_with("GET /v1/node/copies ") {
            match &mut self.reads {
                Some(0) => return (503, json!({ "message": "not now", "retryable": true })),
                Some(left) => *left -= 1,
                None => {}
            }
            return (200, self.settings.clone());
        }
        if line.starts_with("PUT /v1/secrets ") {
            return (200, json!({ "secret": {} }));
        }
        if !line.starts_with("PUT /v1/node/copies ") {
            return missing;
        }
        if let Some(refusal) = self.refuse.take() {
            return refusal;
        }
        let body: Value = serde_json::from_str(body).unwrap();
        for field in ["enabled", "storage", "key"] {
            self.settings[field] = body[field].clone();
        }
        let state = if body["enabled"] == true {
            "working"
        } else {
            "off"
        };
        self.settings["state"] = json!(state);
        (200, self.settings.clone())
    }
}

impl PretendNode {
    pub fn start(settings: Value) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let state = Arc::new(Mutex::new(NodeState {
            settings,
            requests: Vec::new(),
            refuse: None,
            reads: None,
        }));
        let shared = state.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut head = String::new();
                while !head.ends_with("\r\n\r\n") {
                    if reader.read_line(&mut head).unwrap_or(0) == 0 {
                        break;
                    }
                }
                let length = head.lines().find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    let is_length = name.eq_ignore_ascii_case("content-length");
                    is_length.then(|| value.trim().parse::<usize>().unwrap())
                });
                let mut body = vec![0; length.unwrap_or(0)];
                reader.read_exact(&mut body).unwrap();
                let body = String::from_utf8(body).unwrap();
                let (status, answer) = {
                    let mut state = shared.lock().unwrap();
                    state.requests.push(format!("{head}{body}"));
                    state.answer(&head, &body)
                };
                let answer = answer.to_string();
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\n\
                     content-length: {}\r\nconnection: close\r\n\r\n{answer}",
                    answer.len()
                );
            }
        });
        Self { url, state }
    }

    /// The bodies of the requests that begin with `line`.
    pub fn bodies(&self, line: &str) -> Vec<Value> {
        let state = self.state.lock().unwrap();
        let these = state.requests.iter().filter(|r| r.starts_with(line));
        these
            .map(|r| serde_json::from_str(r.split_once("\r\n\r\n").unwrap().1).unwrap())
            .collect()
    }

    /// How many requests would change something.
    pub fn changes(&self) -> usize {
        let state = self.state.lock().unwrap();
        let changing = state.requests.iter().filter(|r| !r.starts_with("GET "));
        changing.count()
    }
}

/// The recovery key in what a terminal showed.
pub fn key_in(shown: &str) -> Option<String> {
    let from = &shown[shown.find("AGE-SECRET-KEY-1")?..];
    let end = from.find(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))?;
    Some(from[..end].to_string())
}

/// The right answer to a question about the key.
pub fn right_answer(key: &str, question: &str) -> String {
    if question.contains("last 6") {
        return key[key.len() - 6..].to_string();
    }
    let before = question.split_once("after ").unwrap().1;
    let before = before.split_once(' ').unwrap().0;
    let after = key.split_once(before).unwrap().1;
    after[..6].to_string()
}
