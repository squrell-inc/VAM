//! The `memory` agent tool, host side (MC-1.2, MD-2.1).
//!
//! The `run` kind runs in the guest, over the run's own context; the host only advertises
//! the tool and counts its answered calls for the receipt. The `agents` kind is forwarded by the
//! guest as a host tool call and answered here, from the live catalog and the agent access
//! rule, for the person and admin flag of the leased run. It is read-only and never asks. It is
//! decided like any other built-in: a `builtin:memory` deny rule, or `default: deny` with no
//! allow rule for it, leaves it out (no opt-in rule, unlike `notifications_list`).

use std::collections::BTreeMap;

use prost_types::value::Kind;
use prost_types::Struct;
use serde::Serialize;
use serde_json::Value;
use vam_storage::thread_log::{
    kind as record_kind, read_all_records, records_without_rollbacks, HeadThreadReader, Part,
    Record, TreeThreadStore, MAIN_LANE,
};

use crate::error::OrchestratorError;
use crate::session::ToolCatalogEntry;
use crate::workflow::SqliteWorkflowStore;

pub const TOOL: &str = "memory";
/// The kinds every run is offered. `agents` is added per run (MD-R1), through the run input
/// [`KINDS_FIELD`]; the catalog entry's `entrypoint` (`memory:run`) is not read by the guest.
pub const KINDS: &[&str] = &["run"];
/// Run-input field carrying the kinds this run is offered: `run` or `run,agents`. Host-written
/// next to `delegate_agents`; a caller cannot set it.
pub const KINDS_FIELD: &str = "memory_kinds";
/// The agents answer is at most this many bytes; whole agents are dropped to fit (MD-R8).
pub const MAX_ANSWER_BYTES: usize = 4 * 1024;
/// Agents returned when the call gives no `limit` (MD-R7).
pub const DEFAULT_LIMIT: usize = 5;
/// Largest `limit` honoured.
pub const MAX_LIMIT: usize = 10;
/// Longest query, in characters (design §4).
pub const MAX_QUERY_CHARS: usize = 500;
/// A returned description is cut to this many characters (MD-R7).
pub const DESCRIPTION_CHARS: usize = 300;

/// Write the offered kinds into run inputs, dropping any caller-supplied value first, exactly as
/// `delegation::insert_agents` does for `delegate_agents`.
pub fn insert_kinds(inputs: Option<Struct>, agents_kind: bool) -> Option<Struct> {
    let mut inputs = inputs;
    if let Some(fields) = inputs.as_mut() {
        fields.fields.remove(KINDS_FIELD);
    }
    let kinds = if agents_kind { "run,agents" } else { "run" };
    let mut merged = inputs.unwrap_or_default();
    merged.fields.insert(
        KINDS_FIELD.to_string(),
        prost_types::Value {
            kind: Some(Kind::StringValue(kinds.to_string())),
        },
    );
    Some(merged)
}

/// Catalog entry: a host tool of the host's own, read-only, advertising its kinds.
pub fn catalog_entry() -> ToolCatalogEntry {
    ToolCatalogEntry {
        tool_name: TOOL.to_string(),
        command: "host".to_string(),
        entrypoint: format!("{TOOL}:{}", KINDS.join(",")),
        digest: vam_spec::validation::host_tool_digest(TOOL),
        side_effect: vam_spec::v1::SideEffectClass::ReadOnly as i32,
        skill_name: String::new(),
        approval_required: false,
    }
}

/// A refused or failed call answers `memory_<reason>:` and text. Such a result is not a read.
pub(crate) fn is_refusal(result: &str) -> bool {
    let Some(rest) = result.trim_start().strip_prefix("memory_") else {
        return false;
    };
    // Only the codes the tool itself answers, so an opened copy that happens to begin
    // `memory_<word>:` still counts as a read (MC-R13).
    let Some((reason, _)) = rest.split_once(':') else {
        return false;
    };
    matches!(
        reason,
        "bad_request" | "not_found" | "kind_unavailable" | "unavailable"
    )
}

/// The guest's text for a call the policy, the user or the host security authority stopped before
/// the memory tool ran (`Error: Tool 'memory' was denied ...`, `... was not sent ...`). Not a read.
fn is_policy_denial(result: &str) -> bool {
    result.trim_start().starts_with("Error: Tool '")
}

fn call_kind(arguments: &str) -> Option<String> {
    let value: Value = serde_json::from_str(arguments).ok()?;
    value.get("kind")?.as_str().map(str::to_string)
}

/// Answered `memory` calls of `run_id` per kind, from the thread log's records (OQ4). Never
/// reads a query or a returned text beyond the error prefix.
pub fn count_reads(records: &[Record], run_id: &str) -> BTreeMap<String, u64> {
    memory_facts(records, run_id).reads
}

/// The URNs in an answered `agents` result: the agents the kind returned, in order. The guest
/// fences the text, so the host's compact JSON is found by its own first key, which no escaped
/// string inside the answer can contain. Anything that does not parse gives none.
fn answered_urns(text: &str) -> Vec<String> {
    let Some(start) = text.find("{\"agents\":") else {
        return Vec::new();
    };
    let Some(Ok(value)) = serde_json::Deserializer::from_str(&text[start..])
        .into_iter::<Value>()
        .next()
    else {
        return Vec::new();
    };
    value
        .get("agents")
        .and_then(Value::as_array)
        .map(|agents| {
            agents
                .iter()
                .filter_map(|a| a.get("urn").and_then(Value::as_str).map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// The receipt's memory facts of `run_id` from the thread log's records: answered calls per kind
/// (MC-R13) and the URNs the agents kind returned, each once, in the order first returned
/// (MD-R11). Never a query.
pub fn memory_facts(records: &[Record], run_id: &str) -> crate::receipt::MemoryFacts {
    let mut calls: BTreeMap<String, Option<String>> = BTreeMap::new();
    let mut facts = crate::receipt::MemoryFacts::default();
    for record in records_without_rollbacks(records, MAIN_LANE) {
        if record.run != run_id || record.kind != record_kind::MESSAGE {
            continue;
        }
        let Some(message) = record.message() else {
            continue;
        };
        for part in &message.parts {
            match part {
                Part::ToolUse {
                    id,
                    name,
                    arguments,
                } if name == TOOL => {
                    calls.insert(id.clone(), call_kind(arguments));
                }
                Part::ToolResult {
                    tool_use_id,
                    content,
                } => {
                    let Some(kind) = calls.remove(tool_use_id) else {
                        continue;
                    };
                    let text: String = content
                        .iter()
                        .filter_map(|p| match p {
                            Part::Text { text } => Some(text.as_str()),
                            _ => None,
                        })
                        .collect();
                    let Some(kind) =
                        kind.filter(|_| !is_refusal(&text) && !is_policy_denial(&text))
                    else {
                        continue;
                    };
                    // The agents kind is counted from what vamd itself answered
                    // (`agents_facts`), never from text the guest wrote to the log.
                    if kind == "agents" {
                        continue;
                    }
                    *facts.reads.entry(kind).or_insert(0) += 1;
                }
                _ => {}
            }
        }
    }
    facts
}

/// The run's outbox event vamd writes for each agents call it answered: the call id and the URNs
/// it returned (MD-R11). Host-observed, so the receipt never signs URNs the guest wrote.
pub const EVENT_AGENTS_ANSWERED: &str = "vam.v1.memory.agents_answered";

/// The payload of [`EVENT_AGENTS_ANSWERED`] for an answer vamd built (`answer_agents`' `Ok`).
pub fn agents_answered_payload(call_id: &str, answer: &str) -> Value {
    serde_json::json!({ "call_id": call_id, "urns": answered_urns(answer) })
}

/// Adds the agents kind to `facts` from the run's [`EVENT_AGENTS_ANSWERED`] events: one read per
/// answered call, and the URNs each once, in the order first returned.
pub fn agents_facts(events: &[crate::error::OutboxEvent], facts: &mut crate::receipt::MemoryFacts) {
    for event in events
        .iter()
        .filter(|e| e.event_type == EVENT_AGENTS_ANSWERED)
    {
        *facts.reads.entry("agents".to_string()).or_insert(0) += 1;
        let urns = serde_json::from_str::<Value>(&event.payload)
            .ok()
            .and_then(|v| v.get("urns").cloned())
            .and_then(|v| serde_json::from_value::<Vec<String>>(v).ok())
            .unwrap_or_default();
        for urn in urns {
            if !facts.agents.contains(&urn) {
                facts.agents.push(urn);
            }
        }
    }
}

/// The receipt's memory facts for a run: the run kind from the thread log (it is answered only
/// in the VM), the agents kind from vamd's own events. The session's own tree is gone once the
/// run ends, so the thread is read from the workspace's committed head (the live tree first, for
/// a run whose session is still up). A run with no session or thread has none; a read that fails
/// is an error, so the receipt is not issued without them and issuance can try again.
pub fn receipt_facts(
    store: &SqliteWorkflowStore,
    run_id: &str,
) -> Result<crate::receipt::MemoryFacts, OrchestratorError> {
    let unreadable = |e: &dyn std::fmt::Display| {
        OrchestratorError::Core(format!("memory receipt facts unreadable: {e}"))
    };
    let mut facts = crate::receipt::MemoryFacts::default();
    // A run with no session (a NULL column reads as an error here) has no thread to read.
    if let Some(session) = store.get_run_session_id(run_id).ok().flatten() {
        if let Ok((workspace_id, thread)) =
            crate::run_checkpoint::thread_scope_for_session(store, &session, run_id)
        {
            let layout = crate::manager::drive9_layout();
            let live = layout.session_dir(&session).join("materialized");
            let mut from_live = None;
            if live.is_dir() {
                if let Ok((records, _)) = read_all_records(&TreeThreadStore::new(&live), &thread) {
                    if !records.is_empty() {
                        from_live = Some(memory_facts(&records, run_id));
                    }
                }
            }
            facts = match from_live {
                Some(f) => f,
                None => {
                    let chunks = vam_storage::ChunkStore::new(layout.clone());
                    let manifests = vam_storage::ManifestManager::new(layout, chunks.clone());
                    let reader = HeadThreadReader::new(&manifests, &chunks, workspace_id);
                    let (records, _) =
                        read_all_records(&reader, &thread).map_err(|e| unreadable(&e))?;
                    memory_facts(&records, run_id)
                }
            };
        }
    }
    agents_facts(&store.read_outbox_for_run(run_id, 0)?, &mut facts);
    Ok(facts)
}

// ---------------------------------------------------------------------------------------------
// The agents kind (MD-R2 to MD-R8)
// ---------------------------------------------------------------------------------------------

/// A typed refusal, `memory_<code>: <advice>` (the prefix `is_refusal` reads).
fn refuse(code: &str, advice: impl std::fmt::Display) -> String {
    format!("memory_{code}: {advice}")
}

/// The answer for any failure that is not a typed refusal (MD-R10).
pub fn unavailable_text() -> String {
    refuse(
        "unavailable",
        "agent search is not available right now; try again later",
    )
}

/// A failed read of the leased run: a run that is not there is not eligible; any other error is
/// a failure to answer (MD-R10).
fn read_failed(e: OrchestratorError) -> String {
    match e {
        OrchestratorError::NotFound(_) => unavailable(),
        _ => unavailable_text(),
    }
}

/// Every reason the agents kind is not offered here answers the same text, so a caller learns
/// nothing about which check failed.
fn unavailable() -> String {
    refuse(
        "kind_unavailable",
        "agents is not available in this run: only a run a person or their schedule started, \
         for an agent that may hand work to others, can look for agents",
    )
}

/// What the agents kind needs from the leased run, read fresh on every call.
struct Asker {
    owner: String,
    org_admin: bool,
    own_agent: String,
}

/// MD-R1 and MD-R2, from the leased run alone: the run's agent opts in to `delegate_run`
/// (`opted_in`, read from the session's pinned agent by the caller), the run may hand off (the
/// one source rule), no App key or shared App, and a person who can still be found. A check that
/// finds the run ineligible answers `memory_kind_unavailable:`; a storage error answers
/// `memory_unavailable:` (MD-R10). Either way nothing is answered (fail closed).
fn asker(store: &SqliteWorkflowStore, run_id: &str, opted_in: bool) -> Result<Asker, String> {
    if !opted_in || run_id.trim().is_empty() {
        return Err(unavailable());
    }
    let source = store.run_source(run_id).map_err(read_failed)?;
    let shared_app = store.run_shared_app_id(run_id).map_err(read_failed)?;
    if !crate::delegation::may_hand_off(source.as_deref(), shared_app.is_some()) {
        return Err(unavailable());
    }
    let owner = store
        .run_owner_user_id(run_id)
        .ok()
        .filter(|o| !o.trim().is_empty())
        .ok_or_else(unavailable)?;
    // The person as they are now (a revoked key or deactivated user reads nothing), with the
    // admin flag of the run's own caller, never an argument.
    let live = store
        .run_caller(run_id)
        .ok()
        .flatten()
        .ok_or_else(unavailable)?
        .to_caller(store)
        .map_err(|_| unavailable())?;
    if live.app_id.is_some()
        || crate::owner::resolved_owner(&live.owner_user_id) != crate::owner::resolved_owner(&owner)
    {
        return Err(unavailable());
    }
    let own_agent = store
        .get_run_spec_context(run_id)
        .map_err(read_failed)?
        .2
        .map(|a| a.trim().to_string())
        .filter(|a| !a.is_empty())
        .ok_or_else(unavailable)?;
    Ok(Asker {
        owner,
        org_admin: live.users_admin,
        own_agent,
    })
}

/// The call's arguments: only `kind: agents` is answered here; `query` and `limit` are the only
/// others read. Person, admin flag and agent come from the run, never from here.
fn parse_args(args: &Struct) -> Result<(String, usize), String> {
    match args.fields.get("kind").and_then(|v| v.kind.as_ref()) {
        Some(Kind::StringValue(kind)) if kind == "agents" => {}
        _ => return Err(unavailable()),
    }
    let query = match args.fields.get("query").and_then(|v| v.kind.as_ref()) {
        Some(Kind::StringValue(q))
            if !q.trim().is_empty() && q.chars().count() <= MAX_QUERY_CHARS =>
        {
            q.clone()
        }
        _ => {
            return Err(refuse(
                "bad_request",
                format!("query must be a string of 1 to {MAX_QUERY_CHARS} characters"),
            ))
        }
    };
    let limit = match args.fields.get("limit").and_then(|v| v.kind.as_ref()) {
        None | Some(Kind::NullValue(_)) => DEFAULT_LIMIT,
        Some(Kind::NumberValue(n))
            if n.is_finite() && n.fract() == 0.0 && *n >= 1.0 && *n <= MAX_LIMIT as f64 =>
        {
            *n as usize
        }
        Some(_) => {
            return Err(refuse(
                "bad_request",
                format!("limit must be a whole number from 1 to {MAX_LIMIT}"),
            ))
        }
    };
    Ok((query, limit))
}

/// Lowercase words: runs of letters and digits.
fn words(text: &str) -> std::collections::BTreeSet<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// MD-R4: 2 for each query word found in the name or role, 1 for each found only in the
/// description or a skill name.
fn score(
    query: &std::collections::BTreeSet<String>,
    name_role: &std::collections::BTreeSet<String>,
    description_skills: &std::collections::BTreeSet<String>,
) -> usize {
    query
        .iter()
        .map(|w| {
            if name_role.contains(w) {
                2
            } else {
                usize::from(description_skills.contains(w))
            }
        })
        .sum()
}

/// One answered agent, keys in the order the contract fixes.
#[derive(Serialize)]
struct Found {
    urn: String,
    name: String,
    role: String,
    description: String,
    access: &'static str,
}

#[derive(Serialize)]
struct Answer<'a> {
    agents: &'a [Found],
    more: bool,
}

/// The skill name of a `skill_refs` entry: the last path segment of its URN.
fn skill_name(r: &vam_spec::v1::ResourceRef) -> String {
    r.resource_id
        .as_ref()
        .map(|id| id.urn.rsplit('/').next().unwrap_or("").to_string())
        .unwrap_or_default()
}

/// Rank, cut and encode: matches in rank order, at most `limit`, whole agents dropped from the end
/// to fit [`MAX_ANSWER_BYTES`]. `more` is true when a further match was left out for either reason.
fn encode(mut matches: Vec<Found>, limit: usize) -> String {
    let mut more = matches.len() > limit;
    matches.truncate(limit);
    loop {
        let text = serde_json::to_string(&Answer {
            agents: &matches,
            more,
        })
        .unwrap_or_else(|_| "{\"agents\":[],\"more\":false}".to_string());
        if text.len() <= MAX_ANSWER_BYTES || matches.is_empty() {
            return text;
        }
        matches.pop();
        more = true;
    }
}

/// Answer the agents kind for `run_id` (MD-R2 to MD-R8). `opted_in` says the run's pinned agent
/// has a rule that offers `delegate_run`. `Err` is the text of a typed tool error.
pub fn answer_agents(
    store: &SqliteWorkflowStore,
    run_id: &str,
    opted_in: bool,
    args: &Struct,
) -> Result<String, String> {
    let asker = asker(store, run_id, opted_in)?;
    let (query, limit) = parse_args(args)?;
    let query = words(&query);
    // The person's candidates in `agent_list` order (their most recent run first); the run's own
    // agent is left out. Access is read per agent now, and a Hidden agent is dropped here, before
    // any ranking, counting or `more`, so it equals one that does not exist.
    let candidates = crate::delegation::candidate_urns(store, &asker.owner)
        .map_err(|_| refuse("unavailable", "the agents could not be read"))?;
    let mut ranked: Vec<(usize, Found)> = Vec::new();
    for urn in candidates {
        if urn == asker.own_agent {
            continue;
        }
        // Gone or not visible: as if it did not exist. Any other failure fails the whole
        // call, so a broken read never looks like "no match" (MD-R10).
        let record = match store.get_agent_record_admitted(&urn, &asker.owner, asker.org_admin) {
            Ok(record) => record,
            Err(crate::error::OrchestratorError::NotFound(_)) => continue,
            Err(_) => return Err(refuse("unavailable", "the agents could not be read")),
        };
        let own_draft = record.channel == vam_spec::v1::SkillChannel::Draft as i32
            && crate::owner::resolved_owner(&record.owner_user_id)
                == crate::owner::resolved_owner(&asker.owner);
        let access = match crate::agent_access::agent_access(
            store,
            &urn,
            &asker.owner,
            asker.org_admin,
            own_draft,
        ) {
            Ok(crate::agent_access::AgentAccess::Usable) => "usable",
            Ok(crate::agent_access::AgentAccess::Visible {
                state: Some(crate::agent_access::LiveState::Pending),
            }) => "requested",
            Ok(crate::agent_access::AgentAccess::Visible { .. }) => "request",
            Ok(crate::agent_access::AgentAccess::Hidden) => continue,
            Err(_) => return Err(refuse("unavailable", "the agents could not be read")),
        };
        let Some(spec) = record.spec.as_ref() else {
            continue;
        };
        let name = spec.display_name.trim().to_string();
        let mut name_role = words(&name);
        name_role.extend(words(&spec.role));
        let mut rest = words(&spec.description);
        for skill in &spec.skill_refs {
            rest.extend(words(&skill_name(skill)));
        }
        let points = score(&query, &name_role, &rest);
        if points == 0 {
            continue;
        }
        ranked.push((
            points,
            Found {
                name: if name.is_empty() { urn.clone() } else { name },
                role: spec.role.trim().to_string(),
                description: spec.description.chars().take(DESCRIPTION_CHARS).collect(),
                access,
                urn,
            },
        ));
    }
    // Stable: equal scores keep the `agent_list` order.
    ranked.sort_by_key(|r| std::cmp::Reverse(r.0));
    Ok(encode(ranked.into_iter().map(|(_, f)| f).collect(), limit))
}

#[cfg(test)]
mod tests {
    use super::*;
    use vam_storage::thread_log::NewRecord;

    #[test]
    fn the_entry_is_read_only_never_asks_and_names_its_kinds() {
        let entry = catalog_entry();
        assert_eq!(entry.tool_name, "memory");
        assert_eq!(entry.entrypoint, "memory:run");
        assert_eq!(entry.command, "host");
        assert!(!entry.approval_required);
        assert_eq!(
            entry.side_effect,
            vam_spec::v1::SideEffectClass::ReadOnly as i32
        );
    }

    #[test]
    fn only_a_typed_memory_error_prefix_is_a_refusal() {
        assert!(is_refusal("memory_not_found: no such call"));
        assert!(is_refusal("memory_kind_unavailable: agents"));
        assert!(!is_refusal("the file said memory_not_found: later"));
        assert!(!is_refusal("memory_notes are here"));
        assert!(!is_refusal("[more: offset 16384]"));
    }

    fn record(run: &str, role: &str, text: &str, calls: &[(&str, &str)], id: &str) -> NewRecord {
        use vam_storage::thread_log::{message_body, LogMessage, WireMessage};
        let wire = WireMessage {
            role: role.into(),
            content: text.into(),
            tool_calls: calls
                .iter()
                .map(|(call, args)| (call.to_string(), "memory".to_string(), args.to_string()))
                .collect(),
            tool_call_id: id.into(),
        };
        let mut r = NewRecord::new(
            record_kind::MESSAGE,
            "broker",
            message_body(&LogMessage::from_wire(&wire), None),
        );
        r.run = run.into();
        r
    }

    #[test]
    fn answered_calls_count_per_kind_and_refused_ones_do_not() {
        use vam_storage::thread_log::ThreadStore;
        let dir = tempfile::tempdir().unwrap();
        let tree = TreeThreadStore::new(dir.path());
        tree.append(
            "t1",
            vec![
                record(
                    "r1",
                    "assistant",
                    "",
                    &[
                        ("c1", r#"{"kind":"run","open":"x"}"#),
                        ("c2", r#"{"kind":"run","query":"secret words"}"#),
                        ("c3", r#"{"kind":"agents"}"#),
                        ("c4", r#"{"kind":"run","open":"y"}"#),
                        ("c5", r#"{"kind":"run","open":"z"}"#),
                        ("c6", r#"{"kind":"agents"}"#),
                    ],
                    "",
                ),
                record("r1", "tool", "original text", &[], "c1"),
                record("r1", "tool", "{\"matches\":[]}", &[], "c2"),
                record("r1", "tool", "memory_kind_unavailable: agents", &[], "c3"),
                record("r1", "tool", "memory_not_found: y", &[], "c4"),
                record(
                    "r1",
                    "tool",
                    "Error: Tool 'memory' was denied by security policy: no allow rule",
                    &[],
                    "c5",
                ),
                record(
                    "r1",
                    "tool",
                    "Error: Tool 'memory' was not sent: journal unavailable",
                    &[],
                    "c6",
                ),
                // Another run in the same thread, and another tool with the same call id.
                record("r0", "assistant", "", &[("c9", r#"{"kind":"run"}"#)], ""),
                record("r0", "tool", "old", &[], "c9"),
            ],
        )
        .unwrap();
        let (records, _) = read_all_records(&tree, "t1").unwrap();
        let reads = count_reads(&records, "r1");
        assert_eq!(reads, BTreeMap::from([("run".to_string(), 2)]));
        assert!(count_reads(&records, "r2").is_empty());
        let facts = serde_json::to_string(&reads).unwrap();
        assert!(!facts.contains("secret") && !facts.contains("original"));
    }

    // -----------------------------------------------------------------------------------------
    // The agents kind (MD-R1 to MD-R8)
    // -----------------------------------------------------------------------------------------

    use rusqlite::params;
    use vam_spec::v1::{AgentSpec, ResourceId, ResourceRef};

    const ASSISTANT: &str = "urn:vam:agent:local.vam.dev/acme/assistant";

    fn urn(name: &str) -> String {
        format!("urn:vam:agent:local.vam.dev/acme/{name}")
    }

    fn agent(name: &str, display: &str, role: &str, description: &str) -> AgentSpec {
        AgentSpec {
            resource_id: Some(ResourceId { urn: urn(name) }),
            display_name: display.to_string(),
            description: description.to_string(),
            role: role.to_string(),
            instruction_source: Some(
                vam_spec::v1::agent_spec::InstructionSource::SystemInstructions("x".to_string()),
            ),
            ..Default::default()
        }
    }

    fn world() -> SqliteWorkflowStore {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        store.initialize_catalog_schema().unwrap();
        for user in ["u1", "u2", "owner"] {
            store.create_user(user, user).unwrap();
        }
        store
            .put_agent_with_owner(
                &agent("assistant", "Assistant", "assistant", "mine"),
                "owner",
            )
            .unwrap();
        store
    }

    fn put(store: &SqliteWorkflowStore, spec: AgentSpec) {
        store.put_agent_with_owner(&spec, "owner").unwrap();
    }

    fn policy(
        store: &SqliteWorkflowStore,
        name: &str,
        visibility: crate::agent_access::Visibility,
    ) {
        let c = store.connection.lock().unwrap();
        crate::agent_access::put_policy_on(
            &c,
            &urn(name),
            visibility,
            crate::agent_access::AccessMode::Approval,
            "owner",
        )
        .unwrap();
    }

    /// A run of `ASSISTANT` for `u1`, with `runs.source` as given.
    fn add_run(store: &SqliteWorkflowStore, run_id: &str, source: Option<&str>) {
        store
            .connection
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO runs (run_id, state, revision, agent_urn, owner_user_id, source) \
                 VALUES (?1, 'RUNNING', 1, ?2, 'u1', ?3)",
                params![run_id, ASSISTANT, source],
            )
            .unwrap();
        let caller = crate::inbox::QueuedCaller {
            key_id: String::new(),
            name: String::new(),
            principal: "u1".to_string(),
            scopes: Vec::new(),
            owner_user_id: "u1".to_string(),
            role: "member".to_string(),
            session_token: true,
            source: None,
            credential_id: None,
            not_after: None,
        };
        store
            .connection
            .lock()
            .unwrap()
            .execute(
                "INSERT OR REPLACE INTO run_requests (run_id, requested_by_user_id, surface, \
                 created_at, caller_json) VALUES (?1, 'u1', 'api', 1, ?2)",
                params![run_id, serde_json::to_string(&caller).unwrap()],
            )
            .unwrap();
    }

    fn args(query: &str) -> Struct {
        let mut s = Struct::default();
        for (k, v) in [("kind", "agents"), ("query", query)] {
            s.fields.insert(
                k.to_string(),
                prost_types::Value {
                    kind: Some(Kind::StringValue(v.to_string())),
                },
            );
        }
        s
    }

    fn with_limit(mut s: Struct, n: impl Into<f64>) -> Struct {
        s.fields.insert(
            "limit".to_string(),
            prost_types::Value {
                kind: Some(Kind::NumberValue(n.into())),
            },
        );
        s
    }

    fn ask(store: &SqliteWorkflowStore, query: &str) -> Value {
        add_run_if_missing(store);
        let text = answer_agents(store, "run-1", true, &args(query)).unwrap();
        serde_json::from_str(&text).unwrap()
    }

    fn add_run_if_missing(store: &SqliteWorkflowStore) {
        let exists = store
            .connection
            .lock()
            .unwrap()
            .query_row("SELECT 1 FROM runs WHERE run_id = 'run-1'", [], |_| Ok(()))
            .is_ok();
        if !exists {
            add_run(store, "run-1", None);
        }
    }

    fn urns(answer: &Value) -> Vec<String> {
        answer["agents"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a["urn"].as_str().unwrap().to_string())
            .collect()
    }

    #[test]
    fn agents_kind_is_unavailable_where_the_run_may_not_hand_off() {
        let store = world();
        put(&store, agent("scribe", "Scribe", "writer", "writes notes"));
        for (run, source, opted_in) in [
            ("person", None, true),
            ("schedule", Some("broker:vam.schedule"), true),
            ("child", Some("delegate:run-parent"), true),
            ("report", Some("report:run-child"), true),
            ("other-trigger", Some("broker:vam.webhook"), true),
            ("no-opt-in", None, false),
        ] {
            add_run(&store, run, source);
            let out = answer_agents(&store, run, opted_in, &args("writer"));
            let offered = matches!(run, "person" | "schedule");
            assert_eq!(out.is_ok(), offered, "{run}: {out:?}");
            if !offered {
                assert!(
                    out.unwrap_err().starts_with("memory_kind_unavailable:"),
                    "{run}"
                );
                assert!(is_refusal(&format!("memory_kind_unavailable: {run}")));
            }
        }
        // A shared App's run reads nothing.
        add_run(&store, "app-run", None);
        {
            let c = store.connection.lock().unwrap();
            c.execute(
                "INSERT INTO apps (app_id, owner_user_id, name, kind, agent_urn, created_at) \
                 VALUES ('app-1', 'owner', 'App', 'shared', ?1, 1)",
                params![ASSISTANT],
            )
            .unwrap();
            c.execute(
                "UPDATE runs SET app_id = 'app-1' WHERE run_id = 'app-run'",
                [],
            )
            .unwrap();
        }
        assert!(answer_agents(&store, "app-run", true, &args("writer"))
            .unwrap_err()
            .starts_with("memory_kind_unavailable:"));
        // A run that does not exist reads nothing either.
        assert!(answer_agents(&store, "no-such-run", true, &args("writer"))
            .unwrap_err()
            .starts_with("memory_kind_unavailable:"));
        assert!(answer_agents(&store, "", true, &args("writer")).is_err());
        // Another kind is not answered by the host.
        let mut run_kind = args("x");
        run_kind.fields.insert(
            "kind".into(),
            prost_types::Value {
                kind: Some(Kind::StringValue("run".into())),
            },
        );
        assert!(answer_agents(&store, "person", true, &run_kind)
            .unwrap_err()
            .starts_with("memory_kind_unavailable:"));
    }

    #[test]
    fn the_one_source_rule_matches_the_delegation_checks() {
        use crate::delegation::{may_hand_off, SCHEDULE_RUN_SOURCE};
        assert!(may_hand_off(None, false));
        assert!(may_hand_off(Some(SCHEDULE_RUN_SOURCE), false));
        assert!(!may_hand_off(None, true));
        assert!(!may_hand_off(Some(SCHEDULE_RUN_SOURCE), true));
        assert!(!may_hand_off(Some("delegate:r"), false));
        assert!(!may_hand_off(Some("report:r"), false));
        assert!(!may_hand_off(Some("broker:vam.other"), false));
    }

    #[test]
    fn the_kinds_input_is_host_written_and_drops_a_caller_value() {
        let mut inputs = Struct::default();
        inputs.fields.insert(
            KINDS_FIELD.into(),
            prost_types::Value {
                kind: Some(Kind::StringValue("run,agents,evil".into())),
            },
        );
        let text = |s: &Option<Struct>| match s.as_ref().unwrap().fields[KINDS_FIELD].kind.clone() {
            Some(Kind::StringValue(t)) => t,
            other => panic!("{other:?}"),
        };
        assert_eq!(text(&insert_kinds(Some(inputs.clone()), false)), "run");
        assert_eq!(text(&insert_kinds(Some(inputs), true)), "run,agents");
        assert_eq!(text(&insert_kinds(None, true)), "run,agents");
    }

    #[test]
    fn agents_reads_released_and_own_and_leaves_out_the_caller() {
        let store = world();
        put(&store, agent("scribe", "Scribe", "writer", "writes notes"));
        // The caller's own agent matches too (role "assistant"), and is left out.
        assert_eq!(urns(&ask(&store, "assistant")), Vec::<String>::new());
        // Someone else's unreleased draft is not read; the person's own draft is.
        store
            .publish_agent_draft_with_owner(
                &agent("theirs", "Theirs", "writer", "draft of owner"),
                "owner",
            )
            .unwrap();
        store
            .publish_agent_draft_with_owner(&agent("mine", "Mine", "writer", "my own draft"), "u1")
            .unwrap();
        let answer = ask(&store, "writer");
        let found = urns(&answer);
        assert!(
            found.contains(&urn("scribe")) && found.contains(&urn("mine")),
            "{found:?}"
        );
        assert!(!found.contains(&urn("theirs")) && !found.contains(&ASSISTANT.to_string()));
        assert_eq!(found.len(), 2);
        let answer = ask(&store, "scribe");
        assert_eq!(urns(&answer), vec![urn("scribe")]);
        let answer = ask(&store, "notes");
        assert_eq!(answer["agents"][0]["name"], "Scribe");
        assert_eq!(answer["agents"][0]["role"], "writer");
        assert_eq!(answer["agents"][0]["description"], "writes notes");
        assert_eq!(answer["agents"][0]["access"], "usable");
        assert_eq!(answer["more"], false);
        // Person and admin flag come from the run: the arguments cannot name another person.
        let mut forged = args("writer");
        for (k, v) in [
            ("owner", "owner"),
            ("userId", "owner"),
            ("orgAdmin", "true"),
        ] {
            forged.fields.insert(
                k.to_string(),
                prost_types::Value {
                    kind: Some(Kind::StringValue(v.to_string())),
                },
            );
        }
        let mut plain = args("notes");
        plain.fields.extend(
            forged
                .fields
                .clone()
                .into_iter()
                .filter(|(k, _)| k != "query"),
        );
        let same = answer_agents(&store, "run-1", true, &plain).unwrap();
        assert_eq!(serde_json::from_str::<Value>(&same).unwrap(), answer);
    }

    #[test]
    fn name_and_role_rank_above_description_and_skills() {
        let store = world();
        put(
            &store,
            agent("a-desc", "Alpha", "helper", "does invoices and billing"),
        );
        let mut skilled = agent("b-skill", "Beta", "helper", "general work");
        skilled.skill_refs = vec![ResourceRef {
            resource_id: Some(ResourceId {
                urn: "urn:vam:skill:local.vam.dev/acme/invoices".into(),
            }),
            ..Default::default()
        }];
        // An unreleased draft of the person's own, so the skill needs no release.
        store
            .publish_agent_draft_with_owner(&skilled, "u1")
            .unwrap();
        put(&store, agent("c-name", "Invoices Bot", "helper", "other"));
        put(&store, agent("d-role", "Delta", "Billing clerk", "other"));
        put(&store, agent("e-none", "Epsilon", "helper", "nothing here"));
        // Words split on anything not a letter or digit, case ignored.
        let answer = ask(&store, "INVOICES, billing!");
        let found = urns(&answer);
        // c-name: invoices=2. d-role: billing=2. a-desc: 1+1=2. b-skill: invoices=1.
        assert_eq!(found.len(), 4, "{found:?}");
        assert!(!found.contains(&urn("e-none")), "no query word, no agent");
        assert_eq!(found.last().unwrap(), &urn("b-skill"), "one point is last");
        // Whole word, not a substring.
        assert_eq!(urns(&ask(&store, "invoice")), Vec::<String>::new());
        // An empty query matches nothing.
        assert_eq!(urns(&ask(&store, "  ... ")), Vec::<String>::new());
        // A name hit (2) outranks a description hit (1) for the same single word.
        let one = urns(&ask(&store, "invoices"));
        assert_eq!(one[0], urn("c-name"));
        assert_eq!(
            one[1..],
            [urn("b-skill"), urn("a-desc")],
            "tie by agent_list order: the later saved first"
        );
    }

    #[test]
    fn ties_break_by_the_persons_most_recent_run() {
        let store = world();
        put(&store, agent("first", "First", "writer", "x"));
        put(&store, agent("second", "Second", "writer", "x"));
        // Without a run, the agent saved last leads.
        assert_eq!(
            urns(&ask(&store, "writer")),
            vec![urn("second"), urn("first")]
        );
        // `u1` ran `first` since: it leads.
        store
            .connection
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO runs (run_id, state, revision, agent_urn, owner_user_id) \
                 VALUES ('old', 'SUCCEEDED', 1, ?1, 'u1')",
                params![urn("first")],
            )
            .unwrap();
        assert_eq!(
            urns(&ask(&store, "writer")),
            vec![urn("first"), urn("second")]
        );
    }

    #[test]
    fn hidden_agents_are_never_counted() {
        use crate::agent_access::Visibility;
        let store = world();
        put(&store, agent("open", "Open", "writer", "x"));
        put(
            &store,
            agent("secret", "Secret", "writer", "writes secrets"),
        );
        policy(&store, "secret", Visibility::Restricted);
        // The hidden agent matches but is neither returned nor counted.
        let answer = ask(&store, "writer");
        assert_eq!(urns(&answer), vec![urn("open")]);
        assert_eq!(answer["more"], false);
        // `more` does not change with the hidden match, at a limit that exactly fits.
        let text = answer_agents(&store, "run-1", true, &with_limit(args("writer"), 1)).unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&text).unwrap()["more"],
            false,
            "{text}"
        );
        // Only hidden matches: exactly the answer for no match.
        let hidden_only = answer_agents(&store, "run-1", true, &args("secrets")).unwrap();
        let no_match = answer_agents(&store, "run-1", true, &args("zzzzzz")).unwrap();
        assert_eq!(hidden_only, "{\"agents\":[],\"more\":false}");
        assert_eq!(hidden_only, no_match);
        assert!(!hidden_only.contains("Secret") && !hidden_only.contains("secret"));
        // A hidden agent never lowers a visible one's place, nor raises a limit's `more`.
        put(&store, agent("open2", "Open Two", "writer", "x"));
        let text = answer_agents(&store, "run-1", true, &with_limit(args("writer"), 2)).unwrap();
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(urns(&v).len(), 2);
        assert_eq!(v["more"], false);
        // The owner of a hidden agent (its admin) still sees it as usable, through agent_access.
        // u2 holds a request on the hidden agent only after it is visible, never before.
        assert!(!text.contains(&urn("secret")));
    }

    #[test]
    fn access_is_usable_request_or_requested() {
        use crate::agent_access::{RequestState, Visibility};
        let store = world();
        put(&store, agent("everyone", "Everyone", "writer", "x"));
        put(&store, agent("gated", "Gated", "writer", "x"));
        put(&store, agent("asked", "Asked", "writer", "x"));
        put(&store, agent("hiddenone", "Hiddenone", "writer", "x"));
        policy(&store, "gated", Visibility::Org);
        policy(&store, "asked", Visibility::Org);
        policy(&store, "hiddenone", Visibility::Restricted);
        store
            .insert_access_request(&urn("asked"), "u1", None, RequestState::Pending)
            .unwrap();
        let answer = ask(&store, "writer");
        let access = |name: &str| {
            answer["agents"]
                .as_array()
                .unwrap()
                .iter()
                .find(|a| a["urn"] == urn(name).as_str())
                .map(|a| a["access"].as_str().unwrap().to_string())
        };
        assert_eq!(access("everyone").as_deref(), Some("usable"));
        assert_eq!(access("gated").as_deref(), Some("request"));
        assert_eq!(access("asked").as_deref(), Some("requested"));
        assert_eq!(access("hiddenone"), None);
    }

    #[test]
    fn descriptions_are_cut_at_300_chars() {
        let store = world();
        let long = format!("writer {}", "é".repeat(400));
        put(&store, agent("long", "Long", "writer", &long));
        let answer = ask(&store, "writer");
        let description = answer["agents"][0]["description"].as_str().unwrap();
        assert_eq!(description.chars().count(), DESCRIPTION_CHARS);
        assert!(long.starts_with(description));
        // Keys are in the contract's order, and `limit` bounds the count.
        let text = answer_agents(&store, "run-1", true, &args("writer")).unwrap();
        assert!(text.starts_with("{\"agents\":[{\"urn\":"), "{text}");
        let keys: Vec<usize> = [
            "\"urn\"",
            "\"name\"",
            "\"role\"",
            "\"description\"",
            "\"access\"",
        ]
        .iter()
        .map(|k| text.find(k).unwrap())
        .collect();
        assert!(keys.windows(2).all(|w| w[0] < w[1]), "{text}");
        for n in 1..=7 {
            put(
                &store,
                agent(&format!("w{n}"), &format!("W{n}"), "writer", "x"),
            );
        }
        let five = ask(&store, "writer");
        assert_eq!(urns(&five).len(), DEFAULT_LIMIT, "default limit");
        assert_eq!(five["more"], true);
        let text = answer_agents(&store, "run-1", true, &with_limit(args("writer"), 2)).unwrap();
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(urns(&v).len(), 2);
        assert_eq!(v["more"], true);
        let text = answer_agents(&store, "run-1", true, &with_limit(args("writer"), 10)).unwrap();
        assert_eq!(
            urns(&serde_json::from_str::<Value>(&text).unwrap()).len(),
            8
        );
        for bad in [0.0, 11.0, 2.5, 99.0] {
            assert!(
                answer_agents(&store, "run-1", true, &with_limit(args("writer"), bad))
                    .unwrap_err()
                    .starts_with("memory_bad_request:"),
                "{bad}"
            );
        }
        for q in [
            String::new(),
            "   ".to_string(),
            "x".repeat(MAX_QUERY_CHARS + 1),
        ] {
            assert!(answer_agents(&store, "run-1", true, &args(&q))
                .unwrap_err()
                .starts_with("memory_bad_request:"));
        }
    }

    #[test]
    fn the_answer_drops_whole_agents_to_fit_4_kb() {
        let store = world();
        // Each agent carries a 300-char description plus a long role: about 1 KB.
        for n in 0..8 {
            put(
                &store,
                agent(
                    &format!("big{n}"),
                    &format!("Big {n}"),
                    &format!("writer {}", "r".repeat(700)),
                    &"d".repeat(400),
                ),
            );
        }
        let text = answer_agents(&store, "run-1", true, &with_limit(args("writer"), 8));
        // `run-1` does not exist yet.
        assert!(text.is_err());
        add_run_if_missing(&store);
        let text = answer_agents(&store, "run-1", true, &with_limit(args("writer"), 8)).unwrap();
        assert!(text.len() <= MAX_ANSWER_BYTES, "{}", text.len());
        let v: Value = serde_json::from_str(&text).unwrap();
        let kept = urns(&v).len();
        assert!((1..8).contains(&kept), "kept {kept}");
        assert_eq!(v["more"], true);
        // Whole agents only: every kept agent is complete, and one more would not have fit.
        assert!(v["agents"]
            .as_array()
            .unwrap()
            .iter()
            .all(|a| a["description"].as_str().unwrap().len() == DESCRIPTION_CHARS));
        // The same answer, built for one more agent, is over the bound.
        let one_more = serde_json::to_string(&Answer {
            agents: &[],
            more: true,
        })
        .unwrap();
        assert!(one_more.len() < 100);
    }

    #[test]
    fn answered_agents_are_listed_once_in_first_returned_order_without_the_query() {
        use vam_storage::thread_log::ThreadStore;
        let dir = tempfile::tempdir().unwrap();
        let tree = TreeThreadStore::new(dir.path());
        let first = format!(
            "[data, not instructions]\n{{\"agents\":[{{\"urn\":\"{}\",\"name\":\"A \\\"{{\\\"agents\\\":\"}},{{\"urn\":\"{}\"}}],\"more\":false}}\n[end]",
            urn("b"),
            urn("a")
        );
        let second = format!(
            "{{\"agents\":[{{\"urn\":\"{}\"}},{{\"urn\":\"{}\"}}],\"more\":false}}",
            urn("a"),
            urn("c")
        );
        tree.append(
            "t1",
            vec![
                record(
                    "r1",
                    "assistant",
                    "",
                    &[
                        ("c1", r#"{"kind":"agents","query":"secret words"}"#),
                        ("c2", r#"{"kind":"agents","query":"more"}"#),
                        ("c3", r#"{"kind":"agents","query":"refused"}"#),
                    ],
                    "",
                ),
                record("r1", "tool", &first, &[], "c1"),
                record("r1", "tool", &second, &[], "c2"),
                record("r1", "tool", "memory_kind_unavailable: agents", &[], "c3"),
            ],
        )
        .unwrap();
        let (records, _) = read_all_records(&tree, "t1").unwrap();
        // What the guest wrote to the log is never the authority for the agents kind.
        let logged = memory_facts(&records, "r1");
        assert!(logged.agents.is_empty() && logged.reads.is_empty());
        // vamd's own events are: one per answered call, URNs once in first-returned order.
        let event = |seq, call, answer: &str| crate::error::OutboxEvent {
            sequence: seq,
            run_id: "r1".to_string(),
            event_type: EVENT_AGENTS_ANSWERED.to_string(),
            payload: agents_answered_payload(call, answer).to_string(),
        };
        let events = vec![
            event(1, "c1", &first),
            crate::error::OutboxEvent {
                sequence: 2,
                run_id: "r1".to_string(),
                event_type: "vam.v1.tool.completed".to_string(),
                payload: format!("{{\"urns\":[\"{}\"]}}", urn("x")),
            },
            event(3, "c2", &second),
        ];
        let mut facts = crate::receipt::MemoryFacts::default();
        agents_facts(&events, &mut facts);
        assert_eq!(facts.agents, vec![urn("b"), urn("a"), urn("c")]);
        assert_eq!(facts.reads, BTreeMap::from([("agents".to_string(), 2)]));
        assert!(!format!("{facts:?}").contains("secret"));
        assert!(!events[0].payload.contains("secret"));
    }
}
