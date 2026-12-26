//! `vam-e2e run --bench --slice bfcl` (BB2): the pinned BFCL slice through VAM's real agent loop.
//!
//! The runner starts the Python bench bridge (`e2e/public/bfcl_bridge.py`) on a loopback port,
//! tells the bench node where it is (`VAMD_BENCH_MCP_URL`, a `bench-bridge` vamd only), and runs
//! each slice case as one trial: load the case in the bridge, refresh the `bench` connection,
//! send each user turn as a chat in one thread, then grade with BFCL's checker in the bridge.
//! One JSON line per case goes to `bench-cases.jsonl`; `bench-results.json` holds rows per
//! (slice, category, model) and is rewritten after every case.
//!
//! A single-turn case is graded on the model's first step, read from the thread; a question to the
//! user before the last turn is stopped and the case goes on (BB4).
//!
//! Specs: `spec/features/bench-baseline/2-bfcl-bridge-and-runner.md` and
//! `spec/features/bench-baseline/4-fair-scoring-and-token-pass.md`.

use crate::api::Api;
use crate::catalog::Catalog;
use crate::driver::{run_scenario_with, ScenarioResult, StepGate};
use crate::engine::{Cfg, Engine, Fail};
use crate::run_cmd::{RunOpts, SliceOpts};
use crate::runner::RunTag;
use crate::scenario::{Class, Scenario};
use crate::vamd::{Vamd, VamdConfig, VamdProcess};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// Exit codes of a slice run (BB-R29).
pub const EXIT_DONE: i32 = 0;
pub const EXIT_ERROR: i32 = 1;
pub const EXIT_USAGE: i32 = 2;
pub const EXIT_CAP: i32 = 3;
pub const EXIT_FAULTS: i32 = 4;

/// The slice file and the bridge, under the catalog root (`e2e`).
pub const SLICE_FILE: &str = "public/bfcl-slice.yaml";
pub const BRIDGE_SCRIPT: &str = "public/bfcl_bridge.py";
/// The bench connection: the one URL a `bench-bridge` vamd maps to the bridge (BB1).
pub const BENCH_URL: &str = "https://bench-bridge.invalid/mcp";
pub const CONNECTION_ID: &str = "bench";
pub const AGENT_PIECE: &str = "agent-for-the-bfcl-bench";
pub const IDENTITY: &str = "org-member";
/// BFCL's own user text for a turn that only adds functions (`DEFAULT_USER_PROMPT_FOR_ADDITIONAL_FUNCTION_FC`).
pub const MORE_FUNCTIONS_TEXT: &str =
    "I have updated some more functions you can choose from. What about now?";
/// The Python the bridge runs on (a venv holding only the hashed bfcl-eval wheel).
pub const PYTHON_ENV: &str = "VAM_E2E_BFCL_PYTHON";
pub const BENCH_ENV: &str = "VAMD_BENCH_MCP_URL";
/// What a vamd built without `bench-bridge` says when given the setting (BB-R3).
const REFUSAL_MARK: &str = "VAMD_BENCH_MCP_URL is set, but the bench bridge is not compiled";
/// Three cases in a row of one fault class stop the run (BB-R33).
pub const FAULTS_IN_A_ROW: u32 = 3;
const SLICE_NAME: &str = "bfcl";

// ---- the slice ------------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SliceFile {
    pub bfcl_version: String,
    pub seed: u64,
    pub slice_version: String,
    pub cases: Vec<SliceCase>,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct SliceCase {
    pub id: String,
    pub category: String,
}

pub fn load_slice(path: &Path) -> Result<SliceFile, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    serde_yaml::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
}

/// The cases a run takes. A mock run takes only scripted cases: with no `--cases`, the first
/// scripted case of each category (BB-R37); with N, the first N scripted ones. A real run takes
/// the first N, or all.
pub fn run_cases(
    cases: &[SliceCase],
    n: Option<usize>,
    scripted: Option<&HashSet<String>>,
) -> Vec<SliceCase> {
    match (scripted, n) {
        (None, None) => cases.to_vec(),
        (None, Some(n)) => cases.iter().take(n).cloned().collect(),
        (Some(s), Some(n)) => cases
            .iter()
            .filter(|c| s.contains(&c.id))
            .take(n)
            .cloned()
            .collect(),
        (Some(s), None) => {
            let mut seen = HashSet::new();
            cases
                .iter()
                .filter(|c| s.contains(&c.id) && seen.insert(c.category.clone()))
                .cloned()
                .collect()
        }
    }
}

/// The finished cases of a stopped run, read from its case lines: what a resumed run keeps and
/// does not run again. A fault case, and a real case that used no tokens (the model was never
/// reached), is left out, so it runs again. `Err` when a line can't be read or is not from the
/// same slice, model and scoring.
pub fn resume_lines(
    path: &Path,
    slice: &SliceFile,
    model: &str,
    mock: bool,
) -> Result<Vec<Value>, String> {
    let at = path.display();
    let text = std::fs::read_to_string(path).map_err(|e| format!("--resume {at}: {e}"))?;
    let beside = path.with_file_name(crate::bench::RESULTS_FILE);
    if let Ok(raw) = std::fs::read(&beside) {
        let v: Value = serde_json::from_slice(&raw)
            .map_err(|e| format!("--resume {}: {e}", beside.display()))?;
        if v["sliceVersion"] != json!(slice.slice_version) {
            return Err(format!(
                "--resume {at}: the run used slice {}, not {}",
                v["sliceVersion"], slice.slice_version
            ));
        }
    }
    let mut seen = HashSet::new();
    let mut kept = Vec::new();
    for (i, raw) in text.lines().enumerate() {
        let n = i + 1;
        let l: Value =
            serde_json::from_str(raw).map_err(|e| format!("--resume {at} line {n}: {e}"))?;
        let id = l["case"].as_str().unwrap_or_default();
        if !slice.cases.iter().any(|c| c.id == id) {
            return Err(format!(
                "--resume {at} line {n}: `{id}` is not a case of this slice"
            ));
        }
        if l["model"] != json!(model) {
            return Err(format!(
                "--resume {at} line {n}: the case ran on {}, not {model}",
                l["model"]
            ));
        }
        // Lines from before the one score (BB-R63) have an all-calls score, or no first step.
        if l.get("firstStepCalls").is_none() || l.get("passAllCalls").is_some() {
            return Err(format!(
                "--resume {at} line {n}: the case was scored by an older rule"
            ));
        }
        if !seen.insert(id.to_string()) {
            return Err(format!("--resume {at} line {n}: `{id}` is there twice"));
        }
        let reached = mock || l["tokensIn"].as_i64().unwrap_or(0) > 0;
        if l["failureClass"] == json!("agent") && reached {
            kept.push(l);
        }
    }
    Ok(kept)
}

/// The cost of kept case lines, in micro-USD.
pub fn lines_micro(lines: &[Value]) -> i64 {
    lines
        .iter()
        .map(|l| (l["usd"].as_f64().unwrap_or(0.0) * 1_000_000.0).round() as i64)
        .sum()
}

// ---- the text a model sees ------------------------------------------------------------------

/// A chat step's text is `e2e-step:t<n> <case text>`. The mock gets it with the script id after
/// it; a real model gets exactly the case text: no marker, no script id, whitespace as written.
pub fn slice_prompt(text: &str, mock: bool, script: &str) -> String {
    if mock {
        return format!("{text} {}{script}", vam_inference::mock_script::MARKER);
    }
    let marker = vam_inference::mock_script::STEP_MARKER;
    match text.strip_prefix(marker) {
        Some(rest) => rest.split_once(' ').map_or("", |(_, t)| t).to_string(),
        None => text.to_string(),
    }
}

/// A turn's chat text: BFCL's own text for a turn with no user message.
pub fn turn_text(t: &str) -> &str {
    if t.is_empty() {
        MORE_FUNCTIONS_TEXT
    } else {
        t
    }
}

/// One step of a case's scenario: `when.0` connects, then each turn has a refresh and a chat. A
/// single-turn case has one step more, the refresh of a turn it does not have: the driver watches
/// the run there and never sends it (BB-R73).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CaseStep {
    Connect,
    Refresh(usize),
    Chat(usize),
}

pub fn case_step(i: usize) -> CaseStep {
    match i {
        0 => CaseStep::Connect,
        i if i % 2 == 1 => CaseStep::Refresh((i - 1) / 2),
        i => CaseStep::Chat(i / 2 - 1),
    }
}

/// The plan of a case: per turn, a refresh when its tool list changed (turn 0 always), then its
/// chat with its text.
pub fn case_plan(turns: &[String], changed: &[bool]) -> Vec<(CaseStep, Option<String>)> {
    let mut out = vec![(CaseStep::Connect, None)];
    for (n, t) in turns.iter().enumerate() {
        if n == 0 || changed.get(n).copied().unwrap_or(false) {
            out.push((CaseStep::Refresh(n), None));
        }
        out.push((CaseStep::Chat(n), Some(turn_text(t).to_string())));
    }
    out
}

/// The scenario of one case: connect the bench connection, then per turn a refresh and a chat
/// in one thread. The driver skips a refresh when the turn's tool list did not change. A
/// `single` case's chat does not wait for its run, and one refresh more follows it.
pub fn case_scenario(
    case_id: &str,
    turns: &[String],
    single: bool,
    step_budget: Duration,
) -> Result<Scenario, String> {
    let ident = IDENTITY;
    let mut when = vec![json!({ "identity-request": {
        "as": ident, "credential": "key", "method": "put", "path": "/v1/mcp/connections",
        "status": 200, "body": { "connectionId": CONNECTION_ID, "url": BENCH_URL } } })];
    let budget = format!("{}s", step_budget.as_secs().max(1));
    let refresh = json!({ "identity-request": {
        "as": ident, "credential": "key", "method": "post",
        "path": format!("/v1/mcp/connections/{CONNECTION_ID}/refresh"),
        "status": 200, "body": { "approveDrift": true } } });
    for (n, t) in turns.iter().enumerate() {
        when.push(refresh.clone());
        let text = format!(
            "{}t{n} {}",
            vam_inference::mock_script::STEP_MARKER,
            turn_text(t)
        );
        let thread = if n == 0 { "new" } else { "continue" };
        when.push(
            json!({ "chat": { "text": text, "agent": AGENT_PIECE, "as": ident,
            "thread": thread, "budget": budget, "wait": !single } }),
        );
    }
    if single {
        when.push(refresh);
    }
    let v = json!({
        "id": format!("bfcl-{case_id}"),
        "title": format!("BFCL case {case_id}"),
        "tags": ["chat", "connectors"],
        "needs": "firecracker",
        "given": [ident, AGENT_PIECE],
        "when": when,
        "status": "active",
    });
    let y = serde_yaml::to_value(&v).map_err(|e| e.to_string())?;
    serde_yaml::from_value(y).map_err(|e| format!("case {case_id}: {e}"))
}

// ---- the node ---------------------------------------------------------------------------------

/// The one setting a bench node gets: the bridge's loopback MCP address.
pub fn bridge_env(port: u16) -> (String, String) {
    (
        BENCH_ENV.to_string(),
        format!("http://127.0.0.1:{port}/mcp"),
    )
}

/// A default vamd refused the setting: its line and the fix, exit 2 (BB-R30).
pub fn refusal_exit(vamd_log: &str) -> Option<(Vec<String>, i32)> {
    let line = vamd_log.lines().find(|l| l.contains(REFUSAL_MARK))?;
    Some((
        vec![
            line.trim().to_string(),
            "use scripts/e2e/run.sh --firecracker --bench-bridge".to_string(),
        ],
        EXIT_USAGE,
    ))
}

// ---- failure classes and the fault stop --------------------------------------------------------

/// What a case's end looked like, for its failure class (BB-R32).
#[derive(Debug, Clone, Default)]
pub struct CaseEnd {
    /// The bridge answered 5xx, was unreachable, a refresh failed, or its self-check failed.
    pub bench_fault: bool,
    /// A run failed with a provider or gateway error (HTTP 401, 402, 403, 429 or 5xx).
    pub provider_error: bool,
    /// Some run of the case had a model reply (`inference.completed`).
    pub replied: bool,
    pub timed_out: bool,
    /// vamd stopped (an `env` failure).
    pub vamd_down: bool,
    /// The case ended on a run parked for approval.
    pub parked: bool,
    /// The runner stopped a single-turn case after its first step (BB-R73).
    pub first_step: bool,
}

/// `(failureClass, timedOut, ended)`.
pub fn failure_class(e: &CaseEnd) -> (&'static str, bool, &'static str) {
    let ended = if e.parked {
        "parked"
    } else if e.timed_out {
        "timedOut"
    } else if e.first_step {
        "firstStep"
    } else {
        "done"
    };
    if e.bench_fault {
        return ("bench", e.timed_out, ended);
    }
    // A case no model ever answered says nothing about the model (BB-R74).
    if e.provider_error || e.vamd_down || !e.replied {
        return ("infra", e.timed_out, ended);
    }
    ("agent", e.timed_out, ended)
}

/// Counts cases of one fault class in a row; a case of another class breaks the row.
#[derive(Debug, Default)]
pub struct FaultRow {
    last: Option<&'static str>,
    run: u32,
}

impl FaultRow {
    /// Adds a case's class; true when the run must start no new case.
    pub fn push(&mut self, class: &'static str) -> bool {
        if class == "agent" {
            self.last = None;
            self.run = 0;
            return false;
        }
        if self.last == Some(class) {
            self.run += 1;
        } else {
            self.last = Some(class);
            self.run = 1;
        }
        self.run >= FAULTS_IN_A_ROW
    }
}

/// The spend cap, applied per case (a multi-turn case counts once, with all its runs).
pub struct CaseCap {
    pub cap_micro: Option<i64>,
    pub spent: i64,
}

impl CaseCap {
    pub fn after_case(&mut self, cost: Option<i64>) -> Option<crate::bench::CapStop> {
        let cap = self.cap_micro?;
        match crate::bench::cap_check(self.spent, cost, cap) {
            Ok(total) => {
                self.spent = total;
                None
            }
            Err(stop) => {
                // The case that passed the cap was paid for too (BB-R66).
                self.spent = stop.spend_micro;
                Some(stop)
            }
        }
    }
}

// ---- per-case lines and rows -------------------------------------------------------------------

/// `s` cut to `max` characters, ending in `…` when cut.
pub fn cut(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

fn payload(e: &Value) -> Value {
    match &e["payload"] {
        Value::String(p) => serde_json::from_str(p).unwrap_or(Value::Null),
        other => other.clone(),
    }
}

fn event_is(e: &Value, name: &str) -> bool {
    crate::events::bare(e["eventType"].as_str().unwrap_or_default()) == name
}

/// Built-in tools called before the first bench call (or at all, with none), in order, once
/// each, leaving out `task_complete` and `find_tools`.
pub fn detours(events: &[&Value]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for e in events.iter().filter(|e| event_is(e, "tool.invoked")) {
        let p = payload(e);
        let name = p["tool_name"]
            .as_str()
            .or(p["toolName"].as_str())
            .or(p["data"]["tool_name"].as_str())
            .unwrap_or_default();
        if name.starts_with(&format!("{CONNECTION_ID}__")) {
            break;
        }
        if name.is_empty() || name == "task_complete" || name == "find_tools" {
            continue;
        }
        if !out.iter().any(|n| n == name) {
            out.push(name.to_string());
        }
    }
    out
}

/// The last assistant message's text in a thread messages answer.
pub fn last_reply(thread: Option<&Value>) -> String {
    let Some(t) = thread else {
        return String::new();
    };
    t["records"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| r["kind"].as_str() == Some("message"))
        .filter(|r| r["message"]["role"].as_str() == Some("assistant"))
        .rev()
        .find_map(|r| {
            let text: String = r["message"]["parts"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|p| p["text"].as_str())
                .collect::<Vec<_>>()
                .join("");
            (!text.is_empty()).then_some(text)
        })
        .unwrap_or_default()
}

/// A single-turn case's first step (BB-R61): the bench calls of the first assistant message with
/// one, in order, as `{name, arguments}` with the name without `bench__` and the arguments as the
/// model's own text. A call vamd refused is in the message too. Empty when no message has a bench
/// call; `Err` when the thread could not be read.
pub fn first_step(thread: Option<&Value>) -> Result<Vec<Value>, String> {
    let thread = thread
        .filter(|t| t["records"].is_array())
        .ok_or("the thread's messages could not be read")?;
    Ok(main_replies(thread)
        .map(bench_calls)
        .find(|calls| !calls.is_empty())
        .unwrap_or_default())
}

/// The model's messages of a thread's main lane, in order.
fn main_replies(thread: &Value) -> impl Iterator<Item = &Value> {
    thread["records"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| r["kind"].as_str() == Some("message"))
        .filter(|r| r["lane"].as_str().is_none_or(|l| l == "main"))
        .filter(|r| r["message"]["role"].as_str() == Some("assistant"))
}

/// The bench calls of one message, as `first_step` gives them.
fn bench_calls(record: &Value) -> Vec<Value> {
    let prefix = format!("{CONNECTION_ID}__");
    record["message"]["parts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|p| p["type"].as_str() == Some("tool_use"))
        .filter_map(|p| {
            let name = p["name"].as_str()?.strip_prefix(&prefix)?;
            Some(json!({ "name": name, "arguments": p["arguments"] }))
        })
        .collect()
}

/// The first step is in the thread and the run has recorded the usage of every reply up to it, so
/// stopping the run loses neither (BB-R73).
pub fn first_step_done(thread: &Value, events: &[Value]) -> bool {
    let Ok(calls) = first_step(Some(thread)) else {
        return false;
    };
    if calls.is_empty() {
        return false;
    }
    let mut replies = 0;
    for r in main_replies(thread) {
        replies += 1;
        if !bench_calls(r).is_empty() {
            break;
        }
    }
    let used = events.iter().filter(|e| event_is(e, "inference.completed"));
    used.count() >= replies
}

/// The bridge recorded calls but the thread shows no first step: a bench fault (BB-R61).
pub fn first_step_missing(first: &[Value], grade: &Value) -> Option<String> {
    let recorded = grade["recordedCalls"].as_u64().unwrap_or(0);
    (first.is_empty() && recorded > 0)
        .then(|| format!("{recorded} recorded call(s), but no first step in the thread"))
}

/// How long after the stop is sent the bridge still holds a tool's answer: by then the guest is
/// gone, and vamd waits only for the call it left open (BB-R73).
const LET_GO_MS: u64 = 1500;

const QUESTION: &str = "APPROVAL_KIND_QUESTION";

/// How many of the approvals a run is parked on are questions to the user.
pub fn questions_in(parked_on: &[String]) -> u64 {
    parked_on.iter().filter(|k| *k == QUESTION).count() as u64
}

/// A run parked before the case's last turn: with only questions pending the case goes on with
/// its next turn (BB-R64); anything else ends it (BB-R65).
pub fn park_goes_on(parked_on: &[String]) -> bool {
    !parked_on.is_empty() && questions_in(parked_on) == parked_on.len() as u64
}

/// A failed connect or refresh step is the bench's fault, never the model's, unless the case
/// ended there because its run is parked for approval (BB-R65). The last step of a single-turn
/// case (a refresh past its `turns`) watches the run, so a failure there is the run's.
pub fn step_is_bench_fault(position: &str, turns: usize, parked: bool) -> bool {
    let at = position
        .strip_prefix("when.")
        .and_then(|i| i.parse::<usize>().ok())
        .map(case_step);
    !parked
        && match at {
            Some(CaseStep::Connect) => true,
            Some(CaseStep::Refresh(n)) => n < turns,
            _ => false,
        }
}

/// The numbers of a case's runs, all from its one measure (MS-R4).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CaseSpend {
    pub tokens_in: i64,
    pub tokens_cached: i64,
    pub tokens_out: i64,
    /// The measured cost: 0 for the mock or a case with no call, `None` when it is unknown.
    pub usd: Option<f64>,
}

impl CaseSpend {
    pub fn of(m: &crate::usage::Measure) -> CaseSpend {
        let u = &m.usage;
        let unknown = u.cost_missing && !u.estimated;
        CaseSpend {
            tokens_in: u.prompt_tokens,
            tokens_cached: u.cached_tokens,
            tokens_out: u.completion_tokens,
            usd: (!unknown).then(|| u.spend_micro.unwrap_or(0) as f64 / 1_000_000.0),
        }
    }
}

/// The facts of one case, as the bridge graded it (a bench or infra case has no grade).
#[derive(Debug, Clone, Default)]
pub struct CaseFacts {
    pub case: String,
    pub category: String,
    pub model: String,
    pub grade: Option<Value>,
    pub class: &'static str,
    pub timed_out: bool,
    pub ended: &'static str,
    pub detours: Vec<String>,
    pub reply: String,
    pub spend: CaseSpend,
    pub run_ids: Vec<String>,
    /// Questions to the user the case's runs parked on.
    pub questions_asked: u64,
}

/// One per-case JSON line (BB-R34).
pub fn case_line(f: &CaseFacts) -> Value {
    let g = f.grade.clone().unwrap_or(Value::Null);
    let b = |k: &str| g[k].as_bool().unwrap_or(false);
    let pass = f.class == "agent" && b("pass");
    json!({
        "slice": SLICE_NAME,
        "case": f.case,
        "category": f.category,
        "model": f.model,
        "pass": pass,
        "firstStepCalls": g["firstStepCalls"],
        "failureClass": f.class,
        "bfclError": if f.class == "agent" { g["bfclError"].clone() } else { Value::Null },
        "expected": cut(&g["expected"].to_string().replace("null", ""), 500),
        "calls": cut(&g["calls"].as_array().map(|a| Value::Array(a.clone()).to_string()).unwrap_or_else(|| "[]".into()), 2000),
        "firstCallRight": b("firstCallRight"),
        "wrongTool": b("wrongTool"),
        "noCall": g["noCall"].as_bool().unwrap_or(true),
        "extraCalls": g["extraCalls"].as_u64().unwrap_or(0),
        "irrelevantCall": b("irrelevantCall"),
        "detours": f.detours,
        "replyHead": cut(&f.reply, 300),
        "timedOut": f.timed_out,
        "ended": f.ended,
        "questionsAsked": f.questions_asked,
        "tokensIn": f.spend.tokens_in,
        "tokensCached": f.spend.tokens_cached,
        "tokensOut": f.spend.tokens_out,
        "usd": f.spend.usd,
        "runIds": f.run_ids,
    })
}

/// Rows per (slice, category, model), each model's total row (`category: all`) first (BB-R35).
pub fn rows(lines: &[Value]) -> Vec<Value> {
    let mut models: Vec<String> = Vec::new();
    for l in lines {
        let m = l["model"].as_str().unwrap_or_default().to_string();
        if !models.contains(&m) {
            models.push(m);
        }
    }
    let mut out = Vec::new();
    for m in &models {
        let mine: Vec<&Value> = lines.iter().filter(|l| l["model"] == json!(m)).collect();
        out.push(row(m, "all", &mine));
        let mut cats: BTreeMap<String, Vec<&Value>> = BTreeMap::new();
        let mut order: Vec<String> = Vec::new();
        for l in &mine {
            let c = l["category"].as_str().unwrap_or_default().to_string();
            if !cats.contains_key(&c) {
                order.push(c.clone());
            }
            cats.entry(c).or_default().push(l);
        }
        for c in order {
            out.push(row(m, &c, &cats[&c]));
        }
    }
    out
}

fn row(model: &str, category: &str, lines: &[&Value]) -> Value {
    let class = |c: &str| {
        lines
            .iter()
            .filter(|l| l["failureClass"] == json!(c))
            .count()
    };
    let agent: Vec<&&Value> = lines
        .iter()
        .filter(|l| l["failureClass"] == json!("agent"))
        .collect();
    let count = |k: &str| {
        agent
            .iter()
            .filter(|l| l[k].as_bool() == Some(true))
            .count()
    };
    let n = lines.len();
    let per = |k: &str| -> Value {
        if n == 0 {
            return Value::Null;
        }
        let sum: f64 = lines.iter().map(|l| l[k].as_f64().unwrap_or(0.0)).sum();
        json!(sum / n as f64)
    };
    let passes = count("pass");
    let rate = match agent.len() {
        0 => Value::Null,
        all => json!(passes as f64 / all as f64),
    };
    json!({
        "slice": SLICE_NAME,
        "category": category,
        "model": model,
        "cases": n,
        "agentCases": agent.len(),
        "passes": passes,
        "passRate": rate,
        "benchFaults": class("bench"),
        "infraFaults": class("infra"),
        "firstCallRight": count("firstCallRight"),
        "wrongTool": count("wrongTool"),
        "noCall": count("noCall"),
        "irrelevantCall": count("irrelevantCall"),
        "timedOut": count("timedOut"),
        "detourCases": agent.iter().filter(|l| l["detours"].as_array().is_some_and(|a| !a.is_empty())).count(),
        "extraCalls": agent.iter().map(|l| l["extraCalls"].as_u64().unwrap_or(0)).sum::<u64>(),
        "tokensInPerCase": per("tokensIn"),
        "tokensCachedPerCase": per("tokensCached"),
        "tokensOutPerCase": per("tokensOut"),
        // One case of unknown cost makes the mean unknown (MS-R5).
        "usdPerCase": if lines.iter().any(|l| l["usd"].is_null()) { Value::Null } else { per("usd") },
    })
}

/// What `bench-results.json` holds for a slice run.
#[derive(Debug, Clone)]
pub struct ResultsHead {
    pub slice_version: String,
    pub bfcl_version: String,
    /// `all` or N, as asked.
    pub cases: Value,
    pub mock: bool,
    pub run_tag: String,
    /// Cases kept from the run this one resumes.
    pub resumed: usize,
}

pub fn results(
    head: &ResultsHead,
    lines: &[Value],
    stopped: Option<&str>,
    spent_micro: i64,
    cap: Option<i64>,
) -> Value {
    let mut v = json!({
        "slice": SLICE_NAME,
        "sliceVersion": head.slice_version,
        "bfclVersion": head.bfcl_version,
        "cases": head.cases,
        "casesRun": lines.len(),
        "stoppedAt": stopped,
        "publishable": false,
        "mock": head.mock,
        "runTag": head.run_tag,
        "rows": rows(lines),
    });
    if head.resumed > 0 {
        v["resumedCases"] = json!(head.resumed);
    }
    if let Some(c) = cap {
        v["maxUsd"] = json!(c as f64 / 1_000_000.0);
        v["spendMicro"] = json!(spent_micro);
    }
    v
}

/// Appends a case's line and rewrites the results from every line so far (BB-R34).
pub fn write_case(out: &Path, line: &Value, all: &[Value], results: &Value) -> std::io::Result<()> {
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(out.join(CASES_FILE))?;
    writeln!(f, "{line}")?;
    debug_assert!(all.last() == Some(line));
    std::fs::write(
        out.join(crate::bench::RESULTS_FILE),
        serde_json::to_vec_pretty(results).unwrap_or_default(),
    )
}

pub const CASES_FILE: &str = "bench-cases.jsonl";

// ---- the bridge process ------------------------------------------------------------------------

pub struct Bridge {
    python: String,
    script: PathBuf,
    slice: PathBuf,
    pub port: u16,
    token: String,
    child: Option<Child>,
    http: reqwest::blocking::Client,
}

#[derive(Debug)]
pub enum BridgeError {
    /// Unreachable, 5xx, or not JSON: a bench fault.
    Fault(String),
    /// A 4xx answer.
    Refused(u16, String),
}

impl std::fmt::Display for BridgeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BridgeError::Fault(e) => write!(f, "bench bridge fault: {e}"),
            BridgeError::Refused(s, b) => write!(f, "bench bridge refused ({s}): {b}"),
        }
    }
}

impl Bridge {
    pub fn new(python: String, root: &Path, port: u16, token: String) -> Result<Bridge, String> {
        let http = reqwest::blocking::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(120))
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Bridge {
            python,
            script: root.join(BRIDGE_SCRIPT),
            slice: root.join(SLICE_FILE),
            port,
            token,
            child: None,
            http,
        })
    }

    /// `bfcl_bridge.py mock-scripts --out DIR`; the case ids it scripted.
    pub fn write_mock_scripts(&self, dir: &Path) -> Result<HashSet<String>, String> {
        let st = Command::new(&self.python)
            .arg("-I")
            .arg(&self.script)
            .args(["mock-scripts", "--out"])
            .arg(dir)
            .arg("--slice")
            .arg(&self.slice)
            .status()
            .map_err(|e| format!("{}: {e}", self.python))?;
        if !st.success() {
            return Err(format!("bfcl_bridge.py mock-scripts exited {st}"));
        }
        let mut ids = HashSet::new();
        for e in std::fs::read_dir(dir).map_err(|e| e.to_string())?.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if let Some(id) = name
                .strip_prefix("bfcl-")
                .and_then(|n| n.strip_suffix(".json"))
            {
                ids.insert(id.to_string());
            }
        }
        Ok(ids)
    }

    /// Starts the bridge (with its self-check) and waits for its health.
    pub fn start(&mut self) -> Result<(), String> {
        self.stop();
        let child = Command::new(&self.python)
            .arg("-I")
            .arg(&self.script)
            .args([
                "serve",
                "--self-check",
                "--port",
                &self.port.to_string(),
                "--slice",
            ])
            .arg(&self.slice)
            .env("BFCL_BRIDGE_TOKEN", &self.token)
            .stdin(Stdio::null())
            .spawn()
            .map_err(|e| format!("{} {}: {e}", self.python, self.script.display()))?;
        self.child = Some(child);
        let deadline = Instant::now() + Duration::from_secs(120);
        loop {
            if let Some(c) = self.child.as_mut() {
                if let Ok(Some(st)) = c.try_wait() {
                    self.child = None;
                    return Err(format!(
                        "the bench bridge exited before it was healthy ({st})"
                    ));
                }
            }
            if let Ok(h) = self.get("/control/health") {
                if h["ok"] == json!(true) {
                    return Ok(());
                }
            }
            if Instant::now() > deadline {
                self.stop();
                return Err("the bench bridge was not healthy in 120 s".into());
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    pub fn stop(&mut self) {
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }

    fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    fn get(&self, path: &str) -> Result<Value, BridgeError> {
        let r = self
            .http
            .get(self.url(path))
            .bearer_auth(&self.token)
            .send()
            .map_err(|e| BridgeError::Fault(e.to_string()))?;
        answer(r)
    }

    pub fn post(&self, path: &str, body: &Value) -> Result<Value, BridgeError> {
        let r = self
            .http
            .post(self.url(path))
            .bearer_auth(&self.token)
            .json(body)
            .send()
            .map_err(|e| BridgeError::Fault(e.to_string()))?;
        answer(r)
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        self.stop();
    }
}

fn answer(r: reqwest::blocking::Response) -> Result<Value, BridgeError> {
    let status = r.status().as_u16();
    let text = r.text().unwrap_or_default();
    if status >= 500 {
        return Err(BridgeError::Fault(format!("{status} {}", cut(&text, 300))));
    }
    if status >= 400 {
        return Err(BridgeError::Refused(status, cut(&text, 300)));
    }
    serde_json::from_str(&text).map_err(|e| BridgeError::Fault(format!("not JSON: {e}")))
}

fn free_port() -> Result<u16, String> {
    let l = std::net::TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
    Ok(l.local_addr().map_err(|e| e.to_string())?.port())
}

// ---- the run -----------------------------------------------------------------------------------

/// A run failed with a provider or gateway status (401, 402, 403, 429 or 5xx).
pub fn is_provider_error(err: &str) -> bool {
    let re = regex::Regex::new(r"\b(40[123]|429|5\d\d)\b").expect("static regex");
    re.is_match(err)
}

/// What a case's runs and scenario result say about its end.
fn case_end(res: &ScenarioResult, bench_fault: bool, parked: bool, first_step: bool) -> CaseEnd {
    let runs = &res.evidence.runs;
    let replied = runs
        .iter()
        .flat_map(|r| r.events.iter())
        .any(|e| event_is(e, "inference.completed"));
    let provider_error = runs.iter().enumerate().any(|(i, r)| {
        let input = crate::usage::RunInput {
            events: &r.events,
            error: &r.error,
            receipt: res.evidence.extras.get(i).and_then(|x| x.receipt.as_ref()),
            thread: None,
            thread_key: "",
        };
        is_provider_error(&crate::usage::run_error(&input))
    });
    let vamd_down = matches!(
        &res.outcome,
        crate::runner::Outcome::Failed {
            class: Class::Env,
            ..
        }
    );
    CaseEnd {
        bench_fault,
        provider_error,
        replied,
        timed_out: res.timed_out,
        vamd_down,
        parked: parked || runs.iter().any(|r| r.state == "RUN_STATE_PAUSED"),
        first_step,
    }
}

fn fail_line(why: &str) {
    eprintln!("vam-e2e run --slice: {why}");
}

/// A stop, park or bridge failure between turns, as the end of the case there.
fn turn_fault(what: &str, why: String, bench_fault: &mut Option<String>) -> StepGate {
    *bench_fault = Some(why.clone());
    StepGate::Fail(Fail::new(Class::Harness, what, why))
}

/// A slice run's model takes the gate of every other bench run (MS-R6).
fn slice_gate(
    so: &SliceOpts,
    b: &crate::run_cmd::BenchOpts,
    firecracker: bool,
    catalog: &vam_inference::ModelCatalog,
) -> Result<(), String> {
    crate::bench::check_models(
        std::slice::from_ref(&so.model),
        !so.mock,
        catalog,
        firecracker,
        &b.provider,
    )
}

/// `vam-e2e run --bench --slice bfcl ...` (flags already checked by `run_cmd::slice_flags`).
pub fn run_slice(o: RunOpts, so: SliceOpts) -> i32 {
    let b = o.bench.clone().unwrap_or_default();
    let slice = match load_slice(&o.root.join(SLICE_FILE)) {
        Ok(s) => s,
        Err(e) => {
            fail_line(&e);
            return EXIT_USAGE;
        }
    };
    let catalog = vam_inference::ModelCatalog::new();
    if let Err(e) = slice_gate(&so, &b, o.firecracker, &catalog) {
        fail_line(&e);
        return EXIT_USAGE;
    }
    let kept = match &so.resume {
        None => Vec::new(),
        Some(p) => match resume_lines(p, &slice, &so.model, so.mock) {
            Ok(l) => l,
            Err(e) => {
                fail_line(&e);
                return EXIT_USAGE;
            }
        },
    };
    if o.state_dir.is_some() {
        if let Err(e) = crate::bench::persistent_master_key(
            std::env::var("VAMD_SECRETS_MASTER_KEY").ok().as_deref(),
        ) {
            fail_line(&e);
            return EXIT_USAGE;
        }
    }
    let cat = Catalog::load(&o.root);
    if !cat.errors.is_empty() {
        cat.errors.iter().for_each(|e| eprintln!("{e}"));
        fail_line("the catalog has errors; run `vam-e2e check`");
        return EXIT_USAGE;
    }
    let tag = match crate::run_cmd::os_random_hex(6) {
        Ok(t) => t,
        Err(e) => {
            fail_line(&e);
            return EXIT_ERROR;
        }
    };
    let out = o
        .out
        .clone()
        .unwrap_or_else(|| PathBuf::from("target/e2e").join(&tag));
    if let Err(e) = std::fs::create_dir_all(out.join("briefs")) {
        fail_line(&format!("{}: {e}", out.display()));
        return EXIT_USAGE;
    }
    let out = std::fs::canonicalize(&out).unwrap_or(out);
    let cases_file = out.join(CASES_FILE);
    if let Some(from) = &so.resume {
        // The new run writes its own case lines: never over the ones it resumes.
        if std::fs::canonicalize(from).ok() == std::fs::canonicalize(&cases_file).ok() {
            fail_line("--resume names this run's own --out folder; give the new run another one");
            return EXIT_USAGE;
        }
    }
    let _ = std::fs::remove_file(&cases_file);
    let vamd_bin = crate::run_cmd::vamd_binary(&o.bin_dir);
    if !vamd_bin.is_file() {
        fail_line(&format!(
            "{} not found. Build it first (scripts/e2e/run.sh --firecracker --bench-bridge)",
            vamd_bin.display()
        ));
        return EXIT_USAGE;
    }

    // The bridge: a free loopback port and a fresh bearer.
    let python = std::env::var(PYTHON_ENV).unwrap_or_else(|_| "python3".to_string());
    let (port, token) = match (free_port(), crate::run_cmd::os_random_hex(32)) {
        (Ok(p), Ok(t)) => (p, t),
        (Err(e), _) | (_, Err(e)) => {
            fail_line(&e);
            return EXIT_ERROR;
        }
    };
    let mut bridge = match Bridge::new(python, &o.root, port, token) {
        Ok(b) => b,
        Err(e) => {
            fail_line(&e);
            return EXIT_ERROR;
        }
    };
    let scripts = out.join("mock-scripts");
    let scripted = if so.mock {
        match bridge.write_mock_scripts(&scripts) {
            Ok(s) => Some(s),
            Err(e) => {
                fail_line(&format!("mock scripts: {e}"));
                return EXIT_ERROR;
            }
        }
    } else {
        let _ = std::fs::create_dir_all(&scripts);
        None
    };
    let mut cases = run_cases(&slice.cases, so.cases, scripted.as_ref());
    // A kept case outside `--cases` is not part of this run.
    let mut lines: Vec<Value> = kept
        .into_iter()
        .filter(|l| cases.iter().any(|c| l["case"] == json!(c.id)))
        .collect();
    cases.retain(|c| !lines.iter().any(|l| l["case"] == json!(c.id)));
    let resumed = lines.len();
    let kept_micro = lines_micro(&lines);
    let kept_text: String = lines.iter().map(|l| format!("{l}\n")).collect();
    if let Err(e) = std::fs::write(&cases_file, kept_text) {
        fail_line(&format!("{}: {e}", cases_file.display()));
        return EXIT_ERROR;
    }
    if let Err(e) = bridge.start() {
        fail_line(&e);
        return EXIT_ERROR;
    }

    // The node.
    let key = format!(
        "vam_sk_e2e_{}",
        crate::run_cmd::os_random_hex(32).unwrap_or_default()
    );
    let (key, master_key) =
        match crate::run_cmd::persistent_node(&o.state_dir, |k| std::env::var(k).ok()) {
            Ok(v) => v.unwrap_or((key, None)),
            Err(e) => {
                fail_line(&e);
                return EXIT_USAGE;
            }
        };
    let mut extra_env = match crate::run_cmd::node_env(o.firecracker) {
        Ok(v) => v,
        Err(e) => {
            fail_line(&e);
            return EXIT_USAGE;
        }
    };
    extra_env.push(bridge_env(port));
    let mut vamd = match VamdProcess::new(VamdConfig {
        bin: vamd_bin.clone(),
        dir: out.join("vamd"),
        scripts_dir: scripts,
        key: key.clone(),
        extra_env,
        snapshot_restore: o.firecracker,
        state_dir: o.state_dir.clone(),
        master_key,
    }) {
        Ok(v) => v,
        Err(e) => {
            fail_line(&e.to_string());
            return EXIT_USAGE;
        }
    };
    let spawn_err = vamd.start().err();
    let base = vamd.base_url();
    let ca_path = vamd.ca_path();
    let mut cfg = Cfg::new(RunTag(tag.clone()));
    (cfg.step_budget, cfg.scenario_budget) =
        crate::run_cmd::resolve_budgets(!so.mock, o.step_budget, o.scenario_budget);
    let step_budget = cfg.step_budget;
    if o.firecracker {
        cfg.health_timeout =
            crate::run_cmd::lane_health_timeout(std::env::var("VAM_GOLDEN_BAKE_SOAK").ok());
    }
    let pieces = cat.pieces.iter().map(|(_, w)| w.clone()).collect();
    let mut engine = Engine::new(
        Api::with_ca_path(&base, &key, &tag, ca_path),
        Box::new(vamd),
        cfg,
        pieces,
    );
    engine.set_verbatim_chat(true);
    if let Some(p) = b.profile.as_deref() {
        engine.set_profile(p);
    }
    let models = vec![so.model.clone()];
    engine.allow_models(&models);
    engine.set_node_mode("vm");
    match spawn_err {
        Some(e) => engine.set_prepare_error(Fail::new(Class::Env, "vamd starts", e)),
        None => engine.prepare(),
    }
    if engine.prepare_failure().is_some() {
        if let Some((lines, code)) = refusal_exit(&engine.vamd_log_tail(80)) {
            engine.vamd.stop();
            lines.iter().for_each(|l| eprintln!("{l}"));
            return code;
        }
        let f = engine
            .prepare_failure()
            .map(|f| format!("{} -> {}", f.expected, f.observed));
        engine.vamd.stop();
        fail_line(&format!(
            "the bench node did not start: {}",
            f.unwrap_or_default()
        ));
        eprintln!("{}", engine.vamd_log_tail(40));
        return EXIT_ERROR;
    }
    if b.provider == crate::bench::PROVIDER_VERCEL {
        engine.set_model_provider("vercel");
    }
    if !so.mock {
        let gate = engine.node_facts().and_then(|(mode, ids)| {
            crate::bench::check_node(mode.as_deref(), &ids, &models, &catalog, &b.provider)
        });
        if let Err(e) = gate {
            engine.vamd.stop();
            fail_line(&e);
            return EXIT_USAGE;
        }
    }

    let head = ResultsHead {
        slice_version: slice.slice_version.clone(),
        bfcl_version: slice.bfcl_version.clone(),
        cases: so.cases.map_or(json!("all"), |n| json!(n)),
        mock: so.mock,
        run_tag: tag.clone(),
        resumed,
    };
    println!(
        "bfcl slice {} (bfcl-eval {}): {} case(s) on {}{}",
        slice.slice_version,
        slice.bfcl_version,
        cases.len(),
        so.model,
        if resumed > 0 {
            format!(", {resumed} kept from the resumed run")
        } else {
            String::new()
        }
    );
    let mut cap = CaseCap {
        cap_micro: b.max_usd_micro,
        spent: 0,
    };
    let mut row = FaultRow::default();
    let mut stopped: Option<&'static str> = None;
    let mut restart = false;
    let started = Instant::now();
    for c in &cases {
        if started.elapsed() > o.budget {
            stopped = Some("budget");
            break;
        }
        if restart {
            // Once per fault: same port and bearer.
            if let Err(e) = bridge.start() {
                eprintln!("bfcl bridge: restart failed: {e}");
            }
            restart = false;
        }
        let script_id = format!("bfcl-{}", c.id);
        engine.set_trial(&script_id, Some((so.model.as_str(), 1)));
        engine.set_model(&so.model);
        let mut facts = CaseFacts {
            case: c.id.clone(),
            category: c.category.clone(),
            model: so.model.clone(),
            ..Default::default()
        };
        let mut cost: Option<i64> = Some(0);
        match bridge.post("/control/case", &json!({ "id": c.id, "turn": 0 })) {
            Err(e) => {
                eprintln!("bfcl {}: {e}", c.id);
                (facts.class, facts.timed_out, facts.ended) = ("bench", false, "done");
            }
            Ok(loaded) => {
                let turns: Vec<String> = loaded["turns"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|t| t.as_str().unwrap_or_default().to_string())
                    .collect();
                let single = !c.category.starts_with("multi_turn");
                let sc = match case_scenario(&c.id, &turns, single, step_budget) {
                    Ok(s) => s,
                    Err(e) => {
                        fail_line(&e);
                        engine.vamd.stop();
                        return EXIT_ERROR;
                    }
                };
                let mut bench_fault: Option<String> = None;
                let mut parked = false;
                let mut asked = 0;
                let mut stopped_early = false;
                let res = run_scenario_with(&mut engine, &sc, |e, i, _pos| match case_step(i) {
                    CaseStep::Connect | CaseStep::Refresh(0) => StepGate::Run,
                    CaseStep::Refresh(_) if single => {
                        match e.watch_last_run(step_budget, first_step_done) {
                            Ok(hit) => stopped_early = hit,
                            Err(f) => return StepGate::Fail(f),
                        }
                        if stopped_early {
                            if let Err(err) =
                                bridge.post("/control/let-go", &json!({ "afterMs": LET_GO_MS }))
                            {
                                return turn_fault(
                                    "the bench bridge lets the answer go",
                                    err.to_string(),
                                    &mut bench_fault,
                                );
                            }
                            if let Err(f) = e.stop_last_run() {
                                // It may have ended by itself just before the stop.
                                if !e.last_run_ended().unwrap_or(false) {
                                    return turn_fault(
                                        "the run stops after its first step",
                                        f.observed,
                                        &mut bench_fault,
                                    );
                                }
                            }
                        }
                        StepGate::Skip
                    }
                    CaseStep::Refresh(n) => {
                        if e.runs()
                            .last()
                            .is_some_and(|r| r.state == "RUN_STATE_PAUSED")
                        {
                            let on = match e.last_run_parked_on() {
                                Ok(on) => on,
                                Err(f) => {
                                    return turn_fault(
                                        "the parked run's approvals are readable",
                                        f.observed,
                                        &mut bench_fault,
                                    )
                                }
                            };
                            if !park_goes_on(&on) {
                                parked = true;
                                return StepGate::Fail(Fail::new(
                                    Class::Scenario,
                                    "the run ends",
                                    "parked for approval",
                                ));
                            }
                            asked += questions_in(&on);
                            if let Err(f) = e.stop_last_run() {
                                return turn_fault(
                                    "the run stops at its question",
                                    f.observed,
                                    &mut bench_fault,
                                );
                            }
                        }
                        match bridge.post("/control/case", &json!({ "id": c.id, "turn": n })) {
                            Ok(a) if a["toolsChanged"] == json!(true) => StepGate::Run,
                            Ok(_) => StepGate::Skip,
                            Err(err) => turn_fault(
                                "the bench bridge loads the turn",
                                err.to_string(),
                                &mut bench_fault,
                            ),
                        }
                    }
                    CaseStep::Chat(_) => StepGate::Run,
                });
                if let crate::runner::Outcome::Failed { position, .. } = &res.outcome {
                    if bench_fault.is_none() && step_is_bench_fault(position, turns.len(), parked) {
                        bench_fault = Some(format!("{} -> {}", res.expected, res.observed));
                    }
                }
                let last = res.evidence.extras.last();
                let thread = last.and_then(|x| x.thread.as_ref());
                // The runs stopped at a question, and one the case may have ended on.
                facts.questions_asked = asked + last.map_or(0, |x| questions_in(&x.parked_on));
                facts.reply = last_reply(thread);
                if bench_fault.is_none() {
                    // A provider or node fault stays one, though its thread may not be readable.
                    let infra =
                        failure_class(&case_end(&res, false, parked, stopped_early)).0 == "infra";
                    let mut body = json!({ "reply": facts.reply });
                    let first = if single {
                        first_step(thread)
                            .or_else(|e| if infra { Ok(Vec::new()) } else { Err(e) })
                            .map(Some)
                    } else {
                        Ok(None)
                    };
                    let graded = first.and_then(|first| {
                        if let Some(f) = &first {
                            body["firstStep"] = json!(f);
                        }
                        let g = bridge
                            .post("/control/grade", &body)
                            .map_err(|e| e.to_string())?;
                        match first.and_then(|f| first_step_missing(&f, &g)) {
                            Some(why) if !infra => Err(why),
                            _ => Ok(g),
                        }
                    });
                    match graded {
                        Ok(g) => facts.grade = Some(g),
                        Err(e) => bench_fault = Some(e),
                    }
                }
                if let Some(f) = &bench_fault {
                    eprintln!("bfcl {}: bench fault: {}", c.id, cut(f, 400));
                }
                let end = case_end(&res, bench_fault.is_some(), parked, stopped_early);
                (facts.class, facts.timed_out, facts.ended) = failure_class(&end);
                let all_events: Vec<&Value> = res
                    .evidence
                    .runs
                    .iter()
                    .flat_map(|r| r.events.iter())
                    .collect();
                facts.detours = detours(&all_events);
                let m = res.measure();
                cost = crate::bench::cap_cost_micro(&m);
                facts.spend = CaseSpend::of(&m);
                facts.run_ids = res.evidence.runs.iter().map(|r| r.run_id.clone()).collect();
                if facts.class != "agent"
                    || facts
                        .grade
                        .as_ref()
                        .is_some_and(|g| g["pass"] != json!(true))
                {
                    let rel = format!(
                        "briefs/{}.md",
                        crate::report::trial_stem(&script_id, &so.model, 1)
                    );
                    let _ = std::fs::write(
                        out.join(&rel),
                        crate::report::brief(&sc, &res, Path::new(".")),
                    );
                }
            }
        }
        let line = case_line(&facts);
        println!(
            "bfcl {:<34} {:<24} {:<5} {}",
            c.id,
            c.category,
            match facts.class {
                "agent" if line["pass"] == json!(true) => "PASS",
                "agent" => "FAIL",
                "bench" => "BENCH",
                _ => "INFRA",
            },
            line["bfclError"].as_str().unwrap_or("")
        );
        lines.push(line.clone());
        if facts.class == "bench" {
            restart = true;
        }
        let cap_stop = cap.after_case(cost);
        let fault_stop = row.push(facts.class);
        if fault_stop {
            stopped = Some("faults");
        } else if cap_stop.is_some() {
            stopped = Some("cap");
        }
        let spent = kept_micro + cap.spent;
        let res = results(&head, &lines, stopped, spent, cap.cap_micro);
        if let Err(e) = write_case(&out, &line, &lines, &res) {
            // Case lines and rows must agree: stop rather than run on with a lost line.
            fail_line(&format!("{}: {e}", out.display()));
            engine.vamd.stop();
            bridge.stop();
            return EXIT_ERROR;
        }
        if stopped.is_some() {
            break;
        }
    }
    engine.vamd.stop();
    bridge.stop();
    let spent = kept_micro + cap.spent;
    let res = results(&head, &lines, stopped, spent, cap.cap_micro);
    if let Err(e) = std::fs::write(
        out.join(crate::bench::RESULTS_FILE),
        serde_json::to_vec_pretty(&res).unwrap_or_default(),
    ) {
        fail_line(&format!("{}: {e}", out.display()));
        return EXIT_ERROR;
    }
    println!(
        "wrote {} and {}",
        out.join(CASES_FILE).display(),
        out.join(crate::bench::RESULTS_FILE).display()
    );
    if let Some(total) = res["rows"].as_array().and_then(|r| r.first()) {
        println!(
            "bfcl {}: {}/{} agent case(s) pass, {} bench fault(s), {} infra fault(s){}",
            so.model,
            total["passes"],
            total["agentCases"],
            total["benchFaults"],
            total["infraFaults"],
            stopped
                .map(|s| format!(", stopped at {s}"))
                .unwrap_or_default()
        );
    }
    match stopped {
        Some("cap") => EXIT_CAP,
        Some("faults") => EXIT_FAULTS,
        Some(_) => EXIT_ERROR,
        None => EXIT_DONE,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(cat: &str, model: &str, class: &'static str, pass: bool) -> Value {
        case_line(&CaseFacts {
            case: format!("{cat}_1"),
            category: cat.into(),
            model: model.into(),
            grade: Some(
                json!({ "pass": pass, "firstStepCalls": 1, "bfclError": if pass { Value::Null } else { json!("value_error") },
                "calls": [], "expected": [], "firstCallRight": pass, "wrongTool": !pass, "noCall": false,
                "extraCalls": 1, "irrelevantCall": false }),
            ),
            class,
            ended: "done",
            spend: CaseSpend {
                tokens_in: 100,
                tokens_cached: 10,
                tokens_out: 5,
                usd: Some(0.002),
            },
            ..Default::default()
        })
    }

    #[test]
    fn slice_takes_the_same_gate() {
        let cat = vam_inference::ModelCatalog::new();
        let gate = |model: &str, mock: bool, firecracker: bool| {
            let so = SliceOpts {
                slice: SLICE_NAME.into(),
                cases: None,
                mock,
                model: model.into(),
                resume: None,
            };
            let b = crate::run_cmd::BenchOpts {
                provider: crate::bench::PROVIDER_VERCEL.into(),
                ..Default::default()
            };
            slice_gate(&so, &b, firecracker, &cat)
        };
        for ok in ["zai/glm-5.3", "anthropic/claude-haiku-5.5", "zai/glm-5"] {
            assert_eq!(gate(ok, false, true), Ok(()), "{ok}");
        }
        assert_eq!(gate(crate::usage::MOCK_MODEL, true, true), Ok(()));
        let e = gate("qwen/qwen3-max", false, true).unwrap_err();
        assert!(
            e.contains("qwen/qwen3-max") && e.contains("bench/prices.json"),
            "{e}"
        );
        assert!(gate("zai/glm-5.3", false, false).is_err());
    }

    #[test]
    fn case_cost_is_the_measured_cost() {
        let measured = |model: &str, prompt: i64| {
            let ev = [
                json!({ "eventType": "vam.v1.inference.completed", "payload": { "data": {
                "modelName": model, "promptTokens": prompt, "completionTokens": 1000,
                "cacheCreationTokens": 10_000, "spendMicro": 7 } } }),
            ];
            let run = crate::usage::RunInput {
                events: &ev,
                ..Default::default()
            };
            crate::usage::measure(&[run], 0)
        };
        let of =
            |m: &crate::usage::Measure| (CaseSpend::of(m).usd, crate::bench::cap_cost_micro(m));
        // 90K x 4 + 10K written x 5 + 1K x 20 = 430,000 micro-USD, in the line and for the cap.
        let m = measured("anthropic/claude-opus-5.5", 100_000);
        assert_eq!(of(&m), (Some(0.43), Some(430_000)));
        assert_eq!(m.usage.spend_micro, Some(430_000));
        // Unknown: no number in the line, and the cap stops. The mock: 0 in the line, tokens for the cap.
        assert_eq!(of(&measured("anthropic/claude-opus-5.5", 0)), (None, None));
        assert_eq!(
            of(&measured(crate::usage::MOCK_MODEL, 10)),
            (Some(0.0), Some(1010))
        );
        assert_eq!(of(&Default::default()), (Some(0.0), Some(0)));
        // One unknown case makes the row's mean unknown, never lower.
        let good = line("parallel", "m", "agent", true);
        let mut bad = good.clone();
        bad["usd"] = Value::Null;
        assert_eq!(rows(&[good, bad])[0]["usdPerCase"], Value::Null);
    }

    #[test]
    fn bfcl_mock_scripts_load() {
        // The shape bfcl_bridge.py mock-scripts writes (single-turn: all calls in one reply).
        let dir = tempfile::tempdir().unwrap();
        let script = json!({ "id": "bfcl-parallel_96", "rules": [
            { "when": { "step": "t0", "stepStart": true }, "reply": {
                "toolCall": { "name": "bench__spending_by_category", "args": { "category": "food" } },
                "alsoToolCalls": [ { "name": "bench__spending_by_category", "args": { "category": "rent" } } ] } },
            { "when": { "step": "t0" }, "reply": { "text": "Done." } } ] });
        let multi = json!({ "id": "bfcl-multi_turn_base_1", "rules": [
            { "when": { "step": "t0", "stepStart": true }, "reply": { "toolCall": { "name": "bench__cd", "args": { "folder": "w" } } } },
            { "when": { "step": "t0", "toolName": "bench__cd" }, "reply": { "toolCall": { "name": "bench__ls", "args": {} } } },
            { "when": { "step": "t0", "toolName": "bench__ls" }, "reply": { "text": "Done." } },
            { "when": { "step": "t1" }, "reply": { "text": "No tool fits that request." } } ] });
        for s in [&script, &multi] {
            let id = s["id"].as_str().unwrap();
            std::fs::write(dir.path().join(format!("{id}.json")), s.to_string()).unwrap();
        }
        let loaded = vam_inference::MockScripts::load_dir(dir.path()).unwrap();
        assert!(loaded.get("bfcl-parallel_96").is_some());
        assert!(loaded.get("bfcl-multi_turn_base_1").is_some());
    }

    #[test]
    fn bridge_env_names_loopback_only() {
        let (k, v) = bridge_env(8765);
        assert_eq!(k, "VAMD_BENCH_MCP_URL");
        assert_eq!(v, "http://127.0.0.1:8765/mcp");
        assert!(!v.contains("bench-bridge.invalid"));
    }

    #[test]
    fn a_default_vamd_refusal_exits_2() {
        let log = "starting\nvamd: VAMD_BENCH_MCP_URL is set, but the bench bridge is not compiled into this vamd (a test-only build option)\n";
        let (lines, code) = refusal_exit(log).unwrap();
        assert_eq!(code, 2);
        assert_eq!(
            lines,
            vec![
                "vamd: VAMD_BENCH_MCP_URL is set, but the bench bridge is not compiled into this vamd (a test-only build option)".to_string(),
                "use scripts/e2e/run.sh --firecracker --bench-bridge".to_string(),
            ]
        );
        assert!(refusal_exit("vamd up").is_none());
    }

    #[test]
    fn case_plan_for_multi_turn() {
        let turns: Vec<String> = ["move it", "grep it", "sort it", "", "diff them"]
            .map(String::from)
            .to_vec();
        let plan = case_plan(&turns, &[true, false, false, true, false]);
        let steps: Vec<CaseStep> = plan.iter().map(|(s, _)| *s).collect();
        assert_eq!(
            steps,
            vec![
                CaseStep::Connect,
                CaseStep::Refresh(0),
                CaseStep::Chat(0),
                CaseStep::Chat(1),
                CaseStep::Chat(2),
                CaseStep::Refresh(3),
                CaseStep::Chat(3),
                CaseStep::Chat(4),
            ]
        );
        assert_eq!(plan[6].1.as_deref(), Some(MORE_FUNCTIONS_TEXT));
        // The scenario holds every refresh; the driver skips the unchanged ones by index.
        let budget = Duration::from_secs(180);
        let sc = case_scenario("multi_turn_miss_func_0", &turns, false, budget).unwrap();
        assert_eq!(sc.when.len(), 1 + 2 * turns.len());
        assert_eq!(case_step(1), CaseStep::Refresh(0));
        assert_eq!(case_step(2), CaseStep::Chat(0));
        assert_eq!(case_step(7), CaseStep::Refresh(3));
        assert_eq!(case_step(8), CaseStep::Chat(3));
        assert_eq!(sc.id, "bfcl-multi_turn_miss_func_0");
        // A single-turn case: its chat does not wait, and one step more watches the run.
        let one = case_scenario("simple_python_0", &turns[..1], true, budget).unwrap();
        assert_eq!(one.when.len(), 4);
    }

    #[test]
    fn real_text_has_no_markers() {
        let text = "Find the area of a triangle\n  with base {10} and height 5. e2e-step:x ";
        let marked = format!("e2e-step:t0 {text}");
        assert_eq!(slice_prompt(&marked, false, "bfcl-simple_python_0"), text);
        let mock = slice_prompt(&marked, true, "bfcl-simple_python_0");
        assert!(mock.starts_with("e2e-step:t0 Find"));
        assert!(mock.ends_with(" mock-script:bfcl-simple_python_0"));
        let empty = format!("e2e-step:t3 {}", turn_text(""));
        assert_eq!(slice_prompt(&empty, false, "x"), MORE_FUNCTIONS_TEXT);
    }

    #[test]
    fn failure_class_order() {
        let c = |e: CaseEnd| failure_class(&e);
        assert_eq!(
            c(CaseEnd {
                bench_fault: true,
                provider_error: true,
                ..Default::default()
            })
            .0,
            "bench"
        );
        assert_eq!(
            c(CaseEnd {
                provider_error: true,
                replied: true,
                ..Default::default()
            })
            .0,
            "infra"
        );
        assert_eq!(
            c(CaseEnd {
                vamd_down: true,
                replied: true,
                ..Default::default()
            })
            .0,
            "infra"
        );
        assert_eq!(
            c(CaseEnd {
                timed_out: true,
                ..Default::default()
            }),
            ("infra", true, "timedOut")
        );
        // No model reply is a fault however the case ended.
        assert_eq!(c(CaseEnd::default()), ("infra", false, "done"));
        assert_eq!(
            c(CaseEnd {
                replied: true,
                first_step: true,
                ..Default::default()
            }),
            ("agent", false, "firstStep")
        );
        assert_eq!(
            c(CaseEnd {
                timed_out: true,
                replied: true,
                ..Default::default()
            }),
            ("agent", true, "timedOut")
        );
        assert_eq!(
            c(CaseEnd {
                parked: true,
                replied: true,
                ..Default::default()
            }),
            ("agent", false, "parked")
        );
        assert_eq!(
            c(CaseEnd {
                replied: true,
                ..Default::default()
            }),
            ("agent", false, "done")
        );
        assert!(is_provider_error(
            "inference failed: HTTP 402 AI Gateway requires a positive credit balance"
        ));
        assert!(is_provider_error("status 503 from gateway"));
        assert!(is_provider_error("HTTP 401 invalid api key"));
        assert!(is_provider_error("HTTP 403 forbidden"));
        assert!(!is_provider_error("HTTP 400 bad request"));
        assert!(!is_provider_error("tool call failed"));
    }

    #[test]
    fn three_faults_in_a_row_stop() {
        let mut r = FaultRow::default();
        assert!(!r.push("bench"));
        assert!(!r.push("bench"));
        assert!(r.push("bench"));
        let mut r = FaultRow::default();
        assert!(!r.push("infra") && !r.push("infra"));
        assert!(r.push("infra"));
    }

    #[test]
    fn faults_apart_do_not_stop() {
        let mut r = FaultRow::default();
        for c in [
            "bench", "bench", "agent", "bench", "bench", "agent", "infra", "infra", "agent",
        ] {
            assert!(!r.push(c), "{c}");
        }
    }

    #[test]
    fn a_bench_infra_mix_does_not_stop() {
        let mut r = FaultRow::default();
        for c in ["bench", "infra", "bench", "infra", "infra", "bench"] {
            assert!(!r.push(c), "{c}");
        }
    }

    #[test]
    fn cap_counts_a_case_once() {
        // A multi-turn case's three runs are one case cost (the measure sums its runs).
        let mut cap = CaseCap {
            cap_micro: Some(1_000_000),
            spent: 0,
        };
        assert!(cap.after_case(Some(300_000 + 300_000 + 300_000)).is_none());
        assert_eq!(cap.spent, 900_000);
        let stop = cap.after_case(Some(200_000)).unwrap();
        assert_eq!(stop.reason, "max-usd");
        assert_eq!(cap.spent, 1_100_000);
        let mut none = CaseCap {
            cap_micro: None,
            spent: 0,
        };
        assert!(none.after_case(None).is_none());
    }

    #[test]
    fn stopping_case_is_in_the_spend() {
        // Check 1: the card's cases added up to 5.72 USD, the reported spend to 4.83.
        let mut cap = CaseCap {
            cap_micro: Some(5_000_000),
            spent: 0,
        };
        let costs = [2_400_000, 2_434_000, 882_000];
        let stops: Vec<bool> = costs
            .iter()
            .map(|c| cap.after_case(Some(*c)).is_some())
            .collect();
        assert_eq!(stops, [false, false, true]);
        assert_eq!(cap.spent, costs.iter().sum::<i64>());
        // A case whose cost is unknown stops the run and adds nothing.
        let mut cap = CaseCap {
            cap_micro: Some(5_000_000),
            spent: 7,
        };
        assert_eq!(cap.after_case(None).unwrap().reason, "cost-missing");
        assert_eq!(cap.spent, 7);
    }

    fn said(role: &str, lane: &str, parts: Value) -> Value {
        json!({ "kind": "message", "lane": lane, "message": { "role": role, "parts": parts } })
    }

    fn call(name: &str, arguments: &str) -> Value {
        json!({ "type": "tool_use", "id": "c", "name": name, "arguments": arguments })
    }

    #[test]
    fn first_step_from_messages() {
        let t = json!({ "records": [
            { "kind": "request", "detail": {} },
            said("user", "main", json!([{ "type": "text", "text": "go" }])),
            said("assistant", "other", json!([call("bench__x", "{}")])),
            said("assistant", "main", json!([{ "type": "text", "text": "ok" },
                call("bench__a", "{\"n\": 5}"), call("bench__b", "{}")])),
            said("tool", "main", json!([{ "type": "tool_result", "tool_use_id": "c", "content": [] }])),
            said("assistant", "main", json!([call("bench__a", "{\"n\": 6}")])),
        ] });
        assert_eq!(
            first_step(Some(&t)).unwrap(),
            vec![
                json!({ "name": "a", "arguments": "{\"n\": 5}" }),
                json!({ "name": "b", "arguments": "{}" }),
            ]
        );
    }

    #[test]
    fn builtin_steps_are_skipped() {
        let t = json!({ "records": [
            said("assistant", "main", json!([call("find_tools", "{}")])),
            said("assistant", "main", json!([call("run", "{}"), call("bench__a", "{}")])),
        ] });
        assert_eq!(
            first_step(Some(&t)).unwrap(),
            vec![json!({ "name": "a", "arguments": "{}" })]
        );
    }

    #[test]
    fn refused_call_is_in_the_first_step() {
        // vamd refused the first call (bad arguments), so the bridge recorded only the retry.
        let t = json!({ "records": [
            said("assistant", "main", json!([call("bench__a", "{\"n\": \"x\"}")])),
            said("tool", "main", json!([{ "type": "tool_result", "tool_use_id": "c",
                "content": [{ "type": "text", "text": "invalid arguments for bench__a" }] }])),
            said("assistant", "main", json!([call("bench__a", "{\"n\": 5}")])),
        ] });
        let first = first_step(Some(&t)).unwrap();
        assert_eq!(
            first,
            vec![json!({ "name": "a", "arguments": "{\"n\": \"x\"}" })]
        );
        let grade = json!({ "calls": [{ "name": "a", "arguments": { "n": 5 }, "turn": 0 }] });
        assert_eq!(first_step_missing(&first, &grade), None);
    }

    #[test]
    fn first_step_done_needs_the_reply_usage() {
        let bench = || said("assistant", "main", json!([call("bench__a", "{}")]));
        let run = || said("assistant", "main", json!([call("run", "{}")]));
        let used = |n: usize| vec![json!({ "eventType": "vam.v1.inference.completed" }); n];
        let t = |r: Vec<Value>| json!({ "records": r });
        assert!(first_step_done(&t(vec![bench()]), &used(1)));
        assert!(!first_step_done(&t(vec![bench()]), &[]));
        // VAM's own tools first: the run goes on until a bench call, and both replies count.
        assert!(!first_step_done(&t(vec![run()]), &used(1)));
        assert!(!first_step_done(&t(vec![run(), bench()]), &used(1)));
        assert!(first_step_done(&t(vec![run(), bench()]), &used(2)));
        assert!(!first_step_done(&json!({}), &used(1)));
    }

    #[test]
    fn missing_first_step_is_a_bench_fault() {
        assert!(first_step(None).is_err());
        assert!(first_step(Some(&json!({ "error": "x" }))).is_err());
        let none = first_step(Some(&json!({ "records": [] }))).unwrap();
        let recorded = json!({ "recordedCalls": 1 });
        assert!(first_step_missing(&none, &recorded)
            .unwrap()
            .contains("no first step"));
        // No call at all is the model's own miss, graded as such.
        assert_eq!(
            first_step_missing(&none, &json!({ "recordedCalls": 0 })),
            None
        );
    }

    #[test]
    fn case_line_has_turn_and_first_step() {
        let mut f = CaseFacts {
            class: "agent",
            ended: "done",
            questions_asked: 1,
            grade: Some(json!({ "pass": true, "firstStepCalls": 1, "expected": [],
                "calls": [{ "name": "a", "arguments": {}, "turn": 0 }, { "name": "a", "arguments": {}, "turn": 2 }] })),
            ..Default::default()
        };
        let l = case_line(&f);
        assert_eq!(l["pass"], true);
        assert_eq!(l.get("passAllCalls"), None);
        assert_eq!(
            (l["firstStepCalls"].clone(), l["questionsAsked"].clone()),
            (json!(1), json!(1))
        );
        let calls: Value = serde_json::from_str(l["calls"].as_str().unwrap()).unwrap();
        assert_eq!(
            (calls[0]["turn"].clone(), calls[1]["turn"].clone()),
            (json!(0), json!(2))
        );
        f.grade.as_mut().unwrap()["firstStepCalls"] = Value::Null;
        assert_eq!(case_line(&f)["firstStepCalls"], Value::Null);
        f.class = "bench";
        assert_eq!(case_line(&f)["pass"], false);
    }

    fn kinds(k: &[&str]) -> Vec<String> {
        k.iter().map(|k| format!("APPROVAL_KIND_{k}")).collect()
    }

    #[test]
    fn question_park_goes_on() {
        assert!(park_goes_on(&kinds(&["QUESTION"])));
        assert!(!park_goes_on(&kinds(&["QUESTION", "TOOL_CALL"])));
        assert!(!park_goes_on(&[]));
        // Stopped at its question, the run has ended: the case is not a parked one.
        let end = CaseEnd {
            replied: true,
            ..Default::default()
        };
        assert_eq!(failure_class(&end), ("agent", false, "done"));
    }

    #[test]
    fn last_turn_question_is_counted() {
        assert_eq!(questions_in(&kinds(&["QUESTION"])), 1);
        assert_eq!(questions_in(&kinds(&["TOOL_CALL"])), 0);
        assert_eq!(questions_in(&[]), 0);
        let end = CaseEnd {
            replied: true,
            parked: true,
            ..Default::default()
        };
        assert_eq!(failure_class(&end), ("agent", false, "parked"));
    }

    #[test]
    fn approval_park_is_the_agents() {
        assert!(!park_goes_on(&kinds(&["TOOL_CALL"])));
        assert!(!park_goes_on(&kinds(&["CHANGE_PROPOSAL"])));
        // The case ends at the next turn's refresh step (when.3), parked: the agent's, not a fault.
        assert!(!step_is_bench_fault("when.3", 2, true));
        assert!(step_is_bench_fault("when.3", 2, false));
        assert!(step_is_bench_fault("when.0", 2, false));
        assert!(!step_is_bench_fault("when.2", 2, false));
        assert!(!step_is_bench_fault("given", 2, false));
        // A single-turn case's last step watches its run.
        assert!(!step_is_bench_fault("when.3", 1, false));
        assert!(step_is_bench_fault("when.1", 1, false));
    }

    #[test]
    fn exit_codes_are_distinct() {
        let codes = [EXIT_DONE, EXIT_ERROR, EXIT_USAGE, EXIT_CAP, EXIT_FAULTS];
        assert_eq!(codes, [0, 1, 2, 3, 4]);
    }

    #[test]
    fn case_line_fields() {
        let l = line("simple_python", "anthropic/claude-haiku-5.5", "agent", true);
        for k in [
            "slice",
            "case",
            "category",
            "model",
            "pass",
            "firstStepCalls",
            "questionsAsked",
            "failureClass",
            "bfclError",
            "expected",
            "calls",
            "firstCallRight",
            "wrongTool",
            "noCall",
            "extraCalls",
            "irrelevantCall",
            "detours",
            "replyHead",
            "timedOut",
            "ended",
            "tokensIn",
            "tokensCached",
            "tokensOut",
            "usd",
            "runIds",
        ] {
            assert!(l.get(k).is_some(), "{k}");
        }
        assert_eq!(l["slice"], "bfcl");
        assert_eq!(l["pass"], true);
        // A bench case never passes and has no BFCL error.
        let b = line("simple_python", "m", "bench", true);
        assert_eq!(
            (b["pass"].clone(), b["bfclError"].clone()),
            (json!(false), Value::Null)
        );
    }

    #[test]
    fn detours_from_events() {
        let ev = |n: &str| json!({ "eventType": "vam.v1.tool.invoked", "payload": json!({ "tool_name": n }).to_string() });
        let events = [
            ev("find_tools"),
            ev("run"),
            ev("read_file"),
            ev("run"),
            ev("bench__get_weather"),
            ev("write_file"),
        ];
        let refs: Vec<&Value> = events.iter().collect();
        assert_eq!(
            detours(&refs),
            vec!["run".to_string(), "read_file".to_string()]
        );
        let none = [ev("task_complete"), ev("write_file")];
        let refs: Vec<&Value> = none.iter().collect();
        assert_eq!(detours(&refs), vec!["write_file".to_string()]);
    }

    #[test]
    fn long_fields_are_cut() {
        assert_eq!(cut("abc", 3), "abc");
        let c = cut(&"x".repeat(400), 300);
        assert_eq!(c.chars().count(), 300);
        assert!(c.ends_with('…'));
        let mut f = CaseFacts {
            reply: "é".repeat(500),
            class: "agent",
            ended: "done",
            ..Default::default()
        };
        f.grade = Some(
            json!({ "calls": (0..400).map(|i| json!({ "name": "f", "arguments": { "i": i } })).collect::<Vec<_>>(),
            "expected": ["y".repeat(900)] }),
        );
        let l = case_line(&f);
        assert_eq!(l["replyHead"].as_str().unwrap().chars().count(), 300);
        assert_eq!(l["calls"].as_str().unwrap().chars().count(), 2000);
        assert_eq!(l["expected"].as_str().unwrap().chars().count(), 500);
        assert!(l["calls"].as_str().unwrap().ends_with('…'));
    }

    #[test]
    fn resume_keeps_finished_cases_only() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../e2e");
        let slice = load_slice(&root.join(SLICE_FILE)).unwrap();
        let of = |i: usize, class: &'static str, pass: bool| {
            let mut l = line("x", "m", class, pass);
            l["case"] = json!(slice.cases[i].id);
            l
        };
        let mut unreached = of(4, "agent", false);
        unreached["tokensIn"] = json!(0);
        let all = [
            of(0, "agent", true),
            of(1, "agent", false),
            of(2, "bench", false),
            of(3, "infra", false),
            unreached,
        ];
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join(CASES_FILE);
        let write = |ls: &[Value]| {
            let text: String = ls.iter().map(|l| format!("{l}\n")).collect();
            std::fs::write(&p, text).unwrap();
        };
        write(&all);
        // A pass and a fail stay; faults and a case that never reached the model run again.
        let kept = resume_lines(&p, &slice, "m", false).unwrap();
        assert_eq!(kept, all[..2]);
        assert_eq!(lines_micro(&kept), 4000);
        assert_eq!(resume_lines(&p, &slice, "m", true).unwrap().len(), 3);

        let refused = |why: &str| {
            let e = resume_lines(&p, &slice, "m", false).unwrap_err();
            assert!(e.contains(why), "{e}");
        };
        assert!(resume_lines(&p, &slice, "other", false)
            .unwrap_err()
            .contains("not other"));
        write(&[all[0].clone(), all[0].clone()]);
        refused("twice");
        let mut old = all[0].clone();
        old["passAllCalls"] = json!(true);
        write(&[old.clone()]);
        refused("an older rule");
        for k in ["passAllCalls", "firstStepCalls"] {
            old.as_object_mut().unwrap().remove(k);
        }
        write(&[old]);
        refused("an older rule");
        let mut stranger = all[0].clone();
        stranger["case"] = json!("nope");
        write(&[stranger]);
        refused("not a case of this slice");
        std::fs::write(&p, "{\"case\":").unwrap();
        refused("line 1");
        write(&all);
        std::fs::write(
            dir.path().join(crate::bench::RESULTS_FILE),
            r#"{"sliceVersion":"s0"}"#,
        )
        .unwrap();
        refused("used slice");
    }

    #[test]
    fn results_rewritten_after_each_case() {
        let dir = tempfile::tempdir().unwrap();
        let head = ResultsHead {
            slice_version: "s1".into(),
            bfcl_version: "2026.3.23".into(),
            cases: json!("all"),
            mock: true,
            run_tag: "t".into(),
            resumed: 0,
        };
        let mut lines = Vec::new();
        for (i, pass) in [true, false].into_iter().enumerate() {
            let l = line("multiple", "mock-model", "agent", pass);
            lines.push(l.clone());
            write_case(
                dir.path(),
                &l,
                &lines,
                &results(&head, &lines, None, 0, None),
            )
            .unwrap();
            let r: Value = serde_json::from_slice(
                &std::fs::read(dir.path().join("bench-results.json")).unwrap(),
            )
            .unwrap();
            assert_eq!(r["casesRun"], i + 1);
            let jsonl = std::fs::read_to_string(dir.path().join(CASES_FILE)).unwrap();
            assert_eq!(jsonl.lines().count(), i + 1);
        }
    }

    #[test]
    fn rows_group_by_category() {
        let lines = vec![
            line("simple_python", "mock-model", "agent", true),
            line("simple_python", "mock-model", "agent", false),
            line("multiple", "mock-model", "agent", true),
            line("multiple", "mock-model", "infra", false),
            line("multiple", "mock-model", "bench", false),
        ];
        let r = rows(&lines);
        assert_eq!(r.len(), 3);
        let sp = &r[1];
        assert_eq!(
            (
                sp["category"].clone(),
                sp["cases"].clone(),
                sp["passes"].clone()
            ),
            (json!("simple_python"), json!(2), json!(1))
        );
        assert_eq!(sp["passRate"], json!(0.5));
        let m = &r[2];
        assert_eq!(
            (
                m["agentCases"].clone(),
                m["benchFaults"].clone(),
                m["infraFaults"].clone()
            ),
            (json!(1), json!(1), json!(1))
        );
        assert_eq!(m["passRate"], json!(1.0));
        // Tokens and USD per case are over every case that ran, faults included.
        assert_eq!(m["usdPerCase"], json!(0.002));
        let only_faults = rows(&[line("parallel", "mock-model", "infra", false)]);
        assert_eq!(only_faults[1]["passRate"], Value::Null);
    }

    #[test]
    fn total_row_first() {
        let lines = vec![
            line("simple_python", "a", "agent", true),
            line("multiple", "a", "agent", false),
            line("simple_python", "b", "agent", true),
        ];
        let r = rows(&lines);
        assert_eq!(r[0]["category"], "all");
        assert_eq!(r[0]["model"], "a");
        assert_eq!(r[0]["cases"], 2);
        assert_eq!(r[3]["category"], "all");
        assert_eq!(r[3]["model"], "b");
    }

    #[test]
    fn slice_results_never_publishable() {
        let head = ResultsHead {
            slice_version: "bfcl-2026.3.23-s1".into(),
            bfcl_version: "2026.3.23".into(),
            cases: json!(100),
            mock: false,
            run_tag: "t".into(),
            resumed: 0,
        };
        let v = results(
            &head,
            &[line("multiple", "m", "agent", true)],
            Some("cap"),
            5,
            Some(1_000_000),
        );
        assert_eq!(v["publishable"], false);
        assert_eq!(v["stoppedAt"], "cap");
        assert_eq!(
            (v["slice"].clone(), v["cases"].clone()),
            (json!("bfcl"), json!(100))
        );
        for r in v["rows"].as_array().unwrap() {
            for k in ["passK", "passAtK", "pass^k", "pass@k", "taskSetVersion"] {
                assert!(r.get(k).is_none(), "{k}");
            }
        }
        assert!(v.get("taskSetVersion").is_none());
        assert!(crate::bench::is_slice_results(&v));
    }

    #[test]
    fn mock_subset_is_one_per_category() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../e2e");
        let s = load_slice(&root.join(SLICE_FILE)).unwrap();
        assert_eq!(s.cases.len(), 200);
        assert_eq!(s.bfcl_version, "2026.3.23");
        // Every case but one multi_turn_base case has a script.
        let skip = s
            .cases
            .iter()
            .find(|c| c.category == "multi_turn_base")
            .unwrap()
            .id
            .clone();
        let scripted: HashSet<String> = s
            .cases
            .iter()
            .map(|c| c.id.clone())
            .filter(|i| *i != skip)
            .collect();
        let sub = run_cases(&s.cases, None, Some(&scripted));
        assert_eq!(sub.len(), 15);
        let cats: HashSet<&str> = sub.iter().map(|c| c.category.as_str()).collect();
        assert_eq!(cats.len(), 15);
        assert!(!sub.iter().any(|c| c.id == skip));
        let first: Vec<_> = run_cases(&s.cases, Some(3), Some(&scripted));
        assert_eq!(first.len(), 3);
        assert_eq!(run_cases(&s.cases, Some(100), None).len(), 100);
        assert_eq!(run_cases(&s.cases, None, None).len(), 200);
    }
}
