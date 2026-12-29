//! The `memory` tool, guest side (memory lane M1). One read-only tool; its `run`
//! kind is tool results that a clearing pass took out of view. The originals live
//! in [`CopyStore`], in the VM only, for the task the VM holds. A new run, a resume
//! after a crash or park, and a compaction all start with an empty store; then the
//! call is forwarded and vamd answers it from the thread log (run recall, RC1),
//! unless the harness lever `context.recallFromLog` is off.
//! Host side (catalog entry, receipt, the log read) is vamd's.

use serde_json::Value;
use vam_spec::v1::{SideEffectClass, ToolSpec};

/// The tool name vamd advertises (duplicated in the host crate, as other tools).
pub const TOOL_NAME: &str = "memory";
/// Bytes of one `open` page.
pub const PAGE_BYTES: usize = 16 * 1024;
/// Snippet length of a `query` result, in chars.
pub const SNIPPET_CHARS: usize = 200;
const MAX_QUERY_CHARS: usize = 500;
const DEFAULT_LIMIT: usize = 5;
const MAX_LIMIT: usize = 10;

/// A kind of memory the host offers this run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Run,
    Agents,
    Personal,
    Space,
    /// HP-R22: the person's pages in this Space, answered by vamd.
    Pages,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Run => "run",
            Kind::Agents => "agents",
            Kind::Personal => "personal",
            Kind::Space => "space",
            Kind::Pages => "pages",
        }
    }

    /// Kinds vamd answers by a host call (everything but `run`).
    pub fn is_host(self) -> bool {
        self != Kind::Run
    }

    fn from_word(word: &str) -> Option<Kind> {
        match word {
            "run" => Some(Kind::Run),
            "agents" => Some(Kind::Agents),
            "personal" => Some(Kind::Personal),
            "space" => Some(Kind::Space),
            "pages" => Some(Kind::Pages),
            _ => None,
        }
    }
}

/// Kinds from the advertised catalog entry's `entrypoint` (`memory:run` or
/// `memory:run,agents`). An empty or unknown value means `run`.
pub fn kinds_from_entrypoint(entrypoint: &str) -> Vec<Kind> {
    let list = entrypoint.strip_prefix("memory:").unwrap_or("");
    let mut kinds: Vec<Kind> = Vec::new();
    for word in list.split(',') {
        let Some(kind) = Kind::from_word(word.trim()) else {
            continue;
        };
        if !kinds.contains(&kind) {
            kinds.push(kind);
        }
    }
    if kinds.is_empty() {
        kinds.push(Kind::Run);
    }
    kinds
}

/// Run input vamd writes: the kinds this run may use (`run` or `run,agents`).
pub const KINDS_INPUT: &str = "memory_kinds";

/// Kinds from the `memory_kinds` run input. `run` is always offered; the others
/// only when the value names them, in the fixed order run, agents, personal,
/// space; unknown words are ignored (MD-R1, MS-R2). Absent or unreadable means `run`.
pub fn kinds_from_inputs(inputs: Option<&prost_types::Struct>) -> Vec<Kind> {
    let text = inputs
        .and_then(|s| s.fields.get(KINDS_INPUT))
        .and_then(|v| match &v.kind {
            Some(prost_types::value::Kind::StringValue(s)) => Some(s.as_str()),
            _ => None,
        })
        .unwrap_or("");
    let mut kinds = vec![Kind::Run];
    for kind in [Kind::Agents, Kind::Personal, Kind::Space, Kind::Pages] {
        if text.split(',').any(|w| w.trim() == kind.as_str()) {
            kinds.push(kind);
        }
    }
    kinds
}

/// Run recall (RC1) for the current task: the harness lever `context.recallFromLog`, set at each
/// task start (a warm VM can serve another run). On unless a task turned it off.
static RECALL_FROM_LOG: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Remember the task's `context.recallFromLog` lever (RC-R12).
pub fn set_recall_from_log(on: bool) {
    RECALL_FROM_LOG.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Whether the current task forwards run-kind misses to vamd (RC-R1, RC-R4, RC-R12).
pub fn recall_from_log() -> bool {
    RECALL_FROM_LOG.load(std::sync::atomic::Ordering::Relaxed)
}

/// The kinds the host offers the current task. Set at each task start (a warm VM can serve another run).
static TASK_KINDS: std::sync::RwLock<Vec<Kind>> = std::sync::RwLock::new(Vec::new());

/// Remember the task's offered kinds from its run inputs.
pub fn set_task_kinds(kinds: Vec<Kind>) {
    if let Ok(mut slot) = TASK_KINDS.write() {
        *slot = kinds;
    }
}

/// The kinds offered for an advertised list: none unless `memory` is in it.
/// The list carries names only; the kinds come from the run input.
pub fn offered_kinds(advertised: &[String]) -> Vec<Kind> {
    if !advertised.iter().any(|name| name == TOOL_NAME) {
        return Vec::new();
    }
    let kinds = TASK_KINDS.read().map(|k| k.clone()).unwrap_or_default();
    if kinds.is_empty() {
        vec![Kind::Run]
    } else {
        kinds
    }
}

/// The kinds an offered `memory` tool spec carries (its `kind` enum); empty
/// when `tools` has no `memory`.
pub fn kinds_in_tools(tools: &[ToolSpec]) -> Vec<Kind> {
    let Some(spec) = tools.iter().find(|t| t.name == TOOL_NAME) else {
        return Vec::new();
    };
    let schema: Value = serde_json::from_str(&spec.input_schema_json).unwrap_or(Value::Null);
    let kinds: Vec<Kind> = schema["properties"]["kind"]["enum"]
        .as_array()
        .map(|names| {
            names
                .iter()
                .filter_map(|n| n.as_str().and_then(Kind::from_word))
                .collect()
        })
        .unwrap_or_default();
    kinds
}

/// The tool spec for the offered kinds (empty `kinds` gives no spec).
pub fn tool_spec(kinds: &[Kind]) -> Option<ToolSpec> {
    if kinds.is_empty() {
        return None;
    }
    let names: Vec<&str> = kinds.iter().map(|k| k.as_str()).collect();
    let schema = serde_json::json!({
        "type": "object",
        "properties": {
            "kind": {"type": "string", "enum": names},
            "query": {"type": "string", "minLength": 1, "maxLength": MAX_QUERY_CHARS},
            "open": {"type": "string", "description": "A call id from a [Cleared ...] line"},
            "offset": {"type": "integer", "minimum": 0, "description": "Byte offset, with open"},
            "limit": {"type": "integer", "minimum": 1, "maximum": MAX_LIMIT, "description": "With query, default 5"}
        },
        "required": ["kind"]
    });
    Some(ToolSpec {
        name: TOOL_NAME.to_string(),
        description: description_for(kinds),
        input_schema_json: schema.to_string(),
        side_effect: SideEffectClass::ReadOnly as i32,
        ..Default::default()
    })
}

fn description_for(kinds: &[Kind]) -> String {
    description_with(kinds, recall_from_log())
}

fn description_with(kinds: &[Kind], recall: bool) -> String {
    let mut text = String::from(if recall {
        "Look up what VAM knows beyond this view. kind run: tool results of this conversation that were cleared from view, also from before a summary or a restart; pass query to search them or open (a call id) to read one."
    } else {
        "Look up what VAM knows beyond this view. kind run: tool results of this task that were cleared from view; pass query to search them or open (a call id) to read one."
    });
    if kinds.contains(&Kind::Agents) {
        text.push_str(
            " kind agents: find an agent of the organisation by what it does; pass query (required).",
        );
    }
    if kinds.contains(&Kind::Personal) {
        text.push_str(
            " kind personal: what this person told you before, and what they shared with all their agents; pass query (required).",
        );
    }
    if kinds.contains(&Kind::Space) {
        text.push_str(
            " kind space: what people in this Space told any agent here, readable by everyone in the Space; pass query (required).",
        );
    }
    if kinds.contains(&Kind::Pages) {
        text.push_str(
            " kind pages: the person's pages in this Space, newest first; pass query to filter by title, or no query to list them.",
        );
    }
    text.push_str(" Read-only.");
    text
}

struct Copy {
    call_id: String,
    tool: String,
    text: String,
}

/// Originals of the results cleared in this task since the last compaction,
/// oldest first. Never written anywhere; a new store is empty.
#[derive(Default)]
pub struct CopyStore {
    copies: Vec<Copy>,
}

impl CopyStore {
    pub fn keep(&mut self, call_id: &str, tool: &str, text: &str) {
        self.copies.retain(|c| c.call_id != call_id);
        self.copies.push(Copy {
            call_id: call_id.to_string(),
            tool: tool.to_string(),
            text: text.to_string(),
        });
    }

    /// Compaction summarized everything before it.
    pub fn clear(&mut self) {
        self.copies.clear();
    }

    pub fn is_empty(&self) -> bool {
        self.copies.is_empty()
    }
}

/// A checked call.
#[derive(Debug, PartialEq, Eq)]
pub enum Request {
    Open {
        call_id: String,
        offset: usize,
    },
    Query {
        query: String,
        limit: usize,
    },
    /// `kind: agents`, `personal` or `space`, forwarded to the host after the
    /// checks (MD-R9, MD-R10, MS-R2).
    Host {
        kind: Kind,
        query: String,
        limit: usize,
    },
}

/// The host tool call for an agents request: adapter `memory`, args as vamd reads them.
pub fn agents_args(query: &str, limit: usize) -> Value {
    serde_json::json!({"kind": "agents", "query": query, "limit": limit})
}

/// [`agents_args`] as the proto struct a host tool call carries.
pub fn agents_struct(query: &str, limit: usize) -> prost_types::Struct {
    use prost_types::{value::Kind as K, Value as V};
    let mut fields = std::collections::BTreeMap::new();
    fields.insert(
        "kind".to_string(),
        V {
            kind: Some(K::StringValue("agents".into())),
        },
    );
    fields.insert(
        "query".to_string(),
        V {
            kind: Some(K::StringValue(query.into())),
        },
    );
    fields.insert(
        "limit".to_string(),
        V {
            kind: Some(K::NumberValue(limit as f64)),
        },
    );
    prost_types::Struct { fields }
}

/// Seconds the host call for `kind: agents` may take before it counts as failed.
pub const AGENTS_TIMEOUT_SECS: u64 = 20;

/// The `memory_unavailable:` text for a kind (MS-R5).
pub fn unavailable_text(kind: Kind) -> &'static str {
    match kind {
        Kind::Personal => "memory_unavailable: personal memory is not available right now; carry on without it and ask the person if you need the detail",
        Kind::Space => "memory_unavailable: Space memory is not available right now; carry on without it",
        Kind::Run => RUN_UNAVAILABLE,
        Kind::Pages => "memory_unavailable: the page list is not available right now; carry on without it",
        _ => "memory_unavailable: agent search is not available right now; try again later",
    }
}

/// The text the model sees for the host's outcome of a forwarded call.
/// `Err` is any failure (transport, host error, timeout): the answer is
/// `memory_unavailable:` for the kind and nothing else is said (MD-R10, MS-R5).
/// A host answer with a `memory_` error prefix passes through; any other text is
/// fenced as data with source `vam:memory:<kind>`, as MCP results are (AR-0.6,
/// MD-R9, MS-R17).
pub fn host_answer(kind: Kind, host: Result<String, String>) -> String {
    match host {
        Err(_) => unavailable_text(kind).to_string(),
        Ok(text) if text.starts_with("memory_") => text,
        Ok(text) => {
            vam_security::vendor_text::fence(
                &format!("vam:memory:{}", kind.as_str()),
                vam_security::vendor_text::VendorTextKind::ToolResult,
                &fence_nonce(),
                &text,
            )
            .text
        }
    }
}

/// [`host_answer`] for `kind: agents`.
pub fn agents_answer(host: Result<String, String>) -> String {
    host_answer(Kind::Agents, host)
}

pub(crate) fn fence_nonce() -> vam_security::vendor_text::FenceNonce {
    // std's hasher keys are random per instance; two of them give 16 bytes.
    use std::hash::{BuildHasher, Hasher};
    let mut bytes = [0u8; 16];
    for chunk in bytes.chunks_mut(8) {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u128(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0),
        );
        chunk.copy_from_slice(&h.finish().to_le_bytes());
    }
    vam_security::vendor_text::FenceNonce::from_bytes(bytes)
}

fn bad(why: &str) -> String {
    format!("memory_bad_request: {why}")
}

fn int_arg(args: &Value, key: &str, min: i64, max: i64) -> Result<Option<usize>, String> {
    let Some(v) = args.get(key) else {
        return Ok(None);
    };
    let n = v
        .as_i64()
        .or_else(|| v.as_f64().filter(|f| f.fract() == 0.0).map(|f| f as i64))
        .ok_or_else(|| bad(&format!("{key} must be an integer")))?;
    if n < min || n > max {
        return Err(bad(&format!("{key} must be {min} to {max}")));
    }
    Ok(Some(n as usize))
}

/// Checks the arguments in the VM, before any host call (MC-R10, MC-R15).
/// `offered` are the kinds this run may use.
pub fn check_args(args: &Value, offered: &[Kind]) -> Result<Request, String> {
    let kind = match args
        .get("kind")
        .and_then(Value::as_str)
        .and_then(Kind::from_word)
    {
        Some(kind) => kind,
        None => {
            let names: Vec<&str> = offered.iter().map(|k| k.as_str()).collect();
            return Err(bad(&format!("kind must be {}", names.join(", "))));
        }
    };
    let query = match args.get("query") {
        None => None,
        Some(Value::String(q)) => {
            let n = q.chars().count();
            if n == 0 || n > MAX_QUERY_CHARS {
                return Err(bad("query must be 1 to 500 chars"));
            }
            Some(q.clone())
        }
        Some(_) => return Err(bad("query must be a string")),
    };
    let open = match args.get("open") {
        None => None,
        Some(Value::String(id)) if !id.is_empty() => Some(id.clone()),
        Some(_) => return Err(bad("open must be a call id")),
    };
    // HP-R22: `pages` may list with no query.
    let list_pages = kind == Kind::Pages && query.is_none() && open.is_none();
    if query.is_some() == open.is_some() && !list_pages {
        return Err(bad("give exactly one of query and open"));
    }
    let offset = int_arg(args, "offset", 0, i64::MAX)?;
    let limit = int_arg(args, "limit", 1, MAX_LIMIT as i64)?;
    if open.is_some() && kind.is_host() {
        return Err(bad("open is for kind run"));
    }
    if offset.is_some() && open.is_none() {
        return Err(bad("offset is only for open"));
    }
    if limit.is_some() && open.is_some() {
        return Err(bad("limit is only for query"));
    }
    if !offered.contains(&kind) {
        return Err(format!(
            "memory_kind_unavailable: kind {} is not available to this run",
            kind.as_str()
        ));
    }
    Ok(match (open, query) {
        (Some(call_id), _) => Request::Open {
            call_id,
            offset: offset.unwrap_or(0),
        },
        (_, Some(query)) if kind.is_host() => Request::Host {
            kind,
            query,
            limit: limit.unwrap_or(DEFAULT_LIMIT),
        },
        (_, Some(query)) => Request::Query {
            query,
            limit: limit.unwrap_or(DEFAULT_LIMIT),
        },
        (None, None) => Request::Host {
            kind,
            query: String::new(),
            limit: limit.unwrap_or(DEFAULT_LIMIT),
        },
    })
}

/// The run kind's `memory_unavailable:` text (RC-R10, RC-R11): never the agents text.
pub const RUN_UNAVAILABLE: &str = "memory_unavailable: the conversation log could not be read right now; re-run the tool to get the result again";
/// ET-R5: an empty run search says what it covered. A literal, so the key order is fixed.
const EMPTY_SEARCH: &str =
    r#"{"results":[],"note":"Covers this conversation only, not other threads."}"#;

/// RC-R1, RC-R4: whether a checked run-kind call needs vamd, with recall on. An `open` the VM has
/// no copy of does; a `query` does when the VM's copies give fewer than `limit` results.
pub fn wants_host(store: &CopyStore, request: &Request) -> bool {
    wants_host_with(store, request, recall_from_log())
}

fn wants_host_with(store: &CopyStore, request: &Request, recall: bool) -> bool {
    if !recall {
        return false;
    }
    match request {
        Request::Open { call_id, .. } => !store.copies.iter().any(|c| &c.call_id == call_id),
        Request::Query { query, limit } => local_matches(store, query, *limit).len() < *limit,
        Request::Host { .. } => false,
    }
}

/// The text the model sees for a run-kind call vamd answered (RC-R1, RC-R4, RC-R10, RC-R11,
/// RC-R14). `memory_not_found:` and `memory_bad_request:` pass through; any other refusal or a
/// failure is the run kind's own unavailable text. An opened page is fenced as data; a query's
/// results follow the VM's own, repeats by call id dropped, at most `limit`, and the list is
/// fenced when vamd added to it. A query with no hit in the VM or in vamd's readable list is
/// `EMPTY_SEARCH`.
pub fn recall_answer(store: &CopyStore, request: &Request, host: Result<String, String>) -> String {
    let text = match host {
        Err(_) => return RUN_UNAVAILABLE.to_string(),
        Ok(text) => text,
    };
    if text.starts_with("memory_") {
        if text.starts_with("memory_not_found:") || text.starts_with("memory_bad_request:") {
            return text;
        }
        return RUN_UNAVAILABLE.to_string();
    }
    match request {
        Request::Query { query, limit } => {
            let mut results = local_matches(store, query, *limit);
            let listed: Option<Vec<Value>> = serde_json::from_str::<Value>(&text)
                .ok()
                .and_then(|v| v.get("results").and_then(Value::as_array).cloned());
            // vamd answered with a readable empty list and the VM had no hit. Lever on:
            // only `wants_host` leads here. An unreadable answer keeps today's bytes.
            if results.is_empty() && listed.as_ref().is_some_and(Vec::is_empty) {
                return EMPTY_SEARCH.to_string();
            }
            let mut added = false;
            for item in listed.unwrap_or_default() {
                if results.len() >= *limit {
                    break;
                }
                let call = item.get("call").and_then(Value::as_str).unwrap_or_default();
                if call.is_empty()
                    || results
                        .iter()
                        .any(|r| r.get("call").and_then(Value::as_str) == Some(call))
                {
                    continue;
                }
                results.push(item);
                added = true;
            }
            let list = serde_json::json!({ "results": results }).to_string();
            if added {
                host_answer(Kind::Run, Ok(list))
            } else {
                list
            }
        }
        _ => host_answer(Kind::Run, Ok(text)),
    }
}

fn floor_boundary(text: &str, mut i: usize) -> usize {
    while i > 0 && !text.is_char_boundary(i) {
        i -= 1;
    }
    i
}

fn ceil_boundary(text: &str, mut i: usize) -> usize {
    while i < text.len() && !text.is_char_boundary(i) {
        i += 1;
    }
    i
}

/// Answers a checked `kind: run` call from the store.
pub fn run(store: &CopyStore, request: &Request) -> String {
    match request {
        // Never answered here: the caller forwards it to the host.
        Request::Host { kind, .. } => host_answer(*kind, Err("forwarded by the caller".into())),
        Request::Open { call_id, offset } => open(store, call_id, *offset),
        Request::Query { query, limit } => query_results(store, query, *limit),
    }
}

fn open(store: &CopyStore, call_id: &str, offset: usize) -> String {
    let Some(copy) = store.copies.iter().find(|c| c.call_id == call_id) else {
        return format!(
            "memory_not_found: no cleared result for call {call_id} in this task; re-run the tool to get it again"
        );
    };
    let text = copy.text.as_str();
    if offset > 0 && offset >= text.len() {
        return bad(&format!(
            "offset {offset} is past the end ({} bytes)",
            text.len()
        ));
    }
    let start = ceil_boundary(text, offset);
    let end = if text.len() - start <= PAGE_BYTES {
        text.len()
    } else {
        floor_boundary(text, start + PAGE_BYTES)
    };
    let mut out = text[start..end].to_string();
    if end < text.len() {
        out.push_str(&format!("\n[more: offset {end}]"));
    }
    out
}

fn snippet(text: &str, words: &[String]) -> String {
    let lower = text.to_lowercase();
    // Lowercasing may change byte lengths for some scripts; search the original
    // when it does not.
    let hit = if lower.len() == text.len() {
        words.iter().filter_map(|w| lower.find(w.as_str())).min()
    } else {
        None
    }
    .unwrap_or(0);
    let from = floor_boundary(text, hit.saturating_sub(40));
    text[from..]
        .chars()
        .take(SNIPPET_CHARS)
        .collect::<String>()
        .replace(['\n', '\r'], " ")
}

/// The VM copies matching every query word (case ignored), newest first, at most `limit`.
fn local_matches(store: &CopyStore, query: &str, limit: usize) -> Vec<Value> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    store
        .copies
        .iter()
        .rev()
        .filter(|c| {
            let tool = c.tool.to_lowercase();
            let text = c.text.to_lowercase();
            words
                .iter()
                .all(|w| tool.contains(w.as_str()) || text.contains(w.as_str()))
        })
        .take(limit)
        .map(|c| {
            serde_json::json!({
                "call": c.call_id,
                "tool": c.tool,
                "bytes": c.text.len(),
                "snippet": snippet(&c.text, &words),
            })
        })
        .collect()
}

fn query_results(store: &CopyStore, query: &str, limit: usize) -> String {
    serde_json::json!({ "results": local_matches(store, query, limit) }).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn store_with(items: &[(&str, &str, &str)]) -> CopyStore {
        let mut s = CopyStore::default();
        for (id, tool, text) in items {
            s.keep(id, tool, text);
        }
        s
    }

    fn check(args: Value) -> Result<Request, String> {
        check_args(&args, &[Kind::Run])
    }

    #[test]
    fn open_returns_16_kb_pages_with_a_more_line() {
        let text = "a".repeat(PAGE_BYTES * 2 + 100);
        let s = store_with(&[("c1", "grep", &text)]);
        let first = run(&s, &check(json!({"kind":"run","open":"c1"})).unwrap());
        assert_eq!(
            first,
            format!("{}\n[more: offset {PAGE_BYTES}]", "a".repeat(PAGE_BYTES))
        );
        let last = run(
            &s,
            &check(json!({"kind":"run","open":"c1","offset": PAGE_BYTES * 2})).unwrap(),
        );
        assert_eq!(last, "a".repeat(100), "the last page has no more line");
        // A page never splits a character.
        let wide = "é".repeat(PAGE_BYTES);
        let s = store_with(&[("c2", "read_file", &wide)]);
        let page = run(&s, &check(json!({"kind":"run","open":"c2"})).unwrap());
        let (body, more) = page.rsplit_once("\n[more: offset ").unwrap();
        assert!(body.len() <= PAGE_BYTES);
        assert_eq!(
            more.trim_end_matches(']').parse::<usize>().unwrap(),
            body.len()
        );
    }

    #[test]
    fn run_query_lists_cleared_results_with_short_snippets() {
        let long = format!("{} Needle {}", "x".repeat(500), "y".repeat(500));
        let s = store_with(&[
            ("c1", "grep", "alpha beta"),
            ("c2", "read_file", &long),
            ("c3", "grep", "alpha needle again"),
        ]);
        let out: Value = serde_json::from_str(&run(
            &s,
            &check(json!({"kind":"run","query":"NEEDLE"})).unwrap(),
        ))
        .unwrap();
        let rows = out["results"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["call"], "c3", "newest first");
        assert_eq!(rows[1]["call"], "c2");
        assert_eq!(rows[1]["tool"], "read_file");
        assert_eq!(rows[1]["bytes"], long.len());
        let snip = rows[1]["snippet"].as_str().unwrap();
        assert!(snip.chars().count() <= SNIPPET_CHARS);
        assert!(snip.contains("Needle"));
        // Every word must match, the tool name counts, and limit caps.
        let both: Value = serde_json::from_str(&run(
            &s,
            &check(json!({"kind":"run","query":"grep alpha","limit":1})).unwrap(),
        ))
        .unwrap();
        assert_eq!(both["results"].as_array().unwrap().len(), 1);
        assert_eq!(both["results"][0]["call"], "c3");
        let none = run(&s, &check(json!({"kind":"run","query":"zebra"})).unwrap());
        assert_eq!(none, r#"{"results":[]}"#);
    }

    #[test]
    fn unknown_call_is_not_found() {
        let s = store_with(&[("c1", "grep", "text")]);
        let out = run(&s, &check(json!({"kind":"run","open":"nope"})).unwrap());
        assert!(out.starts_with("memory_not_found:"), "{out}");
        assert!(out.contains("re-run the tool"));
        let mut s = s;
        s.clear();
        let out = run(&s, &check(json!({"kind":"run","open":"c1"})).unwrap());
        assert!(
            out.starts_with("memory_not_found:"),
            "after compaction: {out}"
        );
    }

    #[test]
    fn bad_arguments_are_refused() {
        for args in [
            json!({"kind":"all","query":"x"}),
            json!({"query":"x"}),
            json!({"kind":"run"}),
            json!({"kind":"run","query":"x","open":"c1"}),
            json!({"kind":"agents","open":"c1"}),
            json!({"kind":"run","query":"x","offset":0}),
            json!({"kind":"run","open":"c1","limit":3}),
            json!({"kind":"run","query":""}),
            json!({"kind":"run","query":"x".repeat(501)}),
            json!({"kind":"run","query":"x","limit":0}),
            json!({"kind":"run","query":"x","limit":11}),
            json!({"kind":"run","query":"x","limit":2.5}),
            json!({"kind":"run","open":"c1","offset":-1}),
            json!({"kind":"run","open":7}),
        ] {
            let err = check(args.clone()).expect_err(&args.to_string());
            assert!(err.starts_with("memory_bad_request:"), "{args}: {err}");
        }
        // Offset past the end reads nothing.
        let s = store_with(&[("c1", "grep", "short")]);
        let out = run(
            &s,
            &check(json!({"kind":"run","open":"c1","offset":99})).unwrap(),
        );
        assert!(out.starts_with("memory_bad_request:"), "{out}");
        // Edges are accepted.
        assert!(check(json!({"kind":"run","query":"x".repeat(500),"limit":10})).is_ok());
        assert_eq!(
            check(json!({"kind":"run","query":"x"})).unwrap(),
            Request::Query {
                query: "x".into(),
                limit: 5
            }
        );
    }

    #[test]
    fn copies_do_not_survive_a_restore() {
        // A restored or follow-up task builds a new loop, hence a new store.
        let mut before = CopyStore::default();
        before.keep("c1", "grep", "text");
        let after = CopyStore::default();
        assert!(after.is_empty());
        let out = run(&after, &check(json!({"kind":"run","open":"c1"})).unwrap());
        assert!(out.starts_with("memory_not_found:"), "{out}");
    }

    #[test]
    fn an_unoffered_kind_is_unavailable() {
        let err = check(json!({"kind":"agents","query":"billing"})).unwrap_err();
        assert!(err.starts_with("memory_kind_unavailable:"), "{err}");
        assert!(check_args(
            &json!({"kind":"agents","query":"billing"}),
            &[Kind::Run, Kind::Agents]
        )
        .is_ok());
    }

    #[test]
    fn the_kinds_follow_the_advertised_entrypoint() {
        assert_eq!(kinds_from_entrypoint("memory:run"), vec![Kind::Run]);
        assert_eq!(
            kinds_from_entrypoint("memory:run,agents"),
            vec![Kind::Run, Kind::Agents]
        );
        assert_eq!(kinds_from_entrypoint(""), vec![Kind::Run]);
        assert_eq!(kinds_from_entrypoint("memory:nonsense"), vec![Kind::Run]);
        let spec = tool_spec(&[Kind::Run]).unwrap();
        assert_eq!(kinds_in_tools(&[spec]), vec![Kind::Run]);
        assert!(tool_spec(&[]).is_none());
    }

    #[test]
    fn host_failure_is_unavailable_and_run_kind_still_works() {
        let out = agents_answer(Err("vsock closed".into()));
        assert!(out.starts_with("memory_unavailable:"), "{out}");
        assert!(!out.contains("vsock"), "no internals leak: {out}");
        // A timeout reads the same, and the run kind is untouched.
        let s = store_with(&[("c1", "grep", "alpha")]);
        let run_out = run(&s, &check(json!({"kind":"run","query":"alpha"})).unwrap());
        assert!(run_out.contains("\"call\":\"c1\""), "{run_out}");
        // A host memory_ error passes through unfenced; success is fenced.
        let pass = agents_answer(Ok("memory_kind_unavailable: no".into()));
        assert_eq!(pass, "memory_kind_unavailable: no");
        let ok = agents_answer(Ok(r#"{"agents":[],"more":false}"#.into()));
        assert!(ok.starts_with("<<<VAM-UNTRUSTED-DATA v1 id="), "{ok}");
    }

    #[test]
    fn agents_requests_are_checked_in_the_vm_and_forwarded_as_adapter_args() {
        let both = [Kind::Run, Kind::Agents];
        let req = check_args(&json!({"kind":"agents","query":"billing","limit":3}), &both).unwrap();
        assert_eq!(
            req,
            Request::Host {
                kind: Kind::Agents,
                query: "billing".into(),
                limit: 3
            }
        );
        let st = agents_struct("billing", 3);
        assert_eq!(st.fields.len(), 3);
        assert_eq!(
            agents_args("billing", 3),
            json!({"kind":"agents","query":"billing","limit":3})
        );
        // query is required for agents; bad shapes are refused before any host call.
        for args in [
            json!({"kind":"agents"}),
            json!({"kind":"agents","query":""}),
            json!({"kind":"agents","query":"x","offset":0}),
            json!({"kind":"agents","query":"x","limit":11}),
        ] {
            let err = check_args(&args, &both).unwrap_err();
            assert!(err.starts_with("memory_bad_request:"), "{args}: {err}");
        }
    }

    #[test]
    fn personal_and_space_come_from_the_run_input() {
        let with = |v: &str| {
            let mut s = prost_types::Struct::default();
            s.fields.insert(
                KINDS_INPUT.into(),
                prost_types::Value {
                    kind: Some(prost_types::value::Kind::StringValue(v.into())),
                },
            );
            kinds_from_inputs(Some(&s))
        };
        assert_eq!(
            with("run,agents,personal,space"),
            vec![Kind::Run, Kind::Agents, Kind::Personal, Kind::Space]
        );
        assert_eq!(with("run,space,future"), vec![Kind::Run, Kind::Space]);
        assert_eq!(with("run,personalx"), vec![Kind::Run]);
        let spec = tool_spec(&[Kind::Run, Kind::Personal, Kind::Space]).unwrap();
        assert_eq!(
            kinds_in_tools(std::slice::from_ref(&spec)),
            vec![Kind::Run, Kind::Personal, Kind::Space]
        );
        assert!(spec.description.contains("kind personal"));
        assert!(spec.description.contains("kind space"));
        assert!(!tool_spec(&[Kind::Run])
            .unwrap()
            .description
            .contains("personal"));
        assert_eq!(
            kinds_from_entrypoint("memory:run,personal,bogus"),
            vec![Kind::Run, Kind::Personal]
        );
    }

    #[test]
    fn the_personal_description_names_shared_facts() {
        let text = description_with(&[Kind::Run, Kind::Personal], false);
        assert!(text.contains(
            " kind personal: what this person told you before, and what they shared with all their agents; pass query (required)."
        ));
        assert!(!description_with(&[Kind::Run, Kind::Space], false).contains("shared with all"));
    }

    #[test]
    fn open_with_personal_or_space_is_a_bad_request() {
        let all = [Kind::Run, Kind::Agents, Kind::Personal, Kind::Space];
        for kind in ["personal", "space"] {
            for args in [
                json!({"kind":kind,"open":"c1"}),
                json!({"kind":kind,"query":"x","offset":0}),
                json!({"kind":kind}),
                json!({"kind":kind,"query":""}),
            ] {
                let err = check_args(&args, &all).unwrap_err();
                assert!(err.starts_with("memory_bad_request:"), "{args}: {err}");
            }
            let req = check_args(&json!({"kind":kind,"query":"German"}), &all).unwrap();
            assert!(matches!(req, Request::Host { query, limit: 5, .. } if query == "German"));
        }
        // Not offered: unavailable, not a bad request.
        let err = check_args(&json!({"kind":"personal","query":"x"}), &[Kind::Run]).unwrap_err();
        assert!(err.starts_with("memory_kind_unavailable:"), "{err}");
    }

    #[test]
    fn personal_and_space_answers_are_fenced() {
        for (kind, source) in [
            (Kind::Personal, "source=vam:memory:personal kind=result"),
            (Kind::Space, "source=vam:memory:space kind=result"),
        ] {
            let ok = host_answer(kind, Ok(r#"{"facts":[],"more":false}"#.into()));
            assert!(ok.starts_with("<<<VAM-UNTRUSTED-DATA v1 id="), "{ok}");
            assert!(ok.contains(source), "{ok}");
            let err = host_answer(kind, Ok("memory_scope_refused: no".into()));
            assert_eq!(err, "memory_scope_refused: no");
        }
    }

    #[test]
    fn per_kind_unavailable_texts() {
        for kind in [Kind::Agents, Kind::Personal, Kind::Space] {
            let out = host_answer(kind, Err("timed out".into()));
            assert_eq!(out, unavailable_text(kind));
        }
        assert_eq!(
            unavailable_text(Kind::Personal),
            "memory_unavailable: personal memory is not available right now; carry on without it and ask the person if you need the detail"
        );
        assert_eq!(
            unavailable_text(Kind::Space),
            "memory_unavailable: Space memory is not available right now; carry on without it"
        );
        assert_eq!(
            unavailable_text(Kind::Agents),
            "memory_unavailable: agent search is not available right now; try again later"
        );
    }

    #[test]
    fn kinds_follow_the_memory_kinds_input() {
        let with = |v: Option<&str>| {
            let mut s = prost_types::Struct::default();
            if let Some(v) = v {
                s.fields.insert(
                    KINDS_INPUT.into(),
                    prost_types::Value {
                        kind: Some(prost_types::value::Kind::StringValue(v.into())),
                    },
                );
            }
            kinds_from_inputs(Some(&s))
        };
        assert_eq!(with(None), vec![Kind::Run]);
        assert_eq!(with(Some("run")), vec![Kind::Run]);
        assert_eq!(with(Some("run,agents")), vec![Kind::Run, Kind::Agents]);
        assert_eq!(with(Some("agentsx")), vec![Kind::Run]);
        assert_eq!(kinds_from_inputs(None), vec![Kind::Run]);
        let spec = tool_spec(&[Kind::Run, Kind::Agents]).unwrap();
        assert_eq!(
            kinds_in_tools(std::slice::from_ref(&spec)),
            vec![Kind::Run, Kind::Agents]
        );
        assert!(spec.description.contains("kind agents"));
        assert!(!tool_spec(&[Kind::Run])
            .unwrap()
            .description
            .contains("agents"));
    }

    #[test]
    fn an_open_miss_is_forwarded_to_the_host() {
        // RC-R1, RC-R3: no copy (a resume, a compaction, an earlier task) asks vamd.
        let empty = CopyStore::default();
        let open = check(json!({"kind":"run","open":"c1"})).unwrap();
        assert!(wants_host_with(&empty, &open, true));
        let s = store_with(&[("c1", "grep", "alpha")]);
        assert!(!wants_host_with(&s, &open, true), "a VM copy answers first");
        let out = recall_answer(&empty, &open, Ok("ledger line from the log".into()));
        assert!(out.contains("ledger line from the log"), "{out}");
        assert!(!out.starts_with("memory_"), "{out}");
        // A query asks vamd only when the VM's copies give fewer than limit.
        let q = check(json!({"kind":"run","query":"alpha","limit":1})).unwrap();
        assert!(!wants_host_with(&s, &q, true));
        let q2 = check(json!({"kind":"run","query":"alpha","limit":2})).unwrap();
        assert!(wants_host_with(&s, &q2, true));
    }

    #[test]
    fn a_failed_run_recall_is_unavailable_and_says_rerun() {
        // RC-R10: a timeout or host failure.
        let open = check(json!({"kind":"run","open":"c1"})).unwrap();
        let out = recall_answer(&CopyStore::default(), &open, Err("timed out".into()));
        assert_eq!(out, RUN_UNAVAILABLE);
        assert!(out.starts_with("memory_unavailable:") && out.contains("re-run the tool"));
        assert_eq!(unavailable_text(Kind::Run), RUN_UNAVAILABLE);
    }

    #[test]
    fn an_old_host_refusing_run_says_rerun() {
        // RC-R11: an older vamd answers the agents text; the model never sees it.
        let open = check(json!({"kind":"run","open":"c1"})).unwrap();
        let empty = CopyStore::default();
        let old = "memory_unavailable: agent search is not available right now; try again later";
        assert_eq!(
            recall_answer(&empty, &open, Ok(old.into())),
            RUN_UNAVAILABLE
        );
        let kind = "memory_kind_unavailable: agents is not available in this run";
        assert_eq!(
            recall_answer(&empty, &open, Ok(kind.into())),
            RUN_UNAVAILABLE
        );
        // A typed not-found or bad request passes through.
        let nf = "memory_not_found: no original result for call c1 in this conversation";
        assert_eq!(recall_answer(&empty, &open, Ok(nf.into())), nf);
        let bad = "memory_bad_request: offset 9 is past the end (3 bytes)";
        assert_eq!(recall_answer(&empty, &open, Ok(bad.into())), bad);
    }

    #[test]
    fn the_recall_lever_off_keeps_todays_behaviour() {
        // RC-R12: never forwarded, today's text.
        let empty = CopyStore::default();
        let open = check(json!({"kind":"run","open":"c1"})).unwrap();
        let q = check(json!({"kind":"run","query":"x"})).unwrap();
        assert!(!wants_host_with(&empty, &open, false));
        assert!(!wants_host_with(&empty, &q, false));
        assert!(description_with(&[Kind::Run], false).contains("tool results of this task"));
        // RC-R13: on, the description reaches past a summary or a restart.
        let on = description_with(&[Kind::Run], true);
        assert!(
            on.contains("of this conversation") && on.contains("before a summary or a restart")
        );
    }

    #[test]
    fn a_run_recall_answer_is_fenced() {
        // RC-R14 for an opened page; RC-R4: the VM's hits first, repeats dropped, at most limit.
        let empty = CopyStore::default();
        let open = check(json!({"kind":"run","open":"c1"})).unwrap();
        let fenced = recall_answer(&empty, &open, Ok("the original".into()));
        assert_ne!(fenced, "the original", "fenced as data");
        assert!(fenced.contains("vam:memory:run"), "{fenced}");
        let s = store_with(&[("c1", "grep", "alpha one")]);
        let q = check(json!({"kind":"run","query":"alpha","limit":3})).unwrap();
        let host = json!({"results": [
            {"call": "c1", "tool": "grep", "bytes": 9, "snippet": "alpha one"},
            {"call": "c2", "tool": "read_file", "bytes": 9, "snippet": "alpha two"}
        ]})
        .to_string();
        let out = recall_answer(&s, &q, Ok(host));
        assert!(out.contains("vam:memory:run"), "{out}");
        assert_eq!(out.matches("\"call\":\"c1\"").count(), 1, "{out}");
        assert!(
            out.find("\"c1\"").unwrap() < out.find("\"c2\"").unwrap(),
            "{out}"
        );
        // Nothing added by vamd: the VM's list, unfenced, as today.
        let only = recall_answer(&s, &q, Ok(json!({"results": []}).to_string()));
        assert!(only.starts_with("{\"results\""), "{only}");
    }

    #[test]
    fn only_an_empty_search_gets_the_note() {
        // ET-R5, ET-R6.
        let empty = CopyStore::default();
        let q = check(json!({"kind":"run","query":"alpha"})).unwrap();
        let none = json!({"results": []}).to_string();
        let out = recall_answer(&empty, &q, Ok(none.clone()));
        assert_eq!(
            out,
            r#"{"results":[],"note":"Covers this conversation only, not other threads."}"#
        );
        let s = store_with(&[("c1", "grep", "alpha")]);
        let vm = recall_answer(&s, &q, Ok(none));
        assert!(vm.contains("\"c1\"") && !vm.contains("note"), "{vm}");
        let hit = json!({"results": [{"call": "c2", "snippet": "alpha"}]}).to_string();
        let out = recall_answer(&empty, &q, Ok(hit));
        assert!(out.contains("\"c2\"") && !out.contains("note"), "{out}");
        let no_call = json!({"results": [{"snippet": "alpha"}]}).to_string();
        assert_eq!(recall_answer(&empty, &q, Ok(no_call)), r#"{"results":[]}"#);
        let open = check(json!({"kind":"run","open":"c1"})).unwrap();
        let out = recall_answer(&empty, &open, Ok("original".into()));
        assert!(!out.contains("note"), "{out}");
        for refusal in ["memory_not_found: x", "memory_unavailable: x"] {
            let out = recall_answer(&empty, &q, Ok(refusal.into()));
            assert!(!out.contains("note"), "{out}");
        }
        assert_eq!(
            recall_answer(&empty, &q, Err("timed out".into())),
            RUN_UNAVAILABLE
        );
        for unreadable in ["not json", "{}"] {
            assert_eq!(
                recall_answer(&empty, &q, Ok(unreadable.into())),
                r#"{"results":[]}"#
            );
        }
        // Lever off: vamd is not asked and the VM answers as today.
        assert!(!wants_host_with(&empty, &q, false));
        assert_eq!(run(&empty, &q), r#"{"results":[]}"#);
    }

    #[test]
    fn pages_kind_takes_an_optional_query() {
        let offered = [Kind::Run, Kind::Pages];
        assert!(matches!(
            check_args(&json!({"kind":"pages"}), &offered),
            Ok(Request::Host {
                kind: Kind::Pages,
                ..
            })
        ));
        assert!(matches!(
            check_args(&json!({"kind":"pages","query":"sales"}), &offered),
            Ok(Request::Host {
                kind: Kind::Pages,
                ..
            })
        ));
        assert!(check_args(&json!({"kind":"pages","open":"c1"}), &offered).is_err());
        assert!(check_args(&json!({"kind":"run"}), &offered).is_err());
        let unoffered = check_args(&json!({"kind":"pages"}), &[Kind::Run]).unwrap_err();
        assert!(unoffered.starts_with("memory_kind_unavailable"));
        let spec = tool_spec(&offered).unwrap();
        assert!(spec.input_schema_json.contains("\"pages\""));
        assert!(spec
            .description
            .contains("kind pages: the person's pages in this Space"));
    }
}
