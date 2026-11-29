//! `vam apps`: shared Apps, the owner-side unit a Space belongs to. The CLI holds no authority:
//! it calls `/v1/apps` and prints what vamd decided.

use anyhow::Result;
use clap::{Args, Subcommand};
use serde_json::{json, Value};

use crate::client::{self, encode_path_segment, resolve_idempotency_key, Client};
use crate::cmd::access::{clean, table};
use crate::output;

#[derive(Subcommand)]
pub enum AppsCmd {
    /// Create a shared App pinned to a released version of an agent you may use.
    Create(CreateArgs),
    /// List your Apps (the personal App each agent gets, and any shared App).
    List(ListArgs),
    /// Show one App.
    Show(ShowArgs),
    /// Deactivate a shared App. Idempotent.
    Deactivate(ShowArgs),
}

#[derive(Args)]
pub struct CreateArgs {
    /// A name for the App.
    pub name: String,
    /// The agent URN.
    #[arg(long)]
    pub agent: String,
    /// A released X.Y.Z (default: the latest released version, stored exact).
    #[arg(long)]
    pub version: Option<String>,
    /// Reuse this idempotency key (default: mint a fresh key).
    #[arg(long)]
    pub idempotency_key: Option<String>,
}

#[derive(Args)]
pub struct ListArgs {
    /// Only `personal` or only `shared` Apps.
    #[arg(long, value_parser = ["personal", "shared"])]
    pub kind: Option<String>,
    /// List another user's Apps (needs `users:admin`).
    #[arg(long)]
    pub owner: Option<String>,
    /// Follow every page.
    #[arg(long)]
    pub all: bool,
    /// Rows per page (vamd default 50, at most 1000).
    #[arg(long)]
    pub page_size: Option<u32>,
}

#[derive(Args)]
pub struct ShowArgs {
    /// The App id (`app_...`).
    pub id: String,
    /// Reuse this idempotency key (deactivate only).
    #[arg(long)]
    pub idempotency_key: Option<String>,
}

fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

/// The `vam apps list` table.
pub fn format_list(body: &str) -> String {
    let Ok(v) = serde_json::from_str::<Value>(body) else {
        return body.to_string();
    };
    let apps = v["apps"].as_array().cloned().unwrap_or_default();
    if apps.is_empty() {
        return "no apps".to_string();
    }
    let rows: Vec<Vec<String>> = apps
        .iter()
        .map(|a| {
            vec![
                text(a, "appId").to_string(),
                text(a, "name").to_string(),
                text(a, "kind").to_string(),
                text(a, "agentUrn").to_string(),
                text(a, "agentVersion").to_string(),
                if a.get("deactivatedAt").is_some() {
                    "deactivated".to_string()
                } else {
                    "active".to_string()
                },
            ]
        })
        .collect();
    table(&["APP", "NAME", "KIND", "AGENT", "VERSION", "STATE"], &rows)
}

/// One App, a line per field.
pub fn format_app(body: &str) -> String {
    let Ok(a) = serde_json::from_str::<Value>(body) else {
        return body.to_string();
    };
    let mut lines = vec![
        format!("app {}", clean(text(&a, "appId"))),
        format!("name {}", clean(text(&a, "name"))),
        format!("kind {}", clean(text(&a, "kind"))),
        format!("agent {}", clean(text(&a, "agentUrn"))),
    ];
    let version = text(&a, "agentVersion");
    if !version.is_empty() {
        lines.push(format!("version {}", clean(version)));
    }
    lines.push(format!("owner {}", clean(text(&a, "ownerUserId"))));
    match a.get("deactivatedAt").and_then(Value::as_str) {
        Some(t) => lines.push(format!("deactivated {}", clean(t))),
        None => lines.push("state active".to_string()),
    }
    lines.join("\n")
}

fn app_path(id: &str) -> String {
    format!("/v1/apps/{}", encode_path_segment(id.trim()))
}

fn print_app(body: &str) {
    if output::is_json() {
        client::print_json(body);
    } else {
        println!("{}", format_app(body));
    }
}

pub async fn run(host: Option<String>, token: Option<String>, cmd: AppsCmd) -> Result<()> {
    let cfg = crate::config::resolve(host, token).await?;
    let c = &Client::new(&cfg)?;
    match cmd {
        AppsCmd::Create(a) => {
            let mut body = json!({ "name": a.name, "agentUrn": a.agent.trim() });
            if let Some(v) = a
                .version
                .as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty())
            {
                body["agentVersion"] = v.into();
            }
            let key = resolve_idempotency_key(a.idempotency_key);
            let out = c.post_raw_json("/v1/apps", &body.to_string(), &key).await?;
            print_app(&out);
        }
        AppsCmd::List(a) => {
            let mut query: Vec<String> = Vec::new();
            if let Some(k) = &a.kind {
                query.push(format!("kind={k}"));
            }
            if let Some(o) = &a.owner {
                query.push(format!("ownerUserId={}", encode_path_segment(o)));
            }
            if let Some(n) = a.page_size {
                query.push(format!("pageSize={n}"));
            }
            let path = if query.is_empty() {
                "/v1/apps".to_string()
            } else {
                format!("/v1/apps?{}", query.join("&"))
            };
            let body = client::list_paged(c, &path, "apps", a.all).await?;
            if output::is_json() {
                client::print_json(&body);
            } else {
                println!("{}", format_list(&body));
            }
        }
        AppsCmd::Show(a) => print_app(&c.get(&app_path(&a.id)).await?),
        AppsCmd::Deactivate(a) => {
            let key = resolve_idempotency_key(a.idempotency_key);
            let path = format!("{}/deactivate", app_path(&a.id));
            print_app(&c.post_raw_json(&path, "{}", &key).await?);
        }
    }
    Ok(())
}
