//! The `memory` agent tool, host side (MC-1.2).
//!
//! The tool itself runs in the guest, over the run's own context; the host only advertises
//! it and counts its answered calls for the receipt. It is read-only and never asks. It is
//! decided like any other built-in: a `builtin:memory` deny rule, or `default: deny` with no
//! allow rule for it, leaves it out (no opt-in rule, unlike `notifications_list`).

use std::collections::BTreeMap;

use serde_json::Value;
use vam_storage::thread_log::{
    kind as record_kind, read_all_records, records_without_rollbacks, HeadThreadReader, Part,
    Record, TreeThreadStore, MAIN_LANE,
};

use crate::session::ToolCatalogEntry;
use crate::workflow::SqliteWorkflowStore;

pub const TOOL: &str = "memory";
/// The kinds vamd offers. Carried in the catalog entry's `entrypoint` as `memory:<kinds>`;
/// a guest reads an empty or unknown value as `run`. M2 adds `agents`.
pub const KINDS: &[&str] = &["run"];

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
fn is_refusal(result: &str) -> bool {
    let Some(rest) = result.trim_start().strip_prefix("memory_") else {
        return false;
    };
    let reason = rest.split(':').next().unwrap_or("");
    rest.contains(':')
        && !reason.is_empty()
        && reason.chars().all(|c| c.is_ascii_lowercase() || c == '_')
}

fn call_kind(arguments: &str) -> Option<String> {
    let value: Value = serde_json::from_str(arguments).ok()?;
    value.get("kind")?.as_str().map(str::to_string)
}

/// Answered `memory` calls of `run_id` per kind, from the thread log's records (OQ4). Never
/// reads a query or a returned text beyond the error prefix.
pub fn count_reads(records: &[Record], run_id: &str) -> BTreeMap<String, u64> {
    let mut calls: BTreeMap<String, Option<String>> = BTreeMap::new();
    let mut reads = BTreeMap::new();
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
                    if let Some(kind) = kind.filter(|_| !is_refusal(&text)) {
                        *reads.entry(kind).or_insert(0) += 1;
                    }
                }
                _ => {}
            }
        }
    }
    reads
}

/// The receipt's memory facts for a run. The session's own tree is gone once the run ends, so
/// the thread is read from the workspace's committed head (the live tree first, for a run whose
/// session is still up). A read that fails leaves them empty (a receipt is still issued).
pub fn receipt_facts(store: &SqliteWorkflowStore, run_id: &str) -> crate::receipt::MemoryFacts {
    let read = || -> Option<BTreeMap<String, u64>> {
        let session = store.get_run_session_id(run_id).ok().flatten()?;
        let (workspace_id, thread) =
            crate::run_checkpoint::thread_scope_for_session(store, &session, run_id).ok()?;
        let layout = crate::manager::drive9_layout();
        let live = layout.session_dir(&session).join("materialized");
        if live.is_dir() {
            if let Ok((records, _)) = read_all_records(&TreeThreadStore::new(&live), &thread) {
                if !records.is_empty() {
                    return Some(count_reads(&records, run_id));
                }
            }
        }
        let chunks = vam_storage::ChunkStore::new(layout.clone());
        let manifests = vam_storage::ManifestManager::new(layout, chunks.clone());
        let reader = HeadThreadReader::new(&manifests, &chunks, workspace_id);
        let (records, _) = read_all_records(&reader, &thread).ok()?;
        Some(count_reads(&records, run_id))
    };
    crate::receipt::MemoryFacts {
        reads: read().unwrap_or_default(),
    }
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
                    ],
                    "",
                ),
                record("r1", "tool", "original text", &[], "c1"),
                record("r1", "tool", "{\"matches\":[]}", &[], "c2"),
                record("r1", "tool", "memory_kind_unavailable: agents", &[], "c3"),
                record("r1", "tool", "memory_not_found: y", &[], "c4"),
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
}
