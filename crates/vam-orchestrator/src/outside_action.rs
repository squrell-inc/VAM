//! The start of an outside-effect action (OA-R7 to OA-R15, design `pages-actions.md` section 4).
//!
//! [`start`] checks one press against the page version's pinned `page.json`, builds the tool args
//! from the manifest alone, writes the `awaiting_confirm` row and answers with the confirm text.
//! It sends nothing to the tool: [`crate::outside_action_confirm`] does that on the owner's
//! confirm.

use std::sync::Arc;

use serde_json::{json, Map, Value};

use crate::app_call::{check_rate, pinned_manifest, rate_limiter, storage_unavailable};
use crate::app_manifest::{pointer_segment, whole_slot};
use crate::page_calls::{
    check_input, input_hash, NewOutsideAction, OutsideBegun, Reply, CONFIRM_PREFIX,
};
use crate::pages::PageRow;
use crate::workflow::SqliteWorkflowStore;

/// A confirm lives this long (OA-R7).
pub const CONFIRM_TTL_SECS: i64 = 5 * 60;
/// Node override of [`CONFIRM_TTL_SECS`], in seconds (tests and scenarios use a few seconds).
pub const CONFIRM_TTL_ENV: &str = "VAMD_ACTION_CONFIRM_SECS";

/// How long a confirm lives: [`CONFIRM_TTL_ENV`] when it is a positive number, else 5 minutes.
pub fn confirm_ttl_secs() -> i64 {
    std::env::var(CONFIRM_TTL_ENV)
        .ok()
        .and_then(|v| v.trim().parse::<i64>().ok())
        .filter(|secs| *secs > 0)
        .unwrap_or(CONFIRM_TTL_SECS)
}

/// The built args of each confirm that is still open, kept in memory only: the call record
/// holds the args' digest and never the args (design section 3). An entry leaves when its
/// confirm is decided or has expired. A vamd restart forgets them, so a confirm made before it
/// fails with nothing sent.
fn pending_args() -> &'static std::sync::Mutex<std::collections::HashMap<String, (i64, Value)>> {
    static ARGS: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<String, (i64, Value)>>,
    > = std::sync::OnceLock::new();
    ARGS.get_or_init(Default::default)
}

fn keep_args(confirm_id: &str, expires_at: i64, args: Value) {
    let now = now_secs();
    let mut map = pending_args()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    map.retain(|_, (expires, _)| *expires > now);
    map.insert(confirm_id.to_string(), (expires_at, args));
}

/// Keeps the args of a confirm that waits on an approval until `keep_until` (OA-R21).
pub(crate) fn keep_args_for_approval(confirm_id: &str, keep_until: i64, args: Value) {
    keep_args(confirm_id, keep_until, args);
}

/// Takes the args kept for `confirm_id` (they are used once).
pub(crate) fn take_args(confirm_id: &str) -> Option<Value> {
    pending_args()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .remove(confirm_id)
        .map(|(_, args)| args)
}

/// Drops the args kept for `confirm_id` (cancelled or expired).
pub(crate) fn forget_args(confirm_id: &str) {
    let _ = take_args(confirm_id);
}
/// The most `values` a start may carry, in bytes of JSON (OA-R13).
pub const MAX_VALUES_BYTES: usize = 16 * 1024;
/// Longest `value` shown on a confirm line, in characters.
pub const MAX_CONFIRM_VALUE_CHARS: usize = 500;

/// A start that reached the route: the checked page and what the caller sent.
pub struct StartJob {
    pub store: Arc<SqliteWorkflowStore>,
    pub page: PageRow,
    /// The authenticated caller's owner id.
    pub caller: String,
    pub name: String,
    pub values: Value,
    pub key: String,
}

pub(crate) fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn rfc3339(secs: i64) -> String {
    chrono::DateTime::from_timestamp(secs, 0)
        .map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
        .unwrap_or_default()
}

/// The tool args from the manifest's `args`, each whole-string `{value}` slot replaced by the
/// checked value (OA-R9). Nothing but `values` comes from the frame. A slot whose optional
/// value was not sent leaves out its key (or list item).
pub fn build_args(args: &Value, values: &Map<String, Value>) -> Value {
    fill(args, values).unwrap_or_else(|| Value::Object(Map::new()))
}

fn fill(node: &Value, values: &Map<String, Value>) -> Option<Value> {
    match node {
        Value::String(s) => match whole_slot(s) {
            Some(slot) => values.get(slot).cloned(),
            None => Some(node.clone()),
        },
        Value::Object(m) => Some(Value::Object(
            m.iter()
                .filter_map(|(k, v)| fill(v, values).map(|v| (k.clone(), v)))
                .collect(),
        )),
        Value::Array(items) => Some(Value::Array(
            items.iter().filter_map(|v| fill(v, values)).collect(),
        )),
        other => Some(other.clone()),
    }
}

/// The `args [{name, value}]` lines of a confirm: one per top-level arg, in vamd's text.
pub fn confirm_lines(args: &Value) -> Vec<Value> {
    let Some(map) = args.as_object() else {
        return Vec::new();
    };
    map.iter()
        .map(|(name, v)| {
            let text = match v {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            json!({
                "name": name,
                "value": crate::page_calls::clip_chars(&text, MAX_CONFIRM_VALUE_CHARS),
            })
        })
        .collect()
}

pub(crate) fn sha256_hex(text: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn bad_values(field: &str, message: impl Into<String>) -> Reply {
    Reply::error(400, "InvalidArgument", "input_invalid", message)
        .with("field", Value::String(field.to_string()))
}

fn not_found(code: &str, message: &str) -> Reply {
    Reply::error(404, "NotFound", code, message)
}

fn precondition(reason: &str, message: impl Into<String>) -> Reply {
    Reply::error(409, "FailedPrecondition", reason, message).with("reason", json!(reason))
}

/// Where the tool lives and what the confirm calls it.
struct Resolved {
    tool: String,
    tool_label: String,
    connection_label: String,
    connection_id: Option<String>,
    broker_id: Option<String>,
}

/// OA-R13 and OA-R14: the tool in the pinned snapshot, its connection or broker, and the args
/// against its input schema.
fn resolve_tool(
    store: &SqliteWorkflowStore,
    owner: &str,
    tool: &Value,
    args: &Value,
) -> Result<Resolved, Reply> {
    let name = tool.get("name").and_then(Value::as_str).unwrap_or_default();
    if let Some(id) = tool.get("connection").and_then(Value::as_str) {
        let conn = crate::mcp_registry::visible_mcp_connection(store, owner, id).map_err(|_| {
            precondition(
                "connection_gone",
                format!("the connection `{id}` is no longer there"),
            )
        })?;
        if crate::host_tools::mcp_connection_needs_reauth(&conn) {
            return Err(precondition(
                "needs_reauth",
                format!("the connection `{id}` needs to be signed in again"),
            ));
        }
        let Some(snapshot) = conn.tools.iter().find(|t| t.name == name) else {
            return Err(precondition(
                "not_host_tool",
                format!("`{name}` is not a tool of the connection `{id}`"),
            ));
        };
        crate::host_tools::check_mcp_arguments(snapshot, args)
            .map_err(|reason| bad_values("", reason))?;
        let connection_label = store
            .connector_entry(id)
            .ok()
            .flatten()
            .map(|e| e.def.display_name)
            .filter(|n| !n.trim().is_empty())
            .unwrap_or_else(|| id.to_string());
        return Ok(Resolved {
            tool: name.to_string(),
            tool_label: snapshot
                .title
                .clone()
                .filter(|t| !t.trim().is_empty())
                .unwrap_or_else(|| name.to_string()),
            connection_label,
            connection_id: Some(id.to_string()),
            broker_id: None,
        });
    }
    let id = tool
        .get("broker")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let enabled = store
        .get_hsp_broker_approval(id)
        .ok()
        .flatten()
        .is_some_and(|a| a.enabled);
    if !enabled {
        return Err(precondition(
            "connection_gone",
            format!("the broker `{id}` is no longer there"),
        ));
    }
    let tools = store
        .list_hsp_broker_tools(id)
        .map_err(|_| storage_unavailable())?;
    let Some(snapshot) = tools.iter().find(|t| t.tool_name == name) else {
        return Err(precondition(
            "not_host_tool",
            format!("`{name}` is not a tool of the broker `{id}`"),
        ));
    };
    let schema: Value = serde_json::from_str(&snapshot.input_schema_json).unwrap_or(json!({}));
    crate::hitl::validate_json_schema(args, &schema, "arguments")
        .map_err(|e| bad_values("", e.to_string()))?;
    Ok(Resolved {
        tool: name.to_string(),
        tool_label: name.to_string(),
        connection_label: id.to_string(),
        connection_id: None,
        broker_id: Some(id.to_string()),
    })
}

/// A repeat of the key: the first answer, or 409 when the press differs (as lane 4's call).
fn replay(row: &crate::page_calls::CallRow, hash: &str) -> Reply {
    if row.input_sha256.as_deref() != Some(hash) {
        return Reply::error(
            409,
            "Aborted",
            "idempotency_conflict",
            "this idempotency_key was used with another action or values",
        );
    }
    row.reply().unwrap_or_else(|| {
        Reply::error(
            409,
            "Aborted",
            "idempotency_conflict",
            "the answer to this idempotency_key has expired; start again with a new key",
        )
    })
}

/// Runs one start to its answer. Every refusal is a [`Reply`].
pub async fn start(job: StartJob) -> Reply {
    let page = &job.page;
    let owner = page.owner_user_id.clone();
    // OA-R11: only the owner of the page, an org admin included.
    if crate::owner::resolved_owner(&job.caller) != owner {
        return Reply::error(
            403,
            "PermissionDenied",
            "owner_only",
            "only the owner of the Space can start an action of its app",
        );
    }
    if page.kind != "app" {
        return not_found("not_an_app", "this page is not an app");
    }
    // OA-R12: the name is in the pinned version's `effects`.
    let manifest = match pinned_manifest(&job.store, page).await {
        Ok(m) => m,
        Err(reply) => return reply,
    };
    if !manifest.effects.iter().any(|n| n == &job.name) {
        return not_found(
            "action_not_found",
            &format!("the app has no outside action `{}`", job.name),
        );
    }
    // Of an agent that isn't installed again after a restore, only its machine is known (DS-R718).
    match job.store.waits_for_its_agent(&page.page_id) {
        Ok(false) => {}
        Ok(true) => {
            return Reply::error(
                403,
                "PermissionDenied",
                "agent_not_runnable",
                "this app's agent isn't installed on this VAM, so the app can't send anything out",
            )
        }
        Err(_) => return storage_unavailable(),
    }
    let (hash, bytes) = input_hash(&job.name, &job.values);
    // OA-R10: a repeat of the key returns the first confirm and writes nothing.
    match job.store.app_call_by_key(&page.page_id, &owner, &job.key) {
        Ok(Some(row)) => return replay(&row, &hash),
        Ok(None) => {}
        Err(_) => return storage_unavailable(),
    }
    // OA-R13: the cap (16 KiB) before the rate, then the shape.
    if job.values.to_string().len() > MAX_VALUES_BYTES {
        return bad_values("values", "values are over 16 KiB");
    }
    // OA-R15: the call rate is shared with own-data calls on the page.
    if let Err(reply) = check_rate(
        rate_limiter(),
        &owner,
        &page.page_id,
        std::time::Instant::now(),
    ) {
        return reply;
    }
    let entry = manifest
        .value
        .pointer(&format!("/effects/{}", pointer_segment(&job.name)))
        .cloned()
        .unwrap_or(Value::Null);
    let raw = job.values.as_object().cloned().unwrap_or_default();
    let values = match check_input(entry.get("values"), &raw) {
        Ok(v) => v,
        Err(e) => return bad_values(&e.field, e.message),
    };
    // OA-R9: the args come from the manifest only.
    let args = build_args(entry.get("args").unwrap_or(&Value::Null), &values);
    let resolved = match resolve_tool(
        &job.store,
        &owner,
        entry.get("tool").unwrap_or(&Value::Null),
        &args,
    ) {
        Ok(r) => r,
        Err(reply) => return reply,
    };
    // OA-R8: every line but the agent's label is vamd's own text.
    let label = entry
        .get("label")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let confirm_id = crate::spaces::mint_id(CONFIRM_PREFIX);
    let expires_at = now_secs() + confirm_ttl_secs();
    let reply = Reply::ok(json!({
        "confirm_id": confirm_id,
        "expires_at": rfc3339(expires_at),
        "confirm": {
            "action_label": label,
            "tool_label": resolved.tool_label,
            "connection_label": resolved.connection_label,
            "effect": "write",
            "args": confirm_lines(&args),
        },
    }));
    // OA-R7: the row is written, nothing is sent.
    let written = job.store.begin_outside_action(&NewOutsideAction {
        page_id: &page.page_id,
        version: page.current_version,
        space_id: &page.space_id,
        user_id: &owner,
        action: &job.name,
        key: &job.key,
        input_sha256: &hash,
        input_bytes: bytes,
        confirm_id: &confirm_id,
        expires_at,
        tool: &resolved.tool,
        connection_id: resolved.connection_id.as_deref(),
        broker_id: resolved.broker_id.as_deref(),
        args_sha256: &sha256_hex(&crate::page_calls::canonical_json(&args)),
        response: &reply,
    });
    match written {
        Ok(OutsideBegun::New) => {
            keep_args(&confirm_id, expires_at, args);
            reply
        }
        // Another start with the same key won the race.
        Ok(OutsideBegun::Existing(row)) => replay(&row, &hash),
        Err(e) => {
            tracing::warn!("outside action row not written: {e}");
            storage_unavailable()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn args_come_from_the_manifest_with_whole_string_slots_filled() {
        let args = json!({ "id": "{ticket}", "state": "Done", "n": 3,
            "nested": { "who": "{who}", "list": ["a", "{ticket}"] } });
        let values = json!({ "ticket": "ENG-12", "who": 7 });
        let built = build_args(&args, values.as_object().unwrap());
        assert_eq!(
            built,
            json!({ "id": "ENG-12", "state": "Done", "n": 3,
                "nested": { "who": 7, "list": ["a", "ENG-12"] } })
        );
    }

    #[test]
    fn a_value_the_frame_did_not_send_leaves_its_slot_out() {
        let args = json!({ "id": "{ticket}", "note": "{note}", "tags": ["{note}", "x"] });
        let values = json!({ "ticket": "ENG-12" });
        let built = build_args(&args, values.as_object().unwrap());
        assert_eq!(built, json!({ "id": "ENG-12", "tags": ["x"] }));
    }

    #[test]
    fn a_value_is_never_read_for_text_it_does_not_name() {
        // The frame cannot add an arg: only the manifest's keys appear.
        let args = json!({ "id": "{ticket}" });
        let values = json!({ "ticket": "ENG-12", "state": "Cancelled" });
        let built = build_args(&args, values.as_object().unwrap());
        assert_eq!(built, json!({ "id": "ENG-12" }));
    }

    #[test]
    fn confirm_lines_show_each_arg_as_text() {
        let lines = confirm_lines(&json!({ "id": "ENG-12", "n": 3 }));
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0], json!({ "name": "id", "value": "ENG-12" }));
        assert_eq!(lines[1], json!({ "name": "n", "value": "3" }));
        let long = "x".repeat(MAX_CONFIRM_VALUE_CHARS + 50);
        let lines = confirm_lines(&json!({ "a": long }));
        assert_eq!(
            lines[0]["value"].as_str().unwrap().chars().count(),
            MAX_CONFIRM_VALUE_CHARS
        );
    }
}
