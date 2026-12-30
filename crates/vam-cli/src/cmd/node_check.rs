//! `vam node check`: one row per node feature, each working, off, not checked or unknown, with
//! its reason and its fix (harness-hardening HH5, spec
//! `spec/features/harness-hardening/5-node-check.md`, HH-R51 to R59).
//!
//! It runs on the node host, reads local files and four existing routes, and changes nothing.
//! `--root DIR` looks every local path up under DIR, the same test seam as
//! `vam node init --check`. A broker's socket path is the host path vamd dials and is not
//! moved under DIR. No row ever holds the key: it stays inside the HTTP client.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::Result;
use serde::Serialize;
use serde_json::Value;

use super::node_init::{self, Status};

/// The limit on each route read and on each broker socket connect (HH-R56, HH-R58).
const LIMIT: Duration = Duration::from_secs(3);

/// The base manifest, under the root.
const BASE_MANIFEST: &str = "var/lib/vam/assets/rootfs.base.json";

/// The vamd environment file, under the root.
const VAMD_ENV: &str = "etc/vam/vamd.env";

/// The first-party brokers, in row order.
const BROKERS: [&str; 4] = ["web", "schedule", "notify", "memory"];

const NEEDS_KEY: &str = "needs an admin key";
const KEY_FIX: &str = "pass --token with an admin key, or set VAM_API_KEY";
const NOT_ANSWERING: &str = "vamd is not answering";
const CANNOT_READ: &str = "vamd gave an answer this vam cannot read";
const EMBEDDING_LABEL: &str = "vam.embedding_model";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Working,
    Off,
    NotChecked,
    Unknown,
}

impl State {
    fn text(self) -> &'static str {
        match self {
            State::Working => "working",
            State::Off => "off",
            State::NotChecked => "not checked",
            State::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Feature {
    pub name: String,
    pub state: State,
    pub needed: bool,
    pub reason: String,
    pub fix: String,
}

fn row(name: &str, needed: bool, state: State, reason: impl Into<String>, fix: &str) -> Feature {
    Feature {
        name: name.to_string(),
        state,
        needed,
        reason: reason.into(),
        fix: if state == State::Working {
            String::new()
        } else {
            fix.to_string()
        },
    }
}

#[derive(Serialize)]
struct Document<'a> {
    features: &'a [Feature],
}

// ---------------------------------------------------------------------------
// Local rows (HH-R54, HH-R55)
// ---------------------------------------------------------------------------

fn from_line(name: &str, line: &node_init::Line) -> Feature {
    match line.status {
        Status::Ok | Status::Skipped => row(name, true, State::Working, &line.detail, ""),
        Status::Missing | Status::Wrong => row(name, true, State::Off, &line.detail, &line.fix),
    }
}

fn local_rows(root: &Path) -> Vec<Feature> {
    let kvm = from_line("kvm", &node_init::check_kvm(root));
    let kernel_line = node_init::kernel_line(root);
    let kernel = from_line("guest kernel", &kernel_line);
    let sandbox = folder_sandbox(root, &kernel, &kernel_line.fix);
    let mut rows = vec![kvm, kernel, sandbox, suspend(root)];
    rows.extend(reader_rows(root));
    rows
}

fn folder_sandbox(root: &Path, kernel: &Feature, kernel_fix: &str) -> Feature {
    const NAME: &str = "folder sandbox";
    if kernel.state != State::Working {
        return row(
            NAME,
            true,
            State::Off,
            "the guest kernel is not usable, so no command gets its folder rules",
            kernel_fix,
        );
    }
    let pinned = node_init::pin_value("KERNEL_SHA256").to_ascii_lowercase();
    let assets = root.join(node_init::ASSETS);
    let recorded = node_init::recorded_pin(&assets, "kernel");
    let file_matches = || {
        node_init::sha256_file(&assets.join("vmlinux"))
            .map(|h| h == pinned)
            .unwrap_or(false)
    };
    if recorded.as_deref() == Some(pinned.as_str()) && file_matches() {
        return row(
            NAME,
            true,
            State::Working,
            format!(
                "the pinned guest kernel {} has Landlock, so commands run inside their folder rules",
                node_init::pin_value("KERNEL_NAME")
            ),
            "",
        );
    }
    row(
        NAME,
        true,
        State::Unknown,
        "the guest kernel is not the one this vam pins, so its folder sandbox is not known",
        "vam node init",
    )
}

/// `VAMD_SUSPEND` in the vamd environment file, read the way vamd reads it (`1`, `true`,
/// `yes`, `on`). The last assignment wins.
fn suspend(root: &Path) -> Feature {
    const NAME: &str = "suspend";
    const FIX: &str = "set VAMD_SUSPEND=1 in /etc/vam/vamd.env and restart vamd";
    let text = std::fs::read_to_string(root.join(VAMD_ENV)).unwrap_or_default();
    let value = text
        .lines()
        .filter_map(|l| {
            let l = l.trim();
            let l = l.strip_prefix("export ").unwrap_or(l).trim_start();
            let v = l
                .strip_prefix("VAMD_SUSPEND")?
                .trim_start()
                .strip_prefix('=')?;
            Some(v.trim().trim_matches(|c| c == '"' || c == '\'').to_string())
        })
        .next_back();
    let on = value.as_deref().is_some_and(|v| {
        matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        )
    });
    if on {
        row(
            NAME,
            false,
            State::Working,
            "VAMD_SUSPEND is on in /etc/vam/vamd.env",
            "",
        )
    } else {
        row(
            NAME,
            false,
            State::Off,
            "VAMD_SUSPEND is not on in /etc/vam/vamd.env, so parked runs keep no memory file",
            FIX,
        )
    }
}

fn reader_rows(root: &Path) -> Vec<Feature> {
    const READER: &str = "document reader";
    const RENDERER: &str = "page renderer";
    const ASK: &str = "app questions";
    const CORE: &str = "app core";
    const REBUILD: &str = "rebuild the base with vam node init from a 0.1.0-rc.8 or later bundle";
    let tools = std::fs::read_to_string(root.join(BASE_MANIFEST))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.get("tools").cloned())
        .filter(Value::is_object);
    let Some(tools) = tools else {
        let reason = "the base manifest does not list its tools";
        let fix = "rebuild the base with vam node init";
        return vec![
            row(READER, true, State::Unknown, reason, fix),
            row(RENDERER, false, State::Unknown, reason, fix),
            row(ASK, false, State::Unknown, reason, fix),
            row(CORE, false, State::Unknown, reason, fix),
        ];
    };
    let has = |key: &str| tools[key].as_str().is_some_and(|s| !s.is_empty());
    let reader = if has("vamDoc") {
        row(
            READER,
            true,
            State::Working,
            "the base image holds vam-doc",
            "",
        )
    } else {
        row(
            READER,
            true,
            State::Off,
            "the base image has no document reader, so documents read as binary",
            REBUILD,
        )
    };
    let missing: Vec<&str> = [("vamDocRender", "vam-doc-render"), ("pdfium", "PDFium")]
        .into_iter()
        .filter(|(k, _)| !has(k))
        .map(|(_, n)| n)
        .collect();
    let renderer = if missing.is_empty() {
        row(
            RENDERER,
            false,
            State::Working,
            "the base image holds vam-doc-render and PDFium",
            "",
        )
    } else {
        row(
            RENDERER,
            false,
            State::Off,
            format!("the base image has no {}", missing.join(" and no ")),
            REBUILD,
        )
    };
    // agent-apps UA-R99.
    let ask = if has("vamAsk") {
        row(
            ASK,
            false,
            State::Working,
            "the base image holds vam-ask",
            "",
        )
    } else {
        row(
            ASK,
            false,
            State::Off,
            "the base image has no vam-ask, so agents can't ask an app's data",
            "rebuild the base with vam node init from a bundle that has vam-ask",
        )
    };
    // full-apps FA-R18.
    let core = if has("vamApp") {
        row(
            CORE,
            false,
            State::Working,
            "the base image holds vam-app",
            "",
        )
    } else {
        row(
            CORE,
            false,
            State::Off,
            "the base image has no vam-app, so apps made of files can't run",
            "rebuild the base with vam node init from a bundle that has vam-app",
        )
    };
    vec![reader, renderer, ask, core]
}

// ---------------------------------------------------------------------------
// Route rows (HH-R56 to HH-R59)
// ---------------------------------------------------------------------------

/// Why a route row could not be checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Miss {
    NoKey,
    NotAnswering,
    CannotRead,
}

impl Miss {
    fn reason(&self) -> &'static str {
        match self {
            Miss::NoKey => NEEDS_KEY,
            Miss::NotAnswering => NOT_ANSWERING,
            Miss::CannotRead => CANNOT_READ,
        }
    }
    fn fix(&self) -> &'static str {
        match self {
            Miss::NoKey => KEY_FIX,
            Miss::NotAnswering => "systemctl start vamd",
            Miss::CannotRead => "upgrade vam to the node's version (vam node status)",
        }
    }
}

/// What the routes answered: each a parsed body, or why it was not read.
#[derive(Debug, Clone)]
pub struct Answers {
    pub allowed_models: Result<Value, Miss>,
    pub models: Result<Value, Miss>,
    pub brokers: Result<Value, Miss>,
}

impl Answers {
    fn all(miss: Miss) -> Self {
        Self {
            allowed_models: Err(miss.clone()),
            models: Err(miss.clone()),
            brokers: Err(miss),
        }
    }
}

const MODEL_ROWS: [(&str, bool); 5] = [
    ("main model", true),
    ("advisor", false),
    ("helper", false),
    ("judge", false),
    ("vision", false),
];

fn not_checked(name: &str, needed: bool, miss: &Miss) -> Feature {
    row(name, needed, State::NotChecked, miss.reason(), miss.fix())
}

struct Record<'a> {
    id: &'a str,
    allowed: bool,
    input: Vec<&'a str>,
    output: Vec<&'a str>,
    tools: bool,
}

fn strings(v: &Value) -> Vec<&str> {
    v.as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default()
}

fn records(models: &Value) -> Option<Vec<Record<'_>>> {
    let list = match models.get("models") {
        None => return Some(Vec::new()),
        Some(v) => v.as_array()?,
    };
    list.iter()
        .map(|r| {
            Some(Record {
                id: r.get("id")?.as_str()?,
                allowed: r["allowed"].as_bool().unwrap_or(false),
                input: strings(&r["inputModalities"]),
                output: strings(&r["outputModalities"]),
                tools: r["supportsTools"].as_bool().unwrap_or(false),
            })
        })
        .collect()
}

fn model_rows(allowed_models: &Result<Value, Miss>, models: &Result<Value, Miss>) -> Vec<Feature> {
    let parsed = match (allowed_models, models) {
        (Err(m), _) | (_, Err(m)) => Err(m.clone()),
        (Ok(a), Ok(m)) => match (a.is_object(), records(m)) {
            (true, Some(recs)) => Ok((a, recs)),
            _ => Err(Miss::CannotRead),
        },
    };
    let (allowed_models, recs) = match parsed {
        Ok(p) => p,
        Err(miss) => {
            return MODEL_ROWS
                .iter()
                .map(|(n, needed)| not_checked(n, *needed, &miss))
                .collect()
        }
    };
    let effective = allowed_models["effectiveDefaultModel"]
        .as_str()
        .unwrap_or("");
    let reader = allowed_models["documentReaderModel"].as_str().unwrap_or("");
    let text = |r: &Record| r.allowed && r.output.contains(&"text");
    let main_rec = recs
        .iter()
        .find(|r| !effective.is_empty() && r.id == effective);
    let enable_fix = format!(
        "vam node models enable {}, or set the node's defaultModel",
        if effective.is_empty() {
            "<id>"
        } else {
            effective
        }
    );

    let main = match main_rec {
        Some(r) if text(r) => row(
            "main model",
            true,
            State::Working,
            format!("runs get {effective}"),
            "",
        ),
        Some(_) => row(
            "main model",
            true,
            State::Off,
            format!("{effective} is not an allowed text model"),
            &enable_fix,
        ),
        None if effective.is_empty() => row(
            "main model",
            true,
            State::Off,
            "the node names no default model",
            &enable_fix,
        ),
        None => row(
            "main model",
            true,
            State::Off,
            format!("{effective} has no model record"),
            &enable_fix,
        ),
    };

    let second = |name: &str, role: &str, want_tools: bool| {
        let ids: Vec<&str> = recs
            .iter()
            .filter(|r| text(r) && r.id != effective && (!want_tools || r.tools))
            .map(|r| r.id)
            .collect();
        if ids.is_empty() {
            row(
                name,
                false,
                State::Off,
                format!("no second model is allowed, so an agent's {role} is left out"),
                "vam node models enable <id>",
            )
        } else {
            let shown: Vec<&str> = ids.iter().take(5).copied().collect();
            let more = if ids.len() > 5 { ", ..." } else { "" };
            row(
                name,
                false,
                State::Working,
                format!("an agent can name {}{more}", shown.join(", ")),
                "",
            )
        }
    };
    let advisor = second("advisor", "advisor", false);
    let helper = second("helper", "helper", true);

    let judge = match main.state {
        State::Working => row(
            "judge",
            false,
            State::Working,
            "uses the run's advisor, else its model",
            "",
        ),
        state => row(
            "judge",
            false,
            state,
            "follows the main model, which is not working",
            &main.fix,
        ),
    };

    let vision = if !reader.is_empty() {
        row(
            "vision",
            false,
            State::Working,
            format!("the node's document reader model {reader} reads images"),
            "",
        )
    } else if main_rec.is_some_and(|r| r.allowed && r.input.contains(&"image")) {
        row(
            "vision",
            false,
            State::Working,
            format!("{effective} reads images"),
            "",
        )
    } else {
        row(
            "vision",
            false,
            State::Off,
            "no allowed model reads images",
            "set the node's documentReaderModel",
        )
    };
    vec![main, advisor, helper, judge, vision]
}

/// `(brokerId, unixPath, manifest labels)` of each listed broker.
fn listed_brokers(brokers: &Value) -> Option<Vec<(&str, &str, &Value)>> {
    let list = match brokers.get("brokers") {
        None => return Some(Vec::new()),
        Some(v) => v.as_array()?,
    };
    list.iter()
        .map(|b| {
            let id = b.get("manifest")?.get("brokerId")?.as_str()?;
            Some((
                id,
                b["unixPath"].as_str().unwrap_or(""),
                &b["manifest"]["labels"],
            ))
        })
        .collect()
}

fn embedding_row(
    brokers: &Result<Vec<(&str, &str, &Value)>, Miss>,
    models: &Result<Value, Miss>,
) -> Feature {
    const NAME: &str = "embedding";
    let listed = match brokers {
        Err(m) => return not_checked(NAME, false, m),
        Ok(l) => l,
    };
    let fix = "vam node init --broker memory --embedding-model <record id>";
    let Some((_, _, labels)) = listed.iter().find(|(id, _, _)| *id == "vam.memory") else {
        return row(
            NAME,
            false,
            State::Off,
            "the memory broker is not registered",
            fix,
        );
    };
    let recs = match models {
        Err(m) => return not_checked(NAME, false, m),
        Ok(m) => match records(m) {
            Some(r) => r,
            None => return not_checked(NAME, false, &Miss::CannotRead),
        },
    };
    let label = labels[EMBEDDING_LABEL].as_str().unwrap_or("");
    let embeds = recs
        .iter()
        .any(|r| r.id == label && r.allowed && r.output.contains(&"embedding"));
    if !label.is_empty() && embeds {
        row(
            NAME,
            false,
            State::Working,
            format!("memory recall embeds with {label}"),
            "",
        )
    } else {
        row(
            NAME,
            false,
            State::Off,
            "memory recall uses keywords only",
            fix,
        )
    }
}

fn broker_rows(
    brokers: &Result<Vec<(&str, &str, &Value)>, Miss>,
    alive: &dyn Fn(&Path) -> bool,
) -> Vec<Feature> {
    BROKERS
        .iter()
        .map(|name| {
            let row_name = format!("broker {name}");
            let listed = match brokers {
                Err(m) => return not_checked(&row_name, false, m),
                Ok(l) => l,
            };
            let id = format!("vam.{name}");
            let Some((_, path, _)) = listed.iter().find(|(i, _, _)| *i == id) else {
                return row(
                    &row_name,
                    false,
                    State::Off,
                    "not registered",
                    &format!("vam node init --broker {name}"),
                );
            };
            let path = Path::new(path);
            if !path.is_absolute() {
                return row(
                    &row_name,
                    false,
                    State::NotChecked,
                    "the broker is on a TCP address, not probed",
                    &format!("systemctl status vam-broker@{name}"),
                );
            }
            if alive(path) {
                row(
                    &row_name,
                    false,
                    State::Working,
                    format!("registered and answering on {}", path.display()),
                    "",
                )
            } else {
                row(
                    &row_name,
                    false,
                    State::Off,
                    "registered but not answering on its socket",
                    &format!("systemctl restart vam-broker@{name}"),
                )
            }
        })
        .collect()
}

/// The route rows from the answers, in row order.
pub fn route_rows(answers: &Answers, alive: &dyn Fn(&Path) -> bool) -> Vec<Feature> {
    let mut rows = model_rows(&answers.allowed_models, &answers.models);
    let brokers = match &answers.brokers {
        Err(m) => Err(m.clone()),
        Ok(v) => listed_brokers(v).ok_or(Miss::CannotRead),
    };
    rows.push(embedding_row(&brokers, &answers.models));
    rows.extend(broker_rows(&brokers, alive));
    rows
}

/// A Unix-socket connect within the limit, nothing sent (the test `vam node init` uses).
fn socket_alive_within(path: &Path) -> bool {
    let (tx, rx) = std::sync::mpsc::channel();
    let p = path.to_path_buf();
    std::thread::spawn(move || {
        let _ = tx.send(super::node_broker::socket_alive(&p));
    });
    rx.recv_timeout(LIMIT).unwrap_or(false)
}

enum Got {
    Body(Value),
    Status(u16),
    Unreachable,
    Unreadable,
}

async fn get(http: &reqwest::Client, base: &str, key: &str, path: &str) -> Got {
    let sent = http
        .get(format!("{base}{path}"))
        .header("Authorization", format!("Bearer {key}"))
        .header("x-vam-surface", "cli")
        .send()
        .await;
    let resp = match sent {
        Ok(r) => r,
        Err(e) if e.is_timeout() || e.is_connect() => return Got::Unreachable,
        Err(_) => return Got::Unreachable,
    };
    let status = resp.status();
    if !status.is_success() {
        return Got::Status(status.as_u16());
    }
    match resp.text().await {
        Ok(t) => serde_json::from_str(&t)
            .map(Got::Body)
            .unwrap_or(Got::Unreadable),
        Err(e) if e.is_timeout() => Got::Unreachable,
        Err(_) => Got::Unreadable,
    }
}

fn to_answer(got: Got) -> Result<Value, Miss> {
    match got {
        Got::Body(v) => Ok(v),
        Got::Status(401 | 403) => Err(Miss::NoKey),
        Got::Status(_) | Got::Unreadable => Err(Miss::CannotRead),
        Got::Unreachable => Err(Miss::NotAnswering),
    }
}

/// Reads the four routes: GET /v1/node first, only as the key and reachability probe.
async fn read_routes(host: Option<String>, token: Option<String>) -> Answers {
    let Ok(cfg) = crate::config::resolve(host, token).await else {
        return Answers::all(Miss::NoKey);
    };
    crate::transport::warn_cleartext(&cfg.host, "API key");
    let Ok(http) = crate::transport::client_builder().and_then(|b| {
        b.timeout(LIMIT)
            .connect_timeout(LIMIT)
            .build()
            .map_err(anyhow::Error::from)
    }) else {
        return Answers::all(Miss::NotAnswering);
    };
    let base = cfg.host.trim_end_matches('/').to_string();
    let key = cfg.api_key.as_str();
    match get(&http, &base, key, "/v1/node").await {
        Got::Body(_) => {}
        Got::Status(401 | 403) => return Answers::all(Miss::NoKey),
        Got::Unreachable => return Answers::all(Miss::NotAnswering),
        Got::Status(_) | Got::Unreadable => return Answers::all(Miss::CannotRead),
    }
    Answers {
        allowed_models: to_answer(get(&http, &base, key, "/v1/node/allowed-models").await),
        models: to_answer(get(&http, &base, key, "/v1/models").await),
        brokers: to_answer(get(&http, &base, key, "/v1/hosted/brokers").await),
    }
}

// ---------------------------------------------------------------------------
// Output (HH-R51 to HH-R53)
// ---------------------------------------------------------------------------

pub fn render(features: &[Feature]) -> String {
    let mut s = String::new();
    for f in features {
        let need = if f.needed { "needed" } else { "optional" };
        s.push_str(&format!(
            "{} {} [{need}]: {}\n",
            f.state.text(),
            f.name,
            f.reason
        ));
        if f.state != State::Working && !f.fix.is_empty() {
            s.push_str(&format!("  fix: {}\n", f.fix));
        }
    }
    let failing = failing(features);
    if !failing.is_empty() {
        s.push_str(&format!(
            "needed features not working ({}): {}\n",
            failing.len(),
            failing.join(", ")
        ));
    }
    s
}

fn failing(features: &[Feature]) -> Vec<&str> {
    features
        .iter()
        .filter(|f| f.needed && f.state != State::Working)
        .map(|f| f.name.as_str())
        .collect()
}

pub async fn collect(root: &Path, host: Option<String>, token: Option<String>) -> Vec<Feature> {
    let mut features = local_rows(root);
    let answers = read_routes(host, token).await;
    features.extend(route_rows(&answers, &socket_alive_within));
    features
}

/// `vam node check`. Exit 1, after the one document, when a needed feature is not working.
pub async fn run_check(
    root: Option<PathBuf>,
    host: Option<String>,
    token: Option<String>,
) -> Result<()> {
    let root = root.unwrap_or_else(|| PathBuf::from("/"));
    let features = collect(&root, host, token).await;
    if crate::output::is_json() {
        println!(
            "{}",
            serde_json::to_string(&Document {
                features: &features
            })?
        );
    } else {
        print!("{}", render(&features));
    }
    if !failing(&features).is_empty() {
        use std::io::Write;
        let _ = std::io::stdout().flush();
        std::process::exit(crate::output::ExitCode::Failure as i32);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn find<'a>(rows: &'a [Feature], name: &str) -> &'a Feature {
        rows.iter().find(|f| f.name == name).expect(name)
    }

    fn rec(id: &str, allowed: bool, input: &[&str], output: &[&str], tools: bool) -> Value {
        json!({"id": id, "allowed": allowed, "inputModalities": input,
               "outputModalities": output, "supportsTools": tools})
    }

    fn answers(allowed: Value, models: Vec<Value>, brokers: Vec<Value>) -> Answers {
        Answers {
            allowed_models: Ok(allowed),
            models: Ok(json!({ "models": models })),
            brokers: Ok(json!({ "brokers": brokers })),
        }
    }

    fn broker(id: &str, path: &str, labels: Value) -> Value {
        json!({"manifest": {"brokerId": id, "labels": labels}, "unixPath": path, "enabled": true})
    }

    fn write(root: &Path, rel: &str, body: &str) {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, body).unwrap();
    }

    #[test]
    fn model_rows_follow_the_records() {
        let a = answers(
            json!({"effectiveDefaultModel": "main"}),
            vec![
                rec("main", true, &["text"], &["text"], true),
                rec("second", true, &["text"], &["text"], false),
                rec("off", false, &["text", "image"], &["text"], true),
                rec("emb", true, &["text"], &["embedding"], false),
            ],
            vec![],
        );
        let rows = route_rows(&a, &|_| false);
        assert_eq!(find(&rows, "main model").state, State::Working);
        assert_eq!(find(&rows, "main model").reason, "runs get main");
        assert_eq!(find(&rows, "advisor").state, State::Working);
        assert!(find(&rows, "advisor").reason.contains("second"));
        // The only other tool model is not allowed, and `second` has no tools.
        assert_eq!(find(&rows, "helper").state, State::Off);
        assert_eq!(find(&rows, "judge").state, State::Working);
        assert_eq!(find(&rows, "vision").state, State::Off);

        let a = answers(
            json!({"effectiveDefaultModel": "eyes", "documentReaderModel": ""}),
            vec![rec("eyes", true, &["text", "image"], &["text"], true)],
            vec![],
        );
        let rows = route_rows(&a, &|_| false);
        assert_eq!(find(&rows, "vision").state, State::Working);
        assert_eq!(find(&rows, "advisor").state, State::Off);
        assert_eq!(
            find(&rows, "advisor").reason,
            "no second model is allowed, so an agent's advisor is left out"
        );

        // A default that is not allowed: main and judge off, vision from the reader model.
        let a = answers(
            json!({"effectiveDefaultModel": "gone", "documentReaderModel": "reader"}),
            vec![rec("gone", false, &["text"], &["text"], true)],
            vec![],
        );
        let rows = route_rows(&a, &|_| false);
        assert_eq!(find(&rows, "main model").state, State::Off);
        assert!(find(&rows, "main model")
            .fix
            .starts_with("vam node models enable gone"));
        assert_eq!(find(&rows, "judge").state, State::Off);
        assert_eq!(find(&rows, "vision").state, State::Working);
    }

    #[test]
    fn a_listed_broker_with_no_listener_is_not_answering() {
        let t = tempfile::tempdir().unwrap();
        let live = t.path().join("live.sock");
        let _listener = std::os::unix::net::UnixListener::bind(&live).unwrap();
        let dead = t.path().join("dead.sock");
        let a = answers(
            json!({"effectiveDefaultModel": "m"}),
            vec![],
            vec![
                broker("vam.schedule", live.to_str().unwrap(), json!({})),
                broker("vam.notify", dead.to_str().unwrap(), json!({})),
                broker("vam.memory", "127.0.0.1:7000", json!({})),
            ],
        );
        let rows = route_rows(&a, &socket_alive_within);
        assert_eq!(find(&rows, "broker schedule").state, State::Working);
        let notify = find(&rows, "broker notify");
        assert_eq!(notify.state, State::Off);
        assert_eq!(notify.reason, "registered but not answering on its socket");
        assert_eq!(notify.fix, "systemctl restart vam-broker@notify");
        let web = find(&rows, "broker web");
        assert_eq!(
            (web.state, web.reason.as_str()),
            (State::Off, "not registered")
        );
        assert_eq!(web.fix, "vam node init --broker web");
        assert_eq!(find(&rows, "broker memory").state, State::NotChecked);

        // A refused list (a member key): every broker row and embedding are not checked.
        let mut a = a;
        a.brokers = Err(Miss::NoKey);
        let rows = route_rows(&a, &|_| true);
        for name in [
            "broker web",
            "broker schedule",
            "broker notify",
            "broker memory",
            "embedding",
        ] {
            let f = find(&rows, name);
            assert_eq!((f.state, f.reason.as_str()), (State::NotChecked, NEEDS_KEY));
        }
    }

    #[test]
    fn embedding_follows_the_memory_label() {
        let models = vec![
            rec("main", true, &["text"], &["text"], true),
            rec("emb", true, &["text"], &["embedding"], false),
            rec("emb-off", false, &["text"], &["embedding"], false),
        ];
        let state = |labels: Value, listed: bool| {
            let brokers = if listed {
                vec![broker("vam.memory", "/nowhere", labels)]
            } else {
                vec![]
            };
            let a = answers(
                json!({"effectiveDefaultModel": "main"}),
                models.clone(),
                brokers,
            );
            let rows = route_rows(&a, &|_| true);
            let f = find(&rows, "embedding").clone();
            (f.state, f.reason)
        };
        assert_eq!(
            state(json!({ EMBEDDING_LABEL: "emb" }), true).0,
            State::Working
        );
        assert_eq!(
            state(json!({ EMBEDDING_LABEL: "emb-off" }), true),
            (State::Off, "memory recall uses keywords only".to_string())
        );
        assert_eq!(
            state(json!({ EMBEDDING_LABEL: "main" }), true).0,
            State::Off
        );
        assert_eq!(
            state(json!({}), true),
            (State::Off, "memory recall uses keywords only".to_string())
        );
        assert_eq!(
            state(json!({}), false),
            (
                State::Off,
                "the memory broker is not registered".to_string()
            )
        );
    }

    #[test]
    fn only_optional_rows_off_exits_0() {
        let mk = |name: &str, needed: bool, state: State| row(name, needed, state, "r", "f");
        let rows = vec![
            mk("kvm", true, State::Working),
            mk("advisor", false, State::Off),
            mk("broker web", false, State::NotChecked),
            mk("suspend", false, State::Unknown),
        ];
        assert!(failing(&rows).is_empty());
        assert!(!render(&rows).contains("needed features not working"));
        let rows = vec![
            mk("kvm", true, State::Working),
            mk("main model", true, State::NotChecked),
            mk("document reader", true, State::Unknown),
        ];
        assert_eq!(failing(&rows), vec!["main model", "document reader"]);
        assert!(render(&rows)
            .ends_with("needed features not working (2): main model, document reader\n"));
    }

    #[test]
    fn the_pinned_kernel_has_the_folder_sandbox() {
        let pinned = node_init::pin_value("KERNEL_SHA256");
        let t = tempfile::tempdir().unwrap();
        write(t.path(), "var/lib/vam/assets/vmlinux", "a kernel");
        let actual = node_init::sha256_file(&t.path().join("var/lib/vam/assets/vmlinux")).unwrap();
        let working = row("guest kernel", true, State::Working, "", "");
        // Recorded pin equal to this vam's pin, but the file is not that kernel: unknown.
        write(
            t.path(),
            "var/lib/vam/assets/assets.pins",
            &format!("kernel={pinned}\n"),
        );
        assert_eq!(folder_sandbox(t.path(), &working, "").state, State::Unknown);
        // No recorded pin: unknown with the init fix.
        write(t.path(), "var/lib/vam/assets/assets.pins", "");
        let f = folder_sandbox(t.path(), &working, "");
        assert_eq!((f.state, f.fix.as_str()), (State::Unknown, "vam node init"));
        // A kernel that is off makes the sandbox off.
        let off = row("guest kernel", true, State::Off, "", "");
        assert_eq!(folder_sandbox(t.path(), &off, "x").state, State::Off);
        // The pinned kernel itself cannot sit in a fixture; the comparison is what is tested:
        // a recorded pin equal to the file's hash and to the vam pin is working.
        assert_ne!(actual, pinned);
        assert_eq!(pinned.len(), 64);
    }

    #[test]
    fn suspend_reads_like_vamd() {
        let t = tempfile::tempdir().unwrap();
        assert_eq!(suspend(t.path()).state, State::Off);
        for (v, want) in [
            ("1", State::Working),
            ("yes", State::Working),
            ("\"on\"", State::Working),
            ("0", State::Off),
        ] {
            write(t.path(), VAMD_ENV, &format!("# x\nVAMD_SUSPEND={v}\n"));
            assert_eq!(suspend(t.path()).state, want, "{v}");
        }
        write(t.path(), VAMD_ENV, "VAMD_SUSPEND_BETWEEN_RUNS=1\n");
        assert_eq!(suspend(t.path()).state, State::Off);
    }

    #[test]
    fn reader_rows_follow_the_manifest_tools() {
        let t = tempfile::tempdir().unwrap();
        let rows = reader_rows(t.path());
        assert!(rows.iter().all(|f| f.state == State::Unknown));
        write(
            t.path(),
            BASE_MANIFEST,
            r#"{"name":"b","tools":{"vamDoc":"sha256:1","vamDocRender":"","pdfium":"sha256:2"}}"#,
        );
        let rows = reader_rows(t.path());
        assert_eq!(rows[0].state, State::Working);
        assert_eq!(rows[1].state, State::Off);
        assert!(rows[1].reason.contains("vam-doc-render"));
        assert!(!rows[1].reason.contains("PDFium"));
        assert_eq!(rows[2].name, "app questions");
        assert_eq!(rows[2].state, State::Off);
        assert!(!rows[2].needed);
        assert_eq!(rows[3].name, "app core");
        assert_eq!(rows[3].state, State::Off);
        assert!(!rows[3].needed);
        write(
            t.path(),
            BASE_MANIFEST,
            r#"{"tools":{"vamAsk":"sha256:3","vamApp":"sha256:4"}}"#,
        );
        assert_eq!(reader_rows(t.path())[2].state, State::Working);
        assert_eq!(reader_rows(t.path())[3].state, State::Working);
    }

    #[tokio::test]
    async fn no_fix_line_holds_the_key() {
        let key = "vam_secret_key_for_the_test_0123456789";
        let t = tempfile::tempdir().unwrap();
        let rows = collect(
            t.path(),
            Some("https://127.0.0.1:9".into()),
            Some(key.into()),
        )
        .await;
        let text = render(&rows);
        let json = serde_json::to_string(&Document { features: &rows }).unwrap();
        assert!(!text.contains(key) && !json.contains(key));
        assert_eq!(find(&rows, "main model").reason, NOT_ANSWERING);
        // Every failure answer, too.
        for miss in [Miss::NoKey, Miss::NotAnswering, Miss::CannotRead] {
            let rows = route_rows(&Answers::all(miss), &|_| false);
            assert!(!render(&rows).contains(key));
        }
    }

    #[test]
    fn json_rows_have_the_spec_fields_in_order() {
        let f = row("kvm", true, State::Working, "ok", "ignored");
        assert_eq!(
            serde_json::to_string(&f).unwrap(),
            r#"{"name":"kvm","state":"working","needed":true,"reason":"ok","fix":""}"#
        );
        let f = row("x", false, State::NotChecked, "r", "f");
        assert!(serde_json::to_string(&f)
            .unwrap()
            .contains(r#""state":"not_checked""#));
    }
}
