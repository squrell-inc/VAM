//! `vam-e2e bench-card`: one bench round's job logs into a dated, read-only card (BB3).
//!
//! A card is three files written once from the logs, never by hand: `<name>.md` (the read-only
//! report), `<name>.json` (each job's `BENCH-META` fields plus its results) and `<name>-cases.jsonl`
//! (every case line, unchanged). Numbers come only from the logs.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::Path;

use regex::Regex;
use serde_json::{json, Map, Value};

/// The key pattern shared with `bench.yml` and `scripts/ci/check-bench-cards.sh`.
pub const KEY_PATTERN: &str = include_str!("../../../scripts/ci/key-pattern.txt");

pub const META_MARK: &str = "BENCH-META ";
pub const CASES_BEGIN: &str = "BENCH-CASES-JSONL-BEGIN";
pub const CASES_END: &str = "BENCH-CASES-JSONL-END";
pub const RESULTS_BEGIN: &str = "BENCH-RESULTS-JSON-BEGIN";
pub const RESULTS_END: &str = "BENCH-RESULTS-JSON-END";

/// Refused input: write nothing, exit 2.
pub const EXIT_REFUSED: i32 = 2;

/// One job's log, read.
#[derive(Debug, Clone)]
pub struct JobLog {
    pub label: String,
    pub meta: Value,
    pub cases: Vec<Value>,
    /// The printed rows JSON, or rows rebuilt from the case lines when the log was cut before it.
    pub results: Value,
    /// The log ended before its rows (a job cut by its time limit).
    pub cut: bool,
}

/// The card's three files.
#[derive(Debug, Clone, PartialEq)]
pub struct Card {
    pub md: String,
    pub json: String,
    pub cases: String,
}

fn timestamp() -> Regex {
    Regex::new(r"^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d+)?Z ").expect("static regex")
}

/// A GitHub job log line without its leading timestamp (and a trailing `\r`).
fn strip(line: &str, ts: &Regex) -> String {
    let l = line.trim_end_matches('\r');
    ts.replace(l, "").into_owned()
}

/// Reads one job log (BB-R42, BB-R43, BB-R47).
pub fn parse_log(label: &str, text: &str) -> Result<JobLog, String> {
    let ts = timestamp();
    let lines: Vec<String> = text.lines().map(|l| strip(l, &ts)).collect();
    let refuse = |why: &str| format!("{label}: {why}");
    let metas: Vec<&String> = lines.iter().filter(|l| l.starts_with(META_MARK)).collect();
    let meta = match metas.as_slice() {
        [] => return Err(refuse("no BENCH-META line")),
        [m] => serde_json::from_str::<Value>(&m[META_MARK.len()..])
            .map_err(|e| refuse(&format!("BENCH-META does not parse: {e}")))?,
        _ => return Err(refuse("more than one BENCH-META line")),
    };
    if !meta.is_object() {
        return Err(refuse("BENCH-META is not an object"));
    }
    let at = |mark: &str| lines.iter().position(|l| l == mark);
    let (Some(cb), ce) = (at(CASES_BEGIN), at(CASES_END)) else {
        return Err(refuse("no case lines (BENCH-CASES-JSONL-BEGIN missing)"));
    };
    let rb = at(RESULTS_BEGIN);
    let re = at(RESULTS_END);
    let cut = ce.is_none() || rb.is_none() || re.is_none();
    if let (Some(e), Some(b)) = (ce, rb) {
        if b < e {
            return Err(refuse("markers out of order"));
        }
    }
    if let (Some(b), Some(e)) = (rb, re) {
        if e < b {
            return Err(refuse("markers out of order"));
        }
    }
    let case_end = ce.unwrap_or(lines.len());
    if case_end < cb {
        return Err(refuse("markers out of order"));
    }
    let mut cases = Vec::new();
    for (i, l) in lines[cb + 1..case_end].iter().enumerate() {
        if l.trim().is_empty() {
            continue;
        }
        // A cut log may end mid-line: drop a last line that does not parse.
        match serde_json::from_str::<Value>(l) {
            Ok(v) if v.is_object() => cases.push(v),
            _ if ce.is_none() && cb + 1 + i == case_end - 1 => {}
            _ => return Err(refuse(&format!("case line {} does not parse", i + 1))),
        }
    }
    if cases.is_empty() {
        return Err(refuse("no case lines"));
    }
    let results = match (rb, re) {
        (Some(b), Some(e)) => {
            let body: String = lines[b + 1..e].join("\n");
            serde_json::from_str::<Value>(&body)
                .map_err(|e| refuse(&format!("rows JSON does not parse: {e}")))?
        }
        _ => json!({
            "slice": cases[0]["slice"],
            "sliceVersion": meta["sliceVersion"],
            "bfclVersion": meta["bfclVersion"],
            "cases": meta["cases"],
            "casesRun": cases.len(),
            "stoppedAt": "time-limit",
            "publishable": false,
            "mock": meta["mock"],
            "rows": crate::bench_slice::rows(&cases),
        }),
    };
    if !results["rows"].is_array() {
        return Err(refuse("rows JSON has no rows"));
    }
    Ok(JobLog {
        label: label.to_string(),
        meta,
        cases,
        results,
        cut,
    })
}

fn is_mock_model(m: &Value) -> bool {
    matches!(m.as_str(), Some("mock") | Some("mock-model"))
}

/// The log is a mock run's (BB-R44).
pub fn is_mock(j: &JobLog) -> bool {
    j.meta["mock"] == json!(true)
        || is_mock_model(&j.meta["model"])
        || j.cases.iter().any(|c| is_mock_model(&c["model"]))
        || j.results["rows"]
            .as_array()
            .is_some_and(|r| r.iter().any(|r| is_mock_model(&r["model"])))
}

/// The card's name: `YYYY-MM-DD-<label>` (BB-R42).
pub fn name_ok(name: &str) -> bool {
    Regex::new(r"^\d{4}-\d\d-\d\d-[a-z0-9]+(-[a-z0-9]+)*$")
        .expect("static regex")
        .is_match(name)
}

fn model_of(j: &JobLog) -> String {
    j.cases
        .first()
        .and_then(|c| c["model"].as_str())
        .or_else(|| j.meta["model"].as_str())
        .unwrap_or("unknown")
        .to_string()
}

/// Builds the card from read logs (BB-R43 to BB-R47). Pure: same input, same bytes.
pub fn make_card(name: &str, logs: &[JobLog], allow_mock: bool) -> Result<Card, String> {
    if !name_ok(name) {
        return Err(format!(
            "card name '{name}' must be YYYY-MM-DD-<label> (lowercase letters, digits, dashes)"
        ));
    }
    if logs.is_empty() {
        return Err("give at least one --log".into());
    }
    let mock = logs.iter().any(is_mock);
    if let Some(j) = logs.iter().find(|j| is_mock(j)) {
        if !allow_mock {
            return Err(format!(
                "{}: a mock run makes no card (use --allow-mock for a local look only)",
                j.label
            ));
        }
    }
    let first = &logs[0];
    let mut models = BTreeSet::new();
    for j in logs {
        if !models.insert(model_of(j)) {
            return Err(format!("{}: model {} is in two logs", j.label, model_of(j)));
        }
        for k in ["sha", "sliceVersion"] {
            if j.meta[k] != first.meta[k] {
                return Err(format!(
                    "{}: {k} {} differs from {}'s {}",
                    j.label, j.meta[k], first.label, first.meta[k]
                ));
            }
        }
    }
    let jobs: Vec<Value> = logs
        .iter()
        .map(|j| {
            let mut m: Map<String, Value> = j.meta.as_object().cloned().unwrap_or_default();
            m.insert("results".into(), j.results.clone());
            Value::Object(m)
        })
        .collect();
    let card_json = json!({
        "card": name,
        "slice": first.results["slice"].as_str().unwrap_or("bfcl"),
        "sliceVersion": first.meta["sliceVersion"],
        "bfclVersion": first.meta["bfclVersion"],
        "sha": first.meta["sha"],
        "jobs": jobs,
    });
    let mut json_text = serde_json::to_string_pretty(&card_json).map_err(|e| e.to_string())?;
    json_text.push('\n');
    let mut cases_text = String::new();
    for j in logs {
        for c in &j.cases {
            cases_text.push_str(&serde_json::to_string(c).map_err(|e| e.to_string())?);
            cases_text.push('\n');
        }
    }
    let md = render_md(name, logs, mock);
    let key = Regex::new(KEY_PATTERN.trim()).map_err(|e| e.to_string())?;
    for (what, text) in [("md", &md), ("json", &json_text), ("cases", &cases_text)] {
        if key.is_match(text) {
            return Err(format!(
                "a key-shaped string would be written to the card's {what} file"
            ));
        }
    }
    Ok(Card {
        md,
        json: json_text,
        cases: cases_text,
    })
}

/// Writes the card's three files; refuses if any exists (BB-R43).
pub fn write_card(dir: &Path, name: &str, card: &Card) -> Result<Vec<String>, String> {
    let files = [
        (format!("{name}.md"), &card.md),
        (format!("{name}.json"), &card.json),
        (format!("{name}-cases.jsonl"), &card.cases),
    ];
    for (f, _) in &files {
        if dir.join(f).exists() {
            return Err(format!(
                "{}: card exists, cards are never edited",
                dir.join(f).display()
            ));
        }
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("io: {e}"))?;
    let mut out = Vec::new();
    for (f, text) in files {
        std::fs::write(dir.join(&f), text).map_err(|e| format!("io: {e}"))?;
        out.push(dir.join(&f).display().to_string());
    }
    Ok(out)
}

fn pct(v: &Value) -> String {
    v.as_f64()
        .map(|f| format!("{:.1}%", f * 100.0))
        .unwrap_or_else(|| "n/a".into())
}

/// A pass rate a log may not have (one from before BB4): `-`, never a guess.
fn pct_or_dash(v: &Value) -> String {
    if v.is_null() {
        "-".into()
    } else {
        pct(v)
    }
}

/// How a `token-pass` job's spend reads: worked out at list price, paid by the pass (BB-R71).
const TOKEN_PASS_SPEND: &str = "list price, covered by Token Pass";

/// A job's spend in USD, labelled when the Token Pass covered it.
fn spend_cell(j: &JobLog) -> String {
    let s = spend(j).map(usd).unwrap_or_else(|| "n/a".into());
    if j.meta["key"] == json!("token-pass") {
        format!("{s} ({TOKEN_PASS_SPEND})")
    } else {
        s
    }
}

fn usd(f: f64) -> String {
    format!("{f:.4}")
}

fn num(v: &Value) -> String {
    match v {
        Value::Null => "n/a".into(),
        Value::Number(n) => match n.as_f64() {
            Some(f) if n.is_f64() && f.fract() != 0.0 => format!("{f:.1}"),
            Some(f) if n.is_f64() => format!("{f:.0}"),
            _ => n.to_string(),
        },
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn cell(v: &Value) -> String {
    num(v).replace('|', "\\|")
}

/// `None` when a case's cost is unknown (MS-R5).
fn spend(j: &JobLog) -> Option<f64> {
    j.cases.iter().map(|c| c["usd"].as_f64()).sum()
}

fn partial_reason(j: &JobLog) -> Option<String> {
    if j.cut {
        return Some("job cut before its rows (time limit)".into());
    }
    match j.results["stoppedAt"].as_str() {
        Some("cap") => Some("spend cap".into()),
        Some("faults") => Some("three faults in a row".into()),
        Some(s) if !s.is_empty() => Some(s.to_string()),
        _ => None,
    }
}

fn total_row(j: &JobLog) -> Value {
    j.results["rows"]
        .as_array()
        .and_then(|r| r.iter().find(|r| r["category"] == json!("all")).cloned())
        .unwrap_or(Value::Null)
}

fn render_md(name: &str, logs: &[JobLog], mock: bool) -> String {
    let first = &logs[0];
    let mut s = String::new();
    let title = if mock {
        format!("# MOCK - not a baseline: bench card {name}")
    } else {
        format!("# Bench card {name}")
    };
    let _ = writeln!(s, "{title}\n");
    if mock {
        let _ = writeln!(
            s,
            "MOCK - not a baseline. Made with --allow-mock; never committed.\n"
        );
    }
    let _ = writeln!(
        s,
        "Read-only: written by vam-e2e bench-card, never edited.\n"
    );
    let partial: Vec<String> = logs
        .iter()
        .filter_map(|j| partial_reason(j).map(|r| format!("{} ({r})", model_of(j))))
        .collect();
    if !partial.is_empty() {
        let _ = writeln!(s, "Partial: {} stopped early.\n", partial.join(", "));
    }
    let _ = writeln!(
        s,
        "VAM `{}`, slice {} (bfcl-eval {}), slice `{}`.\n",
        num(&first.meta["sha"]),
        num(&first.meta["sliceVersion"]),
        num(&first.meta["bfclVersion"]),
        first.results["slice"].as_str().unwrap_or("bfcl"),
    );

    let _ = writeln!(s, "## Runs\n");
    let _ = writeln!(
        s,
        "| Model | Profile | Key | Cases asked | Cases run | Cap USD | Spend USD | Stopped | Job |"
    );
    let _ = writeln!(s, "|---|---|---|---|---|---|---|---|---|");
    for j in logs {
        let stopped = match partial_reason(j) {
            Some(r) => format!("partial: {r}"),
            None => "no".into(),
        };
        let _ = writeln!(
            s,
            "| {} | {} | {} | {} | {} | {} | {} | {} | {} |",
            model_of(j),
            cell(&j.meta["profile"]),
            j.meta["key"].as_str().unwrap_or("-"),
            cell(&j.meta["cases"]),
            j.cases.len(),
            cell(&j.meta["maxUsd"]),
            spend_cell(j),
            stopped,
            match j.meta["jobUrl"].as_str() {
                Some(u) if !u.is_empty() => format!("[run {}]({u})", num(&j.meta["runId"])),
                _ => format!("run {}", num(&j.meta["runId"])),
            }
        );
    }

    let _ = writeln!(s, "\n## Headline\n");
    let _ = writeln!(s, "Pass rate is over agent cases; bench and infra faults are counted apart, never against the model.\n");
    let _ = writeln!(s, "Single-turn cases are scored on the first step, as BFCL does. The all-calls rate also counts every later call.\n");
    let old: Vec<String> = logs
        .iter()
        .filter(|j| !j.cases.iter().any(|c| c["passAllCalls"].is_boolean()))
        .map(model_of)
        .collect();
    if !old.is_empty() {
        let _ = writeln!(
            s,
            "No first-step score in the log of {}: its pass rate counts all calls.\n",
            old.join(", ")
        );
    }
    let _ = writeln!(
        s,
        "| Model | Pass rate | Pass rate, all calls | Passes / agent cases | Bench faults | Infra faults | USD total | USD per case | Tokens in / cached / out per case |"
    );
    let _ = writeln!(s, "|---|---|---|---|---|---|---|---|---|");
    for j in logs {
        let t = total_row(j);
        let _ = writeln!(
            s,
            "| {} | {} | {} | {}/{} | {} | {} | {} | {} | {} / {} / {} |",
            model_of(j),
            pct(&t["passRate"]),
            pct_or_dash(&t["passRateAllCalls"]),
            num(&t["passes"]),
            num(&t["agentCases"]),
            num(&t["benchFaults"]),
            num(&t["infraFaults"]),
            spend_cell(j),
            t["usdPerCase"]
                .as_f64()
                .map(usd)
                .unwrap_or_else(|| "n/a".into()),
            num(&t["tokensInPerCase"]),
            num(&t["tokensCachedPerCase"]),
            num(&t["tokensOutPerCase"]),
        );
    }

    if logs.len() > 1 {
        let sets: Vec<BTreeSet<String>> = logs
            .iter()
            .map(|j| {
                j.cases
                    .iter()
                    .filter_map(|c| c["case"].as_str().map(String::from))
                    .collect()
            })
            .collect();
        let shared: BTreeSet<String> = sets
            .iter()
            .skip(1)
            .fold(sets[0].clone(), |a, b| a.intersection(b).cloned().collect());
        let _ = writeln!(s, "\n## Shared cases\n");
        let _ = writeln!(s, "Only the {} cases every model ran.\n", shared.len());
        let _ = writeln!(
            s,
            "| Model | Pass rate | Pass rate, all calls | Passes / agent cases | Bench faults | Infra faults |"
        );
        let _ = writeln!(s, "|---|---|---|---|---|---|");
        for j in logs {
            let mine: Vec<Value> = j
                .cases
                .iter()
                .filter(|c| c["case"].as_str().is_some_and(|id| shared.contains(id)))
                .cloned()
                .collect();
            // The same row rule as the headline, over the shared cases (one model per log).
            let r = crate::bench_slice::rows(&mine)
                .first()
                .cloned()
                .unwrap_or_else(
                    || json!({ "passes": 0, "agentCases": 0, "benchFaults": 0, "infraFaults": 0 }),
                );
            let _ = writeln!(
                s,
                "| {} | {} | {} | {}/{} | {} | {} |",
                model_of(j),
                pct(&r["passRate"]),
                pct_or_dash(&r["passRateAllCalls"]),
                num(&r["passes"]),
                num(&r["agentCases"]),
                num(&r["benchFaults"]),
                num(&r["infraFaults"]),
            );
        }
    }

    let _ = writeln!(s, "\n## Categories\n");
    let _ = writeln!(
        s,
        "| Model | Category | Cases | Pass rate | Passes / agent cases | Bench faults | Infra faults | USD per case |"
    );
    let _ = writeln!(s, "|---|---|---|---|---|---|---|---|");
    for j in logs {
        for r in j.results["rows"].as_array().into_iter().flatten() {
            if r["category"] == json!("all") {
                continue;
            }
            let _ = writeln!(
                s,
                "| {} | {} | {} | {} | {}/{} | {} | {} | {} |",
                model_of(j),
                cell(&r["category"]),
                num(&r["cases"]),
                pct(&r["passRate"]),
                num(&r["passes"]),
                num(&r["agentCases"]),
                num(&r["benchFaults"]),
                num(&r["infraFaults"]),
                r["usdPerCase"]
                    .as_f64()
                    .map(usd)
                    .unwrap_or_else(|| "n/a".into()),
            );
        }
    }

    let _ = writeln!(s, "\n## Tool choice\n");
    let _ = writeln!(s, "Counts over agent cases.\n");
    let _ = writeln!(
        s,
        "| Model | firstCallRight | wrongTool | noCall | irrelevantCall | timedOut | detourCases | extraCalls |"
    );
    let _ = writeln!(s, "|---|---|---|---|---|---|---|---|");
    for j in logs {
        let t = total_row(j);
        let _ = writeln!(
            s,
            "| {} | {} | {} | {} | {} | {} | {} | {} |",
            model_of(j),
            num(&t["firstCallRight"]),
            num(&t["wrongTool"]),
            num(&t["noCall"]),
            num(&t["irrelevantCall"]),
            num(&t["timedOut"]),
            num(&t["detourCases"]),
            num(&t["extraCalls"]),
        );
    }

    let _ = writeln!(s, "\n## Top BFCL errors\n");
    let _ = writeln!(
        s,
        "The ten most common checker errors per model, over failed agent cases (ties by name).\n"
    );
    let _ = writeln!(s, "| Model | BFCL error | Cases |");
    let _ = writeln!(s, "|---|---|---|");
    for j in logs {
        for (e, n) in top_errors(&j.cases, 10) {
            let _ = writeln!(s, "| {} | {} | {n} |", model_of(j), e.replace('|', "\\|"));
        }
    }
    s
}

/// The `n` most common `bfclError`s over failed agent cases, by count then name (BB-R46).
pub fn top_errors(cases: &[Value], n: usize) -> Vec<(String, usize)> {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for c in cases {
        if c["failureClass"] == json!("agent") && c["pass"] != json!(true) {
            if let Some(e) = c["bfclError"].as_str() {
                *counts.entry(e.to_string()).or_default() += 1;
            }
        }
    }
    let mut v: Vec<(String, usize)> = counts.into_iter().collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    v.truncate(n);
    v
}

/// The command: read logs, make the card, write it. Returns the exit code.
pub fn run(name: &str, logs: &[std::path::PathBuf], out: &Path, allow_mock: bool) -> i32 {
    let mut read = Vec::new();
    for p in logs {
        let label = p.display().to_string();
        let text = match std::fs::read_to_string(p) {
            Ok(t) => t,
            Err(e) => {
                eprintln!("bench-card: {label}: io: {e}");
                return 1;
            }
        };
        match parse_log(&label, &text) {
            Ok(j) => read.push(j),
            Err(e) => {
                eprintln!("bench-card: {e}");
                return EXIT_REFUSED;
            }
        }
    }
    let card = match make_card(name, &read, allow_mock) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("bench-card: {e}");
            return EXIT_REFUSED;
        }
    };
    match write_card(out, name, &card) {
        Ok(files) => {
            files.iter().for_each(|f| println!("{f}"));
            0
        }
        Err(e) if e.starts_with("io:") => {
            eprintln!("bench-card: {e}");
            1
        }
        Err(e) => {
            eprintln!("bench-card: {e}");
            EXIT_REFUSED
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn case(id: &str, cat: &str, model: &str, class: &str, pass: bool, err: Option<&str>) -> Value {
        json!({"slice":"bfcl","case":id,"category":cat,"model":model,"pass":pass,
            "passAllCalls":pass,"firstStepCalls":1,"questionsAsked":0,"failureClass":class,"bfclError":err,"firstCallRight":pass,"wrongTool":!pass,
            "noCall":false,"extraCalls":0,"irrelevantCall":false,"detours":[],"replyHead":"",
            "timedOut":false,"ended":"done","tokensIn":100,"tokensCached":0,"tokensOut":10,
            "usd":0.001,"runIds":["r1"]})
    }

    fn meta(model: &str, sha: &str, mock: bool) -> Value {
        json!({"sha":sha,"ref":"main","runId":"1","runAttempt":"1",
            "jobUrl":"https://github.com/squrell-inc/VAM/actions/runs/1/job/2","model":model,
            "profile":"base","key":"credits","maxUsd":1.0,"cases":"all","mock":mock,
            "sliceVersion":"bfcl-2026.3.23-s1","bfclVersion":"2026.3.23",
            "startedAt":"2026-12-19T00:00:00Z","endedAt":"2026-12-19T01:00:00Z"})
    }

    fn log_text(
        meta: &Value,
        cases: &[Value],
        stopped: Option<&str>,
        ts: bool,
        rows: bool,
    ) -> String {
        let results = json!({"slice":"bfcl","sliceVersion":"bfcl-2026.3.23-s1","bfclVersion":"2026.3.23",
            "cases":"all","casesRun":cases.len(),"stoppedAt":stopped,"publishable":false,"mock":false,
            "rows":crate::bench_slice::rows(cases)});
        let mut l = vec![
            "    echo \"BENCH-CASES-JSONL-BEGIN\"".to_string(),
            format!("BENCH-META {meta}"),
            CASES_BEGIN.into(),
        ];
        l.extend(cases.iter().map(|c| c.to_string()));
        l.push(CASES_END.into());
        if rows {
            l.push(RESULTS_BEGIN.into());
            l.push(results.to_string());
            l.push(RESULTS_END.into());
        }
        l.iter()
            .map(|x| {
                if ts {
                    format!("2026-12-19T04:42:41.5024696Z {x}\n")
                } else {
                    format!("{x}\n")
                }
            })
            .collect()
    }

    fn lite_cases() -> Vec<Value> {
        vec![
            case(
                "simple_python_1",
                "simple_python",
                "anthropic/claude-haiku-5.5",
                "agent",
                true,
                None,
            ),
            case(
                "multiple_2",
                "multiple",
                "anthropic/claude-haiku-5.5",
                "agent",
                false,
                Some("simple_function_checker:wrong_func_name"),
            ),
            case(
                "multiple_3",
                "multiple",
                "anthropic/claude-haiku-5.5",
                "infra",
                false,
                None,
            ),
        ]
    }

    fn beast_cases() -> Vec<Value> {
        vec![
            case(
                "simple_python_1",
                "simple_python",
                "anthropic/claude-opus-5.5",
                "agent",
                true,
                None,
            ),
            case(
                "multiple_2",
                "multiple",
                "anthropic/claude-opus-5.5",
                "agent",
                true,
                None,
            ),
        ]
    }

    fn two_logs() -> Vec<JobLog> {
        let a = log_text(
            &meta("anthropic/claude-haiku-5.5", "abc", false),
            &lite_cases(),
            None,
            true,
            true,
        );
        let b = log_text(
            &meta("anthropic/claude-opus-5.5", "abc", false),
            &beast_cases(),
            None,
            false,
            true,
        );
        vec![
            parse_log("lite.log", &a).unwrap(),
            parse_log("beast.log", &b).unwrap(),
        ]
    }

    #[test]
    fn reads_logs_with_and_without_timestamps() {
        let c = lite_cases();
        let m = meta("anthropic/claude-haiku-5.5", "abc", false);
        let a = parse_log("a", &log_text(&m, &c, None, true, true)).unwrap();
        let b = parse_log("b", &log_text(&m, &c, None, false, true)).unwrap();
        assert_eq!(a.cases, b.cases);
        assert_eq!(a.meta, b.meta);
        assert_eq!(a.cases.len(), 3);
        assert!(!a.cut);
    }

    #[test]
    fn reads_the_bb2_mock_dispatch_log_shape() {
        // The script listing echoes the markers indented; only exact lines count.
        let m = meta("mock", "abc", true);
        let t = log_text(&m, &lite_cases(), None, true, true)
            .replace("anthropic/claude-haiku-5.5", "mock-model");
        let j = parse_log("mock.log", &t).unwrap();
        assert!(is_mock(&j));
    }

    #[test]
    fn name_must_be_dated() {
        assert!(name_ok("2026-12-19-rc9-check1"));
        for bad in [
            "rc9-check1",
            "2026-12-19",
            "2026-12-19-RC9",
            "2026-12-19-a_b",
            "2026-12-19-a--b",
        ] {
            assert!(!name_ok(bad), "{bad}");
        }
        assert!(make_card("check1", &two_logs(), false).is_err());
    }

    #[test]
    fn refuses_no_meta() {
        let t = log_text(&meta("m", "abc", false), &lite_cases(), None, false, true)
            .lines()
            .filter(|l| !l.starts_with(META_MARK))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(parse_log("x", &t).unwrap_err().contains("no BENCH-META"));
    }

    #[test]
    fn refuses_no_case_lines() {
        let t = format!("BENCH-META {}\nother\n", meta("m", "abc", false));
        assert!(parse_log("x", &t).unwrap_err().contains("no case lines"));
        let t = format!(
            "BENCH-META {}\n{CASES_BEGIN}\n{CASES_END}\n",
            meta("m", "abc", false)
        );
        assert!(parse_log("x", &t).unwrap_err().contains("no case lines"));
    }

    #[test]
    fn refuses_bad_json() {
        let m = meta("m", "abc", false);
        let t = log_text(&m, &lite_cases(), None, false, true).replacen(
            "{\"slice\":\"bfcl\",\"case\"",
            "{oops",
            1,
        );
        assert!(parse_log("x", &t)
            .unwrap_err()
            .contains("case line 1 does not parse"));
        let t = format!(
            "BENCH-META {{nope\n{CASES_BEGIN}\n{}\n{CASES_END}\n",
            lite_cases()[0]
        );
        assert!(parse_log("x", &t)
            .unwrap_err()
            .contains("BENCH-META does not parse"));
        let t = format!(
            "BENCH-META {m}\n{CASES_BEGIN}\n{}\n{CASES_END}\n{RESULTS_BEGIN}\n{{bad\n{RESULTS_END}\n",
            lite_cases()[0]
        );
        assert!(parse_log("x", &t)
            .unwrap_err()
            .contains("rows JSON does not parse"));
    }

    #[test]
    fn refuses_same_model_twice() {
        let a = log_text(
            &meta("anthropic/claude-haiku-5.5", "abc", false),
            &lite_cases(),
            None,
            false,
            true,
        );
        let l = vec![parse_log("a", &a).unwrap(), parse_log("b", &a).unwrap()];
        assert!(make_card("2026-12-19-x", &l, false)
            .unwrap_err()
            .contains("in two logs"));
    }

    #[test]
    fn refuses_mixed_sha() {
        let a = log_text(
            &meta("anthropic/claude-haiku-5.5", "abc", false),
            &lite_cases(),
            None,
            false,
            true,
        );
        let b = log_text(
            &meta("anthropic/claude-opus-5.5", "def", false),
            &beast_cases(),
            None,
            false,
            true,
        );
        let l = vec![parse_log("a", &a).unwrap(), parse_log("b", &b).unwrap()];
        assert!(make_card("2026-12-19-x", &l, false)
            .unwrap_err()
            .contains("sha"));
    }

    #[test]
    fn refuses_mixed_slice_version() {
        let mut mb = meta("anthropic/claude-opus-5.5", "abc", false);
        mb["sliceVersion"] = json!("bfcl-2026.3.23-s2");
        let a = log_text(
            &meta("anthropic/claude-haiku-5.5", "abc", false),
            &lite_cases(),
            None,
            false,
            true,
        );
        let b = log_text(&mb, &beast_cases(), None, false, true);
        let l = vec![parse_log("a", &a).unwrap(), parse_log("b", &b).unwrap()];
        assert!(make_card("2026-12-19-x", &l, false)
            .unwrap_err()
            .contains("sliceVersion"));
    }

    #[test]
    fn refuses_key_shapes() {
        let mut c = lite_cases();
        c[0]["replyHead"] = json!("here is sk-ABCDEFGHIJKLMNOP");
        let a = log_text(
            &meta("anthropic/claude-haiku-5.5", "abc", false),
            &c,
            None,
            false,
            true,
        );
        let l = vec![parse_log("a", &a).unwrap()];
        assert!(make_card("2026-12-19-x", &l, false)
            .unwrap_err()
            .contains("key-shaped"));
        assert_eq!(
            KEY_PATTERN.trim(),
            r"\bsk-[A-Za-z0-9_-]{10,}|vck_[A-Za-z0-9_-]{10,}"
        );
    }

    #[test]
    fn never_overwrites() {
        let d = tempfile::tempdir().unwrap();
        let card = make_card("2026-12-19-x", &two_logs(), false).unwrap();
        write_card(d.path(), "2026-12-19-x", &card).unwrap();
        std::fs::remove_file(d.path().join("2026-12-19-x.md")).unwrap();
        let e = write_card(d.path(), "2026-12-19-x", &card).unwrap_err();
        assert!(e.contains("card exists, cards are never edited"), "{e}");
        assert!(!d.path().join("2026-12-19-x.md").exists());
    }

    #[test]
    fn mock_needs_allow_mock() {
        let m = meta("mock", "abc", true);
        let t = log_text(&m, &lite_cases(), None, false, true)
            .replace("anthropic/claude-haiku-5.5", "mock-model");
        let l = vec![parse_log("mock.log", &t).unwrap()];
        assert!(make_card("2026-12-19-x", &l, false)
            .unwrap_err()
            .contains("mock run makes no card"));
        let c = make_card("2026-12-19-x", &l, true).unwrap();
        assert!(c.md.starts_with("# MOCK - not a baseline"));
        assert!(c
            .md
            .lines()
            .nth(2)
            .unwrap()
            .starts_with("MOCK - not a baseline"));
        // A mock case line alone is enough.
        let mut j = parse_log(
            "a",
            &log_text(&meta("x", "abc", false), &lite_cases(), None, false, true),
        )
        .unwrap();
        j.cases[1]["model"] = json!("mock");
        assert!(is_mock(&j));
        // So is a mock row.
        let mut j = parse_log(
            "a",
            &log_text(&meta("x", "abc", false), &lite_cases(), None, false, true),
        )
        .unwrap();
        assert!(!is_mock(&j));
        j.results["rows"][0]["model"] = json!("mock-model");
        assert!(is_mock(&j));
    }

    #[test]
    fn json_shape() {
        let c = make_card("2026-12-19-x", &two_logs(), false).unwrap();
        let v: Value = serde_json::from_str(&c.json).unwrap();
        assert_eq!(v["card"], "2026-12-19-x");
        assert_eq!(v["slice"], "bfcl");
        assert_eq!(v["sliceVersion"], "bfcl-2026.3.23-s1");
        assert_eq!(v["bfclVersion"], "2026.3.23");
        assert_eq!(v["sha"], "abc");
        assert_eq!(v["jobs"].as_array().unwrap().len(), 2);
        assert_eq!(v["jobs"][0]["model"], "anthropic/claude-haiku-5.5");
        assert_eq!(v["jobs"][0]["mock"], false);
        assert!(v["jobs"][1]["results"]["rows"].is_array());
    }

    #[test]
    fn cases_kept_unchanged() {
        let c = make_card("2026-12-19-x", &two_logs(), false).unwrap();
        let want: Vec<Value> = lite_cases().into_iter().chain(beast_cases()).collect();
        let got: Vec<Value> = c
            .cases
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(got, want);
    }

    #[test]
    fn same_input_same_bytes() {
        assert_eq!(
            make_card("2026-12-19-x", &two_logs(), false).unwrap(),
            make_card("2026-12-19-x", &two_logs(), false).unwrap()
        );
    }

    #[test]
    fn md_sections_in_order() {
        let md = make_card("2026-12-19-x", &two_logs(), false).unwrap().md;
        assert!(md.starts_with("# Bench card 2026-12-19-x\n"));
        assert!(md.contains("Read-only: written by vam-e2e bench-card, never edited"));
        let at = |h: &str| md.find(h).unwrap_or_else(|| panic!("{h}"));
        let order = [
            "## Runs",
            "## Headline",
            "## Shared cases",
            "## Categories",
            "## Tool choice",
            "## Top BFCL errors",
        ];
        for w in order.windows(2) {
            assert!(at(w[0]) < at(w[1]), "{} before {}", w[0], w[1]);
        }
        assert!(md.contains("VAM `abc`, slice bfcl-2026.3.23-s1 (bfcl-eval 2026.3.23)"));
    }

    #[test]
    fn shared_cases_only_with_two_models() {
        let l = two_logs();
        let one = make_card("2026-12-19-x", &l[..1], false).unwrap().md;
        assert!(!one.contains("## Shared cases"));
        let md = make_card("2026-12-19-x", &l, false).unwrap().md;
        assert!(md.contains("Only the 2 cases every model ran."));
        // Lite on the shared two: one pass, one fail (multiple_3 is not shared).
        assert!(
            md.contains("| anthropic/claude-haiku-5.5 | 50.0% | 50.0% | 1/2 | 0 | 0 |"),
            "{md}"
        );
        assert!(
            md.contains("| anthropic/claude-opus-5.5 | 100.0% | 100.0% | 2/2 | 0 | 0 |"),
            "{md}"
        );
    }

    #[test]
    fn headline_matches_rows() {
        let md = make_card("2026-12-19-x", &two_logs(), false).unwrap().md;
        // Lite: 2 agent cases, 1 pass, 1 infra fault, 3 cases at 0.001 USD.
        assert!(
            md.contains("| anthropic/claude-haiku-5.5 | 50.0% | 50.0% | 1/2 | 0 | 1 | 0.0030 | 0.0010 | 100 / 0 / 10 |"),
            "{md}"
        );
    }

    #[test]
    fn both_pass_rates() {
        let mut l = two_logs();
        // Beast's second case repeated a call: right on the first step only.
        l[1].cases[1]["passAllCalls"] = json!(false);
        l[1].results["rows"] = json!(crate::bench_slice::rows(&l[1].cases));
        let md = make_card("2026-12-19-x", &l, false).unwrap().md;
        assert!(md.contains("Single-turn cases are scored on the first step, as BFCL does"));
        assert!(!md.contains("No first-step score"));
        let headline = "| anthropic/claude-opus-5.5 | 100.0% | 50.0% | 2/2 | 0 | 0 | 0.0020 |";
        let shared = "| anthropic/claude-opus-5.5 | 100.0% | 50.0% | 2/2 | 0 | 0 |\n";
        assert!(md.contains(headline) && md.contains(shared), "{md}");
    }

    #[test]
    fn token_pass_spend_label() {
        let mut l = two_logs();
        l[1].meta["key"] = json!("token-pass");
        let md = make_card("2026-12-19-x", &l, false).unwrap().md;
        let label = "0.0020 (list price, covered by Token Pass)";
        // In the run table and in the headline, for the pass job only.
        assert_eq!(md.matches(label).count(), 2, "{md}");
        assert_eq!(md.matches("covered by Token Pass").count(), 2);
        assert!(md.contains("| anthropic/claude-opus-5.5 | base | token-pass |"));
        assert!(md.contains("| anthropic/claude-haiku-5.5 | base | credits |"));
    }

    #[test]
    fn a_case_of_unknown_cost_makes_the_spend_unknown() {
        let mut l = two_logs();
        l[1].cases[1]["usd"] = Value::Null;
        l[1].results["rows"] = json!(crate::bench_slice::rows(&l[1].cases));
        let md = make_card("2026-12-19-x", &l, false).unwrap().md;
        let headline = "| anthropic/claude-opus-5.5 | 100.0% | 100.0% | 2/2 | 0 | 0 | n/a | n/a |";
        assert!(md.contains(headline), "{md}");
    }

    #[test]
    fn old_log_shows_dash() {
        let mut m = meta("anthropic/claude-haiku-5.5", "abc", false);
        m.as_object_mut().unwrap().remove("key");
        let mut c = lite_cases();
        for l in &mut c {
            for k in ["passAllCalls", "firstStepCalls", "questionsAsked"] {
                l.as_object_mut().unwrap().remove(k);
            }
        }
        let j = parse_log("old", &log_text(&m, &c, None, false, true)).unwrap();
        let md = make_card("2026-12-19-x", &[j], false).unwrap().md;
        assert!(
            md.contains("| anthropic/claude-haiku-5.5 | base | - |"),
            "{md}"
        );
        assert!(
            md.contains("| anthropic/claude-haiku-5.5 | 50.0% | - | 1/2 |"),
            "{md}"
        );
        assert!(md.contains("No first-step score in the log of anthropic/claude-haiku-5.5"));
    }

    #[test]
    fn top_errors_counted_and_tie_broken() {
        let m = "m";
        let mut c = vec![];
        for (i, e) in ["b_err", "a_err", "b_err", "c_err", "a_err"]
            .iter()
            .enumerate()
        {
            c.push(case(&format!("x_{i}"), "x", m, "agent", false, Some(e)));
        }
        c.push(case("x_9", "x", m, "bench", false, Some("z_err")));
        let t = top_errors(&c, 10);
        assert_eq!(
            t,
            vec![
                ("a_err".into(), 2),
                ("b_err".into(), 2),
                ("c_err".into(), 1)
            ]
        );
        assert_eq!(top_errors(&c, 1).len(), 1);
    }

    #[test]
    fn partial_cap() {
        let a = log_text(
            &meta("anthropic/claude-haiku-5.5", "abc", false),
            &lite_cases(),
            Some("cap"),
            false,
            true,
        );
        let md = make_card("2026-12-19-x", &[parse_log("a", &a).unwrap()], false)
            .unwrap()
            .md;
        assert!(
            md.contains("Partial: anthropic/claude-haiku-5.5 (spend cap) stopped early."),
            "{md}"
        );
        assert!(md.contains("partial: spend cap"));
    }

    #[test]
    fn partial_faults() {
        let a = log_text(
            &meta("anthropic/claude-haiku-5.5", "abc", false),
            &lite_cases(),
            Some("faults"),
            false,
            true,
        );
        let md = make_card("2026-12-19-x", &[parse_log("a", &a).unwrap()], false)
            .unwrap()
            .md;
        assert!(md.contains("(three faults in a row) stopped early"), "{md}");
    }

    #[test]
    fn cut_log_uses_case_lines() {
        let full = log_text(
            &meta("anthropic/claude-haiku-5.5", "abc", false),
            &lite_cases(),
            None,
            true,
            false,
        );
        // Cut mid-way through the last case line, with no end marker.
        let cut_at = full.find(CASES_END).unwrap();
        let t = format!("{}{{\"slice\":\"bf", &full[..cut_at]);
        let j = parse_log("a", &t).unwrap();
        assert!(j.cut);
        assert_eq!(j.cases.len(), 3);
        assert_eq!(
            j.results["rows"],
            json!(crate::bench_slice::rows(&lite_cases()))
        );
        assert_eq!(j.results["sliceVersion"], "bfcl-2026.3.23-s1");
        let md = make_card("2026-12-19-x", &[j], false).unwrap().md;
        assert!(md.contains("job cut before its rows"));
    }

    #[test]
    fn golden_card() {
        let c = make_card("2026-12-19-golden", &two_logs(), false).unwrap();
        let p = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/bench-card/2026-12-19-golden.md");
        if std::env::var("BENCH_CARD_BLESS").is_ok() {
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, &c.md).unwrap();
        }
        assert_eq!(std::fs::read_to_string(&p).unwrap(), c.md);
    }
}
