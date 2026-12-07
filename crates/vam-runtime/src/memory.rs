//! The `memory` tool, guest side (memory lane M1). One read-only tool; in M1 it
//! has one kind, `run`: tool results of this task that a clearing pass took out
//! of view. The originals live in [`CopyStore`], in the VM only, for the task
//! the VM holds. A new run, a resume after a crash or park, and a compaction all
//! start with an empty store, so those results answer `memory_not_found:`.
//! Host side (catalog entry, receipt) is vamd's.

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
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Run => "run",
            Kind::Agents => "agents",
        }
    }
}

/// Kinds from the advertised catalog entry's `entrypoint` (`memory:run` or
/// `memory:run,agents`). An empty or unknown value means `run`.
pub fn kinds_from_entrypoint(entrypoint: &str) -> Vec<Kind> {
    let list = entrypoint.strip_prefix("memory:").unwrap_or("");
    let mut kinds: Vec<Kind> = Vec::new();
    for word in list.split(',') {
        let kind = match word.trim() {
            "run" => Kind::Run,
            "agents" => Kind::Agents,
            _ => continue,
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

/// The kinds offered for an advertised list: none unless `memory` is in it.
/// The list carries names only, so the kinds are `run` until the host's
/// entrypoint reaches the guest.
pub fn offered_kinds(advertised: &[String]) -> Vec<Kind> {
    if advertised.iter().any(|name| name == TOOL_NAME) {
        vec![Kind::Run]
    } else {
        Vec::new()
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
                .filter_map(|n| match n.as_str() {
                    Some("run") => Some(Kind::Run),
                    Some("agents") => Some(Kind::Agents),
                    _ => None,
                })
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
        description: "Look up what VAM knows beyond this view. kind run: tool results of this task that were cleared from view; pass query to search them or open (a call id) to read one. Read-only."
            .to_string(),
        input_schema_json: schema.to_string(),
        side_effect: SideEffectClass::ReadOnly as i32,
        ..Default::default()
    })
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
    Open { call_id: String, offset: usize },
    Query { query: String, limit: usize },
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
    let kind = match args.get("kind").and_then(Value::as_str) {
        Some("run") => Kind::Run,
        Some("agents") => Kind::Agents,
        _ => return Err(bad("kind must be run or agents")),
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
    if query.is_some() == open.is_some() {
        return Err(bad("give exactly one of query and open"));
    }
    let offset = int_arg(args, "offset", 0, i64::MAX)?;
    let limit = int_arg(args, "limit", 1, MAX_LIMIT as i64)?;
    if open.is_some() && kind == Kind::Agents {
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
        (_, Some(query)) => Request::Query {
            query,
            limit: limit.unwrap_or(DEFAULT_LIMIT),
        },
        _ => unreachable!("exactly one of open and query"),
    })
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

fn query_results(store: &CopyStore, query: &str, limit: usize) -> String {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    let results: Vec<Value> = store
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
        .collect();
    serde_json::json!({ "results": results }).to_string()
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
}
