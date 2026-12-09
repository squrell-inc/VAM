//! The stored-call path of `POST /v1/pins/{id}/refresh` (SR-6b.4; SR-R14 to SR-R30, SR-R40) and
//! the stored result a pin shows (SR-6b.5; SR-R32, SR-R48).
//!
//! A refresh runs the checks of design section 5 in order and makes no vendor call if any fails:
//! consent active; arguments unchanged; the connection still visible and the caller's own (its
//! read class cannot be read without it); the tool still read class; the connection not
//! `needs_reauth` and its `ask_tools` not naming the tool; the broker approved, enabled, not
//! web-labelled, not `host_only`; the caller still may use the agent; the agent's current policy
//! allows the call with no ask (the host session, `host_session.rs`); then the floor and the
//! hourly cap, claimed together with the count ([`SqliteWorkflowStore::claim_vendor_call`]).
//! Only then is the vendor called, as the pinning person on their own connection with the
//! stored arguments. The result is redacted as `invoke_mcp_tool` redacts, stored in the row and
//! answered; it is never given to a model nor written to a workspace or thread. Nothing of a
//! refresh outlives a vamd stop but the row and its records (SR-R29).

use serde_json::Value;

use crate::error::OrchestratorError;
use crate::outbox::data_card;
use crate::pin_stored_calls::{self as sc, Claim, RefreshRecord, StoredCallRow};
use crate::pins::{PinRow, ToolCardEvent};
use crate::secrets::{SecretScope, SecretsVault};
use crate::workflow::SqliteWorkflowStore;

/// Setting: vendor calls one person's stored calls may make in an hour (SR-R17), default 120.
pub const CAP_ENV: &str = "VAMD_STORED_REFRESH_PER_HOUR";
pub const DEFAULT_CAP: i64 = 120;
/// The largest result a refresh stores (design section 5).
pub const MAX_RESULT_BYTES: usize = 256 * 1024;
/// A broker export has no connection timeout: the standard tool envelope's wall time.
const BROKER_TIMEOUT_MS: u64 = 30_000;
const READ_CLASS: i32 = vam_spec::v1::SideEffectClass::ReadOnly as i32;

/// `kept` reasons (SR-R21 to SR-R28, SR-R39).
pub const KEPT_NEEDS_REAUTH: &str = "needs_reauth";
pub const KEPT_BROKER_DISABLED: &str = "broker_disabled";
pub const KEPT_AGENT_ACCESS_REVOKED: &str = "agent_access_revoked";
pub const KEPT_AGENT_LOST_TOOL: &str = "agent_lost_tool";
pub const KEPT_TOOL_ERROR: &str = "tool_error";

/// The hourly cap per person (node setting).
pub fn per_hour_cap() -> i64 {
    std::env::var(CAP_ENV)
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(DEFAULT_CAP)
}

/// What started the refresh (SR-R14).
pub fn parse_trigger(raw: &[u8]) -> Result<&'static str, &'static str> {
    if raw.iter().all(u8::is_ascii_whitespace) {
        return Ok("click");
    }
    let body: Value = serde_json::from_slice(raw).map_err(|_| "the body must be JSON")?;
    match body.get("trigger") {
        None | Some(Value::Null) => Ok("click"),
        Some(Value::String(t)) => match t.as_str() {
            "open" => Ok("open"),
            "click" => Ok("click"),
            "timer" => Ok("timer"),
            _ => Err("trigger must be open, click or timer"),
        },
        Some(_) => Err("trigger must be open, click or timer"),
    }
}

/// How a stored-call refresh was answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Refreshed,
    Fresh,
    Kept(&'static str),
    Capped { retry_after_secs: u64 },
}

impl Outcome {
    pub fn status(&self) -> &'static str {
        match self {
            Outcome::Refreshed => "refreshed",
            Outcome::Fresh => "fresh",
            Outcome::Kept(_) => "kept",
            Outcome::Capped { .. } => "capped",
        }
    }

    pub fn reason(&self) -> Option<&'static str> {
        match self {
            Outcome::Kept(r) => Some(r),
            _ => None,
        }
    }
}

/// A failed check: the `kept` reason and whether the row becomes `stopped` with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Kept {
    pub reason: &'static str,
    pub stop: bool,
}

const fn kept(reason: &'static str) -> Kept {
    Kept {
        reason,
        stop: false,
    }
}

const fn stopped(reason: &'static str) -> Kept {
    Kept { reason, stop: true }
}

/// The checked target of a stored call.
#[derive(Debug, Clone)]
pub enum Target {
    Mcp(Box<crate::mcp_registry::McpConnection>),
    Broker(String),
}

/// The checks of design section 5 that read store rows only, in order (SR-R15, SR-R21 to
/// SR-R25, SR-R27, SR-R39). The host session check and the floor and cap come after.
pub fn check_rows(
    store: &SqliteWorkflowStore,
    row: &StoredCallRow,
    caller: &str,
    org_admin: bool,
) -> Result<Target, Kept> {
    if row.state != sc::STATE_ACTIVE {
        // A stopped call says why it stopped; a new consent starts it again.
        let reason = match row.stopped_reason.as_deref() {
            Some(sc::STOPPED_CONNECTION_GONE) => sc::STOPPED_CONNECTION_GONE,
            Some(sc::STOPPED_ARGS_CHANGED) => sc::STOPPED_ARGS_CHANGED,
            _ => sc::STOPPED_TOOL_NOT_READ,
        };
        return Err(kept(reason));
    }
    if sc::args_digest(&row.args_json) != row.args_digest {
        return Err(stopped(sc::STOPPED_ARGS_CHANGED));
    }
    let target = match (row.source.as_str(), &row.connection_id, &row.broker_id) {
        (sc::SOURCE_MCP, Some(conn_id), _) => {
            let conn = crate::mcp_registry::visible_mcp_connection(store, caller, conn_id)
                .map_err(|_| stopped(sc::STOPPED_CONNECTION_GONE))?;
            let mine = conn.scope == SecretScope::User
                && conn.owner_user_id == crate::owner::resolved_owner(caller);
            if !mine {
                return Err(stopped(sc::STOPPED_CONNECTION_GONE));
            }
            let listed = conn.tools.iter().any(|t| t.name == row.tool);
            if !listed || crate::mcp_registry::mcp_tool_side_effect(&conn, &row.tool) != READ_CLASS
            {
                return Err(stopped(sc::STOPPED_TOOL_NOT_READ));
            }
            if conn
                .oauth
                .as_ref()
                .is_some_and(|o| o.status == crate::mcp_registry::McpOauthStatus::NeedsReauth)
            {
                return Err(kept(KEPT_NEEDS_REAUTH));
            }
            if crate::mcp_registry::mcp_tool_source_rule(&conn, &row.tool).is_some() {
                return Err(kept(KEPT_AGENT_LOST_TOOL));
            }
            Target::Mcp(Box::new(conn))
        }
        (sc::SOURCE_BROKER, _, Some(broker)) => {
            let approval = store
                .get_hsp_broker_approval(broker)
                .ok()
                .flatten()
                .filter(|a| a.enabled)
                .ok_or(kept(KEPT_BROKER_DISABLED))?;
            let class = approval
                .manifest
                .tools
                .iter()
                .find(|t| t.tool_name == row.tool)
                .map(|t| t.side_effect);
            if class != Some(READ_CLASS) {
                return Err(stopped(sc::STOPPED_TOOL_NOT_READ));
            }
            if store.hsp_broker_is_web(broker)
                || crate::hsp_registry::host_only_exports(&approval.manifest).contains(&row.tool)
            {
                return Err(kept(KEPT_BROKER_DISABLED));
            }
            Target::Broker(broker.clone())
        }
        _ => return Err(stopped(sc::STOPPED_CONNECTION_GONE)),
    };
    if row.agent_urn.is_empty()
        || !crate::delegation::agent_usable(store, &row.agent_urn, caller, org_admin)
            .unwrap_or(false)
    {
        return Err(kept(KEPT_AGENT_ACCESS_REVOKED));
    }
    Ok(target)
}

/// The host session check (SR-R26): the agent's current policy allows the stored call with no
/// ask. Fails closed.
fn agent_allows(
    store: &SqliteWorkflowStore,
    row: &StoredCallRow,
    caller: &str,
    org_admin: bool,
) -> bool {
    let version = store
        .get_agent_record_admitted(&row.agent_urn, caller, org_admin)
        .ok()
        .and_then(|r| r.version);
    let args = serde_json::from_str::<Value>(&row.args_json)
        .ok()
        .and_then(|v| crate::playbook_activation::json_to_struct(&v));
    let check = crate::host_session::HostCallCheck {
        pin_id: &row.pin_id,
        owner: caller,
        agent_urn: &row.agent_urn,
        agent_version: version,
        connection_id: row.connection_id.as_deref(),
        broker_id: row.broker_id.as_deref(),
        tool: &row.tool,
        args,
    };
    crate::host_session::decide(store, &check).unwrap_or(false)
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// One stored-call refresh of `row`, as `caller` (the pinning person). Writes the row changes
/// and the one `stored_refresh` record of the answer (SR-R30).
pub async fn refresh(
    store: &SqliteWorkflowStore,
    vault: Option<&SecretsVault>,
    pin: &PinRow,
    row: &StoredCallRow,
    caller: &str,
    org_admin: bool,
    trigger: &str,
) -> Result<Outcome, OrchestratorError> {
    let (outcome, bytes) = run_checks_and_call(store, vault, row, caller, org_admin).await?;
    let record = RefreshRecord {
        row,
        space_id: pin.space_id.as_deref().unwrap_or_default(),
        trigger,
        status: outcome.status(),
        reason: outcome.reason(),
        bytes,
    };
    if let Err(e) = store.record_stored_refresh(&record) {
        tracing::warn!(pin = %row.pin_id, "stored call: refresh record not written: {e}");
    }
    Ok(outcome)
}

async fn run_checks_and_call(
    store: &SqliteWorkflowStore,
    vault: Option<&SecretsVault>,
    row: &StoredCallRow,
    caller: &str,
    org_admin: bool,
) -> Result<(Outcome, Option<i64>), OrchestratorError> {
    let target = match check_rows(store, row, caller, org_admin) {
        Ok(t) => t,
        Err(k) => {
            if k.stop {
                store.stop_stored_call(&row.pin_id, k.reason)?;
            }
            return Ok((Outcome::Kept(k.reason), None));
        }
    };
    if !agent_allows(store, row, caller, org_admin) {
        return Ok((Outcome::Kept(KEPT_AGENT_LOST_TOOL), None));
    }
    let now = now_ms();
    let floor_ms = (sc::floor_secs() as i64).saturating_mul(1000);
    match store.claim_vendor_call(&row.pin_id, now, floor_ms, per_hour_cap())? {
        Claim::Go => {}
        Claim::Fresh | Claim::Gone => return Ok((Outcome::Fresh, None)),
        Claim::Capped { retry_after_secs } => {
            return Ok((Outcome::Capped { retry_after_secs }, None))
        }
    }
    let args = serde_json::from_str::<Value>(&row.args_json)
        .ok()
        .and_then(|v| crate::playbook_activation::json_to_struct(&v))
        .unwrap_or_default();
    let result = match &target {
        Target::Mcp(conn) => {
            crate::host_tools::stored_mcp_call(store, vault, conn, &row.tool, &args, caller).await
        }
        Target::Broker(broker) => {
            let caller_ctx = vam_spec::v1::CallerContext {
                tenant_id: vam_telemetry::current_tenant_id().as_str().to_string(),
                user_id: crate::owner::resolved_owner(caller).to_string(),
                agent_urn: row.agent_urn.clone(),
                run_source: format!("{}{}", crate::host_session::RUN_SOURCE_PREFIX, row.pin_id),
                ..Default::default()
            };
            crate::host_tools::stored_broker_call(
                store,
                vault,
                broker,
                &row.tool,
                &args,
                &caller_ctx,
                BROKER_TIMEOUT_MS,
            )
            .await
        }
    };
    if let Err(why) = &result {
        tracing::info!(pin = %row.pin_id, "stored call: vendor call failed: {why}");
    }
    let outcome = vendor_outcome(&result);
    if let (Outcome::Refreshed, Ok(text)) = (&outcome, &result) {
        store.store_stored_result(&row.pin_id, text, now)?;
    }
    Ok((outcome, result.as_ref().ok().map(|t| t.len() as i64)))
}

/// The answer of a made vendor call (SR-R19, SR-R28): `refreshed` within 256 KiB, else `kept`
/// `tool_error` (an error, a timeout or a result too large); the old result stays either way.
pub fn vendor_outcome(result: &Result<String, String>) -> Outcome {
    match result {
        Ok(text) if text.len() <= MAX_RESULT_BYTES => Outcome::Refreshed,
        _ => Outcome::Kept(KEPT_TOOL_ERROR),
    }
}

/// What a card shows: `data`, the data card's `page`, and its time (unix seconds).
#[derive(Debug, Clone, PartialEq)]
pub struct CardView {
    pub data: Value,
    pub page: Option<Value>,
    pub at: i64,
}

/// The stored result of a pin as its card shows it (SR-R32, SR-R48): `None` until a refresh
/// stored one. A data card re-shapes `last_result_json` (SR-R44, SR-R45) and draws its page from
/// it; a skill card shows the result itself.
pub fn stored_view(
    store: &SqliteWorkflowStore,
    template: &str,
    row: &StoredCallRow,
) -> Option<CardView> {
    let (at, text) = (row.last_ok_at?, row.last_result_json.as_deref()?);
    if template == data_card::TEMPLATE_ID {
        let shaped = data_card::shape(&row.tool, text);
        let page = data_card::render_page(&shaped.data, &crate::outbox::card_theme(store));
        return Some(CardView {
            data: shaped.data,
            page,
            at: at / 1000,
        });
    }
    let data = serde_json::from_str(text).unwrap_or_else(|_| Value::String(text.to_string()));
    Some(CardView {
        data,
        page: None,
        at: at / 1000,
    })
}

/// The card a refresh answers with: the stored result, or the pinned card's own data when no
/// refresh has stored one yet ("the old data").
pub fn answer_view(
    store: &SqliteWorkflowStore,
    event: Option<&ToolCardEvent>,
    row: &StoredCallRow,
) -> CardView {
    let template = event.map(|e| e.template.as_str()).unwrap_or_default();
    if let Some(view) = stored_view(store, template, row) {
        return view;
    }
    match event {
        Some(ev) => CardView {
            data: ev.data.clone(),
            page: (!ev.page.is_null()).then(|| ev.page.clone()),
            at: ev.created_at,
        },
        None => CardView {
            data: Value::Null,
            page: None,
            at: 0,
        },
    }
}

#[cfg(test)]
mod tests;
