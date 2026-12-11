//! Tool search (TS1): hold back the tools of MCP connections and load them with `find_tools`.
//!
//! The guest decides at run start. With `find_tools` advertised and 10 or more deferrable tools
//! advertised (`host_exec` adapter ids starting `mcp:`, after the Cedar filter), the deferrable
//! tools are left out of the tool list and the prompt names each connection instead. The model
//! searches with `find_tools` (BM25 over name, description and argument names, or `select:` with
//! exact names) and the matches are appended to the end of the tool list, as `load_skill` does
//! (HB-R21). Holding back is presentation only: every call still goes through the PEP, and only
//! tools that were advertised can be found (TS-R10).

use std::collections::BTreeMap;

use serde_json::Value;
use vam_spec::call_check::CallError;
use vam_spec::v1::{ChatMessage, ToolSpec};

/// The built-in tool name.
pub const TOOL_NAME: &str = "find_tools";
/// Deferrable tools needed, in total across connections, before anything is held back.
pub const DEFER_THRESHOLD: usize = 10;
const QUERY_MAX_CHARS: usize = 500;
const LIMIT_DEFAULT: usize = 5;
const LIMIT_MAX: usize = 10;
const SELECT_MAX: usize = 10;
const SELECT_PREFIX: &str = "select:";
/// Closes every answer that loaded something.
pub const NOW_AVAILABLE: &str = "Now available. Call them directly.";
const BM25_K1: f64 = 1.2;
const BM25_B: f64 = 0.75;

pub const DESCRIPTION: &str = "Find tools that are held back from this request and add them to your tool list. \
`query` is a few words about what you need (for example \"create invoice\"), or `select:name1,name2` \
with exact tool names. Up to `limit` matches (default 5, at most 10) are added at the end of your \
tool list; call them by name afterwards.";

pub const INPUT_SCHEMA: &str = r#"{"type":"object","properties":{"query":{"type":"string","minLength":1,"maxLength":500,"description":"Words that describe the tool, or select:name1,name2 for exact names"},"limit":{"type":"integer","minimum":1,"maximum":10,"description":"Most tools to add; default 5"}},"required":["query"],"additionalProperties":false}"#;

/// One held-back tool with the text it is searched by.
#[derive(Debug, Clone)]
struct Held {
    spec: ToolSpec,
    connection: String,
    /// The description without the vendor-text fence, the part the model reads.
    body: String,
    /// Lower-case tokens of the name, the description and the argument names.
    tokens: Vec<String>,
}

/// What a `find_tools` call found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    /// The answer to the model.
    pub text: String,
    /// Held-back tools the call returned, in answer order. The caller appends those not yet offered.
    pub names: Vec<String>,
}

/// The held-back tools of one run. Fixed at run start; what is offered now lives in the tool list.
#[derive(Debug, Clone, Default)]
pub struct ToolSearch {
    /// Sorted by name.
    held: Vec<Held>,
}

impl ToolSearch {
    /// Splits `tools` (advertised, Cedar filtered) at run start. Returns the tools to offer and
    /// the search over the rest. With fewer than [`DEFER_THRESHOLD`] deferrable tools, or without
    /// `find_tools`, nothing is held back and `find_tools` is not offered.
    pub fn plan(
        tools: Vec<ToolSpec>,
        connection_of: impl Fn(&str) -> Option<String>,
    ) -> (Vec<ToolSpec>, ToolSearch) {
        let find_advertised = tools.iter().any(|t| t.name == TOOL_NAME);
        let deferrable = tools.iter().filter(|t| is_deferrable(t)).count();
        if !find_advertised || deferrable < DEFER_THRESHOLD {
            let offered = tools.into_iter().filter(|t| t.name != TOOL_NAME).collect();
            return (offered, ToolSearch::default());
        }
        let (held_specs, offered): (Vec<ToolSpec>, Vec<ToolSpec>) =
            tools.into_iter().partition(is_deferrable);
        let mut held: Vec<Held> = held_specs
            .into_iter()
            .map(|spec| {
                let connection = connection_of(&spec.name).unwrap_or_else(|| adapter_server(&spec));
                let body = description_body(&spec.description);
                let tokens = tool_tokens(&spec, &body);
                Held {
                    spec,
                    connection,
                    body,
                    tokens,
                }
            })
            .collect();
        held.sort_by(|a, b| a.spec.name.cmp(&b.spec.name));
        (offered, ToolSearch { held })
    }

    /// Whether this run holds tools back.
    pub fn is_active(&self) -> bool {
        !self.held.is_empty()
    }

    /// Whether `name` is a tool this run held back at start (offered since or not).
    pub fn is_held(&self, name: &str) -> bool {
        self.held.iter().any(|h| h.spec.name == name)
    }

    /// The held-back specs called `names`, in the order given; unknown names are skipped.
    fn specs_of(&self, names: &[String]) -> Vec<ToolSpec> {
        names
            .iter()
            .filter_map(|n| self.held.iter().find(|h| &h.spec.name == n))
            .map(|h| h.spec.clone())
            .collect()
    }

    /// `rebuilt` as the model is offered it: held-back tools and, with nothing held back,
    /// `find_tools` are left out.
    pub fn present(&self, rebuilt: Vec<ToolSpec>) -> Vec<ToolSpec> {
        rebuilt
            .into_iter()
            .filter(|t| {
                if self.is_active() {
                    !self.is_held(&t.name)
                } else {
                    t.name != TOOL_NAME
                }
            })
            .collect()
    }

    /// The tools to put after `offered` when a call to `name` is made directly (TS-R9): the
    /// held-back tool itself, when it is not offered yet.
    pub fn for_direct_call(&self, offered: &[ToolSpec], name: &str) -> Vec<ToolSpec> {
        if offered.iter().any(|t| t.name == name) {
            return Vec::new();
        }
        self.specs_of(&[name.to_string()])
    }

    /// A rebuilt list (a playbook start) that keeps the held-back tools `old` already offers,
    /// after the rebuilt ones and in the order `old` had them.
    pub fn keep_loaded(&self, rebuilt: Vec<ToolSpec>, old: &[ToolSpec]) -> Vec<ToolSpec> {
        let mut out = self.present(rebuilt);
        for tool in old.iter().filter(|t| self.is_held(&t.name)) {
            if !out.iter().any(|t| t.name == tool.name) {
                out.push(tool.clone());
            }
        }
        out
    }

    /// A rebuilt list after a resume (TS-R11): the loads recorded in `history` are applied again
    /// in their recorded order, each one after everything offered before it. A `find_tools`
    /// call loads what its result references, so a call with no result yet (pending approval,
    /// or denied on this resume) loads nothing; a direct call to a held-back tool that has a
    /// result loads it whatever became of it (TS-R9). The pending call of a HITL resume is the
    /// caller's to add.
    pub fn restore(
        &self,
        rebuilt: Vec<ToolSpec>,
        history: &[ChatMessage],
        append: impl Fn(&[ToolSpec], Vec<ToolSpec>) -> Vec<ToolSpec>,
    ) -> Vec<ToolSpec> {
        let mut out = self.present(rebuilt);
        if !self.is_active() {
            return out;
        }
        for message in history.iter().filter(|m| m.role == "assistant") {
            for call in &message.tool_calls {
                let names = if call.name == TOOL_NAME {
                    history
                        .iter()
                        .find(|m| m.role == "tool" && m.tool_call_id == call.id)
                        .map(|result| result.tool_references.clone())
                        .unwrap_or_default()
                } else if self.is_held(&call.name)
                    && history.iter().any(|m| {
                        m.role == "tool"
                            && m.tool_call_id == call.id
                            && m.content != crate::hitl_checkpoint::SIBLING_PLACEHOLDER
                    })
                {
                    // A call the run reached has a result; a sibling after a suspended call
                    // was never reached (it has none, or the placeholder an approval closed it
                    // with), and the suspended call itself is the caller's to add.
                    vec![call.name.clone()]
                } else {
                    continue;
                };
                out = append(&out, self.specs_of(&names));
            }
        }
        out
    }

    /// Drops the references that name no tool this run holds back (TS-R15, TS-R16): a thread
    /// continued after a connection was removed, or in a run with tool search off, still carries
    /// the references of earlier runs, and the broker refuses a reference to a tool the request
    /// does not hold. Returns how many were dropped.
    pub fn prune_references(&self, messages: &mut [ChatMessage]) -> usize {
        let mut dropped = 0;
        for message in messages
            .iter_mut()
            .filter(|m| !m.tool_references.is_empty())
        {
            let before = message.tool_references.len();
            message.tool_references.retain(|name| self.is_held(name));
            dropped += before - message.tool_references.len();
        }
        dropped
    }

    /// The tools of one request (TS-R15). `offered` is the guest's list: what was offered at run
    /// start, then what was loaded. With tools held back, the request carries the non-held tools
    /// in that order, then every held-back tool in name order, marked `deferred` unless it was
    /// loaded and no message of the request references it any more (compaction removed the
    /// reference): that tool is sent plain, the one change of the list in a run. With nothing held
    /// back the list is `offered` unchanged.
    pub fn request_tools(&self, offered: &[ToolSpec], messages: &[ChatMessage]) -> Vec<ToolSpec> {
        if !self.is_active() {
            return offered.to_vec();
        }
        let mut out: Vec<ToolSpec> = offered
            .iter()
            .filter(|t| !self.is_held(&t.name))
            .cloned()
            .collect();
        for h in &self.held {
            let loaded = offered.iter().any(|t| t.name == h.spec.name);
            let referenced = messages
                .iter()
                .any(|m| m.tool_references.contains(&h.spec.name));
            let mut spec = h.spec.clone();
            spec.deferred = !loaded || referenced;
            out.push(spec);
        }
        out
    }

    /// The tools `find_tools` returned for `args`, as specs to append (the caller drops the ones
    /// already offered), or the typed error.
    pub fn specs_found(&self, args: &Value) -> Result<Vec<ToolSpec>, CallError> {
        Ok(self.specs_of(&self.search(args)?.names))
    }

    /// The prompt's inventory tools: everything offered except the held-back tools, whether
    /// loaded since or not, so the static text never changes (TS-R4).
    pub fn inventory_tools(&self, tools: &[ToolSpec]) -> Vec<ToolSpec> {
        tools
            .iter()
            .filter(|t| !self.is_held(&t.name))
            .cloned()
            .collect()
    }

    /// One line per held-back connection (TS-R4); empty when nothing is held back.
    pub fn connection_lines(&self) -> String {
        self.counts(None)
            .into_iter()
            .map(|(connection, count)| {
                format!(
                    "- **{connection}**: {count} more tools are held back and not listed here; \
                     find them with `{TOOL_NAME}`."
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Held-back tools per connection, skipping those `offered` already offers.
    fn counts(&self, offered: Option<&[ToolSpec]>) -> BTreeMap<String, usize> {
        let mut counts = BTreeMap::new();
        for h in &self.held {
            if offered.is_some_and(|o| o.iter().any(|t| t.name == h.spec.name)) {
                continue;
            }
            *counts.entry(h.connection.clone()).or_insert(0) += 1;
        }
        counts
    }

    /// Runs `find_tools` with `args` against the tools `offered` now.
    pub fn run(&self, offered: &[ToolSpec], args: &Value) -> Result<Found, CallError> {
        let found = self.search(args)?;
        let query = args.get("query").and_then(Value::as_str).unwrap_or("");
        let is_select = query.starts_with(SELECT_PREFIX);
        let mut lines = Vec::new();
        for name in &found.names {
            let h = self.held.iter().find(|h| &h.spec.name == name);
            if let Some(h) = h {
                let already = offered.iter().any(|t| t.name == h.spec.name);
                lines.push(format!(
                    "{}: {}{}",
                    h.spec.name,
                    first_line(&h.body),
                    if already { " (already available)" } else { "" }
                ));
            }
        }
        let mut text = lines.join("\n");
        if is_select {
            for missing in select_names(query).into_iter().filter(|n| !self.is_held(n)) {
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(&format!("{missing}: not found"));
            }
        }
        if found.names.is_empty() {
            let connections = self.counts(Some(offered));
            let held = if connections.is_empty() {
                "none left".to_string()
            } else {
                connections
                    .iter()
                    .map(|(c, n)| format!("{c} ({n})"))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let head = if is_select {
                "No held-back tool has those names.".to_string()
            } else {
                format!("No held-back tool matches '{query}'.")
            };
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(&format!("{head} Held-back connections: {held}."));
        } else {
            text.push('\n');
            text.push_str(NOW_AVAILABLE);
        }
        Ok(Found {
            text,
            names: found.names,
        })
    }

    /// The names a query returns, in answer order, after checking `args`.
    fn search(&self, args: &Value) -> Result<Found, CallError> {
        let (query, limit) = check_args(args)?;
        let names = if query.starts_with(SELECT_PREFIX) {
            let mut names = Vec::new();
            for name in select_names(&query) {
                if self.is_held(&name) && !names.contains(&name) {
                    names.push(name);
                }
            }
            names
        } else {
            self.rank(&query)
                .into_iter()
                .take(limit)
                .map(|(name, _)| name)
                .collect()
        };
        Ok(Found {
            text: String::new(),
            names,
        })
    }

    /// BM25 over the held-back tools: `(name, score)` for every tool with a score above zero,
    /// highest first, ties by name.
    pub fn rank(&self, query: &str) -> Vec<(String, f64)> {
        let mut terms = tokenize(query);
        terms.sort();
        terms.dedup();
        let n = self.held.len() as f64;
        if terms.is_empty() || n == 0.0 {
            return Vec::new();
        }
        let avg_len = self.held.iter().map(|h| h.tokens.len()).sum::<usize>() as f64 / n;
        let idf: Vec<f64> = terms
            .iter()
            .map(|term| {
                let with_term = self
                    .held
                    .iter()
                    .filter(|h| h.tokens.iter().any(|t| t == term))
                    .count() as f64;
                (1.0 + (n - with_term + 0.5) / (with_term + 0.5)).ln()
            })
            .collect();
        let mut scored: Vec<(String, f64)> = self
            .held
            .iter()
            .filter_map(|h| {
                let len = h.tokens.len() as f64;
                let score: f64 = terms
                    .iter()
                    .zip(&idf)
                    .map(|(term, idf)| {
                        let tf = h.tokens.iter().filter(|t| *t == term).count() as f64;
                        if tf == 0.0 {
                            return 0.0;
                        }
                        let norm = tf + BM25_K1 * (1.0 - BM25_B + BM25_B * len / avg_len.max(1.0));
                        idf * tf * (BM25_K1 + 1.0) / norm
                    })
                    .sum();
                (score > 0.0).then(|| (h.spec.name.clone(), score))
            })
            .collect();
        scored.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        scored
    }
}

/// The `find_tools` arguments: `query` (1 to 500 characters), an optional `limit` (1 to 10) and
/// nothing else. The error is the typed `invalid_arguments` error naming the field (TS-R8).
pub fn check_args(args: &Value) -> Result<(String, usize), CallError> {
    let bad = |field: &str, expected: &str, got: &str, detail: String| {
        CallError::custom(
            TOOL_NAME,
            field,
            expected,
            got,
            &format!("{detail} (invalid_arguments). Call {TOOL_NAME} again with valid arguments."),
        )
    };
    let Some(fields) = args.as_object() else {
        return Err(bad(
            "",
            "a JSON object",
            "not an object",
            "arguments must be a JSON object".into(),
        ));
    };
    if let Some(unknown) = fields.keys().find(|k| *k != "query" && *k != "limit") {
        return Err(bad(
            unknown,
            "query or limit",
            "unknown field",
            format!("unknown field '{unknown}'; only 'query' and 'limit' are accepted"),
        ));
    }
    let query = match fields.get("query") {
        None | Some(Value::Null) => {
            return Err(bad(
                "query",
                "string",
                "missing",
                "missing required field 'query'".into(),
            ))
        }
        Some(Value::String(q)) => q.clone(),
        Some(other) => {
            return Err(bad(
                "query",
                "string",
                "not a string",
                format!("field 'query' must be string, got {other}"),
            ))
        }
    };
    let length = query.chars().count();
    if query.trim().is_empty() || length > QUERY_MAX_CHARS {
        return Err(bad(
            "query",
            "1 to 500 characters",
            &format!("{length} characters"),
            format!("field 'query' must be 1 to {QUERY_MAX_CHARS} characters, got {length}"),
        ));
    }
    if query.starts_with(SELECT_PREFIX) {
        let count = select_names(&query).len();
        if count == 0 || count > SELECT_MAX {
            return Err(bad(
                "query",
                "1 to 10 names after select:",
                &format!("{count} names"),
                format!(
                    "field 'query' must name 1 to {SELECT_MAX} tools after select:, got {count}"
                ),
            ));
        }
    }
    let limit = match fields.get("limit") {
        None | Some(Value::Null) => LIMIT_DEFAULT,
        Some(v) => match v.as_f64() {
            Some(n) if n.fract() == 0.0 && (1.0..=LIMIT_MAX as f64).contains(&n) => n as usize,
            _ => {
                return Err(bad(
                    "limit",
                    "an integer from 1 to 10",
                    &v.to_string(),
                    format!("field 'limit' must be an integer from 1 to {LIMIT_MAX}, got {v}"),
                ))
            }
        },
    };
    Ok((query, limit))
}

/// The names after `select:`, trimmed, without empties.
fn select_names(query: &str) -> Vec<String> {
    query
        .strip_prefix(SELECT_PREFIX)
        .unwrap_or("")
        .split(',')
        .map(|n| n.trim().to_string())
        .filter(|n| !n.is_empty())
        .collect()
}

/// A tool of an MCP connection: the only kind that is held back.
pub fn is_deferrable(tool: &ToolSpec) -> bool {
    matches!(
        &tool.execution_provider,
        Some(vam_spec::v1::tool_spec::ExecutionProvider::HostExec(host))
            if host.adapter_id.starts_with("mcp:")
    )
}

/// `mcp:<connection>:<tool>` as the connection id, when no skill name is known.
fn adapter_server(tool: &ToolSpec) -> String {
    match &tool.execution_provider {
        Some(vam_spec::v1::tool_spec::ExecutionProvider::HostExec(host)) => host
            .adapter_id
            .strip_prefix("mcp:")
            .and_then(|rest| rest.split(':').next())
            .unwrap_or("mcp")
            .to_string(),
        _ => "mcp".to_string(),
    }
}

/// The description the model reads, without the untrusted-data fence the host wraps it in.
fn description_body(description: &str) -> String {
    vam_security::vendor_text::fenced_body(description).unwrap_or_else(|| description.to_string())
}

fn first_line(text: &str) -> &str {
    text.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("")
}

fn tool_tokens(spec: &ToolSpec, body: &str) -> Vec<String> {
    let mut tokens = tokenize(&spec.name);
    tokens.extend(tokenize(body));
    if let Ok(schema) = serde_json::from_str::<Value>(&spec.input_schema_json) {
        if let Some(props) = schema.get("properties").and_then(Value::as_object) {
            for key in props.keys() {
                tokens.extend(tokenize(key));
            }
        }
    }
    tokens
}

/// Lower-case words: split on anything that is not a letter or digit (so `_` splits too).
fn tokenize(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use vam_spec::v1::tool_spec::ExecutionProvider;

    fn mcp(name: &str, description: &str, args: &[&str]) -> ToolSpec {
        let props: serde_json::Map<String, Value> = args
            .iter()
            .map(|a| (a.to_string(), serde_json::json!({"type":"string"})))
            .collect();
        ToolSpec {
            name: name.into(),
            description: description.into(),
            input_schema_json: serde_json::json!({"type":"object","properties":props}).to_string(),
            execution_provider: Some(ExecutionProvider::HostExec(vam_spec::v1::HostExecSpec {
                adapter_id: format!("mcp:box:{name}"),
                ..Default::default()
            })),
            ..Default::default()
        }
    }

    fn builtin(name: &str) -> ToolSpec {
        ToolSpec {
            name: name.into(),
            description: format!("{name} builtin"),
            execution_provider: Some(ExecutionProvider::Builtin(Default::default())),
            ..Default::default()
        }
    }

    fn twelve() -> Vec<ToolSpec> {
        let mut tools = vec![builtin("read_file"), builtin(TOOL_NAME)];
        let rows = [
            (
                "box__search_invoices",
                "Search invoices by customer",
                &["customer"][..],
            ),
            (
                "box__get_invoice",
                "Read one invoice by id",
                &["invoice_id"][..],
            ),
            ("box__list_customers", "List customers", &[][..]),
            (
                "box__get_customer",
                "Read one customer",
                &["customer_id"][..],
            ),
            ("box__list_shipments", "List shipments", &[][..]),
            (
                "box__track_shipment",
                "Track one shipment",
                &["tracking_number"][..],
            ),
            ("box__list_warehouses", "List warehouses", &[][..]),
            (
                "box__get_stock_level",
                "Read the stock level of a product",
                &["sku"][..],
            ),
            ("box__list_suppliers", "List suppliers", &[][..]),
            (
                "box__get_purchase_order",
                "Read one purchase order",
                &["po_number"][..],
            ),
            ("box__list_refunds", "List refunds", &[][..]),
            (
                "box__get_exchange_rate",
                "Read the exchange rate between two currencies",
                &["from", "to"][..],
            ),
        ];
        for (n, d, a) in rows {
            tools.push(mcp(n, d, a));
        }
        tools
    }

    fn plan(tools: Vec<ToolSpec>) -> (Vec<ToolSpec>, ToolSearch) {
        ToolSearch::plan(tools, |_| Some("mcp-box".to_string()))
    }

    fn names(tools: &[ToolSpec]) -> Vec<&str> {
        tools.iter().map(|t| t.name.as_str()).collect()
    }

    fn append(offered: &[ToolSpec], added: Vec<ToolSpec>) -> Vec<ToolSpec> {
        crate::agent::append_new_tools(offered, added)
    }

    #[test]
    fn ten_deferrable_tools_are_held_back_and_nine_are_not() {
        let (offered, search) = plan(twelve());
        assert_eq!(names(&offered), ["read_file", TOOL_NAME]);
        assert!(search.is_active());
        let mut nine = twelve();
        nine.truncate(2 + 9);
        let (offered, search) = plan(nine);
        assert!(!search.is_active());
        assert_eq!(offered.len(), 1 + 9);
        assert!(!names(&offered).contains(&TOOL_NAME));
        // Without find_tools advertised nothing is held back, however many tools there are.
        let without: Vec<_> = twelve()
            .into_iter()
            .filter(|t| t.name != TOOL_NAME)
            .collect();
        let (offered, search) = plan(without);
        assert!(!search.is_active());
        assert_eq!(offered.len(), 13);
    }

    #[test]
    fn held_back_connections_are_one_line_each() {
        let mut tools = twelve();
        for t in tools.iter_mut().filter(|t| t.name.contains("refund")) {
            t.execution_provider = Some(ExecutionProvider::HostExec(vam_spec::v1::HostExecSpec {
                adapter_id: "mcp:other:list_refunds".into(),
                ..Default::default()
            }));
        }
        let (_, search) = ToolSearch::plan(tools, |name| {
            Some(
                if name.contains("refund") {
                    "mcp-other"
                } else {
                    "mcp-box"
                }
                .to_string(),
            )
        });
        let lines = search.connection_lines();
        assert_eq!(lines.lines().count(), 2, "{lines}");
        assert!(lines.contains("**mcp-box**: 11 more tools"), "{lines}");
        assert!(lines.contains("**mcp-other**: 1 more tools"), "{lines}");
        assert!(lines.lines().all(|l| l.contains(TOOL_NAME)));
        // Nothing held back, no line.
        let (_, none) = plan(vec![builtin("read_file")]);
        assert_eq!(none.connection_lines(), "");
        // Held-back tools are out of the inventory whether loaded or not.
        let (offered, search) = plan(twelve());
        let loaded = append(
            &offered,
            search
                .specs_found(&serde_json::json!({"query":"exchange rate"}))
                .unwrap(),
        );
        assert!(names(&loaded).contains(&"box__get_exchange_rate"));
        assert_eq!(
            names(&search.inventory_tools(&loaded)),
            ["read_file", TOOL_NAME]
        );
    }

    #[test]
    fn find_tools_ranks_by_bm25() {
        let (_, search) = plan(twelve());
        let ranked = search.rank("exchange rate currency");
        assert_eq!(ranked[0].0, "box__get_exchange_rate");
        assert!(ranked.iter().all(|(_, s)| *s > 0.0));
        // Argument names count: `sku` appears only as an argument.
        assert_eq!(search.rank("sku")[0].0, "box__get_stock_level");
        // `_` splits words, case does not matter.
        assert_eq!(search.rank("TRACK_SHIPMENT")[0].0, "box__track_shipment");
        // No term in common: nothing, never a zero-score tool.
        assert!(search.rank("zeppelin").is_empty());
        // A shared word ranks the tool that has it most densely first; ties go by name.
        let tied = search.rank("list");
        let tie_names: Vec<_> = tied.iter().map(|(n, _)| n.as_str()).collect();
        let mut sorted = tie_names.clone();
        sorted.sort();
        assert_eq!(tie_names, sorted, "equal scores order by name");
        // limit
        let found = search
            .run(&[], &serde_json::json!({"query":"list","limit":2}))
            .unwrap();
        assert_eq!(found.names.len(), 2);
        let found = search
            .run(&[], &serde_json::json!({"query":"list"}))
            .unwrap();
        assert_eq!(found.names.len(), 5);
        assert!(found.text.ends_with(NOW_AVAILABLE));
    }

    #[test]
    fn found_tools_append_after_offered_tools() {
        let (offered, search) = plan(twelve());
        let args = serde_json::json!({"query":"list","limit":3});
        let found = search.run(&offered, &args).unwrap();
        let mut sorted = found.names.clone();
        sorted.sort();
        let after = append(&offered, search.specs_found(&args).unwrap());
        // The offered tools keep their places; the found ones follow in name order.
        assert_eq!(&names(&after)[..2], &["read_file", TOOL_NAME]);
        assert_eq!(
            names(&after)[2..],
            sorted.iter().map(String::as_str).collect::<Vec<_>>()
        );
        // A second find of the same tools adds nothing and marks them already available.
        let again = search.run(&after, &args).unwrap();
        assert!(again.text.contains("(already available)"));
        assert_eq!(
            append(&after, search.specs_found(&args).unwrap()).len(),
            after.len()
        );
        // select: loads by exact name, reports the rest, and a name that is offered but not held.
        let select = serde_json::json!({"query":"select:box__get_invoice, nope ,read_file"});
        let found = search.run(&offered, &select).unwrap();
        assert_eq!(found.names, ["box__get_invoice"]);
        assert!(found.text.contains("nope: not found"));
        assert!(found.text.contains("read_file: not found"));
        assert!(found.text.ends_with(NOW_AVAILABLE));
        let none = search
            .run(&offered, &serde_json::json!({"query":"select:nope"}))
            .unwrap();
        assert!(none.names.is_empty());
        assert!(none.text.contains("nope: not found") && !none.text.contains(NOW_AVAILABLE));
    }

    #[test]
    fn a_search_with_no_match_names_the_query_and_the_counts() {
        let (offered, search) = plan(twelve());
        let found = search
            .run(&offered, &serde_json::json!({"query":"zeppelin"}))
            .unwrap();
        assert!(found.names.is_empty());
        assert!(found.text.contains("'zeppelin'"), "{}", found.text);
        assert!(found.text.contains("mcp-box (12)"), "{}", found.text);
    }

    #[test]
    fn find_tools_rejects_bad_arguments() {
        let (offered, search) = plan(twelve());
        for (args, field) in [
            (serde_json::json!({"query":""}), "query"),
            (serde_json::json!({"query":"   "}), "query"),
            (serde_json::json!({"query":"x".repeat(501)}), "query"),
            (serde_json::json!({}), "query"),
            (serde_json::json!({"query":5}), "query"),
            (serde_json::json!({"query":"a","limit":0}), "limit"),
            (serde_json::json!({"query":"a","limit":11}), "limit"),
            (serde_json::json!({"query":"a","limit":1.5}), "limit"),
            (serde_json::json!({"query":"a","limit":"2"}), "limit"),
            (serde_json::json!({"query":"a","extra":true}), "extra"),
            (serde_json::json!({"query":"select:"}), "query"),
            (
                serde_json::json!({"query":"select:a,b,c,d,e,f,g,h,i,j,k"}),
                "query",
            ),
        ] {
            let err = search.run(&offered, &args).unwrap_err();
            assert_eq!(err.field, field, "{args}");
            assert!(
                err.message()
                    .starts_with("invalid arguments for find_tools"),
                "{args}"
            );
            assert!(err.message().contains("invalid_arguments"), "{args}");
            assert!(err.message().contains(field), "{args}");
            assert!(search.specs_found(&args).is_err());
        }
        assert!(check_args(&serde_json::json!({"query":"a","limit":10})).is_ok());
        assert!(check_args(&serde_json::json!({"query":"x".repeat(500),"limit":1})).is_ok());
    }

    fn assistant(calls: &[(&str, &str)]) -> ChatMessage {
        ChatMessage {
            role: "assistant".into(),
            tool_calls: calls
                .iter()
                .enumerate()
                .map(|(i, (name, args))| vam_spec::v1::ToolCall {
                    id: format!("c{i}"),
                    name: (*name).into(),
                    arguments: (*args).into(),
                })
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn resume_reapplies_found_tools_in_order() {
        let (offered, search) = plan(twelve());
        // A `find_tools` call loads what its result references.
        let call = |id: &str, calls: &[(&str, &str)]| {
            let mut m = assistant(calls);
            for (i, c) in m.tool_calls.iter_mut().enumerate() {
                c.id = if i == 0 {
                    id.into()
                } else {
                    format!("{id}-{i}")
                };
            }
            m
        };
        let history = vec![
            call(
                "s1",
                &[(TOOL_NAME, r#"{"query":"exchange rate","limit":1}"#)],
            ),
            loaded_result("s1", &["box__get_exchange_rate"]),
            // A bad call loads nothing; a direct call to a held-back tool loads it.
            call(
                "s2",
                &[(TOOL_NAME, r#"{"query":""}"#), ("box__get_invoice", "{}")],
            ),
            loaded_result("s2", &[]),
            loaded_result("s2-1", &["box__get_invoice"]),
            call(
                "s3",
                &[(TOOL_NAME, r#"{"query":"select:box__get_customer"}"#)],
            ),
            loaded_result("s3", &["box__get_customer"]),
            // Not held back: nothing to apply.
            assistant(&[("read_file", "{}"), ("box__unknown", "{}")]),
            // No result yet (pending approval, or denied on this resume), and a sibling the
            // run never reached: nothing loads.
            call(
                "s4",
                &[
                    (TOOL_NAME, r#"{"query":"select:box__list_refunds"}"#),
                    ("box__list_customers", "{}"),
                ],
            ),
            // A sibling an earlier approval closed with the placeholder never ran either.
            call("s5", &[("box__list_refunds", "{}")]),
            ChatMessage {
                role: "tool".into(),
                tool_call_id: "s5".into(),
                content: crate::hitl_checkpoint::SIBLING_PLACEHOLDER.into(),
                ..Default::default()
            },
        ];
        let rebuilt = twelve();
        let restored = search.restore(rebuilt, &history, append);
        assert_eq!(
            names(&restored),
            [
                "read_file",
                TOOL_NAME,
                "box__get_exchange_rate",
                "box__get_invoice",
                "box__get_customer"
            ]
        );
        // The live path gives the same list.
        let mut live = offered;
        for args in [
            serde_json::json!({"query":"exchange rate","limit":1}),
            serde_json::json!({"query":"select:box__get_customer"}),
        ] {
            let specs = search.specs_found(&args).unwrap();
            if args["limit"] == 1 {
                live = append(&live, specs);
                live = append(&live, search.for_direct_call(&live, "box__get_invoice"));
            } else {
                live = append(&live, specs);
            }
        }
        assert_eq!(names(&live), names(&restored));
        // Nothing held back: a resume offers the rebuilt list without find_tools.
        let (_, none) = plan(vec![builtin("read_file"), builtin(TOOL_NAME)]);
        assert_eq!(
            names(&none.restore(
                vec![builtin("read_file"), builtin(TOOL_NAME)],
                &history,
                append
            )),
            ["read_file"]
        );
    }

    #[test]
    fn references_to_tools_no_longer_held_back_are_dropped() {
        let (_, search) = plan(twelve());
        // A continued thread: one result references a tool this run holds back and one whose
        // connection was removed since.
        let mut messages = vec![
            loaded_result("a", &["box__get_invoice", "gone__tool"]),
            loaded_result("b", &["gone__tool"]),
        ];
        assert_eq!(search.prune_references(&mut messages), 2);
        assert_eq!(messages[0].tool_references, ["box__get_invoice"]);
        assert!(messages[1].tool_references.is_empty());
        // With tool search off nothing is held back: every reference goes.
        let (_, off) = plan(vec![builtin("read_file")]);
        let mut messages = vec![loaded_result("a", &["box__get_invoice"])];
        assert_eq!(off.prune_references(&mut messages), 1);
        assert!(messages[0].tool_references.is_empty());
    }

    #[test]
    fn a_playbook_rebuild_keeps_the_loaded_tools() {
        let (offered, search) = plan(twelve());
        let found = search
            .specs_found(&serde_json::json!({"query":"invoice"}))
            .unwrap();
        let loaded = append(&offered, found);
        let rebuilt = search.keep_loaded(twelve(), &loaded);
        assert_eq!(names(&rebuilt), names(&loaded));
    }

    #[test]
    fn a_call_to_a_tool_that_was_not_advertised_is_never_appended() {
        // Only advertised tools reach `plan`; a tool Cedar left out is not held back.
        let mut tools = twelve();
        tools.retain(|t| t.name != "box__get_exchange_rate");
        let (offered, search) = ToolSearch::plan(
            {
                tools.push(mcp("box__extra_one", "Extra", &[]));
                tools
            },
            |_| Some("mcp-box".into()),
        );
        assert!(!search.is_held("box__get_exchange_rate"));
        assert!(search
            .for_direct_call(&offered, "box__get_exchange_rate")
            .is_empty());
        assert!(search
            .specs_found(&serde_json::json!({"query":"select:box__get_exchange_rate"}))
            .unwrap()
            .is_empty());
        assert!(search.rank("exchange").is_empty());
    }

    #[test]
    fn found_tools_survive_clearing() {
        let (offered, search) = plan(twelve());
        let args = serde_json::json!({"query":"exchange rate","limit":1});
        let loaded = append(&offered, search.specs_found(&args).unwrap());
        // A conversation whose first result is the `find_tools` answer, then enough big results
        // after it for clearing to take it.
        let mut messages = vec![assistant(&[(TOOL_NAME, &args.to_string())])];
        messages.push(ChatMessage {
            role: "tool".into(),
            tool_call_id: "c0".into(),
            tool_references: vec!["box__get_exchange_rate".into()],
            content: format!(
                "box__get_exchange_rate: Read the rate\n{}\n{NOW_AVAILABLE}",
                "x".repeat(20_000)
            ),
            ..Default::default()
        });
        for i in 1..9 {
            let mut call = assistant(&[("read_file", "{}")]);
            call.tool_calls[0].id = format!("r{i}");
            messages.push(call);
            messages.push(ChatMessage {
                role: "tool".into(),
                tool_call_id: format!("r{i}"),
                content: "y".repeat(20_000),
                ..Default::default()
            });
        }
        let cleared = crate::context_window::clear_old_results_keeping(
            &mut messages,
            0,
            |_| None,
            |_, _, _| false,
        );
        assert!(cleared > 0);
        assert!(
            messages[1].content.starts_with("[Cleared"),
            "{}",
            messages[1].content
        );
        // Clearing keeps the references of the result it cleared (TS-R15).
        assert_eq!(messages[1].tool_references, ["box__get_exchange_rate"]);
        // The tool list is not made of the messages: it still holds the loaded tool, and a
        // resume from the cleared messages loads it again.
        assert!(names(&loaded).contains(&"box__get_exchange_rate"));
        let restored = search.restore(twelve(), &messages, append);
        assert_eq!(names(&restored), names(&loaded));
    }

    /// A tool result that loaded `refs`.
    fn loaded_result(id: &str, refs: &[&str]) -> ChatMessage {
        ChatMessage {
            role: "tool".into(),
            tool_call_id: id.into(),
            content: format!("loaded\n{NOW_AVAILABLE}"),
            tool_references: refs.iter().map(|r| r.to_string()).collect(),
            ..Default::default()
        }
    }

    fn deferred_names(tools: &[ToolSpec]) -> Vec<&str> {
        tools
            .iter()
            .filter(|t| t.deferred)
            .map(|t| t.name.as_str())
            .collect()
    }

    #[test]
    fn held_back_tools_are_sent_deferred() {
        let (offered, search) = plan(twelve());
        let sent = search.request_tools(&offered, &[]);
        // The offered tools first and plain, then every held-back tool in name order, deferred,
        // from the first request.
        assert_eq!(sent.len(), 14);
        assert_eq!(names(&sent)[..2], ["read_file", TOOL_NAME]);
        assert!(sent[..2].iter().all(|t| !t.deferred));
        let held: Vec<&str> = names(&sent)[2..].to_vec();
        let mut sorted = held.clone();
        sorted.sort();
        assert_eq!(held, sorted);
        assert_eq!(deferred_names(&sent), held);
        // With nothing held back the list is the offered one, none deferred.
        let mut nine = twelve();
        nine.truncate(2 + 9);
        let (offered, search) = plan(nine);
        assert_eq!(search.request_tools(&offered, &[]), offered);
    }

    #[test]
    fn tool_list_is_stable_across_loads() {
        let (offered, search) = plan(twelve());
        let before = search.request_tools(&offered, &[]);
        // A `find_tools` load: the guest appends the tool to its list and the result names it.
        let args = serde_json::json!({"query":"exchange rate","limit":1});
        let loaded = append(&offered, search.specs_found(&args).unwrap());
        let mut messages = vec![
            assistant(&[(TOOL_NAME, &args.to_string())]),
            loaded_result("c0", &["box__get_exchange_rate"]),
        ];
        let after = search.request_tools(&loaded, &messages);
        assert_eq!(after, before);
        // A direct call to a held-back tool (TS-R9) loads the same way and changes nothing.
        let direct = append(&loaded, search.for_direct_call(&loaded, "box__get_invoice"));
        messages.push(assistant(&[("box__get_invoice", "{}")]));
        messages.push(loaded_result("c0", &["box__get_invoice"]));
        assert_eq!(search.request_tools(&direct, &messages), before);
        // Loading it twice, or loading a second tool by search, changes nothing either.
        let again = append(&direct, search.specs_found(&args).unwrap());
        assert_eq!(search.request_tools(&again, &messages), before);
    }

    #[test]
    fn compacted_references_undefer_their_tools() {
        let (offered, search) = plan(twelve());
        let loaded = append(
            &offered,
            search.specs_of(&[
                "box__get_exchange_rate".to_string(),
                "box__get_invoice".to_string(),
            ]),
        );
        let early = loaded_result("c0", &["box__get_exchange_rate"]);
        let late = loaded_result("c1", &["box__get_invoice"]);
        let both = search.request_tools(&loaded, &[early.clone(), late.clone()]);
        assert_eq!(deferred_names(&both).len(), 12);
        // Compaction kept only the late result: the early tool has no reference left and is sent
        // plain, in the same place; the tool whose reference is kept stays deferred.
        let kept = search.request_tools(&loaded, std::slice::from_ref(&late));
        assert_eq!(names(&kept), names(&both));
        let plain: Vec<&str> = kept
            .iter()
            .skip(2)
            .filter(|t| !t.deferred)
            .map(|t| t.name.as_str())
            .collect();
        assert_eq!(plain, ["box__get_exchange_rate"]);
        // A tool that was never loaded stays deferred whatever the messages hold.
        assert!(kept
            .iter()
            .find(|t| t.name == "box__list_refunds")
            .is_some_and(|t| t.deferred));
        // No reference left at all: both loaded tools are plain.
        let none = search.request_tools(&loaded, &[]);
        assert_eq!(deferred_names(&none).len(), 10);
        // Clearing keeps the references: a cleared result still names its tool.
        let mut messages = vec![early];
        messages[0].content = "[Cleared]".into();
        let cleared = search.request_tools(&loaded, &messages);
        assert!(cleared
            .iter()
            .find(|t| t.name == "box__get_exchange_rate")
            .is_some_and(|t| t.deferred));
    }
}
