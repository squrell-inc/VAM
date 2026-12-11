//! Agent-proposed changes (self-aware S3, design/self-aware.md section S3).
//!
//! The guest calls `propose_change {change, target, reason}`. The call is data from an untrusted
//! guest, so the host checks it again here and builds the card itself: every field of the card
//! except `reason` comes from a host template and a host-checked target. `reason` is the
//! agent's own words, capped, plain text, shown labelled as the agent's. Nothing is stored
//! until the gate parks the call as an approval of kind `change_proposal`.

use std::collections::BTreeSet;

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use vam_spec::outbox::{
    MAX_PROPOSALS_PER_RUN, MAX_PROPOSAL_REASON_CHARS, PROPOSAL_COOLDOWN_SECS, PROPOSE_CHANGES,
};

use crate::error::OrchestratorError;
use crate::workflow::SqliteWorkflowStore;

pub(crate) fn initialize_schema(connection: &Connection) -> Result<(), OrchestratorError> {
    connection.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS change_proposals (
            proposal_id TEXT PRIMARY KEY NOT NULL,
            run_id TEXT NOT NULL,
            thread_id TEXT NOT NULL DEFAULT '',
            agent_urn TEXT NOT NULL DEFAULT '',
            change TEXT NOT NULL,
            target TEXT NOT NULL,
            reason TEXT NOT NULL DEFAULT '',
            state TEXT NOT NULL,
            requester_user_id TEXT NOT NULL,
            routed_to TEXT NOT NULL DEFAULT 'self',
            session_id TEXT NOT NULL DEFAULT '',
            decided_by TEXT NOT NULL DEFAULT '',
            decision_reason TEXT NOT NULL DEFAULT '',
            created_at INTEGER NOT NULL,
            decided_at INTEGER
        );
        CREATE INDEX IF NOT EXISTS idx_change_proposals_run ON change_proposals(run_id);
        CREATE INDEX IF NOT EXISTS idx_change_proposals_target
            ON change_proposals(requester_user_id, thread_id, change, target, state, decided_at);
        ",
    )?;
    // A table made before `session_id` existed: add it; a duplicate-column error is expected.
    let _ = connection.execute(
        "ALTER TABLE change_proposals ADD COLUMN session_id TEXT NOT NULL DEFAULT ''",
        [],
    );
    // Who asked: an agent's `propose_change` (`proposal`), or a person answering the fix on a
    // typed denial's card (`denial`, `denial_fix.rs`). Older rows are proposals.
    let _ = connection.execute(
        "ALTER TABLE change_proposals ADD COLUMN source TEXT NOT NULL DEFAULT 'proposal'",
        [],
    );
    Ok(())
}

/// States of a stored proposal (the `ChangeProposalState` names, lower case).
pub const STATE_PENDING: &str = "pending";
pub const STATE_APPROVED: &str = "approved";
pub const STATE_REFUSED: &str = "refused";
pub const STATE_FAILED: &str = "failed";

/// What the agent's skills and the node declare: the only things a proposal may name.
#[derive(Debug, Clone, Default)]
pub struct Declared {
    pub hosts: BTreeSet<String>,
    pub bindings: BTreeSet<String>,
    pub tools: BTreeSet<String>,
    /// Connectors a skill of the agent requires, that this node knows: (id, enabled).
    pub connectors: Vec<(String, bool)>,
}

fn normalize_host(host: &str) -> String {
    host.trim().trim_end_matches('.').to_ascii_lowercase()
}

/// The declared facts for the run's session, read on the host from the agent the run is pinned
/// to. Nothing here comes from the guest.
pub(crate) fn declared(
    store: &SqliteWorkflowStore,
    session_id: &str,
) -> Result<(Declared, String), String> {
    let loaded = crate::policy_legacy::load_session_agent(store, session_id, None)
        .map_err(|e| format!("propose_change could not read this agent: {e}"))?;
    let Some(agent) = loaded.agent else {
        return Err("propose_change could not find this run's agent.".to_string());
    };
    let skills = crate::permissions_migrate::load_skills(store, &agent, &loaded.resolve_owner)
        .map_err(|e| format!("propose_change could not read this agent's skills: {e}"))?;
    let mut d = Declared::default();
    let mut required: BTreeSet<String> = BTreeSet::new();
    for skill in &skills {
        if !skill.requires_connector.is_empty() {
            required.insert(skill.requires_connector.clone());
        }
        for cap in &skill.capabilities {
            if let Some(host) = cap.strip_prefix("egress:") {
                d.hosts.insert(normalize_host(host));
            }
        }
        for tool in &skill.tools {
            for e in &tool.egress {
                d.hosts.insert(normalize_host(&e.host));
            }
        }
        for req in
            crate::secret_requirements::collect_skill_requirements(std::slice::from_ref(skill))
        {
            d.bindings.insert(req.name);
        }
    }
    d.tools = store
        .get_tool_catalog(session_id)
        .map_err(|e| format!("propose_change could not read the tool list: {e}"))?
        .into_iter()
        .map(|t| t.tool_name)
        .collect();
    if let Ok(entries) = store.connector_entries() {
        for entry in entries {
            if required.contains(&entry.def.urn) {
                let id = crate::connectors::connector_id(&entry.def);
                let enabled = store.connector_enabled(&id).unwrap_or(false);
                d.connectors.push((id, enabled));
            }
        }
    }
    Ok((d, agent.resource_id.map(|r| r.urn).unwrap_or_default()))
}

/// Whether `change` on `target` names something the agent and node declare. `Err` is the message
/// the model sees; it never says what else exists.
pub fn check_declared(change: &str, target: &str, d: &Declared) -> Result<(), String> {
    let not = |what: &str| {
        Err(format!(
            "propose_change: '{target}' is not {what} for this agent, so it cannot be proposed."
        ))
    };
    match change {
        "ALLOW_HOST" => {
            if d.hosts.contains(&normalize_host(target)) {
                Ok(())
            } else {
                not("a host its skills declare")
            }
        }
        "ALLOW_TOOL" => {
            if d.tools.contains(target) && !vam_spec::outbox::is_outbox_tool(target) {
                Ok(())
            } else {
                not("a tool it offers")
            }
        }
        "SET_SECRET" => {
            if d.bindings.contains(target) {
                Ok(())
            } else {
                not("a secret its skills declare")
            }
        }
        "CONNECT_CONNECTOR" => {
            if d.connectors
                .iter()
                .any(|(id, enabled)| id == target && *enabled)
            {
                Ok(())
            } else {
                not("an enabled connector its skills need")
            }
        }
        "ENABLE_CONNECTOR" => {
            if d.connectors
                .iter()
                .any(|(id, enabled)| id == target && !*enabled)
            {
                Ok(())
            } else {
                not("a connector its skills need that is installed and not yet enabled")
            }
        }
        _ => Err("propose_change: unknown change.".to_string()),
    }
}

/// The person deciding, as the decide route authenticated them.
#[derive(Debug, Clone, Copy)]
pub struct Approver<'a> {
    pub user_id: &'a str,
    pub users_admin: bool,
    /// The caller's key may write an agent's draft permissions.
    pub can_write_drafts: bool,
}

fn outcome(kind: &str, change: &str, target: &str, note: &str) -> Value {
    json!({ "outcome": kind, "change": change, "target": target, "note": note })
}

/// Settles a decided proposal: refuses it, applies it with the approver's rights, or leaves it
/// for the person who holds the right. Returns the answer the agent reads (what the host did).
/// The approver's click is `decision` (`SUBMITTED` with an `approve` answer, or `REJECTED`);
/// the stored answer decides which.
pub fn settle(
    store: &SqliteWorkflowStore,
    approver: &Approver<'_>,
    request_id: &str,
    session_id: &str,
    answer_json: Option<&str>,
    decision: &str,
) -> Value {
    let now = crate::catalog::unix_timestamp();
    let Ok(Some((agent_urn, change, target))) = store.proposal_row(request_id) else {
        return outcome(
            "failed",
            "",
            "",
            "The proposal could not be found, so nothing was changed.",
        );
    };
    let approved = decision == "SUBMITTED"
        && answer_json
            .and_then(|j| serde_json::from_str::<Value>(j).ok())
            .and_then(|v| {
                v.get("decision")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .as_deref()
            == Some("approve");
    let user = crate::owner::resolved_owner(approver.user_id).to_string();
    if !approved {
        let _ = store.settle_row(request_id, STATE_REFUSED, "self", &user, now);
        return outcome(
            "refused",
            &change,
            &target,
            "A person refused this change. Do not propose it again; tell the user what you need instead.",
        );
    }
    let done = |state: &str, note: &str, kind: &str| {
        let _ = store.settle_row(request_id, state, "self", &user, now);
        outcome(kind, &change, &target, note)
    };
    let send = |to: &str, who: &str| {
        let _ = store.settle_row(request_id, STATE_PENDING, to, &user, now);
        store.raise_change_requested(request_id);
        outcome(
            "sent",
            &change,
            &target,
            &format!("The person approved it, but only {who} can apply it, so it was sent to them. Nothing has changed yet; carry on without it or tell the user."),
        )
    };
    match change.as_str() {
        "ALLOW_TOOL" | "ALLOW_HOST" if !approver.can_write_drafts => {
            send("agent_owner", "someone who may write the agent's draft")
        }
        "ALLOW_TOOL" | "ALLOW_HOST" => match apply_permission(
            store,
            &agent_urn,
            &change,
            &target,
            session_id,
            &user,
        ) {
            Applied::Done => done(
                STATE_APPROVED,
                "Applied to the agent's draft permissions. It takes effect on the next release of the agent, not in this run.",
                "applied",
            ),
            Applied::NotOwner => send("agent_owner", "the agent's owner"),
            Applied::Unnameable => done(
                STATE_FAILED,
                "The change could not be named as a permission, so nothing was changed.",
                "failed",
            ),
            Applied::Failed => done(
                STATE_FAILED,
                "The write was refused, so nothing was changed.",
                "failed",
            ),
        },
        "CONNECT_CONNECTOR" | "SET_SECRET" => done(
            STATE_APPROVED,
            "The person agreed. They finish it themselves in the app (sign in, or enter the value); call the tool again afterwards.",
            "approved",
        ),
        _ => {
            if approver.users_admin {
                done(
                    STATE_APPROVED,
                    "An org admin agreed. Enabling a connector is finished in the connectors page; call the tool again afterwards.",
                    "approved",
                )
            } else {
                send("org_admin", "an org admin")
            }
        }
    }
}

/// How writing an ALLOW_* proposal into the approver's draft went.
pub(crate) enum Applied {
    Done,
    /// Only the draft's owner can write it; anyone else gets "not found".
    NotOwner,
    Unnameable,
    Failed,
}

/// Writes an ALLOW_TOOL or ALLOW_HOST rule into `user`'s draft of the agent.
pub(crate) fn apply_permission(
    store: &SqliteWorkflowStore,
    agent_urn: &str,
    change: &str,
    target: &str,
    session_id: &str,
    user: &str,
) -> Applied {
    let permission_target = if change == "ALLOW_TOOL" {
        store.tool_permission_target(session_id, target)
    } else {
        vam_spec::Target::parse(target)
            .ok()
            .filter(|t| t.is_host())
            .map(|t| t.to_string())
    };
    let Some(permission_target) = permission_target else {
        return Applied::Unnameable;
    };
    let written =
        crate::catalog_publish::update_draft_permissions(store, agent_urn, user, |permissions| {
            crate::catalog_publish::upsert_permission_rule(
                permissions,
                vam_spec::v1::PermissionRule {
                    target: permission_target.clone(),
                    decision: vam_spec::v1::PermissionDecision::Allow as i32,
                },
            );
        });
    match written {
        Ok(_) => Applied::Done,
        Err(OrchestratorError::NotFound(_)) => Applied::NotOwner,
        Err(e) => {
            eprintln!("[orchestrator] applying proposal for {agent_urn} failed: {e}");
            Applied::Failed
        }
    }
}

/// Who and where a proposal belongs, read from the run on the host.
#[derive(Debug, Clone, Default)]
pub struct RunFacts {
    pub requester: String,
    pub thread_id: String,
}

pub(crate) fn run_facts(store: &SqliteWorkflowStore, run_id: &str) -> RunFacts {
    let requester = store.run_owner_user_id(run_id).unwrap_or_default();
    let thread_id = store
        .get_run_spec_context(run_id)
        .ok()
        .and_then(|(spec_json, _, _)| spec_json)
        .and_then(|json| {
            vam_spec::encoding::json_to_proto::<vam_spec::v1::RunSpec>("vam.v1.RunSpec", &json).ok()
        })
        .map(|spec| spec.thread_id)
        .unwrap_or_default();
    RunFacts {
        requester,
        thread_id,
    }
}

impl SqliteWorkflowStore {
    pub(crate) fn proposals_conn(
        &self,
    ) -> Result<std::sync::MutexGuard<'_, Connection>, OrchestratorError> {
        self.connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)
    }

    /// The limits, read before a proposal is parked: at most [`MAX_PROPOSALS_PER_RUN`] per run,
    /// none while the same target waits, and none for a target a person refused in this thread
    /// in the last [`PROPOSAL_COOLDOWN_SECS`].
    pub fn check_proposal_limits(
        &self,
        run_id: &str,
        facts: &RunFacts,
        change: &str,
        target: &str,
        now: i64,
    ) -> Result<(), String> {
        let conn = self
            .proposals_conn()
            .map_err(|_| "propose_change is unavailable right now.".to_string())?;
        let unavailable = |_| "propose_change is unavailable right now.".to_string();
        let in_run: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM change_proposals WHERE run_id = ?1",
                params![run_id],
                |r| r.get(0),
            )
            .map_err(unavailable)?;
        if in_run >= MAX_PROPOSALS_PER_RUN as i64 {
            return Err(format!(
                "propose_change: rate limited. A run may make {MAX_PROPOSALS_PER_RUN} proposals."
            ));
        }
        let waiting: i64 = conn
            .query_row(
                // A row whose approval was closed (decided or expired) is stale and does not block a
                // new proposal. A parked approval may not have its row yet, so absence counts as open.
                "SELECT COUNT(*) FROM change_proposals p
                 WHERE p.change = ?2 AND p.target = ?3 AND p.state = ?4
                   AND NOT EXISTS (SELECT 1 FROM approvals a
                                   WHERE a.request_id = p.proposal_id AND a.decision IS NOT NULL)
                   AND (p.run_id = ?1
                        OR (?5 != '' AND p.thread_id = ?5 AND p.requester_user_id = ?6))",
                params![
                    run_id,
                    change,
                    target,
                    STATE_PENDING,
                    facts.thread_id,
                    facts.requester
                ],
                |r| r.get(0),
            )
            .map_err(unavailable)?;
        if waiting > 0 {
            return Err("propose_change: this change is already waiting for a person.".to_string());
        }
        let refused: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM change_proposals
                 WHERE requester_user_id = ?1 AND thread_id = ?2 AND change = ?3
                   AND target = ?4 AND state = ?5 AND decided_at >= ?6",
                params![
                    facts.requester,
                    facts.thread_id,
                    change,
                    target,
                    STATE_REFUSED,
                    now - PROPOSAL_COOLDOWN_SECS
                ],
                |r| r.get(0),
            )
            .map_err(unavailable)?;
        if refused > 0 {
            return Err(
                "propose_change: a person refused this change in this thread recently. Do not propose it again; tell the user what you need instead."
                    .to_string(),
            );
        }
        Ok(())
    }

    /// Stores a proposal that was just parked. `proposal_id` is the approval's request id.
    #[allow(clippy::too_many_arguments)]
    pub fn insert_change_proposal(
        &self,
        proposal_id: &str,
        run_id: &str,
        facts: &RunFacts,
        agent_urn: &str,
        planned: &Planned,
        now: i64,
    ) -> Result<(), OrchestratorError> {
        let conn = self.proposals_conn()?;
        conn.execute(
            "INSERT OR IGNORE INTO change_proposals
               (proposal_id, run_id, thread_id, agent_urn, change, target, reason, state,
                requester_user_id, routed_to, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'self', ?10)",
            params![
                proposal_id,
                run_id,
                facts.thread_id,
                agent_urn,
                planned.change,
                planned.target,
                planned.reason,
                STATE_PENDING,
                facts.requester,
                now
            ],
        )?;
        Ok(())
    }

    /// Replaces the answer the guest will read for a decided proposal. Only a `SUBMITTED` or
    /// `REJECTED` row of kind `change_proposal` changes.
    pub fn replace_stored_answer(
        &self,
        request_id: &str,
        answer_json: &str,
    ) -> Result<(), OrchestratorError> {
        let conn = self.proposals_conn()?;
        conn.execute(
            "UPDATE approvals SET amended_args_json = ?2
             WHERE request_id = ?1 AND kind = 'change_proposal'
               AND decision IN ('SUBMITTED', 'REJECTED')",
            params![request_id, answer_json],
        )?;
        Ok(())
    }

    fn settle_row(
        &self,
        proposal_id: &str,
        state: &str,
        routed_to: &str,
        decided_by: &str,
        now: i64,
    ) -> Result<(), OrchestratorError> {
        let conn = self.proposals_conn()?;
        let decided = state != STATE_PENDING;
        conn.execute(
            "UPDATE change_proposals
             SET state = ?2, routed_to = ?3,
                 decided_by = CASE WHEN ?6 THEN ?4 ELSE decided_by END,
                 decided_at = CASE WHEN ?6 THEN ?5 ELSE decided_at END
             WHERE proposal_id = ?1 AND state = 'pending'",
            params![proposal_id, state, routed_to, decided_by, now, decided],
        )?;
        Ok(())
    }

    /// The agent and change a stored proposal names, if the row was written.
    fn proposal_row(
        &self,
        proposal_id: &str,
    ) -> Result<Option<(String, String, String)>, OrchestratorError> {
        let conn = self.proposals_conn()?;
        Ok(conn
            .query_row(
                "SELECT agent_urn, change, target FROM change_proposals WHERE proposal_id = ?1",
                params![proposal_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?)
    }

    /// The permission target the session names a tool by, read from the session's own rows.
    fn tool_permission_target(&self, session_id: &str, tool_name: &str) -> Option<String> {
        let conn = self.proposals_conn().ok()?;
        conn.query_row(
            "SELECT target FROM session_tool_targets WHERE session_id = ?1 AND tool_name = ?2",
            params![session_id, tool_name],
            |r| r.get::<_, String>(0),
        )
        .optional()
        .ok()
        .flatten()
        .filter(|t| !t.is_empty())
    }

    /// The state of a stored proposal, if any.
    pub fn change_proposal_state(
        &self,
        proposal_id: &str,
    ) -> Result<Option<String>, OrchestratorError> {
        let conn = self.proposals_conn()?;
        Ok(conn
            .query_row(
                "SELECT state FROM change_proposals WHERE proposal_id = ?1",
                params![proposal_id],
                |r| r.get(0),
            )
            .optional()?)
    }
}

/// One stored proposal, as the queue shows it. Every text here was written by the host except
/// `reason` (the agent's, capped and plain) and `decision_reason` (the decider's).
#[derive(Debug, Clone)]
pub struct ChangeRow {
    pub proposal_id: String,
    pub thread_id: String,
    pub agent_urn: String,
    pub change: String,
    pub target: String,
    pub reason: String,
    pub state: String,
    pub requester_user_id: String,
    pub routed_to: String,
    pub session_id: String,
    pub decided_by: String,
    pub decision_reason: String,
    pub created_at: i64,
    pub decided_at: Option<i64>,
    /// `proposal` (an agent's `propose_change`) or `denial` (the fix on a denial's card).
    pub source: String,
    /// The run the proposal or the refusal came from (empty for a refusal before any run).
    pub run_id: String,
}

const ROW_COLS: &str = "proposal_id, thread_id, agent_urn, change, target, reason, state, \
    requester_user_id, routed_to, session_id, decided_by, decision_reason, created_at, decided_at, \
    source, run_id";

fn map_change_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<ChangeRow> {
    Ok(ChangeRow {
        proposal_id: r.get(0)?,
        thread_id: r.get(1)?,
        agent_urn: r.get(2)?,
        change: r.get(3)?,
        target: r.get(4)?,
        reason: r.get(5)?,
        state: r.get(6)?,
        requester_user_id: r.get(7)?,
        routed_to: r.get(8)?,
        session_id: r.get(9)?,
        decided_by: r.get(10)?,
        decision_reason: r.get(11)?,
        created_at: r.get(12)?,
        decided_at: r.get(13)?,
        source: r.get(14)?,
        run_id: r.get(15)?,
    })
}

/// Why a queued proposal could not be decided.
#[derive(Debug, PartialEq, Eq)]
pub enum QueueError {
    /// No such row, or not the caller's to see.
    NotFound,
    /// Already decided, or not routed to a person (the requester decided it themselves).
    Closed,
    /// The caller may see it but lacks the right the change needs.
    CannotApply(&'static str),
}

/// Whether `user` may see and decide a row routed to `routed_to` for the agent.
pub(crate) fn may_decide(
    store: &SqliteWorkflowStore,
    row: &ChangeRow,
    user: &str,
    org_admin: bool,
) -> bool {
    match row.routed_to.as_str() {
        "org_admin" => org_admin,
        // Applying writes the owner's own draft, so only the owner may decide.
        "agent_owner" => store
            .agent_owner_user_id(&row.agent_urn)
            .is_ok_and(|o| o == crate::owner::resolved_owner(user)),
        _ => false,
    }
}

impl SqliteWorkflowStore {
    /// Records the session that parked a proposal (the tool catalog its ALLOW_TOOL names).
    pub fn set_proposal_session(&self, proposal_id: &str, session_id: &str) {
        if let Ok(conn) = self.proposals_conn() {
            let _ = conn.execute(
                "UPDATE change_proposals SET session_id = ?2 WHERE proposal_id = ?1",
                params![proposal_id, session_id],
            );
        }
    }

    pub fn get_change_row(
        &self,
        proposal_id: &str,
    ) -> Result<Option<ChangeRow>, OrchestratorError> {
        let conn = self.proposals_conn()?;
        Ok(conn
            .query_row(
                &format!("SELECT {ROW_COLS} FROM change_proposals WHERE proposal_id = ?1"),
                params![proposal_id],
                map_change_row,
            )
            .optional()?)
    }

    /// Rows the host sent to a person (`routed_to` not `self`), newest first, with `state`
    /// (`None` for all) and the cursor `(created_at, id)` applied.
    pub fn list_queued_changes(
        &self,
        state: Option<&str>,
        after: Option<&(i64, String)>,
    ) -> Result<Vec<ChangeRow>, OrchestratorError> {
        let conn = self.proposals_conn()?;
        let mut stmt = conn.prepare(&format!(
            "SELECT {ROW_COLS} FROM change_proposals
             WHERE routed_to != 'self' AND (?1 IS NULL OR state = ?1)
               AND (?2 IS NULL OR created_at < ?2 OR (created_at = ?2 AND proposal_id < ?3))
             ORDER BY created_at DESC, proposal_id DESC"
        ))?;
        let rows = stmt
            .query_map(
                params![
                    state,
                    after.map(|a| a.0),
                    after.map(|a| a.1.as_str()).unwrap_or("")
                ],
                map_change_row,
            )?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// The requester's own proposals, newest first.
    pub fn list_my_changes(
        &self,
        user: &str,
        after: Option<&(i64, String)>,
    ) -> Result<Vec<ChangeRow>, OrchestratorError> {
        let conn = self.proposals_conn()?;
        let mut stmt = conn.prepare(&format!(
            "SELECT {ROW_COLS} FROM change_proposals
             WHERE requester_user_id = ?1
               AND (?2 IS NULL OR created_at < ?2 OR (created_at = ?2 AND proposal_id < ?3))
             ORDER BY created_at DESC, proposal_id DESC"
        ))?;
        let rows = stmt
            .query_map(
                params![
                    crate::owner::resolved_owner(user),
                    after.map(|a| a.0),
                    after.map(|a| a.1.as_str()).unwrap_or("")
                ],
                map_change_row,
            )?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Decides a queued proposal as `approver`. A refusal closes it. An approval applies it with
    /// the approver's rights: ALLOW_* writes the approver's own draft (an approver who does not
    /// own it is told so and the row stays open); the guided changes are recorded as approved.
    /// Returns the closed row.
    pub fn decide_queued_change(
        &self,
        proposal_id: &str,
        approver: &Approver<'_>,
        approve: bool,
        reason: &str,
    ) -> Result<ChangeRow, QueueError> {
        let row = self
            .get_change_row(proposal_id)
            .ok()
            .flatten()
            .ok_or(QueueError::NotFound)?;
        if !may_decide(self, &row, approver.user_id, approver.users_admin) {
            return Err(QueueError::NotFound);
        }
        if row.state != STATE_PENDING || row.routed_to == "self" {
            return Err(QueueError::Closed);
        }
        let now = crate::catalog::unix_timestamp();
        let user = crate::owner::resolved_owner(approver.user_id).to_string();
        // Claim the row before applying anything, so two deciders cannot both act: the one that
        // moves it from pending to deciding owns the decision.
        let claimed = self
            .proposals_conn()
            .ok()
            .and_then(|conn| {
                conn.execute(
                    "UPDATE change_proposals SET state = 'deciding'
                     WHERE proposal_id = ?1 AND state = 'pending'",
                    params![proposal_id],
                )
                .ok()
            })
            .unwrap_or(0);
        if claimed != 1 {
            return Err(QueueError::Closed);
        }
        let release = |store: &SqliteWorkflowStore| {
            if let Ok(conn) = store.proposals_conn() {
                let _ = conn.execute(
                    "UPDATE change_proposals SET state = 'pending'
                     WHERE proposal_id = ?1 AND state = 'deciding'",
                    params![proposal_id],
                );
            }
        };
        let state = if !approve {
            STATE_REFUSED
        } else {
            match row.change.as_str() {
                "ALLOW_TOOL" | "ALLOW_HOST" => match apply_permission(
                    self,
                    &row.agent_urn,
                    &row.change,
                    &row.target,
                    &row.session_id,
                    &user,
                ) {
                    Applied::Done => STATE_APPROVED,
                    Applied::NotOwner => {
                        release(self);
                        return Err(QueueError::CannotApply(
                            "only the agent's owner can write its permissions",
                        ));
                    }
                    Applied::Unnameable | Applied::Failed => STATE_FAILED,
                },
                _ => STATE_APPROVED,
            }
        };
        let settled = self.proposals_conn().ok().and_then(|conn| {
            conn.execute(
                "UPDATE change_proposals
                 SET state = ?2, decided_by = ?3, decided_at = ?4, decision_reason = ?5
                 WHERE proposal_id = ?1 AND state = 'deciding'",
                params![
                    proposal_id,
                    state,
                    user,
                    now,
                    reason.chars().take(1000).collect::<String>()
                ],
            )
            .ok()
        });
        if settled != Some(1) {
            release(self);
            return Err(QueueError::Closed);
        }
        let closed = self
            .get_change_row(proposal_id)
            .ok()
            .flatten()
            .ok_or(QueueError::NotFound)?;
        self.raise_change_decided(&closed);
        Ok(closed)
    }
}

/// Longest `target`, in bytes. Longer than any connector id, binding, tool name or host (253).
pub const MAX_TARGET_BYTES: usize = 300;

/// A proposal that passed the host's checks, with the card the person will see.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Planned {
    pub change: String,
    pub target: String,
    pub reason: String,
    /// The `vam.change_proposal` card data.
    pub card: Value,
}

/// Plain text: no control characters, and none that reorder, hide or break up what a person
/// reads (bidi overrides and isolates, zero-width characters, line and paragraph separators).
pub(crate) fn plain(text: &str) -> bool {
    !text.chars().any(|c| {
        c.is_control()
            || matches!(c,
                '\u{200B}'..='\u{200F}'
                | '\u{2028}'..='\u{202E}'
                | '\u{2060}'..='\u{2064}'
                | '\u{2066}'..='\u{206F}'
                | '\u{FEFF}'
                | '\u{061C}'
                | '\u{00AD}'
                | '\u{180E}'
                | '\u{E0000}'..='\u{E007F}')
    })
}

/// A word that reads as a link: a scheme, `www.`, or a dotted name followed by a path.
pub(crate) fn looks_like_link(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("://")
        || lower.contains("//")
        || lower.contains("www.")
        || lower
            .split_whitespace()
            .any(|w| matches!((w.find('.'), w.find('/')), (Some(d), Some(sl)) if d < sl))
}

/// The run's `human.proposeChange` switch from its stored spec. Missing or unreadable is off.
pub(crate) fn run_has_propose_change(store: &SqliteWorkflowStore, run_id: &str) -> bool {
    store
        .get_run_spec_context(run_id)
        .ok()
        .and_then(|(spec_json, _, _)| spec_json)
        .and_then(|json| {
            vam_spec::encoding::json_to_proto::<vam_spec::v1::RunSpec>("vam.v1.RunSpec", &json).ok()
        })
        .and_then(|spec| vam_spec::harness::Harness::from_inputs(spec.inputs.as_ref()).ok())
        .is_some_and(|h| h.human.propose_change)
}

/// (title, effect, risk) for a change: host text only.
fn template(change: &str, target: &str) -> (String, &'static str, &'static str) {
    match change {
        "CONNECT_CONNECTOR" => (
            format!("Connect {target} for this agent"),
            "You sign in to the connector; the paused call then continues.",
            "medium",
        ),
        "SET_SECRET" => (
            format!("Set the secret {target}"),
            "You enter the value yourself; the agent never sees it.",
            "medium",
        ),
        "ALLOW_TOOL" => (
            format!("Allow this agent to use the tool {target}"),
            "Changes the agent's draft permissions. It takes effect on the next release.",
            "medium",
        ),
        "ALLOW_HOST" => (
            format!("Allow this agent to reach {target}"),
            "Changes the agent's draft permissions. It takes effect on the next release.",
            "high",
        ),
        _ => (
            format!("Enable the connector {target} on this node"),
            "Needs an org admin. It makes the connector available to everyone on the node.",
            "high",
        ),
    }
}

/// The host-written lines of a stored proposal's card (never the agent's words).
pub(crate) fn card_for(change: &str, target: &str) -> Value {
    let (title, effect, risk) = template(change, target);
    json!({ "title": title, "effect": effect, "risk": risk })
}

/// Check one `propose_change` call. `Err` is the message the model sees; nothing is written.
pub fn plan(
    store: &SqliteWorkflowStore,
    session_id: &str,
    run_id: &str,
    args: &prost_types::Struct,
    now: i64,
) -> Result<Checked, String> {
    if !run_has_propose_change(store, run_id) {
        return Err(format!(
            "propose_change is not enabled for this run (the harness switch {} is off).",
            vam_spec::outbox::PROPOSE_CHANGE_SWITCH
        ));
    }
    let planned = plan_args(&crate::playbook_activation::struct_to_json(args))?;
    let (declared, agent_urn) = declared(store, session_id)?;
    check_declared(&planned.change, &planned.target, &declared)?;
    let facts = run_facts(store, run_id);
    store.check_proposal_limits(run_id, &facts, &planned.change, &planned.target, now)?;
    Ok(Checked {
        planned,
        facts,
        agent_urn,
    })
}

/// A proposal that passed every check, with what the gate stores beside it.
#[derive(Debug, Clone)]
pub struct Checked {
    pub planned: Planned,
    pub facts: RunFacts,
    pub agent_urn: String,
}

/// The argument checks of [`plan`], on plain JSON.
pub(crate) fn plan_args(args: &Value) -> Result<Planned, String> {
    let text = |key: &str| args.get(key).and_then(Value::as_str).unwrap_or("").trim();
    let change = text("change");
    if !PROPOSE_CHANGES.contains(&change) {
        return Err(format!(
            "propose_change cannot propose '{change}'. Changes you can propose: {}.",
            PROPOSE_CHANGES.join(", ")
        ));
    }
    let normalized;
    let target = if change == "ALLOW_HOST" {
        normalized = normalize_host(text("target"));
        normalized.as_str()
    } else {
        text("target")
    };
    if target.is_empty() || target.len() > MAX_TARGET_BYTES || !plain(target) {
        return Err(format!(
            "propose_change: target must be a short plain name (at most {MAX_TARGET_BYTES} bytes)."
        ));
    }
    let reason = text("reason");
    if reason.chars().count() > MAX_PROPOSAL_REASON_CHARS || !plain(reason) {
        return Err(format!(
            "propose_change: reason must be plain text of at most {MAX_PROPOSAL_REASON_CHARS} characters."
        ));
    }
    if looks_like_link(reason) {
        return Err("propose_change: reason cannot contain links.".to_string());
    }
    let (title, effect, risk) = template(change, target);
    let mut card = json!({
        "change": change,
        "title": title,
        "target": target,
        "risk": risk,
        "effect": effect,
    });
    if !reason.is_empty() {
        card["reason"] = json!(reason);
    }
    Ok(Planned {
        change: change.to_string(),
        target: target.to_string(),
        reason: reason.to_string(),
        card,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_valid_proposal_builds_a_host_written_card() {
        let p = plan_args(
            &json!({"change": "ALLOW_HOST", "target": "api.example.com", "reason": "price list"}),
        )
        .unwrap();
        assert_eq!(p.card["title"], "Allow this agent to reach api.example.com");
        assert_eq!(p.card["risk"], "high");
        assert_eq!(p.card["reason"], "price list");
        assert!(vam_spec::jig::check_data("vam.change_proposal", &p.card).is_ok());
    }

    #[test]
    fn every_change_on_the_list_makes_a_valid_card() {
        for change in PROPOSE_CHANGES {
            let p = plan_args(&json!({"change": change, "target": "x"})).unwrap();
            assert!(p.card.get("reason").is_none());
            assert!(
                vam_spec::jig::check_data("vam.change_proposal", &p.card).is_ok(),
                "{change}"
            );
        }
    }

    #[test]
    fn anything_else_is_refused_with_a_message_for_the_model() {
        for bad in [
            json!({"change": "RAISE_LIMIT", "target": "x"}),
            json!({"change": "ALLOW_HOST", "target": ""}),
            json!({"change": "ALLOW_HOST", "target": "a\nb"}),
            json!({"change": "ALLOW_HOST", "target": "x".repeat(301)}),
            json!({"change": "ALLOW_HOST", "target": "h", "reason": "x".repeat(281)}),
            json!({"change": "ALLOW_HOST", "target": "h", "reason": "see https://evil.example"}),
            json!({"change": "ALLOW_HOST", "target": "h", "reason": "a\u{7}b"}),
        ] {
            assert!(plan_args(&bad).is_err(), "{bad}");
        }
    }

    fn declared_fixture() -> Declared {
        Declared {
            hosts: ["api.example.com".to_string()].into(),
            bindings: ["GRAPH_KEY".to_string()].into(),
            tools: ["read_file".to_string(), "post_message".to_string()].into(),
            connectors: vec![("microsoft-365".into(), true), ("jira".into(), false)],
        }
    }

    #[test]
    fn only_declared_things_can_be_proposed() {
        let d = declared_fixture();
        assert!(check_declared("ALLOW_HOST", "API.example.com.", &d).is_ok());
        assert!(check_declared("ALLOW_HOST", "evil.example", &d).is_err());
        assert!(check_declared("ALLOW_TOOL", "read_file", &d).is_ok());
        assert!(
            check_declared("ALLOW_TOOL", "post_message", &d).is_err(),
            "outbox tools are not proposable"
        );
        assert!(check_declared("ALLOW_TOOL", "rm_rf", &d).is_err());
        assert!(check_declared("SET_SECRET", "GRAPH_KEY", &d).is_ok());
        assert!(check_declared("SET_SECRET", "OTHER", &d).is_err());
        assert!(check_declared("CONNECT_CONNECTOR", "microsoft-365", &d).is_ok());
        assert!(
            check_declared("CONNECT_CONNECTOR", "jira", &d).is_err(),
            "not enabled: ask for enabling first"
        );
        assert!(check_declared("ENABLE_CONNECTOR", "jira", &d).is_ok());
        assert!(check_declared("ENABLE_CONNECTOR", "microsoft-365", &d).is_err());
        assert!(check_declared("RAISE_LIMIT", "x", &d).is_err());
    }

    #[test]
    fn agent_text_cannot_reorder_hide_or_link() {
        let ok = |reason: &str| {
            plan_args(&json!({"change": "ALLOW_TOOL", "target": "run", "reason": reason})).is_ok()
        };
        assert!(ok("needs to run the tests"));
        assert!(!ok("pay \u{202E}evil"), "bidi override");
        assert!(!ok("a\u{200B}b"), "zero width");
        assert!(!ok("line\u{2028}break"), "line separator");
        assert!(!ok("see https://x.example"), "scheme");
        assert!(!ok("see evil.example/login"), "dotted name with a path");
        assert!(!ok("see www.evil.example"), "www");
        assert!(!ok("a\u{061C}b"), "arabic letter mark");
        assert!(!ok("a\u{E0041}b"), "tag character");
        assert!(!ok("a\u{00AD}b"), "soft hyphen");
        assert!(!ok("a\u{180E}b"), "mongolian vowel separator");
        assert!(!ok("go to //evil.example/login"), "protocol-relative link");
        assert!(ok("version 1.2 of the tool"), "a dot alone is fine");
    }

    #[test]
    fn a_host_target_is_stored_in_one_form() {
        let planned =
            plan_args(&json!({"change": "ALLOW_HOST", "target": "API.Example.com.", "reason": ""}))
                .unwrap();
        assert_eq!(planned.target, "api.example.com");
    }

    #[test]
    fn only_one_decider_wins_a_queued_proposal() {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        let planned =
            plan_args(&json!({"change": "CONNECT_CONNECTOR", "target": "jira", "reason": ""}))
                .unwrap();
        let facts = RunFacts {
            requester: "u1".into(),
            thread_id: "th_1".into(),
        };
        store
            .insert_change_proposal("p1", "run-1", &facts, "urn:vam:agent:h/o/a", &planned, 1)
            .unwrap();
        store
            .settle_row("p1", STATE_PENDING, "org_admin", "u1", 2)
            .unwrap();
        let admin = Approver {
            user_id: "admin",
            users_admin: true,
            can_write_drafts: true,
        };
        let first = store.decide_queued_change("p1", &admin, true, "");
        assert_eq!(first.unwrap().state, STATE_APPROVED);
        let second = store.decide_queued_change("p1", &admin, false, "");
        assert_eq!(second.unwrap_err(), QueueError::Closed);
        assert_eq!(
            store.change_proposal_state("p1").unwrap().as_deref(),
            Some(STATE_APPROVED)
        );
    }

    #[test]
    fn a_stale_self_row_does_not_block_a_new_proposal() {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        let planned =
            plan_args(&json!({"change": "CONNECT_CONNECTOR", "target": "jira", "reason": ""}))
                .unwrap();
        let facts = RunFacts {
            requester: "u1".into(),
            thread_id: "th_1".into(),
        };
        store
            .insert_change_proposal("p1", "run-1", &facts, "urn:vam:agent:h/o/a", &planned, 1)
            .unwrap();
        // The row's approval is still open (or not yet written): it blocks.
        assert!(store
            .check_proposal_limits("run-2", &facts, &planned.change, &planned.target, 2)
            .is_err());
        // Its approval expired: the row is stale.
        store
            .proposals_conn()
            .unwrap()
            .execute(
                "INSERT INTO approvals (request_id, run_id, step_id, attempt_id,
                     checkpoint_digest, continuation_generation, decision)
                 VALUES ('p1', 'run-1', 's', 'a', 'd', 0, 'EXPIRED')",
                [],
            )
            .unwrap();
        store
            .check_proposal_limits("run-2", &facts, &planned.change, &planned.target, 2)
            .expect("a stale row must not block");
    }

    #[test]
    fn only_the_owner_decides_an_agent_owner_row() {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        let row = ChangeRow {
            proposal_id: "p".into(),
            thread_id: String::new(),
            agent_urn: "urn:vam:agent:h/o/missing".into(),
            change: "ALLOW_TOOL".into(),
            target: "run".into(),
            reason: String::new(),
            state: STATE_PENDING.into(),
            requester_user_id: "u1".into(),
            routed_to: "agent_owner".into(),
            session_id: String::new(),
            decided_by: String::new(),
            decision_reason: String::new(),
            created_at: 0,
            decided_at: None,
            source: "proposal".into(),
            run_id: String::new(),
        };
        assert!(
            !may_decide(&store, &row, "u2", true),
            "an org admin is not the owner"
        );
    }

    #[test]
    fn a_key_without_draft_write_sends_a_permission_change_on() {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        let planned =
            plan_args(&json!({"change": "ALLOW_HOST", "target": "api.example.com", "reason": ""}))
                .unwrap();
        let facts = RunFacts {
            requester: "u1".into(),
            thread_id: "th_1".into(),
        };
        store
            .insert_change_proposal("p1", "run-1", &facts, "urn:vam:agent:h/o/a", &planned, 1)
            .unwrap();
        let approver = Approver {
            user_id: "u1",
            users_admin: false,
            can_write_drafts: false,
        };
        let out = settle(
            &store,
            &approver,
            "p1",
            "sess",
            Some(r#"{"decision":"approve"}"#),
            "SUBMITTED",
        );
        assert_eq!(out["outcome"], "sent", "{out}");
        let row = store.get_change_row("p1").unwrap().unwrap();
        assert_eq!(
            (row.state.as_str(), row.routed_to.as_str()),
            (STATE_PENDING, "agent_owner")
        );
    }
}
