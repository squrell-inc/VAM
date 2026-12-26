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
    /// Deactivate a shared App and revoke its keys. Idempotent.
    Deactivate(ShowArgs),
    /// App keys: secrets a backend uses to read its own App. Never put one in a browser.
    Keys {
        #[command(subcommand)]
        command: KeysCmd,
    },
    /// An App's Spaces: the places its users, channels or tickets work in. They are the App's, not
    /// your own workspaces, so `vam space ls` never shows them.
    Spaces {
        #[command(subcommand)]
        command: SpacesCmd,
    },
    /// Move a shared App's pin to another released version of its agent. Every Space of the App
    /// follows at its next run; a run already started keeps the version it started with.
    Pin(PinArgs),
    /// An App's limit: a forbid-only Cedar policy that takes tools, files or hosts away from its
    /// runs. It can never add authority. The owner sets it while the App is staging; once it is
    /// prod only an org admin may.
    Limit {
        #[command(subcommand)]
        command: LimitCmd,
    },
    /// An App's switches: what its runs may do (ask, approvals, delegate, make pages, memory,
    /// tools, what the client can show). Switches only take power away. The owner sets them while
    /// the App is staging; once it is prod only an org admin may.
    Surface {
        #[command(subcommand)]
        command: SurfaceCmd,
    },
    /// Move a shared App between staging and prod (org admin only).
    Stage(StageArgs),
    /// An App's caps: concurrent runs and Space creates per minute. The owner sets them while the
    /// App is staging; once it is prod only an org admin may.
    Quota {
        #[command(subcommand)]
        command: QuotaCmd,
    },
    /// Runs, tokens and spend per Space of an App.
    Usage(UsageArgs),
    /// How long an App's idle Spaces live: `keep`, or `idle_ttl` (at most 30 days). The owner
    /// sets it while the App is staging; once it is prod only an org admin may.
    Retention {
        #[command(subcommand)]
        command: RetentionCmd,
    },
    /// An App's own secrets. A shared App's runs read these and never the owner's own secrets or
    /// connected accounts. Values are write-only.
    Secrets {
        #[command(subcommand)]
        command: AppSecretsCmd,
    },
    /// An App's runs, newest first: the runs its key started, owned by the App's owner.
    Runs {
        #[command(subcommand)]
        command: RunsCmd,
    },
    /// Move a shared App to another user (needs `users:admin`). Reassign before you deactivate
    /// the previous owner: deactivating a user revokes every key they own, App keys included.
    Reassign(ReassignArgs),
}

#[derive(Subcommand)]
pub enum SpacesCmd {
    /// List an App's Spaces, oldest first. The App's owner and its key may read.
    List(SpacesListArgs),
    /// Show one Space of an App with its threads.
    Show(SpacesShowArgs),
    /// Get the Space for a ref, or make it. Only an App key (set as the token) may call this;
    /// the owner's own key may not. The ref is yours and is never stored: only its hash is.
    GetOrCreate(SpacesGetOrCreateArgs),
    /// Keep a Space: it is never deleted for being idle (App key only).
    Keep(SpacesShowArgs),
    /// Erase a Space and its workspace now. If it has apps with data, say what becomes of them.
    Delete(SpacesDeleteArgs),
}

#[derive(Subcommand)]
pub enum QuotaCmd {
    /// Set one or both caps.
    Set(QuotaSetArgs),
    /// Show the App's caps.
    Show(ShowArgs),
}

#[derive(Args)]
pub struct QuotaSetArgs {
    /// The App id (`app_...`).
    pub id: String,
    /// Runs that may be in flight at once.
    #[arg(long)]
    pub max_concurrent_runs: Option<i64>,
    /// Spaces the App may make per minute.
    #[arg(long)]
    pub space_creates_per_minute: Option<i64>,
}

#[derive(Args)]
pub struct UsageArgs {
    /// The App id (`app_...`).
    pub id: String,
    /// Only this Space.
    #[arg(long)]
    pub space: Option<String>,
    /// Only runs created at or after this unix time.
    #[arg(long)]
    pub since: Option<i64>,
    /// Only runs created before this unix time.
    #[arg(long)]
    pub until: Option<i64>,
}

#[derive(Subcommand)]
pub enum RetentionCmd {
    /// Set `keep`, or `idle_ttl` with --days or --seconds (default and maximum 30 days).
    Set(RetentionSetArgs),
    /// Show the App's retention.
    Show(ShowArgs),
}

#[derive(Args)]
pub struct RetentionSetArgs {
    /// The App id (`app_...`).
    pub id: String,
    /// `keep` or `idle_ttl`.
    pub mode: String,
    /// Idle days before a Space is deleted (with `idle_ttl`).
    #[arg(long, conflicts_with = "seconds")]
    pub days: Option<i64>,
    /// Idle seconds before a Space is deleted (with `idle_ttl`).
    #[arg(long)]
    pub seconds: Option<i64>,
}

#[derive(Subcommand)]
pub enum LimitCmd {
    /// Set the limit from a Cedar file or text. Every `forbid` must be scoped
    /// `principal in App::"<this app>"`; a permit or an unless is refused.
    Set(LimitSetArgs),
    /// Show the current limit, or every change with --history.
    Show(LimitShowArgs),
    /// Clear the limit (the history keeps it).
    Clear(ShowArgs),
}

#[derive(Args)]
pub struct LimitSetArgs {
    /// The App id (`app_...`).
    pub id: String,
    /// A file holding the Cedar policy.
    #[arg(long, conflicts_with = "policy")]
    pub file: Option<std::path::PathBuf>,
    /// The Cedar policy text.
    #[arg(long)]
    pub policy: Option<String>,
}

#[derive(Args)]
pub struct LimitShowArgs {
    /// The App id (`app_...`).
    pub id: String,
    /// List every change, oldest first.
    #[arg(long)]
    pub history: bool,
}

#[derive(Subcommand)]
pub enum SurfaceCmd {
    /// Show the App's switches (the answer preset when none are set).
    Show(ShowArgs),
    /// Set switches: a preset and/or single switches. Only the flags given are sent.
    Set(SurfaceSetArgs),
}

#[derive(Args)]
pub struct SurfaceSetArgs {
    /// The App id (`app_...`).
    pub id: String,
    /// Start from a preset: answer, assistant or agent.
    #[arg(long)]
    pub preset: Option<String>,
    /// Ask the person in the chat: on or off.
    #[arg(long)]
    pub ask_user: Option<String>,
    /// Ask a colleague: on or off.
    #[arg(long)]
    pub ask_person: Option<String>,
    /// Hand work to another agent: on or off.
    #[arg(long)]
    pub delegate: Option<String>,
    /// Make pages and cards: on or off.
    #[arg(long)]
    pub make: Option<String>,
    /// Approvals: owner or deny.
    #[arg(long)]
    pub approvals: Option<String>,
    /// Memory: off, read or read_write.
    #[arg(long)]
    pub memory: Option<String>,
    /// Tools: all, read_only, or a comma list of tool names.
    #[arg(long)]
    pub tools: Option<String>,
    /// What the client can show: a comma list of markdown, cards, asks, pages.
    #[arg(long)]
    pub show: Option<String>,
}

/// The PUT body for `vam apps surface set`: only the flags given. An on/off value that is neither
/// is sent as the string, so vamd's error names the switch.
fn surface_body(a: &SurfaceSetArgs) -> Value {
    let mut body = serde_json::Map::new();
    let on_off = |v: &str| match v {
        "on" | "true" => Value::Bool(true),
        "off" | "false" => Value::Bool(false),
        other => Value::String(other.to_string()),
    };
    let list = |v: &str| {
        Value::Array(
            v.split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| Value::String(s.to_string()))
                .collect(),
        )
    };
    if let Some(p) = &a.preset {
        body.insert("preset".into(), Value::String(p.clone()));
    }
    for (key, value) in [
        ("ask_user", &a.ask_user),
        ("ask_person", &a.ask_person),
        ("delegate", &a.delegate),
        ("make", &a.make),
    ] {
        if let Some(v) = value {
            body.insert(key.into(), on_off(v));
        }
    }
    for (key, value) in [("approvals", &a.approvals), ("memory", &a.memory)] {
        if let Some(v) = value {
            body.insert(key.into(), Value::String(v.clone()));
        }
    }
    if let Some(v) = &a.tools {
        let v = v.trim();
        let tools = if v == "all" || v == "read_only" {
            Value::String(v.to_string())
        } else {
            list(v)
        };
        body.insert("tools".into(), tools);
    }
    if let Some(v) = &a.show {
        body.insert("show".into(), list(v));
    }
    Value::Object(body)
}

fn format_surface(body: &str) -> String {
    let v: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let s = &v["surface"];
    let on_off = |b: &Value| {
        if b.as_bool() == Some(true) {
            "on"
        } else {
            "off"
        }
    };
    let text = |b: &Value| match b {
        Value::String(s) => clean(s),
        Value::Array(items) => items
            .iter()
            .filter_map(Value::as_str)
            .map(clean)
            .collect::<Vec<_>>()
            .join(","),
        _ => String::new(),
    };
    let mut out = format!(
        "Switches of {} ({}, preset {}, seq {})\n",
        clean(v["appId"].as_str().unwrap_or("")),
        if v["isDefault"].as_bool() == Some(true) {
            "default"
        } else {
            "set"
        },
        clean(s["preset"].as_str().unwrap_or("")),
        v["seq"],
    );
    out.push_str(&format!("  ask_user    {}\n", on_off(&s["ask_user"])));
    out.push_str(&format!("  ask_person  {}\n", on_off(&s["ask_person"])));
    out.push_str(&format!("  approvals   {}\n", text(&s["approvals"])));
    out.push_str(&format!("  delegate    {}\n", on_off(&s["delegate"])));
    out.push_str(&format!("  make        {}\n", on_off(&s["make"])));
    out.push_str(&format!("  memory      {}\n", text(&s["memory"])));
    out.push_str(&format!("  tools       {}\n", text(&s["tools"])));
    out.push_str(&format!("  show        {}", text(&s["show"])));
    if let Some(unknown) = v["unknownTools"].as_array().filter(|u| !u.is_empty()) {
        out.push_str(&format!(
            "\nUnknown to the pinned agent: {}",
            text(&Value::Array(unknown.clone()))
        ));
    }
    out
}

fn print_surface(body: &str) {
    if output::is_json() {
        client::print_json(body);
    } else {
        println!("{}", format_surface(body));
    }
}

#[derive(Subcommand)]
pub enum AppSecretsCmd {
    /// Store a value for the App under a name. Reads the value from stdin unless --value is given.
    Set(AppSecretSetArgs),
    /// List the App's secret names and fingerprints (never values).
    List(ShowArgs),
    /// Remove one of the App's secrets.
    Rm(AppSecretNameArgs),
}

#[derive(Args)]
pub struct AppSecretSetArgs {
    /// The App id (`app_...`).
    pub id: String,
    /// The secret's name, as the skill's `required_secrets` names it.
    pub name: String,
    /// The value. Prefer stdin: a value on the command line shows in shell history.
    #[arg(long)]
    pub value: Option<String>,
}

#[derive(Args)]
pub struct AppSecretNameArgs {
    /// The App id (`app_...`).
    pub id: String,
    /// The secret's name.
    pub name: String,
}

#[derive(Args)]
pub struct StageArgs {
    /// The App id (`app_...`).
    pub id: String,
    /// `staging` or `prod`.
    pub stage: String,
}

#[derive(Subcommand)]
pub enum RunsCmd {
    /// List an App's runs, optionally of one Space.
    List(RunsListArgs),
}

#[derive(Args)]
pub struct RunsListArgs {
    /// The App id (`app_...`).
    pub app: String,
    /// Only runs in this Space (`sp_...`).
    #[arg(long)]
    pub space: Option<String>,
    /// Follow every page.
    #[arg(long)]
    pub all: bool,
    /// Rows per page (vamd default 50, at most 1000).
    #[arg(long)]
    pub page_size: Option<u32>,
}

#[derive(Args)]
pub struct PinArgs {
    /// The App id (`app_...`).
    pub id: String,
    /// A released X.Y.Z of the App's agent.
    pub version: String,
}

#[derive(Args)]
pub struct SpacesListArgs {
    /// The App id (`app_...`).
    pub app: String,
    /// Follow every page.
    #[arg(long)]
    pub all: bool,
    /// Rows per page (vamd default 50, at most 1000).
    #[arg(long)]
    pub page_size: Option<u32>,
}

#[derive(Args)]
pub struct SpacesShowArgs {
    /// The App id (`app_...`).
    pub app: String,
    /// The Space id (`sp_...`).
    pub space: String,
}

#[derive(Args)]
pub struct SpacesDeleteArgs {
    /// The App id (`app_...`).
    pub app: String,
    /// The Space id (`sp_...`).
    pub space: String,
    /// What becomes of the apps with data: `keep` removes everything but them, `delete` removes
    /// them too. Only needed when the Space has one.
    #[arg(long)]
    pub app_data: Option<AppData>,
}

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
pub enum AppData {
    Keep,
    Delete,
}

#[derive(Args)]
pub struct SpacesGetOrCreateArgs {
    /// The App id (`app_...`).
    pub app: String,
    /// Your own id for the user, channel or ticket (1 to 256 bytes).
    pub r#ref: String,
    /// A label to show the owner; leave it out unless you are willing to show it.
    #[arg(long)]
    pub label: Option<String>,
}

#[derive(Subcommand)]
pub enum KeysCmd {
    /// Issue an App key. The secret is printed once and cannot be shown again.
    Issue(IssueArgs),
    /// List an App's keys (no secrets), live and revoked. Revoke one with `vam keys revoke <key id>`.
    List(KeysListArgs),
}

#[derive(Args)]
pub struct IssueArgs {
    /// The App id (`app_...`); you must own it.
    pub app: String,
    /// A name for the key.
    #[arg(long, default_value = "backend")]
    pub name: String,
    /// When the key stops working, RFC 3339 (default: never expires).
    #[arg(long)]
    pub expires_at: Option<String>,
    /// A capability to give the key: runs:start, spaces:create or spaces:read. Repeat it for
    /// several. Without any, the key gets all three. You must hold the scope behind each one.
    #[arg(long = "capability")]
    pub capabilities: Vec<String>,
}

#[derive(Args)]
pub struct KeysListArgs {
    /// The App id (`app_...`); you must own it.
    pub app: String,
}

#[derive(Args)]
#[command(group(clap::ArgGroup::new("keys").required(true).args(["keep_keys", "revoke_keys"])))]
pub struct ReassignArgs {
    /// The App id (`app_...`).
    pub id: String,
    /// The new owner: a user id or username of an active user who may use the App's agent.
    #[arg(long)]
    pub to: String,
    /// Let the App's live keys follow the App to the new owner (a deployed backend keeps working).
    /// The previous owner may still hold a secret: issue a new key and revoke the old one to rotate.
    #[arg(long)]
    pub keep_keys: bool,
    /// Revoke the App's live keys instead of letting them follow the App.
    #[arg(long)]
    pub revoke_keys: bool,
    /// Reuse this idempotency key (default: mint a fresh key).
    #[arg(long)]
    pub idempotency_key: Option<String>,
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

/// What `vam apps keys issue` prints: the key, then its secret once.
pub fn format_issued(body: &str) -> String {
    let Ok(v) = serde_json::from_str::<Value>(body) else {
        return body.to_string();
    };
    let key = &v["key"];
    let mut lines = vec![
        format!("key {}", clean(key["keyId"]["urn"].as_str().unwrap_or(""))),
        format!("name {}", clean(text(key, "name"))),
        format!("app {}", clean(text(key, "targetId"))),
    ];
    match key.get("expiresAt").and_then(Value::as_str) {
        Some(t) => lines.push(format!("expires {}", clean(t))),
        None => lines.push("expires never".to_string()),
    }
    lines.push(format!("secret {}", text(&v, "secret")));
    lines.push(
        "This secret is shown once. Keep it in your backend only, never in a browser or an app."
            .to_string(),
    );
    lines.join("\n")
}

/// Unix seconds of a UTC timestamp `YYYY-MM-DDTHH:MM:SS[.f]Z`, as vamd prints them.
fn unix_seconds(t: &str) -> Option<i64> {
    let t = t.strip_suffix('Z')?;
    let (date, time) = t.split_once('T')?;
    let mut d = date.split('-').map(|p| p.parse::<i64>().ok());
    let (y, m, day) = (d.next()??, d.next()??, d.next()??);
    let mut hms = time.split(':');
    let h = hms.next()?.parse::<i64>().ok()?;
    let mi = hms.next()?.parse::<i64>().ok()?;
    let sec = hms.next()?.split('.').next()?.parse::<i64>().ok()?;
    // Days from civil (proleptic Gregorian), after Howard Hinnant.
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + h * 3_600 + mi * 60 + sec)
}

/// The state of a key row: revoked, expired, or live.
fn key_state(k: &Value, now: i64) -> &'static str {
    if k.get("revokedAt").is_some() {
        return "revoked";
    }
    let expired = k
        .get("expiresAt")
        .and_then(Value::as_str)
        .and_then(unix_seconds)
        .is_some_and(|at| at <= now);
    if expired {
        "expired"
    } else {
        "live"
    }
}

/// The `vam apps keys list` table.
pub fn format_keys(body: &str) -> String {
    let Ok(v) = serde_json::from_str::<Value>(body) else {
        return body.to_string();
    };
    let keys = v["keys"].as_array().cloned().unwrap_or_default();
    if keys.is_empty() {
        return "no keys".to_string();
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let rows: Vec<Vec<String>> = keys
        .iter()
        .map(|k| {
            vec![
                k["keyId"]["urn"].as_str().unwrap_or("").to_string(),
                text(k, "name").to_string(),
                key_state(k, now).to_string(),
                text(k, "expiresAt").to_string(),
                text(k, "lastUsedAt").to_string(),
            ]
        })
        .collect();
    table(&["KEY", "NAME", "STATE", "EXPIRES", "LAST USED"], &rows)
}

/// What `vam apps reassign` prints: the App, what moved, and the order to follow.
pub fn format_reassigned(body: &str) -> String {
    let Ok(v) = serde_json::from_str::<Value>(body) else {
        return body.to_string();
    };
    let mut out = vec![
        format_app(&v["app"].to_string()),
        format!("spaces moved {}", v["spacesMoved"].as_i64().unwrap_or(0)),
        format!(
            "grants revoked {}",
            v["grantsRevoked"].as_i64().unwrap_or(0)
        ),
    ];
    let keys = v["keys"].as_array().cloned().unwrap_or_default();
    if keys.is_empty() {
        out.push("keys none".to_string());
    }
    for k in &keys {
        let state = if k.get("revokedAt").is_some() {
            "revoked"
        } else {
            "live, moved with the App"
        };
        out.push(format!(
            "key {} {}",
            clean(k["keyId"]["urn"].as_str().unwrap_or("")),
            state
        ));
    }
    out.push(
        "Reassign before deactivating the previous owner: deactivating a user revokes every key they own."
            .to_string(),
    );
    out.join("\n")
}

/// The `vam apps spaces list` table.
pub fn format_spaces(body: &str) -> String {
    let Ok(v) = serde_json::from_str::<Value>(body) else {
        return body.to_string();
    };
    let spaces = v["spaces"].as_array().cloned().unwrap_or_default();
    if spaces.is_empty() {
        return "no spaces".to_string();
    }
    let rows: Vec<Vec<String>> = spaces
        .iter()
        .map(|sp| {
            vec![
                text(sp, "spaceId").to_string(),
                clean(text(sp, "name")),
                text(sp, "lastActiveAt").to_string(),
            ]
        })
        .collect();
    table(&["SPACE", "NAME", "LAST ACTIVE"], &rows)
}

/// `vam apps runs list`: a row per run.
pub fn format_runs(body: &str) -> String {
    let Ok(v) = serde_json::from_str::<Value>(body) else {
        return body.to_string();
    };
    let runs = v["statuses"].as_array().cloned().unwrap_or_default();
    if runs.is_empty() {
        return "no runs".to_string();
    }
    let rows: Vec<Vec<String>> = runs
        .iter()
        .map(|r| {
            vec![
                clean(r["runId"]["urn"].as_str().unwrap_or("")),
                text(r, "spaceId").to_string(),
                clean(
                    text(r, "state")
                        .trim_start_matches("RUN_STATE_")
                        .to_ascii_lowercase()
                        .as_str(),
                ),
            ]
        })
        .collect();
    table(&["RUN", "SPACE", "STATE"], &rows)
}

/// One Space of an App, a line per field and one per thread.
pub fn format_app_space(body: &str) -> String {
    let Ok(v) = serde_json::from_str::<Value>(body) else {
        return body.to_string();
    };
    let mut out = vec![
        format!("space {}", text(&v, "spaceId")),
        format!("app {}", text(&v, "appId")),
        format!("name {}", clean(text(&v, "name"))),
        format!("agent {}", text(&v, "agentUrn")),
        format!("last active {}", text(&v, "lastActiveAt")),
    ];
    for t in v["threads"].as_array().cloned().unwrap_or_default() {
        out.push(format!(
            "thread {} {}",
            text(&t, "threadId"),
            clean(text(&t, "name"))
        ));
    }
    out.join("\n")
}

fn app_path(id: &str) -> String {
    format!("/v1/apps/{}", encode_path_segment(id.trim()))
}

fn format_app_secrets(body: &str) -> String {
    let v: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let rows: Vec<Vec<String>> = v["secrets"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|e| {
                    vec![
                        clean(e["name"].as_str().unwrap_or("")),
                        clean(e["kind"].as_str().unwrap_or("")),
                        clean(e["fingerprint"].as_str().unwrap_or("")),
                    ]
                })
                .collect()
        })
        .unwrap_or_default();
    table(&["NAME", "KIND", "FINGERPRINT"], &rows)
}

fn print_limit(body: &str) {
    if output::is_json() {
        client::print_json(body);
    } else {
        println!("{}", format_limit(body));
    }
}

fn format_limit(body: &str) -> String {
    let v: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    format!(
        "Limit {} of {} ({})\n{}",
        v["seq"],
        clean(v["appId"].as_str().unwrap_or("")),
        clean(v["digest"].as_str().unwrap_or("none")),
        v["policy"].as_str().unwrap_or("")
    )
}

fn format_limit_history(body: &str) -> String {
    let v: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let rows: Vec<Vec<String>> = v["entries"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|e| {
                    vec![
                        e["seq"].to_string(),
                        clean(e["digest"].as_str().unwrap_or("cleared")),
                        clean(e["setBy"].as_str().unwrap_or("")),
                        e["setAt"].to_string(),
                    ]
                })
                .collect()
        })
        .unwrap_or_default();
    table(&["SEQ", "DIGEST", "SET BY", "AT"], &rows)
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
        AppsCmd::Keys {
            command: KeysCmd::Issue(a),
        } => {
            let mut body = json!({ "name": a.name });
            if let Some(t) = a
                .expires_at
                .as_deref()
                .map(str::trim)
                .filter(|t| !t.is_empty())
            {
                body["expiresAt"] = t.into();
            }
            if !a.capabilities.is_empty() {
                body["capabilities"] = json!(a.capabilities);
            }
            // vamd ignores the header (no replay row); a retry mints a second key.
            let key = resolve_idempotency_key(None);
            let path = format!("{}/keys", app_path(&a.app));
            let out = c.post_raw_json(&path, &body.to_string(), &key).await?;
            if output::is_json() {
                client::print_json(&out);
            } else {
                println!("{}", format_issued(&out));
            }
        }
        AppsCmd::Keys {
            command: KeysCmd::List(a),
        } => {
            let out = c.get(&format!("{}/keys", app_path(&a.app))).await?;
            if output::is_json() {
                client::print_json(&out);
            } else {
                println!("{}", format_keys(&out));
            }
        }
        AppsCmd::Spaces {
            command: SpacesCmd::List(a),
        } => {
            let mut path = format!("{}/spaces", app_path(&a.app));
            if let Some(n) = a.page_size {
                path = format!("{path}?pageSize={n}");
            }
            let body = client::list_paged(c, &path, "spaces", a.all).await?;
            if output::is_json() {
                client::print_json(&body);
            } else {
                println!("{}", format_spaces(&body));
            }
        }
        AppsCmd::Spaces {
            command: SpacesCmd::Show(a),
        } => {
            let path = format!(
                "{}/spaces/{}",
                app_path(&a.app),
                encode_path_segment(a.space.trim())
            );
            let out = c.get(&path).await?;
            if output::is_json() {
                client::print_json(&out);
            } else {
                println!("{}", format_app_space(&out));
            }
        }
        AppsCmd::Spaces {
            command: SpacesCmd::GetOrCreate(a),
        } => {
            let mut body = json!({ "ref": a.r#ref });
            if let Some(l) = a.label.as_deref().map(str::trim).filter(|l| !l.is_empty()) {
                body["label"] = l.into();
            }
            let key = resolve_idempotency_key(None);
            let path = format!("{}/spaces", app_path(&a.app));
            let out = c.post_raw_json(&path, &body.to_string(), &key).await?;
            if output::is_json() {
                client::print_json(&out);
            } else {
                println!("{}", format_app_space(&out));
            }
        }
        AppsCmd::Pin(a) => {
            let body = json!({ "agentVersion": a.version.trim() });
            let path = format!("{}/version", app_path(&a.id));
            print_app(&c.put_raw_json(&path, &body.to_string(), None).await?);
        }
        AppsCmd::Quota { command } => match command {
            QuotaCmd::Set(a) => {
                let mut body = json!({});
                if let Some(n) = a.max_concurrent_runs {
                    body["maxConcurrentRuns"] = n.into();
                }
                if let Some(n) = a.space_creates_per_minute {
                    body["spaceCreatesPerMinute"] = n.into();
                }
                let path = format!("{}/quota", app_path(&a.id));
                let out = c.put_raw_json(&path, &body.to_string(), None).await?;
                print_json_or(&out);
            }
            QuotaCmd::Show(a) => {
                let out = c.get(&format!("{}/quota", app_path(&a.id))).await?;
                print_json_or(&out);
            }
        },
        AppsCmd::Usage(a) => {
            let mut query = Vec::new();
            if let Some(s) = a.space.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                query.push(format!("spaceId={}", encode_path_segment(s)));
            }
            if let Some(t) = a.since {
                query.push(format!("since={t}"));
            }
            if let Some(t) = a.until {
                query.push(format!("until={t}"));
            }
            let mut path = format!("{}/usage", app_path(&a.id));
            if !query.is_empty() {
                path = format!("{path}?{}", query.join("&"));
            }
            print_json_or(&c.get(&path).await?);
        }
        AppsCmd::Retention { command } => match command {
            RetentionCmd::Set(a) => {
                let mut body = json!({ "mode": a.mode.trim() });
                if let Some(secs) = a.seconds.or(a.days.map(|d| d.saturating_mul(86_400))) {
                    body["idleTtlSeconds"] = secs.into();
                }
                let path = format!("{}/retention", app_path(&a.id));
                let out = c.put_raw_json(&path, &body.to_string(), None).await?;
                print_json_or(&out);
            }
            RetentionCmd::Show(a) => {
                let out = c.get(&format!("{}/retention", app_path(&a.id))).await?;
                print_json_or(&out);
            }
        },
        AppsCmd::Spaces {
            command: SpacesCmd::Keep(a),
        } => {
            let path = format!(
                "{}/spaces/{}",
                app_path(&a.app),
                encode_path_segment(a.space.trim())
            );
            let out = c
                .put_raw_json(&path, &json!({ "keep": true }).to_string(), None)
                .await?;
            if output::is_json() {
                client::print_json(&out);
            } else {
                println!("{}", format_app_space(&out));
            }
        }
        AppsCmd::Spaces {
            command: SpacesCmd::Delete(a),
        } => {
            let choice = match a.app_data {
                None => "",
                Some(AppData::Keep) => "?appData=keep",
                Some(AppData::Delete) => "?appData=delete",
            };
            let path = format!(
                "{}/spaces/{}{choice}",
                app_path(&a.app),
                encode_path_segment(a.space.trim())
            );
            let out = c.delete(&path, None).await?;
            let kept = serde_json::from_str::<serde_json::Value>(&out)
                .ok()
                .filter(|body| body["emptied"] == true)
                .map(|body| body["appsKept"].as_u64().unwrap_or(0));
            let space = a.space.trim();
            match kept {
                _ if output::is_json() => client::print_json(&out),
                Some(1) => println!("Space {space} emptied; 1 app and its data stay"),
                Some(n) => println!("Space {space} emptied; {n} apps and their data stay"),
                None => println!("Space {space} erased"),
            }
        }
        AppsCmd::Surface { command } => match command {
            SurfaceCmd::Show(a) => {
                let path = format!("{}/surface", app_path(&a.id));
                print_surface(&c.get(&path).await?);
            }
            SurfaceCmd::Set(a) => {
                let path = format!("{}/surface", app_path(&a.id));
                let out = c
                    .put_raw_json(&path, &surface_body(&a).to_string(), None)
                    .await?;
                print_surface(&out);
            }
        },
        AppsCmd::Limit { command } => match command {
            LimitCmd::Set(a) => {
                let text = match (&a.file, &a.policy) {
                    (Some(f), None) => std::fs::read_to_string(f)
                        .map_err(|e| anyhow::anyhow!("cannot read {}: {e}", f.display()))?,
                    (None, Some(t)) => t.clone(),
                    _ => anyhow::bail!("give the limit with --file or --policy"),
                };
                let body = json!({ "policy": text });
                let path = format!("{}/limit", app_path(&a.id));
                let out = c.put_raw_json(&path, &body.to_string(), None).await?;
                print_limit(&out);
            }
            LimitCmd::Show(a) => {
                let base = format!("{}/limit", app_path(&a.id));
                if a.history {
                    let out = c.get(&format!("{base}/history")).await?;
                    if output::is_json() {
                        client::print_json(&out);
                    } else {
                        println!("{}", format_limit_history(&out));
                    }
                } else {
                    print_limit(&c.get(&base).await?);
                }
            }
            LimitCmd::Clear(a) => {
                let path = format!("{}/limit", app_path(&a.id));
                let out = c.delete(&path, None).await?;
                if output::is_json() {
                    client::print_json(&out);
                } else {
                    println!("Limit cleared for {}", a.id.trim());
                }
            }
        },
        AppsCmd::Secrets { command } => match command {
            AppSecretsCmd::Set(a) => {
                let value = match a.value {
                    Some(v) => v,
                    None => {
                        use std::io::Read;
                        let mut buf = String::new();
                        std::io::stdin().read_to_string(&mut buf)?;
                        buf.trim_end_matches(['\n', '\r']).to_string()
                    }
                };
                let path = format!(
                    "{}/secrets/{}",
                    app_path(&a.id),
                    encode_path_segment(a.name.trim())
                );
                let out = c
                    .put_raw_json(&path, &json!({ "value": value }).to_string(), None)
                    .await?;
                if output::is_json() {
                    client::print_json(&out);
                } else {
                    println!("Stored {} for {}", a.name.trim(), a.id.trim());
                }
            }
            AppSecretsCmd::List(a) => {
                let out = c.get(&format!("{}/secrets", app_path(&a.id))).await?;
                if output::is_json() {
                    client::print_json(&out);
                } else {
                    println!("{}", format_app_secrets(&out));
                }
            }
            AppSecretsCmd::Rm(a) => {
                let path = format!(
                    "{}/secrets/{}",
                    app_path(&a.id),
                    encode_path_segment(a.name.trim())
                );
                c.delete(&path, None).await?;
                println!("Removed {} from {}", a.name.trim(), a.id.trim());
            }
        },
        AppsCmd::Stage(a) => {
            let body = json!({ "stage": a.stage.trim() });
            let path = format!("{}/stage", app_path(&a.id));
            let out = c.put_raw_json(&path, &body.to_string(), None).await?;
            if output::is_json() {
                client::print_json(&out);
            } else {
                println!("{} is now {}", a.id.trim(), a.stage.trim());
            }
        }
        AppsCmd::Runs {
            command: RunsCmd::List(a),
        } => {
            let mut query = vec![format!("appId={}", encode_path_segment(a.app.trim()))];
            if let Some(sp) = a.space.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
                query.push(format!("spaceId={}", encode_path_segment(sp)));
            }
            if let Some(n) = a.page_size {
                query.push(format!("pageSize={n}"));
            }
            let path = format!("/v1/runs?{}", query.join("&"));
            let body = client::list_paged(c, &path, "statuses", a.all).await?;
            if output::is_json() {
                client::print_json(&body);
            } else {
                println!("{}", format_runs(&body));
            }
        }
        AppsCmd::Reassign(a) => {
            let body = json!({ "userId": a.to.trim(), "revokeKeys": a.revoke_keys });
            let key = resolve_idempotency_key(a.idempotency_key);
            let path = format!("{}/owner", app_path(&a.id));
            let out = c.put_raw_json(&path, &body.to_string(), Some(&key)).await?;
            if output::is_json() {
                client::print_json(&out);
            } else {
                println!("{}", format_reassigned(&out));
            }
        }
    }
    Ok(())
}

/// Prints a small JSON answer as indented text, or as it came with `--json`.
fn print_json_or(body: &str) {
    if output::is_json() {
        client::print_json(body);
    } else {
        let value: serde_json::Value = serde_json::from_str(body).unwrap_or_default();
        println!(
            "{}",
            serde_json::to_string_pretty(&value).unwrap_or_default()
        );
    }
}
