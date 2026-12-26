use anyhow::Result;
use clap::Subcommand;

use crate::client::{self, Client};
use crate::config;

#[derive(Subcommand)]
pub enum NodeCmd {
    /// GET /v1/node
    Status,
    /// The node's receipt-signing public keys as JSON (`vam receipt verify --trusted-keys` reads it)
    Keys,
    /// On the node host: one row per feature (working, off, not checked or unknown) with its
    /// reason and fix. Reads local files and the node's routes, changes nothing, and exits 1 when
    /// a feature a default run needs is not working. Without an admin key the route rows say so.
    Check {
        /// Look every local path up under this directory instead of `/` (tests and packaging).
        #[arg(long, value_name = "DIR")]
        root: Option<std::path::PathBuf>,
    },
    /// Prepare this host to run a node. `--check` lists what the host lacks, each with its fix,
    /// and changes nothing; it needs no host and no key.
    Init {
        /// Only check: print one line per requirement and exit 1 if any is missing or wrong.
        #[arg(long)]
        check: bool,
        /// Look every host path up under this directory instead of `/` (tests and packaging).
        #[arg(long, value_name = "DIR")]
        root: Option<std::path::PathBuf>,
        /// The `vamd` binary that supplies the jailer rules (`vamd --preflight`). Default: the
        /// `vamd` beside `vam`.
        #[arg(long, value_name = "PATH")]
        vamd: Option<std::path::PathBuf>,
        /// Install without writing a systemd unit (containers, packaging).
        #[arg(long)]
        no_systemd: bool,
        /// Write the unit but do not enable or start the service.
        #[arg(long)]
        no_start: bool,
        /// Use this base image (a path or URL; its `.base.json` manifest sits beside it)
        /// instead of building one from the checkout. Needs `--base-sha256`.
        #[arg(long, value_name = "PATH|URL")]
        base: Option<String>,
        /// The sha256 the `--base` image must have.
        #[arg(long, value_name = "SHA256")]
        base_sha256: Option<String>,
        /// The name clients use for this node; added to the TLS certificate names.
        #[arg(long, value_name = "NAME")]
        host_name: Option<String>,
        /// The repository checkout to build the base image from (default: the current
        /// directory, or the checkout the binary was built in).
        #[arg(long, value_name = "DIR")]
        checkout: Option<std::path::PathBuf>,
        /// The node kit to build the base image from: a `share/vam/base/` directory with a
        /// `manifest.json` (default: the one beside this `vam`, in a release bundle). The
        /// runtime is the `vam-runtime` beside `vam`.
        #[arg(long, value_name = "DIR", conflicts_with = "checkout")]
        kit: Option<std::path::PathBuf>,
        /// Curated images to build and hold beside the base, so skills can name their
        /// runtimes: `vam/python`, `vam/node` (comma separated or repeated). They are built
        /// from the same kit or checkout into `/var/lib/vam/images/<name>@<revision>/` and
        /// the node reads them from `VAMD_IMAGES_DIR`. With `--check`, each is verified.
        #[arg(long = "image", value_delimiter = ',', value_name = "NAME")]
        images: Vec<String>,
        /// First-party brokers to install and register with `vamd`: `web`, `schedule`,
        /// `notify`, `memory` (comma separated or repeated). Default: none. Each binary must sit beside
        /// `vam`. Registration needs an API key (the admin key a first run mints, `--token`,
        /// `VAM_API_KEY` or the signed-in config); without one the command that registers each
        /// broker is printed.
        #[arg(
            long = "broker",
            value_delimiter = ',',
            value_enum,
            value_name = "NAME"
        )]
        brokers: Vec<super::node_broker::Broker>,
        /// The model record the memory broker embeds with (needs `--broker memory`): an enabled
        /// record that makes `embedding`, read from the running node. Writes the broker's four
        /// embedding flags and registers the matching manifest; a re-run with another id
        /// replaces them. Without it the broker keeps keyword recall only.
        #[arg(long, value_name = "RECORD_ID")]
        embedding_model: Option<String>,
        /// With no `--embedding-model`: keep the embedding flags the memory broker's argument
        /// file already has (what `vam upgrade` passes, so an upgrade does not turn the broker
        /// keyword-only). Reads that file only; the node is not called.
        #[arg(long, hide = true)]
        keep_embedding: bool,
    },
    /// The notification channels this node offers (operator): show them, or set the adapter, the
    /// vault secret names it reads its tokens from, the org's kind defaults and the app URL.
    Notify {
        #[command(subcommand)]
        command: Option<NotifyCmd>,
    },
    /// On an empty machine: bring all apps, their data and the people back from the copies on the
    /// storage. It asks for the storage password and the recovery key on this terminal.
    Restore(super::node_restore::RestoreArgs),
    /// Locked copies of app data on a storage elsewhere (operator): how they are doing, where they
    /// go, and the recovery key that opens them.
    Copies {
        #[command(subcommand)]
        command: Option<super::node_copies::CopiesCmd>,
    },
    /// The model records (changes need an organization admin or the operator): list them, or add, set, enable, disable and remove one.
    Models {
        #[command(subcommand)]
        command: Option<ModelsCmd>,
    },
    /// Calls, tokens and cost by provider or model over a UTC date range (operator).
    Usage {
        /// Group by `provider` (default) or `model`.
        #[arg(long, value_parser = ["provider", "model"])]
        by: Option<String>,
        /// First UTC day, YYYY-MM-DD (default: 29 days before `--to`).
        #[arg(long)]
        from: Option<String>,
        /// Last UTC day, YYYY-MM-DD (default: today).
        #[arg(long)]
        to: Option<String>,
    },
    /// What held agents back, grouped and counted over a UTC date range (org admin).
    GapNotes {
        /// First UTC day, YYYY-MM-DD (default: 29 days before `--to`).
        #[arg(long)]
        from: Option<String>,
        /// Last UTC day, YYYY-MM-DD (default: today).
        #[arg(long)]
        to: Option<String>,
        /// Only notes of this agent urn.
        #[arg(long)]
        agent: Option<String>,
    },
    /// The node default assistant (operator): show it, set it, or clear it.
    Pa {
        #[command(subcommand)]
        command: Option<super::pa::NodePaCmd>,
    },
}

/// The fields of a model record a flag can set. Prices are dollars per million tokens.
#[derive(clap::Args, Default)]
pub struct ModelFlags {
    /// The provider: anthropic, openai, openrouter or vercel.
    #[arg(long)]
    provider: Option<String>,
    /// The name the provider knows the model by.
    #[arg(long)]
    model_name: Option<String>,
    #[arg(long)]
    display_name: Option<String>,
    /// What it reads: text, image, audio, video (comma separated).
    #[arg(long = "input", value_delimiter = ',')]
    input: Option<Vec<String>>,
    /// What it makes: text, image, audio, video, embedding (comma separated).
    #[arg(long = "output", value_delimiter = ',')]
    output: Option<Vec<String>>,
    #[arg(long)]
    context_window: Option<i32>,
    #[arg(long)]
    embedding_dimensions: Option<i32>,
    /// Supports tool calls (`--tools` or `--tools false`).
    #[arg(long, num_args = 0..=1, default_missing_value = "true")]
    tools: Option<bool>,
    /// Supports structured output (`--structured-output` or `--structured-output false`).
    #[arg(long, num_args = 0..=1, default_missing_value = "true")]
    structured_output: Option<bool>,
    #[arg(long)]
    price_input: Option<f64>,
    #[arg(long)]
    price_output: Option<f64>,
    #[arg(long)]
    price_cache_read: Option<f64>,
    #[arg(long)]
    price_cache_write: Option<f64>,
    /// Cache write price for the one-hour cache.
    #[arg(long)]
    price_cache_write_long: Option<f64>,
    /// Price of a minute of sound, for a voice model (`0` removes it).
    #[arg(long, value_name = "DOLLARS")]
    price_audio_minute: Option<f64>,
}

#[derive(Subcommand)]
pub enum ModelsCmd {
    /// GET /v1/models (the default)
    List,
    /// PUT /v1/node/models/<id>: a new record
    Add {
        id: String,
        #[command(flatten)]
        flags: ModelFlags,
    },
    /// PUT /v1/node/models/<id>: the record as it is, with the named changes
    Set {
        id: String,
        #[command(flatten)]
        flags: ModelFlags,
    },
    /// Turn a record off: runs naming it are refused
    Disable { id: String },
    /// Turn a record back on
    Enable { id: String },
    /// DELETE /v1/node/models/<id>
    Remove { id: String },
}

#[derive(Subcommand)]
pub enum NotifyCmd {
    /// GET /v1/node/notify
    Show,
    /// PUT /v1/node/notify (what you do not name stays as it is). Values are vault secret
    /// **names** (`vam secrets set --scope org ...` first); a token itself is never sent here.
    Set {
        /// Turn the Slack adapter on or off.
        #[arg(long, value_parser = ["on", "off"])]
        slack: Option<String>,
        /// Org vault secret holding the Slack bot token (for example notify/slack/bot-token).
        #[arg(long)]
        bot_token_ref: Option<String>,
        /// Org vault secret holding the Slack app-level token.
        #[arg(long)]
        app_token_ref: Option<String>,
        /// The https URL of the VAM app, for the Open in VAM link.
        #[arg(long)]
        app_url: Option<String>,
        /// Org default for a kind, `kind=immediate|off` (repeatable).
        #[arg(long = "kind", value_name = "KIND=MODE")]
        kinds: Vec<String>,
    },
}

pub async fn run(host: Option<String>, token: Option<String>, cmd: NodeCmd) -> Result<()> {
    // `restore` runs on a machine whose VAM is lost or stopped: no host, no key, no config.
    if let NodeCmd::Restore(args) = cmd {
        return super::node_restore::run(args);
    }
    // `check` prints its local rows even with no key or no vamd (HH-R51, HH-R56).
    if let NodeCmd::Check { root } = cmd {
        return super::node_check::run_check(root, host, token).await;
    }
    // `init` runs on a host that has no node yet: no host, no key, no config.
    if let NodeCmd::Init {
        check,
        root,
        vamd,
        no_systemd,
        no_start,
        base,
        base_sha256,
        host_name,
        checkout,
        kit,
        images,
        brokers,
        embedding_model,
        keep_embedding,
    } = cmd
    {
        let brokers = super::node_broker::dedupe(&brokers);
        if check {
            return super::node_init::run_check(root, vamd, kit, &brokers, &images);
        }
        return super::node_install::run_install(super::node_install::Options {
            root: root.unwrap_or_else(|| std::path::PathBuf::from("/")),
            vamd,
            no_systemd,
            no_start,
            base,
            base_sha256,
            host_name,
            checkout,
            kit,
            images,
            brokers,
            embedding_model,
            keep_embedding,
            api_host: host,
            api_token: token,
        })
        .await;
    }
    let cfg = config::resolve(host, token).await?;
    let c = Client::new(&cfg)?;
    match cmd {
        NodeCmd::Status => {
            let body = c.get("/v1/node").await?;
            if !crate::output::is_json() {
                for line in version_lines(&body, &vam_spec::build_info!()) {
                    println!("{line}");
                }
                if let Some(line) = isolation_line(&body) {
                    println!("isolation: {line}");
                }
                if let Some(line) = base_line(&body) {
                    println!("{line}");
                }
                // An older node, or a key without `node:read`, simply prints no models.
                if let Ok(models) = c.get("/v1/node/allowed-models").await {
                    for line in models_lines(&models) {
                        println!("{line}");
                    }
                }
            }
            client::print_json(&body);
        }
        NodeCmd::Keys => {
            let body = c.get("/v1/node").await?;
            println!("{}", keys_document(&body)?);
        }
        NodeCmd::Init { .. } | NodeCmd::Check { .. } | NodeCmd::Restore(_) => {
            anyhow::bail!("this command is handled before the config is resolved")
        }
        NodeCmd::Pa { command } => super::pa::run_node(&c, command).await?,
        NodeCmd::Usage { by, from, to } => {
            let mut query = Vec::new();
            for (key, value) in [("by", &by), ("from", &from), ("to", &to)] {
                if let Some(value) = value {
                    query.push(format!("{key}={}", client::encode_path_segment(value)));
                }
            }
            let path = if query.is_empty() {
                "/v1/node/model-usage".to_string()
            } else {
                format!("/v1/node/model-usage?{}", query.join("&"))
            };
            let body = c.get(&path).await?;
            if !crate::output::is_json() {
                for line in usage_lines(&body) {
                    println!("{line}");
                }
                return Ok(());
            }
            client::print_json(&body);
        }
        NodeCmd::GapNotes { from, to, agent } => {
            let mut query = Vec::new();
            for (key, value) in [("from", &from), ("to", &to), ("agent", &agent)] {
                if let Some(value) = value {
                    query.push(format!("{key}={}", client::encode_path_segment(value)));
                }
            }
            let path = if query.is_empty() {
                "/v1/node/gap-notes".to_string()
            } else {
                format!("/v1/node/gap-notes?{}", query.join("&"))
            };
            let body = c.get(&path).await?;
            if !crate::output::is_json() {
                for line in gap_note_lines(&body) {
                    println!("{line}");
                }
                return Ok(());
            }
            client::print_json(&body);
        }
        NodeCmd::Copies { command } => {
            let command = command.unwrap_or(super::node_copies::CopiesCmd::Show);
            super::node_copies::run(&c, &cfg.host, command).await?
        }
        NodeCmd::Models { command } => run_models(&c, command.unwrap_or(ModelsCmd::List)).await?,
        NodeCmd::Notify { command } => match command.unwrap_or(NotifyCmd::Show) {
            NotifyCmd::Show => {
                let body = c.get("/v1/node/notify").await?;
                if !crate::output::is_json() {
                    for line in notify_lines(&body) {
                        println!("{line}");
                    }
                }
                client::print_json(&body);
            }
            NotifyCmd::Set {
                slack,
                bot_token_ref,
                app_token_ref,
                app_url,
                kinds,
            } => {
                let current = c.get("/v1/node/notify").await?;
                let next = merge_notify(
                    &current,
                    slack.as_deref(),
                    bot_token_ref.as_deref(),
                    app_token_ref.as_deref(),
                    app_url.as_deref(),
                    &kinds,
                )?;
                let key = client::resolve_idempotency_key(None);
                let body = c
                    .put_raw_json("/v1/node/notify", &next.to_string(), Some(&key))
                    .await?;
                client::print_json(&body);
            }
        },
    }
    Ok(())
}

async fn run_models(c: &Client, cmd: ModelsCmd) -> Result<()> {
    let path = |id: &str| format!("/v1/node/models/{}", client::encode_path_segment(id));
    let put = |id: String, body: serde_json::Value| async move {
        let key = client::resolve_idempotency_key(None);
        c.put_raw_json(&path(&id), &body.to_string(), Some(&key))
            .await
    };
    match cmd {
        ModelsCmd::List => {
            let body = c.get("/v1/models").await?;
            if !crate::output::is_json() {
                for line in model_lines(&body) {
                    println!("{line}");
                }
                return Ok(());
            }
            client::print_json(&body);
        }
        ModelsCmd::Add { id, flags } => {
            let body = put(id.clone(), merge_model(None, &flags)?).await?;
            print_model(&body);
        }
        ModelsCmd::Set { id, flags } => {
            let current = current_model(c, &id).await?;
            let body = put(id, merge_model(Some(&current), &flags)?).await?;
            print_model(&body);
        }
        ModelsCmd::Disable { id } => {
            let current = current_model(c, &id).await?;
            let mut body = merge_model(Some(&current), &ModelFlags::default())?;
            body["enabled"] = serde_json::json!(false);
            print_model(&put(id, body).await?);
        }
        ModelsCmd::Enable { id } => {
            let current = current_model(c, &id).await?;
            let mut body = merge_model(Some(&current), &ModelFlags::default())?;
            body["enabled"] = serde_json::json!(true);
            print_model(&put(id, body).await?);
        }
        ModelsCmd::Remove { id } => {
            let key = client::resolve_idempotency_key(None);
            c.delete(&path(&id), Some(&key)).await?;
            println!("removed {id}");
        }
    }
    Ok(())
}

/// The record `id` as `GET /v1/models` shows it.
async fn current_model(c: &Client, id: &str) -> Result<serde_json::Value> {
    let body = c.get("/v1/models").await?;
    find_model(&body, id)
}

pub fn find_model(body: &str, id: &str) -> Result<serde_json::Value> {
    let v: serde_json::Value = serde_json::from_str(body).unwrap_or_default();
    v["models"]
        .as_array()
        .and_then(|m| m.iter().find(|r| r["id"] == id))
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("Wrong: no model record '{id}'.\nFix: `vam node models` lists them; `vam node models add {id} ...` makes one."))
}

fn print_model(body: &str) {
    if crate::output::is_json() {
        client::print_json(body);
    } else if let Ok(v) = serde_json::from_str::<serde_json::Value>(body) {
        println!("{}", model_line(&v));
    } else {
        client::print_json(body);
    }
}

/// Dollars per million tokens from a `*Micro` price (an int64 may arrive as a string).
fn dollars(v: &serde_json::Value) -> String {
    let micro = v
        .as_i64()
        .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
        .unwrap_or(0);
    let s = format!("{:.6}", micro as f64 / 1_000_000.0);
    let s = s.trim_end_matches('0').trim_end_matches('.');
    format!("${s}")
}

fn yes_no(v: &serde_json::Value) -> &'static str {
    if v.as_bool().unwrap_or(false) {
        "yes"
    } else {
        "no"
    }
}

/// One line for a record: id, provider, model name, input and output price per million tokens,
/// enabled, allowed, source.
pub fn model_line(r: &serde_json::Value) -> String {
    format!(
        "{} provider={} model={} in={}/M out={}/M enabled={} allowed={} source={}",
        r["id"].as_str().unwrap_or("?"),
        r["provider"].as_str().unwrap_or("?"),
        r["modelName"].as_str().unwrap_or("?"),
        dollars(&r["prices"]["inputMicro"]),
        dollars(&r["prices"]["outputMicro"]),
        yes_no(&r["enabled"]),
        yes_no(&r["allowed"]),
        r["source"].as_str().unwrap_or("?"),
    )
}

/// The lines of a `GET /v1/models` body, one per record.
pub fn model_lines(body: &str) -> Vec<String> {
    let v: serde_json::Value = serde_json::from_str(body).unwrap_or_default();
    v["models"]
        .as_array()
        .map(|m| m.iter().map(model_line).collect())
        .unwrap_or_default()
}

/// An int64 that may arrive as a number or a string; a field left out reads as 0.
fn count(v: &serde_json::Value) -> i64 {
    v.as_i64()
        .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
        .unwrap_or(0)
}

/// Whole dollars and cents with up to six places, from micro-USD: `$0.0015`, `$12.5`.
fn cost_dollars(micro: i64) -> String {
    let s = format!("{:.6}", micro as f64 / 1_000_000.0);
    let s = s.trim_end_matches('0').trim_end_matches('.');
    format!("${s}")
}

/// The lines of a `GET /v1/node/model-usage` body: one per row, then a total line (MR-R31).
pub fn usage_lines(body: &str) -> Vec<String> {
    let v: serde_json::Value = serde_json::from_str(body).unwrap_or_default();
    let by_model = v["by"].as_str() == Some("model");
    let mut lines: Vec<String> = v["rows"]
        .as_array()
        .map(|rows| {
            rows.iter()
                .map(|r| {
                    let name = if by_model {
                        format!(
                            "{} model={}",
                            r["provider"].as_str().unwrap_or("?"),
                            r["model"].as_str().unwrap_or("?")
                        )
                    } else {
                        r["provider"].as_str().unwrap_or("?").to_string()
                    };
                    format!(
                        "{name} calls={} tokens={} cost={}",
                        count(&r["calls"]),
                        count(&r["promptTokens"]) + count(&r["completionTokens"]),
                        cost_dollars(count(&r["costMicro"]))
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    let t = &v["totals"];
    let mut total = format!(
        "total calls={} tokens={} cost={}",
        count(&t["calls"]),
        count(&t["promptTokens"]) + count(&t["completionTokens"]),
        cost_dollars(count(&t["costMicro"]))
    );
    let unpriced = count(&v["unpricedCalls"]);
    if unpriced > 0 {
        total.push_str(&format!(" unpriced-calls={unpriced}"));
    }
    lines.push(total);
    lines
}

/// The fixed sentence for one gap-note row (GN-R15). Subjects are shown as text.
fn gap_sentence(kind: &str, reason: &str, subject: &str) -> String {
    match (kind, reason) {
        ("denial", "EGRESS_RULE") => format!("refused the site {subject}"),
        ("denial", "POLICY_RULE") => format!("refused the tool {subject}"),
        ("denial", "SECRET_MISSING") => format!("missing the secret {subject}"),
        ("denial", "CONNECTOR_NOT_CONNECTED") => format!("connector {subject} not connected"),
        ("denial", "CONNECTOR_DISABLED") => format!("connector {subject} disabled"),
        ("denial", "AGENT_NOT_GRANTED") => format!("no access to agent {subject}"),
        ("denial", "QUOTA") => "hit a quota".to_string(),
        ("denial", other) => format!("refused ({other}) {subject}")
            .trim_end()
            .to_string(),
        ("loop_warning", _) => "loop warnings".to_string(),
        ("declined", _) => "declined requests".to_string(),
        ("loop_stop", _) if subject.is_empty() => "stopped in a loop".to_string(),
        ("loop_stop", _) => format!("stopped in a loop on {subject}"),
        ("repair_budget", _) if subject.is_empty() => "ran out of repairs".to_string(),
        ("repair_budget", _) => format!("ran out of repairs on {subject}"),
        (other, _) => other.to_string(),
    }
}

/// The `why` of an agent note in words (GN-R51).
fn why_in_words(why: &str) -> String {
    match why {
        "missing_tool" => "a tool was missing".to_string(),
        "missing_access" => "access was missing".to_string(),
        "missing_info" => "information was missing".to_string(),
        "missing_skill" => "a skill was missing".to_string(),
        "other" => "another reason".to_string(),
        other => other.chars().filter(|c| !c.is_control()).collect(),
    }
}

/// An agent's words, as plain text: control characters are dropped.
fn plain_text(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).collect()
}

/// The lines of a `GET /v1/node/gap-notes` body: one per host row, then "The agent said:" and one
/// line per `agent_note` row, then a total line (GN-R15, GN-R51).
pub fn gap_note_lines(body: &str) -> Vec<String> {
    let v: serde_json::Value = serde_json::from_str(body).unwrap_or_default();
    let rows = v["rows"].as_array().cloned().unwrap_or_default();
    let (agent, host): (Vec<_>, Vec<_>) = rows
        .iter()
        .partition(|r| r["kind"].as_str() == Some("agent_note"));
    let tail = |r: &serde_json::Value| {
        format!(
            "runs={} agents={} last-seen={}",
            count(&r["runs"]),
            count(&r["agents"]),
            plain_text(r["lastSeen"].as_str().unwrap_or("?"))
        )
    };
    let mut lines: Vec<String> = host
        .iter()
        .map(|r| {
            format!(
                "{} {}",
                gap_sentence(
                    &plain_text(r["kind"].as_str().unwrap_or("")),
                    &plain_text(r["reason"].as_str().unwrap_or("")),
                    &plain_text(r["subject"].as_str().unwrap_or(""))
                ),
                tail(r)
            )
        })
        .collect();
    if !agent.is_empty() {
        lines.push("The agent said:".to_string());
        lines.extend(agent.iter().map(|r| {
            format!(
                "\"{}\" ({}) {}",
                plain_text(r["subject"].as_str().unwrap_or("")),
                why_in_words(r["reason"].as_str().unwrap_or("")),
                tail(r)
            )
        }));
    }
    let t = &v["totals"];
    lines.push(format!(
        "total runs={} notes={} ({} to {})",
        count(&t["runs"]),
        count(&t["notes"]),
        plain_text(v["from"].as_str().unwrap_or("?")),
        plain_text(v["to"].as_str().unwrap_or("?"))
    ));
    lines
}

fn micro(dollars: f64) -> i64 {
    (dollars * 1_000_000.0).round() as i64
}

/// The unit of `--price-audio-minute` in `unitPrices`.
const AUDIO_MINUTE: &str = "audio_minute";

/// The `PUT` body: the current record (or an empty new one) with the named flags laid over it.
/// Only the fields the route accepts are kept (`id`, `source`, `allowed` are not sent).
pub fn merge_model(
    current: Option<&serde_json::Value>,
    f: &ModelFlags,
) -> Result<serde_json::Value> {
    use serde_json::{json, Value};
    let mut out = match current {
        Some(cur) => {
            let mut o = serde_json::Map::new();
            for key in [
                "provider",
                "modelName",
                "displayName",
                "inputModalities",
                "outputModalities",
                "contextWindow",
                "embeddingDimensions",
                "supportsTools",
                "supportsStructuredOutput",
                "enabled",
                "unitPrices",
            ] {
                if let Some(v) = cur.get(key) {
                    o.insert(key.into(), v.clone());
                }
            }
            let p = &cur["prices"];
            let get = |k: &str| -> i64 {
                p[k].as_i64()
                    .or_else(|| p[k].as_str().and_then(|s| s.parse().ok()))
                    .unwrap_or(0)
            };
            o.insert(
                "prices".into(),
                json!({
                    "inputMicro": get("inputMicro"),
                    "outputMicro": get("outputMicro"),
                    "cacheReadMicro": get("cacheReadMicro"),
                    "cacheWriteMicro": get("cacheWriteMicro"),
                    "cacheWriteLongMicro": get("cacheWriteLongMicro"),
                }),
            );
            Value::Object(o)
        }
        None => json!({
            "inputModalities": ["text"],
            "prices": {"inputMicro": 0, "outputMicro": 0, "cacheReadMicro": 0, "cacheWriteMicro": 0, "cacheWriteLongMicro": 0},
            "enabled": true,
        }),
    };
    let o = out.as_object_mut().expect("object");
    if let Some(v) = &f.provider {
        o.insert("provider".into(), json!(v));
    }
    if let Some(v) = &f.model_name {
        o.insert("modelName".into(), json!(v));
    }
    if let Some(v) = &f.display_name {
        o.insert("displayName".into(), json!(v));
    }
    if let Some(v) = &f.input {
        o.insert("inputModalities".into(), json!(v));
    }
    if let Some(v) = &f.output {
        o.insert("outputModalities".into(), json!(v));
    }
    if let Some(v) = f.context_window {
        o.insert("contextWindow".into(), json!(v));
    }
    if let Some(v) = f.embedding_dimensions {
        o.insert("embeddingDimensions".into(), json!(v));
    }
    if let Some(v) = f.tools {
        o.insert("supportsTools".into(), json!(v));
    }
    if let Some(v) = f.structured_output {
        o.insert("supportsStructuredOutput".into(), json!(v));
    }
    for (value, key) in [
        (f.price_input, "inputMicro"),
        (f.price_output, "outputMicro"),
        (f.price_cache_read, "cacheReadMicro"),
        (f.price_cache_write, "cacheWriteMicro"),
        (f.price_cache_write_long, "cacheWriteLongMicro"),
    ] {
        if let Some(d) = value {
            if !(d.is_finite() && d >= 0.0) {
                anyhow::bail!(
                    "Wrong: a price of {d}.\nFix: give dollars per million tokens, 0 or more."
                );
            }
            o.get_mut("prices")
                .and_then(Value::as_object_mut)
                .expect("prices")
                .insert(key.into(), json!(micro(d)));
        }
    }
    if let Some(d) = f.price_audio_minute {
        if !(d.is_finite() && d >= 0.0) {
            anyhow::bail!("Wrong: a price of {d}.\nFix: give dollars per minute, 0 or more.");
        }
        // The other units of the list stay.
        let mut list: Vec<Value> = o
            .get("unitPrices")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        list.retain(|p| p["unit"] != AUDIO_MINUTE);
        if d > 0.0 {
            list.push(json!({"unit": AUDIO_MINUTE, "micro": micro(d)}));
        }
        o.insert("unitPrices".into(), Value::Array(list));
    }
    Ok(out)
}

/// The `{"signingKeys":[{keyId,publicKey,state}]}` document of a `GET /v1/node` body.
/// Only those three public fields are copied; nothing else of the response is printed.
pub fn keys_document(body: &str) -> Result<String> {
    let v: serde_json::Value = serde_json::from_str(body)?;
    let listed = v["status"]["signingKeys"]
        .as_array()
        .filter(|a| !a.is_empty())
        .ok_or_else(|| anyhow::anyhow!("this node does not publish signing keys"))?;
    let mut keys = Vec::with_capacity(listed.len());
    for k in listed {
        let field = |name: &str| {
            k[name]
                .as_str()
                .map(String::from)
                .ok_or_else(|| anyhow::anyhow!("signing key without {name}"))
        };
        keys.push(serde_json::json!({
            "keyId": field("keyId")?,
            "publicKey": field("publicKey")?,
            "state": field("state")?,
        }));
    }
    Ok(serde_json::to_string_pretty(
        &serde_json::json!({ "signingKeys": keys }),
    )?)
}

/// The `node:` and `cli:` lines of `vam node status`, then a warning when the node's and the
/// CLI's major or minor version differ. A node that reports no `build` is an older `vamd`.
pub fn version_lines(body: &str, cli: &vam_spec::build_info::BuildInfo) -> Vec<String> {
    use vam_spec::build_info::BuildInfo;
    let v: serde_json::Value = serde_json::from_str(body).unwrap_or_default();
    let build = &v["status"]["build"];
    let text = |k: &str| build[k].as_str().unwrap_or_default();
    let mut lines = Vec::new();
    let node_version = text("version");
    if node_version.is_empty() {
        lines.push("node: version unknown (older vamd)".to_string());
    } else {
        let channel = if text("channel").is_empty() {
            String::new()
        } else {
            format!(" {}", text("channel"))
        };
        lines.push(format!(
            "node: vamd {node_version} ({}){channel}",
            text("commit")
        ));
    }
    lines.push(format!("cli: vam {}", cli.version_line()));
    if let (Some(n), Some(c)) = (
        BuildInfo::major_minor(node_version),
        BuildInfo::major_minor(&cli.version),
    ) {
        if n != c {
            lines.push(format!(
                "warning: the node runs {}.{}, this vam is {}.{}: minor versions differ",
                n.0, n.1, c.0, c.1
            ));
        }
    }
    lines
}

/// The node's isolation line from a `GET /v1/node` body; `None` for an older node.
pub fn isolation_line(body: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(body).ok()?;
    v["status"]["isolation"]["summary"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(String::from)
}

/// The `base:` line of a `GET /v1/node` body, for example
/// `base: vam/base:2 (sha256:0123456789ab, verified) python 3.13.5, git 2.47.3`; `None` for a
/// node that reports no base.
pub fn base_line(body: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(body).ok()?;
    let base = v["status"]["base"].as_object()?;
    let text = |k: &str| base.get(k).and_then(|x| x.as_str()).unwrap_or_default();
    let name = text("name");
    let digest = text("digest");
    let digest = digest.strip_prefix("sha256:").unwrap_or(digest);
    let short: String = digest.chars().take(12).collect();
    let state = if base.get("verified").and_then(|x| x.as_bool()) == Some(true) {
        "verified"
    } else {
        "unverified"
    };
    let runtimes: Vec<String> = base
        .get("runtimes")
        .and_then(|r| r.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|r| {
                    Some(format!(
                        "{} {}",
                        r["name"].as_str()?,
                        r["version"].as_str()?
                    ))
                })
                .collect()
        })
        .unwrap_or_default();
    let tail = if runtimes.is_empty() {
        "no runtimes".to_string()
    } else {
        runtimes.join(", ")
    };
    let head = if name.is_empty() {
        format!("base: none ({state})")
    } else if short.is_empty() {
        format!("base: {name} ({state})")
    } else {
        format!("base: {name} (sha256:{short}, {state})")
    };
    Some(format!("{head} {tail}"))
}

/// The `models:` lines of a `GET /v1/node/allowed-models` body: the default a run gets when
/// nothing names a model, and the allowed list. Empty for a body that is not that answer.
pub fn models_lines(body: &str) -> Vec<String> {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(body) else {
        return Vec::new();
    };
    let listed: Vec<&str> = v["models"]
        .as_array()
        .map(|a| a.iter().filter_map(|m| m.as_str()).collect())
        .unwrap_or_default();
    let default = match (
        v["defaultModel"].as_str(),
        v["effectiveDefaultModel"].as_str(),
    ) {
        (Some(d), _) if !d.is_empty() => format!("{d} (set by the operator)"),
        (_, Some(e)) if !e.is_empty() => format!("{e} (none set)"),
        _ => return Vec::new(),
    };
    let allowed = if listed.is_empty() {
        "any (the operator has not set a list)".to_string()
    } else {
        listed.join(", ")
    };
    let mut lines = vec![
        format!("default model: {default}"),
        format!("allowed models: {allowed}"),
    ];
    if let Some(g) = v["defaultGateway"].as_str().filter(|g| !g.is_empty()) {
        lines.push(format!(
            "default gateway: {g} (for a provider/model id the catalog does not know)"
        ));
    }
    lines
}

/// The body for `PUT /v1/node/notify`: the current settings with the named changes laid over them.
/// Only the fields the endpoint accepts are carried over (`channels`, `updatedAt` are not).
pub fn merge_notify(
    current: &str,
    slack: Option<&str>,
    bot_token_ref: Option<&str>,
    app_token_ref: Option<&str>,
    app_url: Option<&str>,
    kinds: &[String],
) -> Result<serde_json::Value> {
    let cur: serde_json::Value = serde_json::from_str(current).unwrap_or_default();
    let mut s = cur["slack"].as_object().cloned().unwrap_or_default();
    // A reader without the operator scope sees no refs; setting then needs both named.
    s.entry("enabled").or_insert(serde_json::json!(false));
    if let Some(v) = slack {
        s.insert("enabled".into(), serde_json::json!(v == "on"));
    }
    if let Some(v) = bot_token_ref {
        s.insert("botTokenRef".into(), serde_json::json!(v));
    }
    if let Some(v) = app_token_ref {
        s.insert("appTokenRef".into(), serde_json::json!(v));
    }
    let mut defaults = cur["kindDefaults"].as_object().cloned().unwrap_or_default();
    for k in kinds {
        let (kind, mode) = k.split_once('=').ok_or_else(|| {
            anyhow::anyhow!("Wrong: --kind {k}.\nFix: --kind KIND=immediate or --kind KIND=off.")
        })?;
        defaults.insert(kind.trim().into(), serde_json::json!(mode.trim()));
    }
    let mut out = serde_json::json!({ "slack": s, "kindDefaults": defaults });
    if let Some(u) = app_url
        .map(String::from)
        .or_else(|| cur["appUrl"].as_str().map(String::from))
    {
        out["appUrl"] = serde_json::json!(u);
    }
    Ok(out)
}

/// A readable summary of a `GET /v1/node/notify` body.
pub fn notify_lines(body: &str) -> Vec<String> {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(body) else {
        return Vec::new();
    };
    let on = v["slack"]["enabled"].as_bool().unwrap_or(false);
    let mut lines = vec![format!("slack: {}", if on { "on" } else { "off" })];
    for (label, key) in [("bot token", "botTokenRef"), ("app token", "appTokenRef")] {
        if let Some(r) = v["slack"][key].as_str() {
            lines.push(format!("  {label}: vault secret `{r}`"));
        }
    }
    if let Some(u) = v["appUrl"].as_str() {
        lines.push(format!("app url: {u}"));
    }
    if let Some(d) = v["kindDefaults"].as_object().filter(|d| !d.is_empty()) {
        let list: Vec<String> = d
            .iter()
            .map(|(k, m)| format!("{k}={}", m.as_str().unwrap_or("?")))
            .collect();
        lines.push(format!("org kind defaults: {}", list.join(", ")));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::{
        base_line, isolation_line, keys_document, merge_notify, models_lines, notify_lines,
        version_lines,
    };
    use super::{find_model, merge_model, model_lines, ModelFlags};

    const MODELS: &str = r#"{"models":[{"id":"team-haiku","provider":"anthropic","modelName":"team-haiku","inputModalities":["text"],"outputModalities":["text"],"contextWindow":8000,"prices":{"inputMicro":"1500000","outputMicro":5000000},"enabled":true,"allowed":false,"source":"operator"}]}"#;

    #[test]
    fn gap_sentence_for_declined() {
        assert_eq!(super::gap_sentence("declined", "", ""), "declined requests");
        let body = r#"{"rows":[{"kind":"declined","reason":"","subject":"","runs":"2","agents":"1","lastSeen":"2026-12-11T00:00:00Z"}],"totals":{"runs":"2","notes":"2"},"from":"2026-12-01","to":"2026-12-11"}"#;
        assert_eq!(
            super::gap_note_lines(body)[0],
            "declined requests runs=2 agents=1 last-seen=2026-12-11T00:00:00Z"
        );
    }

    #[test]
    fn gap_note_lines_print_a_sentence_per_row_and_a_total() {
        let body = r#"{"from":"2026-11-11","to":"2026-12-10","rows":[
          {"kind":"denial","reason":"EGRESS_RULE","subject":"example.com","runs":"2","hits":"3","agents":1,"lastSeen":"2026-12-09T14:02:00Z"},
          {"kind":"loop_stop","reason":"","subject":"","runs":1,"agents":1,"lastSeen":"2026-12-09T10:00:00Z"}],
          "totals":{"runs":"3","notes":"2"}}"#;
        assert_eq!(
            super::gap_note_lines(body),
            [
                "refused the site example.com runs=2 agents=1 last-seen=2026-12-09T14:02:00Z",
                "stopped in a loop runs=1 agents=1 last-seen=2026-12-09T10:00:00Z",
                "total runs=3 notes=2 (2026-11-11 to 2026-12-10)"
            ]
        );
        assert_eq!(
            super::gap_note_lines("{}"),
            ["total runs=0 notes=0 (? to ?)"]
        );
    }

    #[test]
    fn host_rows_print_as_plain_text() {
        let body = "{\"from\":\"2026-11-11\",\"to\":\"2026-12-10\",\"rows\":[{\"kind\":\"denial\",\"reason\":\"EGRESS_RULE\",\"subject\":\"exa\\u001b[31mmple.com\\r\",\"runs\":1,\"agents\":1,\"lastSeen\":\"2026-12-09T14:02:00Z\\u0007\"}],\"totals\":{\"runs\":\"1\",\"notes\":\"1\"}}";
        let lines = super::gap_note_lines(body);
        assert_eq!(
            lines[0],
            "refused the site exa[31mmple.com runs=1 agents=1 last-seen=2026-12-09T14:02:00Z"
        );
        assert!(lines.iter().all(|l| !l.chars().any(char::is_control)));
    }

    #[test]
    fn agent_notes_print_apart_after_the_host_rows_as_plain_text() {
        let body = r#"{"from":"2026-11-11","to":"2026-12-10","rows":[
          {"kind":"agent_note","reason":"missing_tool","subject":"a CRM export tool","runs":"1","agents":1,"lastSeen":"2026-12-09T14:02:00Z"},
          {"kind":"denial","reason":"EGRESS_RULE","subject":"example.com","runs":"2","agents":1,"lastSeen":"2026-12-09T14:02:00Z"}],
          "totals":{"runs":"3","notes":"2"}}"#;
        assert_eq!(
            super::gap_note_lines(body),
            [
                "refused the site example.com runs=2 agents=1 last-seen=2026-12-09T14:02:00Z",
                "The agent said:",
                "\"a CRM export tool\" (a tool was missing) runs=1 agents=1 last-seen=2026-12-09T14:02:00Z",
                "total runs=3 notes=2 (2026-11-11 to 2026-12-10)"
            ]
        );
    }

    #[test]
    fn usage_lines_print_a_line_per_row_and_a_total() {
        let body = r#"{"from":"2026-11-08","to":"2026-12-07","by":"model","rows":[{"provider":"mock","modelId":"mock-model","model":"mock-model","calls":"2","promptTokens":"10","completionTokens":5,"costMicro":"1500"}],"totals":{"calls":2,"promptTokens":10,"completionTokens":5,"costMicro":1500},"unpricedCalls":1}"#;
        assert_eq!(
            super::usage_lines(body),
            vec![
                "mock model=mock-model calls=2 tokens=15 cost=$0.0015",
                "total calls=2 tokens=15 cost=$0.0015 unpriced-calls=1"
            ]
        );
        let by_provider =
            r#"{"by":"provider","rows":[{"provider":"mock","calls":1}],"totals":{"calls":1}}"#;
        assert_eq!(
            super::usage_lines(by_provider),
            vec![
                "mock calls=1 tokens=0 cost=$0",
                "total calls=1 tokens=0 cost=$0"
            ]
        );
    }

    #[test]
    fn model_lines_show_prices_in_dollars_per_million() {
        let lines = model_lines(MODELS);
        assert_eq!(
            lines,
            vec!["team-haiku provider=anthropic model=team-haiku in=$1.5/M out=$5/M enabled=yes allowed=no source=operator"]
        );
        assert!(model_lines("nope").is_empty());
    }

    #[test]
    fn model_set_sends_the_whole_record_with_changes() {
        let cur = find_model(MODELS, "team-haiku").unwrap();
        let flags = ModelFlags {
            price_output: Some(2.5),
            output: Some(vec!["text".into(), "image".into()]),
            ..Default::default()
        };
        let body = merge_model(Some(&cur), &flags).unwrap();
        assert_eq!(body["provider"], "anthropic");
        assert_eq!(body["prices"]["inputMicro"], 1_500_000);
        assert_eq!(body["prices"]["outputMicro"], 2_500_000);
        assert_eq!(
            body["outputModalities"],
            serde_json::json!(["text", "image"])
        );
        assert!(body.get("id").is_none() && body.get("allowed").is_none());
        assert!(find_model(MODELS, "nope").is_err());
    }

    #[test]
    fn model_add_starts_enabled_with_text_input() {
        let flags = ModelFlags {
            provider: Some("openai".into()),
            price_input: Some(-1.0),
            ..Default::default()
        };
        assert!(merge_model(None, &flags).is_err());
        let ok = ModelFlags {
            provider: Some("openai".into()),
            ..Default::default()
        };
        let body = merge_model(None, &ok).unwrap();
        assert_eq!(body["enabled"], true);
        assert_eq!(body["inputModalities"], serde_json::json!(["text"]));
    }

    #[test]
    fn the_long_cache_price_is_sent_and_kept() {
        use super::ModelsCmd;
        #[derive(clap::Parser)]
        struct Cli {
            #[command(subcommand)]
            cmd: ModelsCmd,
        }
        let cli = <Cli as clap::Parser>::parse_from([
            "models",
            "add",
            "team-haiku",
            "--price-cache-write-long",
            "1.6",
        ]);
        let ModelsCmd::Add { flags, .. } = cli.cmd else {
            panic!("add");
        };
        let body = merge_model(None, &flags).unwrap();
        assert_eq!(body["prices"]["cacheWriteLongMicro"], 1_600_000);
        // `set`, `disable` and `enable` lay their flags over the stored record.
        let stored =
            r#"{"models":[{"id":"team-haiku","prices":{"cacheWriteLongMicro":"1600000"}}]}"#;
        let cur = find_model(stored, "team-haiku").unwrap();
        let body = merge_model(Some(&cur), &ModelFlags::default()).unwrap();
        assert_eq!(body["prices"]["cacheWriteLongMicro"], 1_600_000);
        let change = ModelFlags {
            price_input: Some(1.0),
            ..Default::default()
        };
        let body = merge_model(Some(&cur), &change).unwrap();
        assert_eq!(body["prices"]["cacheWriteLongMicro"], 1_600_000);
    }

    #[test]
    fn the_audio_price_is_sent_kept_and_removed() {
        let flags = |dollars| ModelFlags {
            price_audio_minute: Some(dollars),
            ..Default::default()
        };
        let price = serde_json::json!([{"unit": "audio_minute", "micro": 6402}]);
        let body = merge_model(None, &flags(0.006402)).unwrap();
        assert_eq!(body["unitPrices"], price);
        // `set`, `disable` and `enable` lay their flags over the stored record.
        let stored =
            r#"{"models":[{"id":"ears","unitPrices":[{"unit":"audio_minute","micro":"6402"}]}]}"#;
        let cur = find_model(stored, "ears").unwrap();
        let body = merge_model(Some(&cur), &ModelFlags::default()).unwrap();
        assert_eq!(body["unitPrices"], cur["unitPrices"]);
        let body = merge_model(Some(&cur), &flags(0.01)).unwrap();
        assert_eq!(
            body["unitPrices"],
            serde_json::json!([{"unit": "audio_minute", "micro": 10_000}])
        );
        let body = merge_model(Some(&cur), &flags(0.0)).unwrap();
        assert_eq!(body["unitPrices"], serde_json::json!([]));
        assert!(merge_model(None, &flags(-1.0)).is_err());
    }

    #[test]
    fn notify_set_lays_changes_over_the_current_settings() {
        let cur = r#"{"slack":{"enabled":true,"botTokenRef":"b","appTokenRef":"a"},"kindDefaults":{"budget.hit":"off"},"appUrl":"https://x.test","channels":["slack"],"updatedAt":5}"#;
        let out = merge_notify(
            cur,
            None,
            Some("b2"),
            None,
            None,
            &["run.finished=immediate".to_string()],
        )
        .unwrap();
        assert_eq!(out["slack"]["botTokenRef"], "b2");
        assert_eq!(out["slack"]["appTokenRef"], "a");
        assert_eq!(out["slack"]["enabled"], true);
        assert_eq!(out["kindDefaults"]["budget.hit"], "off");
        assert_eq!(out["kindDefaults"]["run.finished"], "immediate");
        assert_eq!(out["appUrl"], "https://x.test");
        assert!(out.get("channels").is_none() && out.get("updatedAt").is_none());
        let off = merge_notify(cur, Some("off"), None, None, Some("https://y.test"), &[]).unwrap();
        assert_eq!(off["slack"]["enabled"], false);
        assert_eq!(off["appUrl"], "https://y.test");
        assert!(merge_notify(cur, None, None, None, None, &["nomode".into()]).is_err());
        let from_nothing = merge_notify("{}", Some("on"), Some("b"), Some("a"), None, &[]).unwrap();
        assert_eq!(from_nothing["slack"]["appTokenRef"], "a");
    }

    #[test]
    fn notify_show_names_refs_not_values() {
        let lines = notify_lines(
            r#"{"slack":{"enabled":true,"botTokenRef":"notify/slack/bot-token"},"appUrl":"https://x.test","kindDefaults":{"budget.hit":"off"}}"#,
        );
        assert_eq!(lines[0], "slack: on");
        assert!(lines[1].contains("notify/slack/bot-token"));
        assert!(lines
            .iter()
            .any(|l| l == "org kind defaults: budget.hit=off"));
        assert!(notify_lines("nope").is_empty());
    }

    #[test]
    fn models_show_the_default_and_the_allowed_list() {
        let b = r#"{"models":["a/one","b/two"],"defaultModel":"b/two","effectiveDefaultModel":"b/two"}"#;
        assert_eq!(
            models_lines(b),
            vec![
                "default model: b/two (set by the operator)",
                "allowed models: a/one, b/two"
            ]
        );
        let gw = r#"{"models":[],"effectiveDefaultModel":"x","defaultGateway":"openrouter"}"#;
        assert_eq!(
            models_lines(gw)[2],
            "default gateway: openrouter (for a provider/model id the catalog does not know)"
        );
        let none_set = r#"{"models":["a/one"],"effectiveDefaultModel":"a/one"}"#;
        assert_eq!(models_lines(none_set)[0], "default model: a/one (none set)");
        let open = r#"{"models":[],"effectiveDefaultModel":"claude-x"}"#;
        assert_eq!(
            models_lines(open)[1],
            "allowed models: any (the operator has not set a list)"
        );
        assert!(models_lines("not json").is_empty());
        assert!(models_lines(r#"{"models":[]}"#).is_empty());
    }

    const NODE_BODY: &str = r#"{"status":{"guestMode":"vm","listenAddr":"x","signingKeys":[
        {"keyId":"ed25519:fe812c12f3ab4ce6","publicKey":"ea4a6c63e29c520abef5507b132ec5f9954776aebebe7b92421eea691446d22c","state":"current","seed":"SECRET"},
        {"keyId":"ed25519:aaaaaaaaaaaaaaaa","publicKey":"00","state":"retired"}]}}"#;

    #[test]
    fn keys_document_prints_public_fields_only_in_the_shape_verify_reads() {
        let out = keys_document(NODE_BODY).unwrap();
        assert!(!out.contains("SECRET") && !out.contains("listenAddr"));
        let keys = vam_security::receipt::trusted_keys_from_json(out.as_bytes()).unwrap();
        assert_eq!(keys.len(), 2);
        assert_eq!(keys[0].key_id, "ed25519:fe812c12f3ab4ce6");
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["signingKeys"][1]["state"], "retired");
    }

    #[test]
    fn an_older_node_without_keys_is_an_error() {
        assert!(keys_document(r#"{"status":{"guestMode":"vm"}}"#).is_err());
        assert!(keys_document(r#"{"status":{"signingKeys":[]}}"#).is_err());
        assert!(keys_document("not json").is_err());
    }

    #[test]
    fn reads_the_summary() {
        let b = r#"{"status":{"guestMode":"vm","isolation":{"vmm":"firecracker","summary":"firecracker microVM, jailer off"}}}"#;
        assert_eq!(
            isolation_line(b).as_deref(),
            Some("firecracker microVM, jailer off")
        );
    }

    fn cli_build(version: &str) -> vam_spec::build_info::BuildInfo {
        vam_spec::build_info::BuildInfo::new(version, "9be41d0", "", "dev")
    }

    fn node_body(version: &str) -> String {
        format!(
            r#"{{"status":{{"build":{{"version":"{version}","commit":"abc1234","channel":"dev"}}}}}}"#
        )
    }

    #[test]
    fn version_lines_same_version_has_no_warning() {
        assert_eq!(
            version_lines(&node_body("0.1.0+dev"), &cli_build("0.1.0+dev")),
            vec![
                "node: vamd 0.1.0+dev (abc1234) dev".to_string(),
                "cli: vam 0.1.0+dev (9be41d0)".to_string()
            ]
        );
    }

    #[test]
    fn version_lines_warn_when_minor_differs() {
        let lines = version_lines(&node_body("0.2.0"), &cli_build("0.1.0+dev"));
        assert_eq!(lines.len(), 3, "{lines:?}");
        assert_eq!(
            lines[2],
            "warning: the node runs 0.2, this vam is 0.1: minor versions differ"
        );
    }

    #[test]
    fn version_lines_patch_difference_is_quiet() {
        let lines = version_lines(&node_body("0.1.3"), &cli_build("0.1.0+dev.2"));
        assert_eq!(lines.len(), 2, "{lines:?}");
    }

    #[test]
    fn version_lines_for_a_node_without_build() {
        let lines = version_lines(r#"{"status":{"guestMode":"vm"}}"#, &cli_build("0.1.0+dev"));
        assert_eq!(lines[0], "node: version unknown (older vamd)");
        assert_eq!(lines.len(), 2);
    }

    #[test]
    fn older_node_prints_nothing() {
        assert_eq!(isolation_line(r#"{"status":{"guestMode":"vm"}}"#), None);
        assert_eq!(isolation_line("not json"), None);
    }

    #[test]
    fn base_line_from_a_recorded_body() {
        let b = r#"{"status":{"guestMode":"vm","base":{"name":"vam/base:2","version":"2.0.0",
            "digest":"sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
            "verified":true,"runtimes":[{"name":"git","version":"2.47.3"},
            {"name":"python","version":"3.13.5"}]}}}"#;
        assert_eq!(
            base_line(b).as_deref(),
            Some("base: vam/base:2 (sha256:0123456789ab, verified) git 2.47.3, python 3.13.5")
        );
        let u = r#"{"status":{"base":{"name":"vam/base:2","digest":"sha256:abcdef0123456789",
            "runtimes":[]}}}"#;
        assert_eq!(
            base_line(u).as_deref(),
            Some("base: vam/base:2 (sha256:abcdef012345, unverified) no runtimes")
        );
        assert_eq!(base_line(r#"{"status":{"guestMode":"vm"}}"#), None);
        assert_eq!(base_line("not json"), None);
    }
}
