//! `vam change-requests`: proposals an agent made that the first approver could not apply, sent
//! to the people who can. The CLI holds no authority: it calls the change-request routes and
//! prints what vamd decided. Agent-written text is cleaned and labelled as the agent's.

use anyhow::Result;
use clap::{Args, Subcommand};
use serde_json::{json, Value};

use crate::client::{self, resolve_idempotency_key, Client};
use crate::cmd::access::{clean, table};
use crate::output;

const IDEM_HELP: &str = "Reuse this idempotency key (default: mint a fresh key).";

#[derive(Subcommand)]
pub enum ChangeRequestsCmd {
    /// Proposals that wait for you (pending by default); `--mine` lists your own instead.
    Ls(LsArgs),
    /// Approve a proposal: the change is applied with your own rights.
    Approve(DecideArgs),
    /// Refuse a proposal.
    Refuse(DecideArgs),
}

#[derive(Args)]
pub struct LsArgs {
    /// Which proposals to list.
    #[arg(long, default_value = "pending", value_parser = ["pending", "approved", "refused", "failed", "all"])]
    pub state: String,
    /// Your own proposals, in every state they match.
    #[arg(long)]
    pub mine: bool,
    /// Follow every page.
    #[arg(long)]
    pub all: bool,
}

#[derive(Args)]
pub struct DecideArgs {
    /// The change request id (`vam change-requests ls`).
    pub id: String,
    /// A note the requester can read.
    #[arg(long)]
    pub reason: Option<String>,
    #[arg(long, help = IDEM_HELP)]
    pub idempotency_key: Option<String>,
}

fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

/// The list: host-written title first, the agent's own reason under it, labelled.
pub fn format_list(body: &str) -> String {
    let Ok(v) = serde_json::from_str::<Value>(body) else {
        return body.to_string();
    };
    let rows = v["requests"].as_array().cloned().unwrap_or_default();
    if rows.is_empty() {
        return "no change requests".to_string();
    }
    let cells: Vec<Vec<String>> = rows
        .iter()
        .map(|r| {
            vec![
                text(r, "id").to_string(),
                text(r, "state").to_string(),
                text(r, "agentUrn").to_string(),
                r.pointer("/card/title")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
            ]
        })
        .collect();
    let rendered = table(&["REQUEST", "STATE", "AGENT", "CHANGE"], &cells);
    let mut out = Vec::new();
    let mut lines = rendered.lines();
    out.extend(lines.next().map(str::to_string));
    for (line, r) in lines.zip(&rows) {
        out.push(line.to_string());
        out.extend(for_site_line(r));
        let reason = clean(text(r, "agentReason"));
        if !reason.is_empty() {
            out.push(format!("    the agent says: {reason}"));
        }
    }
    out.join("\n")
}

/// The website of a secret that an agent asks for, and who can use the secret.
pub fn for_site_line(card: &Value) -> Option<String> {
    let website = clean(text(card, "website"));
    if website.is_empty() {
        return None;
    }
    let who = match text(card, "forWhom") {
        "everyone" => "everyone",
        _ => "only you",
    };
    Some(format!("    for {website}, {who}"))
}

/// The decided row, then the host's sentence on what happened (a denial's fix carries one).
pub fn format_decided(body: &str) -> String {
    let v: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let r = &v["request"];
    let mut out = format!(
        "change request {} {}",
        clean(text(r, "id")),
        clean(text(r, "state"))
    );
    let note = clean(text(&v, "note"));
    if !note.is_empty() {
        out.push_str(&format!(". {note}"));
    }
    out
}

pub async fn run(
    host: Option<String>,
    token: Option<String>,
    cmd: ChangeRequestsCmd,
) -> Result<()> {
    let cfg = crate::config::resolve(host, token).await?;
    let c = &Client::new(&cfg)?;
    match cmd {
        ChangeRequestsCmd::Ls(a) => {
            let path = if a.mine {
                format!("/v1/change-requests?scope=mine&state={}", a.state)
            } else {
                format!("/v1/change-requests?state={}", a.state)
            };
            let body = client::list_paged(c, &path, "requests", a.all).await?;
            if output::is_json() {
                client::print_json(&body);
            } else {
                println!("{}", format_list(&body));
            }
        }
        ChangeRequestsCmd::Approve(a) => decide(c, a, "approve").await?,
        ChangeRequestsCmd::Refuse(a) => decide(c, a, "refuse").await?,
    }
    Ok(())
}

async fn decide(c: &Client, a: DecideArgs, decision: &str) -> Result<()> {
    let mut body = json!({ "decision": decision });
    if let Some(r) = a.reason.as_deref().map(str::trim).filter(|r| !r.is_empty()) {
        body["reason"] = json!(r);
    }
    let path = format!(
        "/v1/change-requests/{}/decide",
        client::encode_path_segment(&a.id)
    );
    let key = resolve_idempotency_key(a.idempotency_key);
    let out = c.post_raw_json(&path, &body.to_string(), &key).await?;
    if output::is_json() {
        client::print_json(&out);
    } else {
        println!("{}", format_decided(&out));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_labels_the_agents_reason_and_cleans_it() {
        let body = json!({"requests": [{
            "id": "crq_1", "state": "pending", "agentUrn": "urn:vam:agent:h/o/a",
            "agentReason": "needs it\u{1b}[31m now",
            "card": {"title": "Allow this agent to use the tool run"}
        }]})
        .to_string();
        let out = format_list(&body);
        assert!(out.contains("Allow this agent to use the tool run"));
        assert!(out.contains("the agent says: needs it[31m now"));
        assert!(!out.contains('\u{1b}'));
        assert_eq!(format_list("{\"requests\":[]}"), "no change requests");
    }

    #[test]
    fn a_decided_denial_fix_prints_the_hosts_note() {
        let body = json!({
            "request": {"id": "dnl_1", "state": "pending"},
            "note": "Sent to an org admin. Nothing has changed yet."
        })
        .to_string();
        assert_eq!(
            format_decided(&body),
            "change request dnl_1 pending. Sent to an org admin. Nothing has changed yet."
        );
    }
}
