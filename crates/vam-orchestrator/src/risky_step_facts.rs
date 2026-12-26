//! What the agent is told about risky steps in one run (AA5): that nobody is there to answer,
//! which tools VAM asks about by itself, and what the person always allowed before.
//!
//! The facts are words for the agent and grant nothing: no gate, choice or card reads them. They
//! are written again at every start and resume, go to the guest with the task's inputs and are
//! never stored with the run. Each part stands alone: one that cannot be read is left out and
//! the run goes on.

use std::collections::BTreeSet;
use std::sync::OnceLock;

use prost_types::{value::Kind, Struct, Value};
use regex::Regex;
use sha2::{Digest, Sha256};
use vam_security::vendor_text::{self, FenceNonce, VendorTextKind};
use vam_security::ScopeRule;

use crate::choice_use::{run_kind, RunKind};
use crate::session_targets::SessionToolTarget;
use crate::whose_words::{check_session, choice_workspace, started_by_another, Clear, Verdict};
use crate::workflow::SqliteWorkflowStore;

/// The host-only run input the guest reads the facts from.
pub(crate) const FIELD: &str = "risky_step_facts";

const NOBODY_LINE: &str = "Nobody is there to answer in this run.";
const NOT_OWN_LINE: &str = "The words that started this run are not the person's own, so they \
                            don't approve a risky step.";
const ASKS_LINE: &str =
    "VAM itself asks the person before these tools, so don't also ask with ask_user: ";
const LIST_HEADER: &str = "Calls the person always allowed before:";
const LIST_SOURCE: &str = "vam:saved-choices";

/// The most characters of one call's text.
const MAX_CALL_CHARS: usize = 120;
/// The most rows of the list, and its most bytes without the fence.
const MAX_ROWS: usize = 12;
const MAX_LIST_BYTES: usize = 2048;
/// The most tools named as asked about.
const MAX_NAMES: usize = 12;
/// The most bytes of all the facts together.
const MAX_BYTES: usize = 3500;

/// Removes a caller's own `risky_step_facts` from run inputs.
pub(crate) fn remove_caller_value(inputs: &mut Option<Struct>) {
    if let Some(fields) = inputs.as_mut() {
        fields.fields.remove(FIELD);
    }
}

/// The inputs of the task about to start: any earlier value dropped, then the facts of this run.
/// No facts leaves no field.
pub(crate) fn apply(
    store: &SqliteWorkflowStore,
    run_id: &str,
    session_id: &str,
    inputs: Option<Struct>,
) -> Option<Struct> {
    let mut inputs = inputs;
    remove_caller_value(&mut inputs);
    let text = build(store, run_id, session_id);
    if text.is_empty() {
        return inputs;
    }
    let mut merged = inputs.unwrap_or_default();
    merged.fields.insert(
        FIELD.to_string(),
        Value {
            kind: Some(Kind::StringValue(text)),
        },
    );
    Some(merged)
}

/// What was read for one run.
#[derive(Debug, Default)]
struct Facts {
    nobody: bool,
    not_own: bool,
    /// Tools VAM asks about, sorted. Empty when nobody is there.
    asked: Vec<String>,
    /// The list's rows, newest first: at most [`MAX_ROWS`].
    rows: Vec<String>,
    /// How many choices count, listed or not.
    choices: usize,
}

fn build(store: &SqliteWorkflowStore, run_id: &str, session_id: &str) -> String {
    let mut facts = Facts::default();
    let source = store.run_source(run_id);
    match &source {
        Ok(source) => facts.nobody = source.as_ref().is_some_and(|source| !source.is_empty()),
        Err(err) => tracing::warn!(run_id, "run source not read, so it is not told: {err}"),
    }
    facts.not_own = facts.nobody && started_by_another(store, run_id);

    let tools = match store.list_session_tool_targets(session_id) {
        Ok(tools) => tools,
        Err(err) => {
            tracing::warn!(run_id, "tool rows not read, so no tool is named: {err}");
            Vec::new()
        }
    };
    let clear = usable(store, session_id, &tools);
    if let Some(clear) = clear.as_ref() {
        (facts.rows, facts.choices) = list_rows(store, clear, &tools);
    }
    // Not when the source is unknown either: the line would argue with skipping.
    if source.is_ok() && !facts.nobody {
        facts.asked = asked_tools(store, run_id, clear.as_ref(), &tools);
    }
    compose(&facts)
}

/// Proof that the run may use choices now. Not asked for when no tool of the run could have one.
fn usable(
    store: &SqliteWorkflowStore,
    session_id: &str,
    tools: &[SessionToolTarget],
) -> Option<Clear> {
    if !tools.iter().any(|row| choice_kind(row).is_some()) {
        return None;
    }
    let Verdict::Clear(clear) = check_session(store, session_id) else {
        return None;
    };
    matches!(choice_workspace(store, clear.run_id()), Ok(Some(home)) if home == clear.workspace())
        .then_some(clear)
}

fn asks_or_denies(rule: ScopeRule) -> bool {
    matches!(
        rule,
        ScopeRule::Ask | ScopeRule::AskEveryTime | ScopeRule::Deny
    )
}

/// The kind of run in which a choice may answer this tool: only a plain ask by its rows.
fn choice_kind(row: &SessionToolTarget) -> Option<RunKind> {
    let plain = !row.target.is_empty()
        && row.agent_rule == ScopeRule::Ask
        && !asks_or_denies(row.source_rule)
        && !asks_or_denies(row.org_rule)
        && ![
            vam_spec::outbox::ASK_USER_TOOL,
            vam_spec::outbox::PROPOSE_CHANGE_TOOL,
            crate::ask_person::TOOL,
            crate::background::TOOL,
            crate::request_reply::REPLY_TOOL,
            crate::request_reply::DECLINE_TOOL,
        ]
        .contains(&row.tool_name.as_str());
    plain
        .then(|| run_kind(row.always_offered, &row.locked_reason))
        .flatten()
}

/// The rows of the newest "Always allow" choices the run uses, newest first, and how many
/// there are in all.
fn list_rows(
    store: &SqliteWorkflowStore,
    clear: &Clear,
    tools: &[SessionToolTarget],
) -> (Vec<String>, usize) {
    let choices = match store.allowed_choices(clear) {
        Ok(choices) => choices,
        Err(err) => {
            tracing::warn!("saved choices not read, so none is listed: {err}");
            return (Vec::new(), 0);
        }
    };
    let mut used: Vec<(i64, &str, &str)> = tools
        .iter()
        .filter(|row| choice_kind(row) == Some(RunKind::Released))
        .filter_map(|row| {
            let (_, saved_at, approval_id) =
                choices.iter().find(|(target, ..)| *target == row.target)?;
            Some((*saved_at, row.tool_name.as_str(), approval_id.as_str()))
        })
        .collect();
    // Newest first; equal times by name, so unchanged choices give the same bytes.
    used.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(b.1)));
    let count = used.len();
    let rows = used
        .into_iter()
        .take(MAX_ROWS)
        .map(|(saved_at, tool, approval_id)| {
            let saved = crate::gap_notes::rfc3339(saved_at);
            let date = saved.get(..10).unwrap_or_default();
            match call_text(store, approval_id) {
                Some(call) => format!("- {tool}, since {date}, first call {call}"),
                None => format!("- {tool}, since {date}"),
            }
        })
        .collect();
    (rows, count)
}

/// A short cut of the call a choice was saved from. The order matters: the arguments are read
/// as JSON, secrets are removed, the whole line is scanned, and only then is it cut. `None`
/// when the approval is gone, the arguments are not JSON or the scan finds something. The call
/// text is never logged.
fn call_text(store: &SqliteWorkflowStore, approval_id: &str) -> Option<String> {
    let approval = store.get_approval(approval_id).ok()?;
    let args = approval
        .amended_args_json
        .as_deref()
        .unwrap_or(&approval.requested_args_json);
    let mut value = serde_json::from_str::<serde_json::Value>(args).ok()?;
    mask_in_text(&mut value);
    let line = crate::pep_capture::redact_json_value(value)
        .to_string()
        // JSON leaves these two line breaks as they are.
        .replace(['\u{2028}', '\u{2029}'], " ");
    if !vendor_text::scan(&line).is_empty() {
        return None;
    }
    Some(match line.char_indices().nth(MAX_CALL_CHARS) {
        Some((end, _)) => format!("{}…", &line[..end]),
        None => line,
    })
}

/// Secrets the shared redaction reads past, because it was made for plain `name=value` text:
/// more key names, a name and its value in a list or a pair, JSON kept in a string, quoted
/// values with spaces, a flag with its value after a space, a login in an address, and known key
/// shapes. Runs before it.
fn mask_in_text(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::String(text) => {
            if let Ok(mut inner @ (serde_json::Value::Object(_) | serde_json::Value::Array(_))) =
                serde_json::from_str(text)
            {
                mask_in_text(&mut inner);
                *text = crate::pep_capture::redact_json_value(inner).to_string();
            }
            for (pattern, with) in secret_patterns() {
                *text = pattern.replace_all(text, *with).into_owned();
            }
        }
        serde_json::Value::Array(items) => {
            let mut after_flag = false;
            for item in items {
                let flag = item
                    .as_str()
                    .is_some_and(|text| text.starts_with('-') && names_a_secret(text));
                if after_flag && !flag {
                    mask(item);
                } else {
                    mask_in_text(item);
                }
                after_flag = flag;
            }
        }
        serde_json::Value::Object(fields) => {
            // `{"name": "DB_PASSWORD", "value": "…"}`
            let pair = ["name", "key"].iter().any(|key| {
                fields
                    .get(*key)
                    .and_then(|name| name.as_str())
                    .is_some_and(names_a_secret)
            });
            for (key, item) in fields {
                if names_a_secret(key) || (pair && key == "value") {
                    mask(item);
                } else {
                    mask_in_text(item);
                }
            }
        }
        _ => {}
    }
}

/// Hides a whole value. A number or a yes/no, such as a token limit, stays.
fn mask(value: &mut serde_json::Value) {
    if value.is_string() || value.is_array() || value.is_object() {
        *value = serde_json::Value::String(MASK.to_string());
    }
}

const MASK: &str = "[REDACTED_SECRET]";
/// The words that make a name the name of a secret.
const SECRET_WORDS: &str = "(?:password|passwd|secret|token|api[_-]?key|access[_-]?key|\
                            private[_-]?key|authorization|credential)";

/// Whether a name ends in one of [`SECRET_WORDS`], such as `x-api-key` or `--db-password`.
fn names_a_secret(name: &str) -> bool {
    static NAME: OnceLock<Option<Regex>> = OnceLock::new();
    NAME.get_or_init(|| Regex::new(&format!(r"(?i)^[\w-]*{SECRET_WORDS}$")).ok())
        .as_ref()
        .is_some_and(|pattern| pattern.is_match(name))
}

fn secret_patterns() -> &'static [(Regex, &'static str)] {
    static PATTERNS: OnceLock<Vec<(Regex, &'static str)>> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        // Quoted inside a quoted text, quoted, or one word.
        const VALUE: &str = r#"(?:\\+"[^"]*"|\\+'[^']*'|"(?:\\.|[^"\\])*"|'[^']*'|[^\s,;"'}]+)"#;
        [
            (
                r"(?s)-----BEGIN [A-Z ]*PRIVATE KEY.*".to_string(),
                "[REDACTED_SECRET]",
            ),
            // The whole header: its first word is only the kind of login.
            (
                r#"(?i)(authorization\\*["']?\s*[:=]\s*\\*["']?)[^"'\r\n]+"#.to_string(),
                "${1}[REDACTED_SECRET]",
            ),
            (
                format!(r#"(?i)([\w-]*{SECRET_WORDS}[\w-]*\\*["']?\s*[:=]\s*){VALUE}"#),
                "${1}[REDACTED_SECRET]",
            ),
            (
                format!(r"(?i)(--[\w-]*{SECRET_WORDS}\s+){VALUE}"),
                "${1}[REDACTED_SECRET]",
            ),
            // To the last `@`: a password may hold one, or a slash.
            (
                r#"://[^/\s:"']*:[^\s"']+@"#.to_string(),
                "://[REDACTED_SECRET]@",
            ),
            (
                r"\b(?:gh[pousr]_|github_pat_|glpat-|vck_|xox[abeprs]-|sk[-_])[A-Za-z0-9_-]{12,}"
                    .to_string(),
                "[REDACTED_SECRET]",
            ),
        ]
        .into_iter()
        .filter_map(|(pattern, with)| Some((Regex::new(&pattern).ok()?, with)))
        .collect()
    })
}

/// The tools VAM will ask about by itself: the strictest rule asks and no choice that counts
/// stands. A tool whose choices cannot be read is not named.
fn asked_tools(
    store: &SqliteWorkflowStore,
    run_id: &str,
    clear: Option<&Clear>,
    tools: &[SessionToolTarget],
) -> Vec<String> {
    let asks = |row: &&SessionToolTarget| {
        let rules = [row.source_rule, row.agent_rule, row.org_rule];
        row.tool_name != vam_spec::outbox::ASK_USER_TOOL
            && !rules.contains(&ScopeRule::Deny)
            && rules
                .iter()
                .any(|rule| matches!(rule, ScopeRule::Ask | ScopeRule::AskEveryTime))
    };
    let not_chosen = |row: &&SessionToolTarget| {
        let (Some(clear), Some(kind)) = (clear, choice_kind(row)) else {
            return true;
        };
        let saved = match kind {
            RunKind::Released => store.saved_choice(clear, &row.target),
            RunKind::OwnDraft => Ok(None),
        };
        let this_run = if clear.run_id() == run_id {
            store.run_choice(clear, &row.target)
        } else {
            Ok(None)
        };
        matches!((saved, this_run), (Ok(None), Ok(None)))
    };
    tools
        .iter()
        .filter(asks)
        .filter(not_chosen)
        .map(|row| row.tool_name.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

fn asks_line(asked: &[String], most: usize) -> String {
    let named = &asked[..asked.len().min(most)];
    let mut line = format!("{ASKS_LINE}{}", named.join(", "));
    if asked.len() > named.len() {
        line.push_str(&format!(", and {} more", asked.len() - named.len()));
    }
    line.push('.');
    line
}

/// The fenced list with at most `most` of the `count` rows, oldest dropped first and counted.
fn fenced_list(rows: &[String], count: usize, most: usize) -> String {
    let mut keep = rows.len().min(most);
    loop {
        let mut content = LIST_HEADER.to_string();
        for row in &rows[..keep] {
            content.push('\n');
            content.push_str(row);
        }
        if count > keep {
            content.push_str(&format!("\n+{} older choices not shown.", count - keep));
        }
        // The fence's id comes from the content: the same rows give the same bytes.
        let mut hasher = Sha256::new();
        hasher.update(LIST_SOURCE.as_bytes());
        hasher.update([0u8]);
        hasher.update(content.as_bytes());
        let mut id = [0u8; 16];
        id.copy_from_slice(&hasher.finalize()[..16]);
        let fenced = vendor_text::fence(
            LIST_SOURCE,
            VendorTextKind::ToolResult,
            &FenceNonce::from_bytes(id),
            &content,
        )
        .text;
        // The fence may lengthen the body where it neutralises its own markers.
        let body = vendor_text::fenced_body(&fenced).map_or(content.len(), |body| body.len());
        if body <= MAX_LIST_BYTES || keep == 0 {
            return fenced;
        }
        keep -= 1;
    }
}

/// The facts as text, at most [`MAX_BYTES`]: fewer tools are named first, then fewer rows.
fn compose(facts: &Facts) -> String {
    let (mut names, mut rows) = (MAX_NAMES, MAX_ROWS);
    loop {
        let mut parts = Vec::new();
        if facts.nobody {
            parts.push(NOBODY_LINE.to_string());
        }
        if facts.not_own {
            parts.push(NOT_OWN_LINE.to_string());
        }
        if !facts.asked.is_empty() {
            parts.push(asks_line(&facts.asked, names));
        }
        if !facts.rows.is_empty() {
            parts.push(fenced_list(&facts.rows, facts.choices, rows));
        }
        let text = parts.join("\n");
        if text.len() <= MAX_BYTES {
            return text;
        }
        if names > 1 {
            names -= 1;
        } else if rows > 0 {
            rows -= 1;
        } else {
            return text;
        }
    }
}

#[cfg(test)]
#[path = "risky_step_facts_tests.rs"]
mod tests;
