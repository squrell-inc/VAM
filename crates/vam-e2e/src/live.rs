//! The live check (harness-hardening HH8, `spec/features/harness-hardening/8-live-check.md`):
//! `e2e/live-checks.yaml` lists one entry per harness switch; `vam-e2e run --live` runs each once
//! with that switch merged into its scenario, caps the spend between entries, and writes a report
//! that says which switches are ready. Pure functions over the list, the scenario YAML and the
//! run's reads, so the rules are tested without a node.

use crate::catalog::{Catalog, CheckError};
use crate::scenario::{Scenario, Status};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::path::Path;

/// The list, under the catalog root.
pub const LIST_FILE: &str = "live-checks.yaml";
/// The run ceiling every entry gets unless it or its scenario sets one (HH-R142).
pub const ENTRY_RUN_CEILING: u64 = 200_000;
/// The entry that needs `--advisor-model` on a real run (HH-R144).
pub const ADVISOR_SWITCH: &str = "advisor";
/// The cap a live run gets when `--max-usd` is not given (HH-R146), in micro-USD.
pub const DEFAULT_CAP_MICRO: i64 = 1_000_000;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LiveList {
    pub version: u32,
    pub entries: Vec<LiveEntry>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LiveEntry {
    pub switch: String,
    pub scenario: String,
    /// Switches merged into every chat step (the entry wins on the same switch).
    #[serde(default)]
    pub harness: Option<Value>,
    /// `path` (present and not 0, false, "", [], {} or null) or `path != value`.
    #[serde(default)]
    pub evidence: Vec<String>,
}

impl LiveEntry {
    fn harness(&self) -> Value {
        match &self.harness {
            None | Some(Value::Null) => json!({}),
            Some(v) => v.clone(),
        }
    }
}

pub fn load(path: &Path) -> Result<LiveList, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    serde_yaml::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
}

/// One evidence item: a receipt path, and the value it must not equal.
#[derive(Debug, Clone, PartialEq)]
pub struct Evidence {
    pub path: String,
    pub not: Option<String>,
}

pub fn parse_evidence(item: &str) -> Result<Evidence, String> {
    let (path, not) = match item.split_once("!=") {
        Some((p, v)) => (p.trim(), Some(v.trim().to_string())),
        None => (item.trim(), None),
    };
    let ok_path = path.starts_with("receipt.")
        && path.len() > "receipt.".len()
        && !path.contains(char::is_whitespace)
        && !path.split('.').any(str::is_empty);
    if !ok_path || not.as_deref() == Some("") {
        return Err(format!(
            "evidence `{item}` must be a `receipt.` path, or `path != value`"
        ));
    }
    Ok(Evidence {
        path: path.to_string(),
        not,
    })
}

fn kebab(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with('-')
        && !s.ends_with('-')
        && !s.contains("--")
        && s.chars().all(|c| c.is_ascii_lowercase() || c == '-')
}

/// HH-R140: every problem in the list, each naming its entry.
pub fn lint(list: &LiveList, cat: &Catalog, file: &str) -> Vec<CheckError> {
    let mut errors = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    if list.version != 1 {
        errors.push(CheckError::new(
            file,
            "live-list",
            format!("version must be 1 (got {})", list.version),
        ));
    }
    for (i, e) in list.entries.iter().enumerate() {
        let at = format!("entries.{i} ({})", e.switch);
        let mut err =
            |m: String| errors.push(CheckError::new(file, "live-list", format!("{at}: {m}")));
        if !kebab(&e.switch) {
            err(format!(
                "switch `{}` must be lower-case words joined by hyphens",
                e.switch
            ));
        }
        if !seen.insert(e.switch.clone()) {
            err(format!("switch `{}` is listed twice", e.switch));
        }
        match cat.scenarios.iter().find(|(_, s)| s.id == e.scenario) {
            None => err(format!("scenario `{}` is not in the catalog", e.scenario)),
            Some((_, s)) if s.status == Status::Retired => {
                err(format!("scenario `{}` is retired", e.scenario))
            }
            Some(_) => {}
        }
        if let Err(h) = vam_spec::harness::Harness::resolve(&e.harness()) {
            err(format!("harness is refused: {h}"));
        }
        for item in &e.evidence {
            if let Err(m) = parse_evidence(item) {
                err(m);
            }
        }
    }
    errors
}

/// `vam-e2e check`: the shipped list, when the catalog has one.
pub fn check(root: &Path, cat: &Catalog) -> Vec<CheckError> {
    let path = root.join(LIST_FILE);
    if !path.is_file() {
        return Vec::new();
    }
    let file = path.display().to_string();
    match load(&path) {
        Ok(list) => lint(&list, cat, &file),
        Err(e) => vec![CheckError::new(&file, "live-list", e)],
    }
}

/// The entries `--only` keeps, in list order. An unknown name is refused (HH-R142).
pub fn select<'a>(list: &'a LiveList, only: &[String]) -> Result<Vec<&'a LiveEntry>, String> {
    for name in only {
        if !list.entries.iter().any(|e| &e.switch == name) {
            return Err(format!("--only `{name}` is not a switch in the live list"));
        }
    }
    Ok(list
        .entries
        .iter()
        .filter(|e| only.is_empty() || only.contains(&e.switch))
        .collect())
}

/// The selectors and bench flags `--live` cannot be given with (HH-R142).
#[derive(Debug, Clone, Default)]
pub struct Combos {
    pub bench: bool,
    pub smoke: bool,
    pub all: bool,
    pub tags: bool,
    pub scenarios: bool,
    pub k: bool,
    pub recorded: bool,
    pub task_set_version: bool,
    pub profile: bool,
}

pub fn refuse_combos(c: &Combos) -> Result<(), String> {
    let named: Vec<&str> = [
        (c.bench, "--bench"),
        (c.smoke, "--smoke"),
        (c.all, "--all"),
        (c.tags, "--tags"),
        (c.scenarios, "--scenarios"),
        (c.k, "-k"),
        (c.recorded, "--recorded"),
        (c.task_set_version, "--task-set-version"),
        (c.profile, "--profile"),
    ]
    .into_iter()
    .filter_map(|(on, f)| on.then_some(f))
    .collect();
    if named.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "--live runs the live list once each; it does not take {}",
            named.join(", ")
        ))
    }
}

fn merge(into: &mut Map<String, Value>, from: &Map<String, Value>) {
    for (k, v) in from {
        match (into.get_mut(k), v) {
            (Some(Value::Object(a)), Value::Object(b)) => merge(a, b),
            _ => {
                into.insert(k.clone(), v.clone());
            }
        }
    }
}

/// HH-R142: the entry's switches over one chat step's own (the entry wins), plus the entry run
/// ceiling when neither sets `loop.maxRunTokens`.
pub fn merged_harness(step: Option<&Value>, entry: &Value) -> Value {
    let mut out = match step {
        Some(Value::Object(m)) => m.clone(),
        _ => Map::new(),
    };
    if let Value::Object(e) = entry {
        merge(&mut out, e);
    }
    let has_ceiling = out
        .get("loop")
        .and_then(|l| l.get("maxRunTokens"))
        .is_some();
    if !has_ceiling {
        let l = out
            .entry("loop".to_string())
            .or_insert_with(|| Value::Object(Map::new()));
        if let Value::Object(l) = l {
            l.insert("maxRunTokens".into(), json!(ENTRY_RUN_CEILING));
        }
    }
    Value::Object(out)
}

/// The scenario as the entry runs it: its YAML with the merged harness on every chat step.
pub fn live_scenario(yaml: &str, entry: &LiveEntry) -> Result<Scenario, String> {
    let mut doc: Value = serde_yaml::from_str(yaml).map_err(|e| e.to_string())?;
    let entry_h = entry.harness();
    for list in ["when", "then"] {
        let Some(Value::Array(steps)) = doc.get_mut(list) else {
            continue;
        };
        for step in steps {
            let Some(chat) = step.get_mut("chat") else {
                continue;
            };
            if let Value::String(text) = chat {
                *chat = json!({ "text": text.clone() });
            }
            if let Value::Object(c) = chat {
                let h = merged_harness(c.get("harness"), &entry_h);
                c.insert("harness".into(), h);
            }
        }
    }
    serde_json::from_value(doc).map_err(|e| format!("scenario `{}`: {e}", entry.scenario))
}

fn at_path<'a>(v: &'a Value, path: &str) -> Option<&'a Value> {
    let mut cur = v;
    for seg in path.split('.') {
        cur = match cur {
            Value::Object(m) => m.get(seg)?,
            Value::Array(a) => a.get(seg.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    Some(cur)
}

fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(m) => !m.is_empty(),
    }
}

/// One evidence item against a receipt body (`GET /v1/runs/{id}/receipt`, whose top key is
/// `receipt`). `Err` names what is missing.
pub fn evidence_holds(receipt: Option<&Value>, item: &str) -> Result<(), String> {
    let ev = parse_evidence(item)?;
    let found = receipt.and_then(|r| at_path(r, &ev.path));
    match (found, &ev.not) {
        (None, _) => Err(format!("evidence {} is absent", ev.path)),
        (Some(v), None) if !truthy(v) => Err(format!("evidence {} is {v}", ev.path)),
        (Some(v), Some(not)) => {
            let shown = v
                .as_str()
                .map(String::from)
                .unwrap_or_else(|| v.to_string());
            if &shown == not {
                Err(format!("evidence {} is {not}", ev.path))
            } else {
                Ok(())
            }
        }
        _ => Ok(()),
    }
}

/// An entry's result (HH-R145).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiveResult {
    Pass,
    Fail,
    Error,
    NotRun,
    Skipped,
}

impl LiveResult {
    pub fn as_str(self) -> &'static str {
        match self {
            LiveResult::Pass => "pass",
            LiveResult::Fail => "fail",
            LiveResult::Error => "error",
            LiveResult::NotRun => "not_run",
            LiveResult::Skipped => "skipped",
        }
    }
}

/// HH-R145: `pass` when every step passed and the evidence holds on the last run's receipt;
/// `error` when the scenario failed with no completed model call (the endpoint is down); else
/// `fail` with the first failing step or evidence item.
pub fn classify(
    steps_passed: bool,
    failure: &str,
    completed_calls: u64,
    receipt: Option<&Value>,
    evidence: &[String],
) -> (LiveResult, String) {
    if !steps_passed {
        if completed_calls == 0 {
            return (
                LiveResult::Error,
                format!("no model call completed: {failure}"),
            );
        }
        return (LiveResult::Fail, failure.to_string());
    }
    for item in evidence {
        if let Err(why) = evidence_holds(receipt, item) {
            return (LiveResult::Fail, why);
        }
    }
    (LiveResult::Pass, String::new())
}

/// HH-R146: `Some(reason)` when no further entry may start: the spend so far is at or over the
/// cap, or the last entry made calls and has no known cost.
pub fn cap_stop(
    spent_micro: i64,
    cap_micro: i64,
    last_cost: Option<Option<i64>>,
) -> Option<&'static str> {
    if last_cost == Some(None) {
        return Some("cost-missing");
    }
    (spent_micro >= cap_micro).then_some("max-usd")
}

/// Replaces each key's occurrences with `[redacted]`; returns the text and how many.
pub fn redact(text: &str, keys: &[&str]) -> (String, u64) {
    let mut out = text.to_string();
    let mut n = 0;
    for k in keys.iter().filter(|k| k.len() >= 8) {
        let c = out.matches(k).count() as u64;
        if c > 0 {
            n += c;
            out = out.replace(k, "[redacted]");
        }
    }
    (out, n)
}

/// HH-R147: the model's replies in order (assistant messages' parts other than tool results),
/// from the threads the runner read (`view=all`; a thread several runs continue is taken once,
/// from its last read), with the keys redacted. Returns the recording and the redaction count.
pub fn recording(
    switch: &str,
    scenario: &str,
    threads: &[(String, Option<&Value>)],
    keys: &[&str],
) -> (Value, u64) {
    let mut last: Vec<(String, &Value)> = Vec::new();
    for (key, t) in threads {
        let Some(t) = t else { continue };
        if let Some(i) = last.iter().position(|(k, _)| !k.is_empty() && k == key) {
            last.remove(i);
        }
        last.push((key.clone(), t));
    }
    let mut replies = Vec::new();
    for (_, body) in last {
        for rec in body["records"].as_array().into_iter().flatten() {
            if rec["kind"].as_str() != Some("message") || rec["message"]["role"] != "assistant" {
                continue;
            }
            let parts: Vec<Value> = rec["message"]["parts"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|p| p["type"].as_str() != Some("tool_result"))
                .cloned()
                .collect();
            if !parts.is_empty() {
                replies.push(json!({ "parts": parts }));
            }
        }
    }
    let raw = json!({ "switch": switch, "scenario": scenario, "replies": replies }).to_string();
    let (clean, n) = redact(&raw, keys);
    (serde_json::from_str(&clean).unwrap_or(Value::Null), n)
}

/// One entry's row in the report.
#[derive(Debug, Clone)]
pub struct Row {
    pub switch: String,
    pub scenario: String,
    pub result: LiveResult,
    pub reason: String,
    pub tokens: i64,
    pub cost_micro: Option<i64>,
    pub run_ids: Vec<String>,
    pub redactions: u64,
}

/// What the report says about the run as a whole.
#[derive(Debug, Clone, Default)]
pub struct Header {
    pub version: Option<String>,
    pub model: String,
    pub advisor_model: Option<String>,
    pub provider: String,
    pub mock: bool,
    pub max_usd_micro: i64,
    pub spend_micro: i64,
    pub stopped_at: Option<&'static str>,
    pub run_tag: String,
}

/// HH-R148: `live-results.json`.
pub fn results_json(h: &Header, rows: &[Row]) -> Value {
    json!({
        "schema": 1,
        "version": h.version.clone().unwrap_or_else(|| "unknown".into()),
        "model": h.model,
        "advisorModel": h.advisor_model,
        "provider": h.provider,
        "mock": h.mock,
        "maxUsd": h.max_usd_micro as f64 / 1_000_000.0,
        "spendMicro": h.spend_micro,
        "stoppedAt": h.stopped_at,
        "runTag": h.run_tag,
        "entries": rows.iter().map(|r| json!({
            "switch": r.switch,
            "scenario": r.scenario,
            "result": r.result.as_str(),
            "reason": r.reason,
            "tokens": r.tokens,
            "costMicro": r.cost_micro,
            "runIds": r.run_ids,
            "redactions": r.redactions,
        })).collect::<Vec<_>>(),
    })
}

/// HH-R148: `live-report.md`, three lists to paste into release notes.
pub fn report_md(h: &Header, rows: &[Row]) -> String {
    let list = |pick: &dyn Fn(LiveResult) -> bool| -> String {
        let lines: Vec<String> = rows
            .iter()
            .filter(|r| pick(r.result))
            .map(|r| {
                if r.reason.is_empty() {
                    format!("- {} ({})", r.switch, r.result.as_str())
                } else {
                    format!(
                        "- {} ({}): {}",
                        r.switch,
                        r.result.as_str(),
                        r.reason.replace('\n', " ")
                    )
                }
            })
            .collect();
        if lines.is_empty() {
            "- none".into()
        } else {
            lines.join("\n")
        }
    };
    let ready = list(&|r| r == LiveResult::Pass);
    let experimental = list(&|r| matches!(r, LiveResult::Fail | LiveResult::Error));
    let not_run = list(&|r| matches!(r, LiveResult::NotRun | LiveResult::Skipped));
    let stop = match h.stopped_at {
        Some(s) => format!("Stopped early: {s}.\n\n"),
        None => String::new(),
    };
    format!(
        "# Live check {version}\n\nModel {model}{adv}, provider {provider}{mock}. Spent {spent:.4} USD of a {cap:.2} USD cap.\n\n{stop}## Ready\n\n{ready}\n\n## Experimental\n\n{experimental}\n\n## Not run\n\n{not_run}\n",
        version = h.version.as_deref().unwrap_or("unknown"),
        model = h.model,
        adv = h.advisor_model.as_deref().map(|a| format!(", advisor {a}")).unwrap_or_default(),
        provider = h.provider,
        mock = if h.mock { " (mock model: not publishable)" } else { "" },
        spent = h.spend_micro as f64 / 1_000_000.0,
        cap = h.max_usd_micro as f64 / 1_000_000.0,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(switch: &str, scenario: &str, harness: Value, evidence: &[&str]) -> LiveEntry {
        LiveEntry {
            switch: switch.into(),
            scenario: scenario.into(),
            harness: Some(harness),
            evidence: evidence.iter().map(|s| s.to_string()).collect(),
        }
    }

    fn repo_root() -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../e2e")
    }

    #[test]
    fn a_bad_live_list_names_each_problem() {
        let cat = Catalog::load(&repo_root());
        let list = LiveList {
            version: 1,
            entries: vec![
                entry(
                    "Job_Mode",
                    "planned-task-finishes-every-step",
                    json!({}),
                    &[],
                ),
                entry("judge", "no-such-scenario", json!({}), &[]),
                entry(
                    "judge",
                    "planned-task-finishes-every-step",
                    json!({"loop": {"nope": true}}),
                    &[],
                ),
                entry(
                    "triage",
                    "planned-task-finishes-every-step",
                    json!({}),
                    &["review.picks", "receipt.x != "],
                ),
            ],
        };
        let errs: Vec<String> = lint(&list, &cat, "l.yaml")
            .iter()
            .map(|e| e.message.clone())
            .collect();
        let all = errs.join("\n");
        assert!(
            all.contains("entries.0 (Job_Mode): switch `Job_Mode` must be lower-case"),
            "{all}"
        );
        assert!(
            all.contains("entries.1 (judge): scenario `no-such-scenario` is not in the catalog"),
            "{all}"
        );
        assert!(
            all.contains("entries.2 (judge): switch `judge` is listed twice"),
            "{all}"
        );
        assert!(
            all.contains("entries.2 (judge): harness is refused"),
            "{all}"
        );
        assert!(all.contains("evidence `review.picks`"), "{all}");
        assert!(all.contains("evidence `receipt.x != `"), "{all}");
        assert_eq!(errs.len(), 6, "{all}");
    }

    #[test]
    fn the_shipped_live_list_is_clean() {
        let root = repo_root();
        let cat = Catalog::load(&root);
        let errs = check(&root, &cat);
        assert!(errs.is_empty(), "{errs:?}");
    }

    #[test]
    fn the_live_list_has_the_ten_switches() {
        let list = load(&repo_root().join(LIST_FILE)).unwrap();
        let names: Vec<&str> = list.entries.iter().map(|e| e.switch.as_str()).collect();
        assert_eq!(
            names,
            [
                "job-mode",
                "loop-detect",
                "repair-budget",
                "thinking-keep",
                "tool-search",
                "capability-map",
                "judge",
                "advisor",
                "triage",
                "document-reader"
            ]
        );
    }

    #[test]
    fn entry_harness_wins_and_the_ceiling_is_added() {
        let e = entry(
            "x",
            "s",
            json!({"loop": {"jobMode": "long"}, "context": {"reciteTodo": true}}),
            &[],
        );
        let yaml = "id: s\ntitle: t\ntags: [chat]\nneeds: process\nwhen:\n  - chat: plain text\n  - chat: { text: hi, harness: { context: { reciteTodo: false, reminders: true } } }\nthen:\n  - expect: { run: succeeded }\nstatus: active\n";
        let s = live_scenario(yaml, &e).unwrap();
        let hs: Vec<Value> = s
            .when
            .iter()
            .filter_map(|st| match st {
                crate::scenario::Step::Chat(c) => {
                    c.harness().map(|h| serde_json::to_value(h).unwrap())
                }
                _ => None,
            })
            .collect();
        assert_eq!(hs.len(), 2);
        assert_eq!(
            hs[0],
            json!({"loop": {"jobMode": "long", "maxRunTokens": 200000}, "context": {"reciteTodo": true}})
        );
        assert_eq!(
            hs[1],
            json!({"loop": {"jobMode": "long", "maxRunTokens": 200000}, "context": {"reciteTodo": true, "reminders": true}})
        );
        // An entry or step ceiling is kept.
        let own = merged_harness(None, &json!({"loop": {"maxRunTokens": 500000}}));
        assert_eq!(own["loop"]["maxRunTokens"], 500000);
    }

    fn opts(model: Option<&str>, real: bool, advisor: Option<&str>) -> crate::run_cmd::LiveOpts {
        crate::run_cmd::LiveOpts {
            file: repo_root().join(LIST_FILE),
            model: model.map(String::from),
            mock: model.is_none(),
            real,
            advisor_model: advisor.map(String::from),
            provider: crate::bench::PROVIDER_DIRECT.into(),
            max_usd_micro: DEFAULT_CAP_MICRO,
            ..Default::default()
        }
    }

    #[test]
    fn live_real_takes_the_bench_gates() {
        let cat = Catalog::load(&repo_root());
        let prep = |o: &crate::run_cmd::LiveOpts, fc: bool| {
            crate::run_cmd::prepare_live(&cat, o, fc)
                .err()
                .unwrap_or_default()
        };
        assert!(prep(&opts(Some("no-such-model"), true, None), true).contains("no-such-model"));
        assert!(prep(&opts(Some("claude-haiku-5-5"), false, None), true).contains("--real"));
        assert!(prep(&opts(Some("claude-haiku-5-5"), true, None), false).contains("--firecracker"));
        assert!(crate::run_cmd::prepare_live(
            &cat,
            &opts(Some("claude-haiku-5-5"), true, None),
            true
        )
        .is_ok());
        assert!(crate::run_cmd::prepare_live(&cat, &opts(None, false, None), false).is_ok());
    }

    #[test]
    fn live_refuses_an_unpriced_advisor() {
        let cat = Catalog::load(&repo_root());
        let o = opts(
            Some("claude-haiku-5-5"),
            true,
            Some("claude-3-5-sonnet-latest"),
        );
        let e = crate::run_cmd::prepare_live(&cat, &o, true).err().unwrap();
        assert!(
            e.contains("claude-3-5-sonnet-latest") && e.contains("bench/prices.json"),
            "{e}"
        );
    }

    #[test]
    fn live_runs_listed_scenarios_on_the_vm_node() {
        let cat = Catalog::load(&repo_root());
        let p = crate::run_cmd::prepare_live(&cat, &opts(None, false, None), false).unwrap();
        assert_eq!(p.entries.len(), 10);
        for (e, s) in &p.entries {
            let s = s
                .as_ref()
                .unwrap_or_else(|| panic!("{} has a scenario", e.switch));
            // Either lane runs every entry, whatever its `needs`.
            assert!(
                crate::run_cmd::lane_ok(s, true, false, true)
                    && crate::run_cmd::lane_ok(s, false, false, true)
            );
        }
        let planned = cat
            .scenarios
            .iter()
            .find(|(_, s)| s.id == "planned-task-finishes-every-step")
            .unwrap();
        assert!(
            !crate::run_cmd::lane_ok(&planned.1, false, false, false),
            "not without --live"
        );
        // The merged switch is on the chat step.
        let (_, s) = &p.entries[0];
        let h = s.as_ref().unwrap().when.iter().find_map(|st| match st {
            crate::scenario::Step::Chat(c) => c.harness().map(|h| serde_json::to_value(h).unwrap()),
            _ => None,
        });
        assert_eq!(h.unwrap()["loop"]["jobMode"], "long");
    }

    #[test]
    fn advisor_entry_is_skipped_without_the_flag() {
        let cat = Catalog::load(&repo_root());
        let p =
            crate::run_cmd::prepare_live(&cat, &opts(Some("claude-haiku-5-5"), true, None), true)
                .unwrap();
        let adv = p
            .entries
            .iter()
            .find(|(e, _)| e.switch == ADVISOR_SWITCH)
            .unwrap();
        assert!(adv.1.is_none());
        let p = crate::run_cmd::prepare_live(
            &cat,
            &opts(Some("claude-haiku-5-5"), true, Some("claude-sonnet-5-5")),
            true,
        )
        .unwrap();
        assert!(p.entries.iter().all(|(_, s)| s.is_some()));
        assert_eq!(p.models(), ["claude-haiku-5-5", "claude-sonnet-5-5"]);
        // The mock runs it with the default advisor.
        let p = crate::run_cmd::prepare_live(&cat, &opts(None, false, None), false).unwrap();
        assert!(p.entries.iter().all(|(_, s)| s.is_some()) && p.advisor.is_none());
    }

    #[test]
    fn advisor_model_must_differ() {
        let cat = Catalog::load(&repo_root());
        let e = crate::run_cmd::prepare_live(
            &cat,
            &opts(Some("claude-haiku-5-5"), true, Some("claude-haiku-5-5")),
            true,
        )
        .err()
        .unwrap();
        assert!(e.contains("must differ"), "{e}");
    }

    #[test]
    fn live_refuses_other_selectors() {
        assert!(refuse_combos(&Combos::default()).is_ok());
        let e = refuse_combos(&Combos {
            bench: true,
            k: true,
            scenarios: true,
            ..Default::default()
        })
        .unwrap_err();
        assert!(
            e.contains("--bench") && e.contains("-k") && e.contains("--scenarios"),
            "{e}"
        );
        for c in [
            Combos {
                smoke: true,
                ..Default::default()
            },
            Combos {
                all: true,
                ..Default::default()
            },
            Combos {
                tags: true,
                ..Default::default()
            },
        ] {
            assert!(refuse_combos(&c).is_err());
        }
    }

    #[test]
    fn an_unknown_only_name_is_refused() {
        let list = LiveList {
            version: 1,
            entries: vec![
                entry("a", "s", json!({}), &[]),
                entry("b", "s", json!({}), &[]),
            ],
        };
        assert!(select(&list, &["c".into()])
            .unwrap_err()
            .contains("--only `c`"));
        let kept: Vec<&str> = select(&list, &["b".into()])
            .unwrap()
            .iter()
            .map(|e| e.switch.as_str())
            .collect();
        assert_eq!(kept, ["b"]);
        assert_eq!(select(&list, &[]).unwrap().len(), 2);
    }

    #[test]
    fn results_follow_then_and_evidence() {
        let r = json!({"receipt": {"review": {"judgeCalls": 1, "judgeVerdict": "pass"}, "triage": {"picks": 0}}});
        let ev = |items: &[&str]| items.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            classify(
                true,
                "",
                3,
                Some(&r),
                &ev(&[
                    "receipt.review.judgeCalls",
                    "receipt.review.judgeVerdict != error"
                ])
            )
            .0,
            LiveResult::Pass
        );
        let (res, why) = classify(true, "", 3, Some(&r), &ev(&["receipt.triage.picks"]));
        assert_eq!(
            (res, why.as_str()),
            (LiveResult::Fail, "evidence receipt.triage.picks is 0")
        );
        let (res, why) = classify(true, "", 3, Some(&r), &ev(&["receipt.review.jobCalls"]));
        assert_eq!(
            (res, why.as_str()),
            (
                LiveResult::Fail,
                "evidence receipt.review.jobCalls is absent"
            )
        );
        let err = json!({"receipt": {"review": {"judgeVerdict": "error"}}});
        assert_eq!(
            classify(
                true,
                "",
                3,
                Some(&err),
                &ev(&["receipt.review.judgeVerdict != error"])
            )
            .0,
            LiveResult::Fail
        );
        let (res, why) = classify(false, "then.1: file report.txt", 2, Some(&r), &[]);
        assert_eq!(
            (res, why.as_str()),
            (LiveResult::Fail, "then.1: file report.txt")
        );
    }

    #[test]
    fn no_completed_call_is_error_not_fail() {
        let (res, why) = classify(false, "when.0: run failed", 0, None, &[]);
        assert_eq!(res, LiveResult::Error);
        assert!(why.starts_with("no model call completed"));
        // A failure after a completed call is a fail, on purpose.
        assert_eq!(classify(false, "x", 1, None, &[]).0, LiveResult::Fail);
    }

    #[test]
    fn cap_is_checked_before_each_entry() {
        assert_eq!(cap_stop(999_999, 1_000_000, Some(Some(10))), None);
        assert_eq!(
            cap_stop(1_000_000, 1_000_000, Some(Some(10))),
            Some("max-usd")
        );
        assert_eq!(cap_stop(0, 1_000_000, None), None);
    }

    #[test]
    fn unknown_cost_stops_the_run() {
        assert_eq!(cap_stop(5, 1_000_000, Some(None)), Some("cost-missing"));
    }

    #[test]
    fn mock_cap_counts_tokens() {
        let mut m = crate::usage::Measure::default();
        m.usage.estimated = true;
        m.usage.prompt_tokens = 700;
        m.usage.completion_tokens = 300;
        assert_eq!(crate::bench::cap_cost_micro(&m), Some(1000));
    }

    #[test]
    fn recording_keeps_replies_in_order_and_redacts_the_keys() {
        let key = "vam_sk_e2e_0123456789abcdef";
        let t1 = json!({"records": [
            {"kind": "message", "message": {"role": "user", "parts": [{"type": "text", "text": "go"}]}},
            {"kind": "message", "message": {"role": "assistant", "parts": [{"type": "tool_call", "name": "write_file", "args": {"path": "a"}}]}},
            {"kind": "message", "message": {"role": "tool", "parts": [{"type": "tool_result", "content": "ok"}]}},
            {"kind": "message", "message": {"role": "assistant", "parts": [{"type": "text", "text": format!("done {key} and {key}")}]}}
        ]});
        let (rec, n) = recording(
            "judge",
            "s",
            &[("w/t".into(), Some(&t1)), ("w/t".into(), Some(&t1))],
            &[key],
        );
        assert_eq!(n, 2);
        let replies = rec["replies"].as_array().unwrap();
        assert_eq!(replies.len(), 2, "a continued thread is taken once");
        assert_eq!(replies[0]["parts"][0]["name"], "write_file");
        assert_eq!(
            replies[1]["parts"][0]["text"],
            "done [redacted] and [redacted]"
        );
        assert!(!rec.to_string().contains(key));
    }

    #[test]
    fn report_has_every_entry_and_three_lists() {
        let row = |s: &str, r: LiveResult, why: &str| Row {
            switch: s.into(),
            scenario: "x".into(),
            result: r,
            reason: why.into(),
            tokens: 10,
            cost_micro: Some(5),
            run_ids: vec!["r1".into()],
            redactions: 0,
        };
        let rows = vec![
            row("judge", LiveResult::Pass, ""),
            row(
                "triage",
                LiveResult::Fail,
                "evidence receipt.triage.picks is 0",
            ),
            row("tool-search", LiveResult::Error, "no model call completed"),
            row("advisor", LiveResult::Skipped, "needs --advisor-model"),
            row("document-reader", LiveResult::NotRun, ""),
        ];
        let h = Header {
            version: Some("0.1.0-rc.9".into()),
            model: "vmc/squrl-beast".into(),
            provider: "direct".into(),
            max_usd_micro: 1_000_000,
            spend_micro: 250_000,
            stopped_at: Some("max-usd"),
            ..Default::default()
        };
        let j = results_json(&h, &rows);
        assert_eq!(j["schema"], 1);
        assert_eq!(j["version"], "0.1.0-rc.9");
        assert_eq!(j["stoppedAt"], "max-usd");
        assert_eq!(j["entries"].as_array().unwrap().len(), 5);
        assert_eq!(j["entries"][3]["result"], "skipped");
        let md = report_md(&h, &rows);
        let ready = md.find("## Ready").unwrap();
        let exp = md.find("## Experimental").unwrap();
        let nr = md.find("## Not run").unwrap();
        assert!(md[ready..exp].contains("- judge (pass)"));
        assert!(
            md[exp..nr].contains("- triage (fail)")
                && md[exp..nr].contains("- tool-search (error)")
        );
        assert!(
            md[nr..].contains("- advisor (skipped): needs --advisor-model")
                && md[nr..].contains("- document-reader (not_run)")
        );
        assert!(md.contains("Stopped early: max-usd."));
    }
}
