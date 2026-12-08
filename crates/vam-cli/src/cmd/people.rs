//! `vam people <q>`: find a colleague by name, to tag with `vam run --mention`.

use anyhow::Result;
use clap::Args;
use serde_json::Value;

use crate::client::{self, Client};
use crate::config;

#[derive(Args)]
pub struct PeopleArgs {
    /// The first letters of a name or username (2 to 64 characters).
    #[arg(value_name = "NAME")]
    pub q: String,
}

/// `GET /v1/people?q=...` for `q`, trimmed and percent-encoded.
fn path(q: &str) -> String {
    format!("/v1/people?q={}", client::encode_path_segment(q.trim()))
}

/// A readable view of a `GET /v1/people` body: label, username, whether she has an assistant, and
/// the user id `vam run --mention` takes.
pub fn people_lines(body: &Value) -> Vec<String> {
    let people = body["people"].as_array().cloned().unwrap_or_default();
    if people.is_empty() {
        return vec!["No one found. Try the first letters of a name or username.".to_string()];
    }
    let s = |p: &Value, k: &str| p.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let mut lines = vec![format!(
        "{:<24} {:<20} {:<9} USER ID",
        "LABEL", "USERNAME", "ASSISTANT"
    )];
    for p in &people {
        let assistant = if p["hasAssistant"].as_bool().unwrap_or(false) {
            "yes"
        } else {
            "no"
        };
        lines.push(format!(
            "{:<24} {:<20} {:<9} {}",
            s(p, "label"),
            s(p, "username"),
            assistant,
            s(p, "userId")
        ));
    }
    lines
}

pub async fn run(host: Option<String>, token: Option<String>, args: PeopleArgs) -> Result<()> {
    let q = args.q.trim().to_string();
    let n = q.chars().count();
    if !(2..=64).contains(&n) {
        return Err(crate::output::CliError {
            code: crate::output::ExitCode::Usage,
            message: "Wrong: the name must be 2 to 64 characters.\nFix: vam people ad".to_string(),
            http_status: None,
        }
        .into());
    }
    let cfg = config::resolve(host, token).await?;
    let c = Client::new(&cfg)?;
    let text = c.get(&path(&q)).await?;
    if crate::output::is_json() {
        client::print_json(&text);
    } else {
        for line in people_lines(&serde_json::from_str(&text)?) {
            println!("{line}");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn people_prints_matches() {
        let body = json!({"people": [
            {"userId": "usr_a", "label": "Ada Rao", "username": "ada", "hasAssistant": true},
            {"userId": "usr_n", "label": "nora", "username": "nora", "hasAssistant": false},
        ]});
        let lines = people_lines(&body);
        assert!(lines[0].starts_with("LABEL"), "{lines:?}");
        assert!(
            lines[1].contains("Ada Rao") && lines[1].contains("ada") && lines[1].contains("yes")
        );
        assert!(lines[1].ends_with("usr_a"));
        assert!(lines[2].contains("nora") && lines[2].contains("no "));
        assert_eq!(people_lines(&json!({"people": []})).len(), 1);
        assert_eq!(path(" ra o "), "/v1/people?q=ra%20o");
    }
}
