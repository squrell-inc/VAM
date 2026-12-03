//! `vam pa` (your assistant) and the node default behind `vam node pa`.

use anyhow::Result;
use clap::Subcommand;
use serde_json::{json, Value};

use super::access::resolve_agent;
use crate::client::{self, resolve_idempotency_key, Client};
use crate::config;

#[derive(Subcommand)]
pub enum PaCmd {
    /// Pick the agent "My assistant" opens, optionally with one of your Spaces bound to it.
    Set {
        /// Agent URN or short name.
        agent: String,
        /// One of your own Spaces, bound to the same agent.
        #[arg(long, value_name = "SP_ID")]
        space: Option<String>,
        #[arg(long)]
        idempotency_key: Option<String>,
    },
    /// Clear your pick and print what you now get.
    Clear {
        #[arg(long)]
        idempotency_key: Option<String>,
    },
}

#[derive(Subcommand)]
pub enum NodePaCmd {
    /// Set the node default assistant (`brokers:admin`).
    Set {
        /// Agent URN or short name.
        agent: String,
        #[arg(long)]
        idempotency_key: Option<String>,
    },
    /// Clear the node default.
    Clear {
        #[arg(long)]
        idempotency_key: Option<String>,
    },
}

fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

/// The member's assistant: one `key: value` line each, or `No assistant set`.
pub fn format_pa(primary: Option<&Value>) -> String {
    let Some(p) = primary.filter(|p| p.is_object()) else {
        return "No assistant set".into();
    };
    let space = match text(p, "spaceId") {
        "" => "-",
        s => s,
    };
    let stale = p.get("stale").and_then(Value::as_bool).unwrap_or(false);
    let mut out = format!(
        "agent: {}\nlabel: {}\nspace: {}\nsource: {}\nstale: {}",
        text(p, "agentUrn"),
        text(p, "label"),
        space,
        text(p, "source"),
        stale
    );
    if stale {
        out.push_str("\nyour pick is not usable; showing the node default");
    }
    out
}

pub fn format_clear(primary: Option<&Value>) -> String {
    match primary.filter(|p| p.is_object()) {
        Some(p) => format!(
            "Cleared. You now get {} (source {})",
            text(p, "agentUrn"),
            text(p, "source")
        ),
        None => "Cleared. No assistant set".into(),
    }
}

pub fn format_node(v: &Value) -> String {
    match v
        .get("agentUrn")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        Some(urn) => match text(v, "label") {
            "" => format!("Node default: {urn}"),
            l => format!("Node default: {urn} ({l})"),
        },
        None => "Node default: none".into(),
    }
}

fn primary_of(body: &str) -> Option<Value> {
    serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v.get("primaryAgent").cloned())
}

fn print_json_or(body: &str, human: impl FnOnce() -> String) {
    if crate::output::is_json() {
        client::print_json(body);
    } else {
        println!("{}", human());
    }
}

pub async fn run(host: Option<String>, token: Option<String>, cmd: Option<PaCmd>) -> Result<()> {
    let cfg = config::resolve(host, token).await?;
    let c = Client::new(&cfg)?;
    match cmd {
        None => {
            let body = c.get("/v1/me").await?;
            let p = primary_of(&body);
            let out = serde_json::to_string(&json!({ "primaryAgent": p }))?;
            if crate::output::is_json() {
                client::print_json(&out);
            } else {
                println!("{}", format_pa(p.as_ref()));
            }
        }
        Some(PaCmd::Set {
            agent,
            space,
            idempotency_key,
        }) => {
            let urn = resolve_agent(&c, &agent).await?;
            let mut req = json!({ "agentUrn": urn });
            if let Some(sp) = space {
                req["spaceId"] = json!(sp);
            }
            let key = resolve_idempotency_key(idempotency_key);
            let body = c
                .put_raw_json("/v1/me/primary-agent", &req.to_string(), Some(&key))
                .await?;
            print_json_or(&body, || format_pa(primary_of(&body).as_ref()));
        }
        Some(PaCmd::Clear { idempotency_key }) => {
            let key = resolve_idempotency_key(idempotency_key);
            let body = c
                .put_raw_json("/v1/me/primary-agent", r#"{"agentUrn":""}"#, Some(&key))
                .await?;
            print_json_or(&body, || format_clear(primary_of(&body).as_ref()));
        }
    }
    Ok(())
}

pub async fn run_node(c: &Client, cmd: Option<NodePaCmd>) -> Result<()> {
    let body = match cmd {
        None => c.get("/v1/node/primary-agent").await?,
        Some(NodePaCmd::Set {
            agent,
            idempotency_key,
        }) => {
            let urn = resolve_agent(c, &agent).await?;
            let key = resolve_idempotency_key(idempotency_key);
            c.put_raw_json(
                "/v1/node/primary-agent",
                &json!({ "agentUrn": urn }).to_string(),
                Some(&key),
            )
            .await?
        }
        Some(NodePaCmd::Clear { idempotency_key }) => {
            let key = resolve_idempotency_key(idempotency_key);
            c.put_raw_json("/v1/node/primary-agent", r#"{"agentUrn":""}"#, Some(&key))
                .await?
        }
    };
    print_json_or(&body, || {
        format_node(&serde_json::from_str(&body).unwrap_or(Value::Null))
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn none_says_no_assistant_set() {
        assert_eq!(format_pa(None), "No assistant set");
        assert_eq!(format_clear(None), "Cleared. No assistant set");
    }

    #[test]
    fn a_user_pick_prints_every_field() {
        let p = json!({"agentUrn":"urn:a","label":"Plain","spaceId":"sp_1","source":"user","stale":false});
        let t = format_pa(Some(&p));
        for s in ["urn:a", "Plain", "sp_1", "source: user", "stale: false"] {
            assert!(t.contains(s), "{t}");
        }
        assert!(!t.contains("not usable"));
    }

    #[test]
    fn a_missing_space_prints_a_dash() {
        let p = json!({"agentUrn":"urn:a","label":"P","source":"node","stale":false});
        assert!(format_pa(Some(&p)).contains("space: -"));
    }

    #[test]
    fn a_stale_pick_says_the_node_default_shows() {
        let p = json!({"agentUrn":"urn:n","label":"N","source":"node","stale":true});
        let t = format_pa(Some(&p));
        assert!(t.contains("stale: true") && t.contains("not usable"), "{t}");
    }

    #[test]
    fn clear_names_what_you_now_get() {
        let p = json!({"agentUrn":"urn:n","label":"N","source":"node","stale":false});
        assert_eq!(
            format_clear(Some(&p)),
            "Cleared. You now get urn:n (source node)"
        );
    }

    #[test]
    fn node_default_prints_urn_or_none() {
        assert_eq!(format_node(&json!({"agentUrn":null})), "Node default: none");
        assert_eq!(
            format_node(&json!({"agentUrn":"urn:a","label":"Plain"})),
            "Node default: urn:a (Plain)"
        );
    }
}
