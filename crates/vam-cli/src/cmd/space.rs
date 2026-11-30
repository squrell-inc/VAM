//! `vam space`: list, create and rename Spaces. A Space is reached by its `sp_…` id; the label
//! is only a name the person chose (any characters, not unique, never a lookup key).

use anyhow::{Context, Result};
use clap::Subcommand;
use serde_json::{json, Value};

use crate::client::{self, Client};
use crate::config;
use crate::output::{self, ExitCode};

#[derive(Subcommand)]
pub enum SpaceCmd {
    /// List your Spaces: id, label, agent
    Ls,
    /// Create a Space for an agent
    Create {
        /// Agent URN the Space belongs to
        #[arg(long)]
        agent: String,
        /// Label for the Space (any characters)
        label: String,
    },
    /// Show a Space: its agent, pinned, previous and latest version
    Show {
        /// Space id (`sp_…`)
        space: String,
    },
    /// Move a Space to another version of its agent (default: the latest release)
    Upgrade {
        /// Space id (`sp_…`)
        space: String,
        /// A version like 1.3.0
        #[arg(long, conflicts_with_all = ["latest", "rollback"])]
        to: Option<String>,
        /// The newest release (the default)
        #[arg(long, conflicts_with = "rollback")]
        latest: bool,
        /// Go back to the version before the last change
        #[arg(long)]
        rollback: bool,
    },
    /// Rename a Space (the id stays)
    Rename {
        /// Space id (`sp_…`)
        space: String,
        /// New label
        label: String,
    },
}

/// `sp_` + 26 base32 characters (a-z, 2-7).
pub fn is_space_id(value: &str) -> bool {
    has_id_shape(value, "sp_")
}

/// `th_` + 26 base32 characters (a-z, 2-7).
pub fn is_thread_id(value: &str) -> bool {
    has_id_shape(value, "th_")
}

fn has_id_shape(value: &str, prefix: &str) -> bool {
    value.strip_prefix(prefix).is_some_and(|rest| {
        rest.len() == 26
            && rest
                .bytes()
                .all(|b| b.is_ascii_lowercase() || (b'2'..=b'7').contains(&b))
    })
}

/// A Space is named by its id; a label would reach nothing, so it is refused up front.
pub fn require_space_id(value: &str) -> Result<()> {
    if is_space_id(value.trim()) {
        return Ok(());
    }
    Err(output::fail(
        ExitCode::Usage,
        format!(
            "'{}' is not a Space id. A Space is reached by its id (sp_…), not by its label.\nList your Spaces with: vam space ls",
            value.trim()
        ),
    ))
}

/// A thread is named by its id.
pub fn require_thread_id(value: &str) -> Result<()> {
    if is_thread_id(value.trim()) {
        return Ok(());
    }
    Err(output::fail(
        ExitCode::Usage,
        format!(
            "'{}' is not a thread id. A thread is reached by its id (th_…), not by its label.\nList threads with: vam thread ls --space <sp_id>",
            value.trim()
        ),
    ))
}

/// `space sp_… (label) · thread th_… (label)`.
pub fn place_line(space: &str, space_label: &str, thread: &str, thread_label: &str) -> String {
    let show = |id: &str, label: &str| {
        if label.is_empty() {
            id.to_string()
        } else {
            format!("{id} ({label})")
        }
    };
    format!(
        "space {} · thread {}",
        show(space, &clean(space_label)),
        show(thread, &clean(thread_label))
    )
}

/// Labels are user text: control characters never reach the terminal.
fn clean(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).collect()
}

pub async fn run(host: Option<String>, token: Option<String>, cmd: SpaceCmd) -> Result<()> {
    let cfg = config::resolve(host, token).await?;
    let c = Client::new(&cfg)?;
    match cmd {
        SpaceCmd::Ls => ls(&c).await,
        SpaceCmd::Create { agent, label } => create(&c, &agent, &label).await,
        SpaceCmd::Show { space } => show(&c, &space).await,
        SpaceCmd::Upgrade {
            space,
            to,
            latest: _,
            rollback,
        } => upgrade(&c, &space, to, rollback).await,
        SpaceCmd::Rename { space, label } => rename(&c, &space, &label).await,
    }
}

async fn ls(c: &Client) -> Result<()> {
    let body = c
        .get("/v1/spaces?pageSize=200")
        .await
        .context("GET /v1/spaces")?;
    if output::is_json() {
        client::print_json(&body);
        return Ok(());
    }
    let value: Value = serde_json::from_str(&body).context("parse space list JSON")?;
    for line in render_list(&value) {
        println!("{line}");
    }
    Ok(())
}

pub(crate) fn render_list(value: &Value) -> Vec<String> {
    value["spaces"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|s| {
            format!(
                "{}\t{}\t{}",
                clean(s["spaceId"].as_str().unwrap_or("?")),
                clean(s["name"].as_str().unwrap_or("")),
                clean(s["agentUrn"].as_str().unwrap_or("-")),
            )
        })
        .collect()
}

async fn create(c: &Client, agent: &str, label: &str) -> Result<()> {
    let agent = agent.trim();
    let body = json!({ "agentUrn": agent, "label": label }).to_string();
    // A fresh key per invocation: a retried HTTP call is safe, a second command is a new Space.
    let key = client::new_idempotency_key();
    let resp = c
        .post_raw_json("/v1/spaces", &body, &key)
        .await
        .context("POST /v1/spaces")?;
    print_space(&resp)
}

async fn rename(c: &Client, space: &str, label: &str) -> Result<()> {
    require_space_id(space)?;
    let id = client::encode_path_segment(space.trim());
    let path = format!("/v1/spaces/{id}");
    let resp = c
        .patch_raw_json(&path, &json!({ "label": label }).to_string(), None)
        .await
        .with_context(|| format!("PATCH {path}"))?;
    print_space(&resp)
}

async fn show(c: &Client, space: &str) -> Result<()> {
    require_space_id(space)?;
    let id = client::encode_path_segment(space.trim());
    let path = format!("/v1/spaces/{id}");
    let body = c.get(&path).await.with_context(|| format!("GET {path}"))?;
    if output::is_json() {
        client::print_json(&body);
        return Ok(());
    }
    let v: Value = serde_json::from_str(&body).context("parse space JSON")?;
    for line in render_show(&v) {
        println!("{line}");
    }
    Ok(())
}

/// The lines of `vam space show`: agent and the version fields, all user-safe text.
pub(crate) fn render_show(v: &Value) -> Vec<String> {
    let text = |key: &str| clean(v[key].as_str().unwrap_or(""));
    let or_dash = |s: String| if s.is_empty() { "-".to_string() } else { s };
    let mut lines = vec![
        format!("space    {} ({})", text("spaceId"), text("name")),
        format!("agent    {}", or_dash(text("agentUrn"))),
        format!("pinned   {}", or_dash(text("agentVersion"))),
        format!("previous {}", or_dash(text("previousAgentVersion"))),
        format!("latest   {}", or_dash(text("latestVersion"))),
    ];
    if v["pinnedVersionYanked"].as_bool().unwrap_or(false) {
        lines.push(format!(
            "note     version {} was withdrawn by its publisher; upgrade to continue: vam space upgrade {}",
            text("agentVersion"),
            text("spaceId")
        ));
    } else if v["updateAvailable"].as_bool().unwrap_or(false) {
        lines.push(format!(
            "note     an update is available: vam space upgrade {}",
            text("spaceId")
        ));
    }
    lines
}

async fn upgrade(c: &Client, space: &str, to: Option<String>, rollback: bool) -> Result<()> {
    require_space_id(space)?;
    let id = client::encode_path_segment(space.trim());
    let path = format!("/v1/spaces/{id}/agent-version");
    let body = if rollback {
        json!({ "rollback": true })
    } else {
        json!({ "version": to.as_deref().map(str::trim).filter(|v| !v.is_empty()).unwrap_or("latest") })
    }
    .to_string();
    // A fresh key per invocation: a retried HTTP call replays, a second command is a new move.
    let key = client::new_idempotency_key();
    let resp = c
        .post_raw_json(&path, &body, &key)
        .await
        .with_context(|| format!("POST {path}"))?;
    if output::is_json() {
        client::print_json(&resp);
        return Ok(());
    }
    let v: Value = serde_json::from_str(&resp).context("parse space JSON")?;
    println!(
        "{} now runs {}",
        clean(v["spaceId"].as_str().unwrap_or("?")),
        clean(v["agentVersion"].as_str().unwrap_or("?"))
    );
    for thread in v["threadsStartingFresh"].as_array().into_iter().flatten() {
        println!(
            "thread {} used tools this version may not have; its next message continues in a new thread",
            clean(thread.as_str().unwrap_or("?"))
        );
    }
    Ok(())
}

fn print_space(body: &str) -> Result<()> {
    if output::is_json() {
        client::print_json(body);
        return Ok(());
    }
    let v: Value = serde_json::from_str(body).context("parse space JSON")?;
    println!(
        "{} ({})",
        clean(v["spaceId"].as_str().unwrap_or("?")),
        clean(v["name"].as_str().unwrap_or(""))
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SP: &str = "sp_k3q7xw2m5b4n6a7c3d2e3f4g5h";
    const TH: &str = "th_k3q7xw2m5b4n6a7c3d2e3f4g5h";

    #[test]
    fn ids_and_labels_are_told_apart() {
        assert!(is_space_id(SP) && !is_space_id(TH) && !is_space_id("assistant"));
        assert!(is_thread_id(TH) && !is_thread_id(SP) && !is_thread_id("main"));
        assert!(require_space_id("my notes").is_err());
        assert!(require_thread_id("main").is_err());
        assert!(require_space_id(&format!(" {SP} ")).is_ok());
    }

    #[test]
    fn the_place_line_shows_ids_and_labels() {
        assert_eq!(
            place_line(SP, "my notes", TH, "plan\u{1b}[2J"),
            format!("space {SP} (my notes) · thread {TH} (plan[2J)")
        );
        assert_eq!(
            place_line(SP, "", TH, ""),
            format!("space {SP} · thread {TH}")
        );
    }

    #[test]
    fn show_lists_the_versions_and_says_when_to_upgrade() {
        let v = json!({"spaceId": SP, "name": "n", "agentUrn": "urn:a", "agentVersion": "1.0.0",
            "latestVersion": "1.1.0", "updateAvailable": true});
        let lines = render_show(&v);
        assert!(lines.contains(&"pinned   1.0.0".to_string()));
        assert!(lines.contains(&"previous -".to_string()));
        assert!(lines
            .last()
            .unwrap()
            .contains(&format!("vam space upgrade {SP}")));
        let yanked = json!({"spaceId": SP, "agentVersion": "1.0.0", "pinnedVersionYanked": true});
        assert!(render_show(&yanked).last().unwrap().contains("withdrawn"));
    }

    #[test]
    fn the_list_shows_id_label_and_agent() {
        let v = json!({"spaces": [{"spaceId": SP, "name": "my notes", "agentUrn": "urn:a"}]});
        assert_eq!(render_list(&v), vec![format!("{SP}\tmy notes\turn:a")]);
    }
}
