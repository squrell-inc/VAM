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
    AGENT_CHANGES, AGENT_INPUT, MAX_PROPOSALS_PER_RUN, MAX_PROPOSAL_REASON_CHARS,
    PROPOSAL_COOLDOWN_SECS, PROPOSE_CHANGES,
};

use crate::error::OrchestratorError;
use crate::tool_failure::ToolFailure;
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
    // `lasting` (a draft rule on approval) or `task` (an allow for one run, GN-R58). Internal:
    // no route serves it.
    let _ = connection.execute(
        "ALTER TABLE change_proposals ADD COLUMN scope TEXT NOT NULL DEFAULT 'lasting'",
        [],
    );
    // What only a chore has (`chores.rs`). Empty in every other row.
    for column in ["website", "for_whom", "proposed_by", "auth"] {
        let _ = connection.execute(
            &format!("ALTER TABLE change_proposals ADD COLUMN {column} TEXT NOT NULL DEFAULT ''"),
            [],
        );
    }
    // The hosts an org admin allowed one session to reach (GN-R60). Read by the egress gate.
    connection.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS session_egress_allows (
            session_id TEXT NOT NULL,
            host TEXT NOT NULL,
            decided_by TEXT NOT NULL,
            created_at INTEGER NOT NULL,
            UNIQUE(session_id, host)
        );
        ",
    )?;
    Ok(())
}

/// A proposal whose approval writes a draft rule (every change, and a host the skills declare).
pub const SCOPE_LASTING: &str = "lasting";
/// A proposal for a public site no skill declares: allowed for this task only (GN5).
pub const SCOPE_TASK: &str = "task";

/// Why a task row closed with no answer from an org admin (GN-R64).
pub const TASK_ENDED_REASON: &str =
    "The task ended before an org admin answered, so nothing was allowed.";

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
) -> Result<(Declared, String), ToolFailure> {
    let loaded =
        crate::policy_legacy::load_session_agent(store, session_id, None).map_err(|e| {
            ToolFailure::Fault(format!("propose_change could not read this agent: {e}"))
        })?;
    let Some(agent) = loaded.agent else {
        return Err(ToolFailure::fault(
            "propose_change could not find this run's agent.",
        ));
    };
    let skills = crate::permissions_migrate::load_skills(store, &agent, &loaded.resolve_owner)
        .map_err(|e| {
            ToolFailure::Fault(format!(
                "propose_change could not read this agent's skills: {e}"
            ))
        })?;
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
        .map_err(|e| {
            ToolFailure::Fault(format!("propose_change could not read the tool list: {e}"))
        })?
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
    let Ok(Some(row)) = store.get_change_row(request_id) else {
        return outcome(
            "failed",
            "",
            "",
            "The proposal could not be found, so nothing was changed.",
        );
    };
    let is_chore = row.is_chore();
    let ChangeRow {
        agent_urn,
        change,
        target,
        ..
    } = row.clone();
    let approved = is_approval(decision, answer_json);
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
    if row.is_allow_chore() {
        // Written with the person's own rights or not at all. It is never sent to anyone.
        use crate::chores::allow::{self, Saved};
        let saved = if approver.can_write_drafts {
            allow::write(store, &row, &user)
        } else {
            Saved::Failed
        };
        let state = if saved == Saved::Failed {
            STATE_FAILED
        } else {
            STATE_APPROVED
        };
        let _ = store.settle_row(request_id, state, "self", &user, now);
        return allow::answer(store, &row, saved);
    }
    if is_chore {
        let sent = crate::chores::needs_admin(&row, approver.users_admin);
        let answer = crate::chores::answer(store, &row, session_id, sent);
        if sent {
            let _ = store.settle_row(request_id, STATE_PENDING, "org_admin", &user, now);
            store.raise_change_requested(request_id);
        } else {
            let _ = store.settle_row(request_id, STATE_APPROVED, "self", &user, now);
        }
        return answer;
    }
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

/// Whether a decision on a proposal's card is a yes.
pub(crate) fn is_approval(decision: &str, answer_json: Option<&str>) -> bool {
    decision == "SUBMITTED"
        && answer_json
            .and_then(|j| serde_json::from_str::<Value>(j).ok())
            .is_some_and(|v| v.get("decision").and_then(Value::as_str) == Some("approve"))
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

/// The other agent that a row `p` would change, or empty for every row that isn't such a chore.
const FOR_AGENT_SQL: &str =
    "CASE WHEN p.proposed_by != '' AND p.change IN ('ALLOW_HOST', 'ALLOW_TOOL')
     THEN p.agent_urn ELSE '' END";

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
    /// in the last [`PROPOSAL_COOLDOWN_SECS`]. `for_agent` is the other agent whose rule would
    /// change, or empty: a target counts for that agent alone (CH-R413).
    pub fn check_proposal_limits(
        &self,
        run_id: &str,
        facts: &RunFacts,
        change: &str,
        target: &str,
        for_agent: &str,
        now: i64,
    ) -> Result<(), ToolFailure> {
        let conn = self
            .proposals_conn()
            .map_err(|_| ToolFailure::fault("propose_change is unavailable right now."))?;
        let unavailable = |_| ToolFailure::fault("propose_change is unavailable right now.");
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
            )
            .into());
        }
        let waiting: i64 = conn
            .query_row(
                // A row whose approval was closed (decided or expired) is stale and does not block a
                // new proposal. A parked approval may not have its row yet, so absence counts as open.
                &format!(
                    "SELECT COUNT(*) FROM change_proposals p
                 WHERE p.change = ?2 AND p.target = ?3 AND p.state = ?4 AND {FOR_AGENT_SQL} = ?7
                   AND NOT EXISTS (SELECT 1 FROM approvals a
                                   WHERE a.request_id = p.proposal_id AND a.decision IS NOT NULL)
                   AND (p.run_id = ?1
                        OR (?5 != '' AND p.thread_id = ?5 AND p.requester_user_id = ?6))"
                ),
                params![
                    run_id,
                    change,
                    target,
                    STATE_PENDING,
                    facts.thread_id,
                    facts.requester,
                    for_agent
                ],
                |r| r.get(0),
            )
            .map_err(unavailable)?;
        if waiting > 0 {
            return Err("propose_change: this change is already waiting for a person.".into());
        }
        let refused: i64 = conn
            .query_row(
                &format!(
                    "SELECT COUNT(*) FROM change_proposals p
                 WHERE requester_user_id = ?1 AND thread_id = ?2 AND change = ?3
                   AND target = ?4 AND state = ?5 AND decided_at >= ?6 AND {FOR_AGENT_SQL} = ?7"
                ),
                params![
                    facts.requester,
                    facts.thread_id,
                    change,
                    target,
                    STATE_REFUSED,
                    now - PROPOSAL_COOLDOWN_SECS,
                    for_agent
                ],
                |r| r.get(0),
            )
            .map_err(unavailable)?;
        if refused > 0 {
            return Err(
                "propose_change: a person refused this change in this thread recently. Do not propose it again; tell the user what you need instead."
                    .into(),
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
        self.insert_change_proposal_for_session(
            proposal_id,
            run_id,
            facts,
            agent_urn,
            planned,
            now,
            "",
        )
    }

    /// [`Self::insert_change_proposal`] with the parking session written by the same statement, so
    /// no reader sees the row with an empty `session_id`.
    #[allow(clippy::too_many_arguments)]
    pub fn insert_change_proposal_for_session(
        &self,
        proposal_id: &str,
        run_id: &str,
        facts: &RunFacts,
        agent_urn: &str,
        planned: &Planned,
        now: i64,
        session_id: &str,
    ) -> Result<(), OrchestratorError> {
        let conn = self.proposals_conn()?;
        let chore = planned.chore.as_ref();
        let of_chore = |field: fn(&crate::chores::Chore) -> &str| chore.map_or("", field);
        conn.execute(
            "INSERT OR IGNORE INTO change_proposals
               (proposal_id, run_id, thread_id, agent_urn, change, target, reason, state,
                requester_user_id, routed_to, created_at, scope, session_id,
                website, for_whom, proposed_by, auth)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9,
                     CASE WHEN ?11 = 'task' THEN 'org_admin' ELSE 'self' END, ?10, ?11, ?12,
                     ?13, ?14, ?15, ?16)",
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
                now,
                planned.scope,
                session_id,
                of_chore(|c| &c.website),
                of_chore(|c| &c.for_whom),
                of_chore(|c| &c.proposed_by),
                of_chore(|c| &c.auth)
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
    /// [`SCOPE_LASTING`] or [`SCOPE_TASK`]. Never served; it words the card.
    pub scope: String,
    /// The one website of a secret that an assistant asked for ([`Self::is_chore`]).
    pub website: String,
    /// `me` or `everyone`, for such a secret.
    pub for_whom: String,
    /// The assistant that asked. Empty for every row that isn't a chore.
    pub proposed_by: String,
    /// The key type that the assistant proposed, as JSON. Never a value.
    pub auth: String,
}

impl ChangeRow {
    /// Something that a person's own assistant asked for (`chores.rs`).
    pub fn is_chore(&self) -> bool {
        !self.proposed_by.is_empty()
    }

    /// A chore that adds a rule to another agent of the person (`chores/allow.rs`).
    pub fn is_allow_chore(&self) -> bool {
        self.is_chore() && AGENT_CHANGES.contains(&self.change.as_str())
    }

    /// The host-written lines of the row's card.
    pub(crate) fn card(&self) -> Value {
        if self.is_chore() {
            crate::chores::row_card(self)
        } else {
            card_for_scope(&self.change, &self.target, &self.scope)
        }
    }
}

const ROW_COLS: &str = "proposal_id, thread_id, agent_urn, change, target, reason, state, \
    requester_user_id, routed_to, session_id, decided_by, decision_reason, created_at, decided_at, \
    source, run_id, scope, website, for_whom, proposed_by, auth";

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
        scope: r.get(16)?,
        website: r.get(17)?,
        for_whom: r.get(18)?,
        proposed_by: r.get(19)?,
        auth: r.get(20)?,
    })
}

/// Why a queued proposal could not be decided.
#[derive(Debug, PartialEq, Eq)]
pub enum QueueError {
    /// The secret isn't saved as the request says. The row stays open.
    NotReady(String),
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
             WHERE requester_user_id = ?1 AND scope != 'task'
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
        if approve && row.is_chore() {
            crate::chores::check_admin(self, &row).map_err(QueueError::NotReady)?;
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

const TERMINAL_RUN_STATES_SQL: &str =
    "'SUCCEEDED','FAILED','CANCELLED','TIMED_OUT','EXPIRED','REJECTED'";

/// Closes the admins' open `change.requested` notification of every task row that ended
/// `failed` (the task ended before anyone decided), so it stops asking for an action.
const RESOLVE_FAILED_TASK_NOTES: &str = "UPDATE notifications
     SET resolved_at = ?1, resolved_reason = 'run_ended', updated_at = ?1
     WHERE kind = 'change.requested' AND resolved_at IS NULL
       AND subject_key IN (SELECT proposal_id FROM change_proposals
                           WHERE scope = 'task' AND state = 'failed')";

/// GN-R64: in the transaction that ends `run_id`, drops the run's task-only allows and closes
/// its unanswered task rows as `failed`, with no decider.
pub(crate) fn close_task_rows_for_run(
    conn: &Connection,
    run_id: &str,
    now: i64,
) -> Result<(), OrchestratorError> {
    conn.execute(
        "DELETE FROM session_egress_allows WHERE EXISTS (
             SELECT 1 FROM change_proposals p
             WHERE p.run_id = ?1 AND p.scope = 'task' AND p.state = 'approved'
               AND p.session_id = session_egress_allows.session_id
               AND p.target = session_egress_allows.host)",
        params![run_id],
    )?;
    conn.execute(
        "UPDATE change_proposals
         SET state = 'failed', decided_by = '', decision_reason = ?3, decided_at = ?2
         WHERE run_id = ?1 AND scope = 'task' AND state IN ('pending', 'deciding')",
        params![run_id, now, TASK_ENDED_REASON],
    )?;
    conn.execute(RESOLVE_FAILED_TASK_NOTES, params![now])?;
    Ok(())
}

impl SqliteWorkflowStore {
    /// Closes a claimed task row as `failed` with no decider (its approval was no longer open).
    pub fn fail_task_row(&self, proposal_id: &str, reason: &str) {
        if let Ok(conn) = self.proposals_conn() {
            let _ = conn.execute(
                "UPDATE change_proposals
                 SET state = 'failed', decided_by = '', decision_reason = ?2, decided_at = ?3
                 WHERE proposal_id = ?1 AND state IN ('pending', 'deciding') AND scope = 'task'",
                params![proposal_id, reason, crate::catalog::unix_timestamp()],
            );
            let _ = conn.execute(
                RESOLVE_FAILED_TASK_NOTES,
                params![crate::catalog::unix_timestamp()],
            );
        }
    }

    /// GN-R67: `ALLOW_HOST` rows sent to someone for one requester and agent in the last 24
    /// hours (task-only proposals and denial-card asks together) stop at the daily cap.
    pub fn check_host_ask_cap(
        &self,
        requester: &str,
        agent_urn: &str,
        now: i64,
    ) -> Result<(), ToolFailure> {
        let n = self
            .host_asks_sent(requester, agent_urn, now)
            .map_err(|_| ToolFailure::fault("propose_change is unavailable right now."))?;
        if n >= crate::denial_fix::HOST_REQUESTS_PER_DAY {
            return Err(
                "propose_change: rate limited. Too many site requests for this agent in the last 24 hours; try again later."
                    .into(),
            );
        }
        Ok(())
    }

    /// `ALLOW_HOST` rows of the requester for the agent sent in the last 24 hours: the fix on a
    /// denial's card and task-only proposals.
    pub(crate) fn host_asks_sent(
        &self,
        requester: &str,
        agent_urn: &str,
        now: i64,
    ) -> Result<i64, OrchestratorError> {
        let conn = self.proposals_conn()?;
        Ok(conn.query_row(
            "SELECT COUNT(*) FROM change_proposals
             WHERE requester_user_id = ?1 AND agent_urn = ?2 AND change = 'ALLOW_HOST'
               AND (source = 'denial' OR scope = 'task') AND routed_to != 'self'
               AND created_at >= ?3",
            params![requester, agent_urn, now - crate::denial_fix::DEDUPE_SECS],
            |r| r.get(0),
        )?)
    }

    /// Whether `proposal_id` is the parked approval of a task-only proposal (GN-R59).
    pub fn is_task_proposal(&self, proposal_id: &str) -> bool {
        self.proposals_conn()
            .ok()
            .and_then(|conn| {
                conn.query_row(
                    "SELECT 1 FROM change_proposals WHERE proposal_id = ?1 AND scope = 'task'",
                    params![proposal_id],
                    |_| Ok(()),
                )
                .optional()
                .ok()
                .flatten()
            })
            .is_some()
    }

    /// Whether an org admin allowed `host` (exact) for the session. Fails closed.
    pub fn session_has_task_allow(&self, session_id: &str, host: &str) -> bool {
        let host = normalize_host(host);
        self.proposals_conn().is_ok_and(|conn| {
            conn.query_row(
                "SELECT 1 FROM session_egress_allows WHERE session_id = ?1 AND host = ?2",
                params![session_id, host],
                |_| Ok(()),
            )
            .optional()
            .ok()
            .flatten()
            .is_some()
        })
    }

    /// The hosts allowed for a session now.
    pub fn session_task_hosts(&self, session_id: &str) -> Vec<String> {
        let Ok(conn) = self.proposals_conn() else {
            return Vec::new();
        };
        let Ok(mut stmt) =
            conn.prepare("SELECT host FROM session_egress_allows WHERE session_id = ?1")
        else {
            return Vec::new();
        };
        stmt.query_map(params![session_id], |r| r.get::<_, String>(0))
            .map(|rows| rows.flatten().collect())
            .unwrap_or_default()
    }

    /// GN-R64: the session ended, so every allow of it goes.
    pub fn drop_session_egress_allows(&self, session_id: &str) {
        if let Ok(conn) = self.proposals_conn() {
            let _ = conn.execute(
                "DELETE FROM session_egress_allows WHERE session_id = ?1",
                params![session_id],
            );
        }
    }

    /// Every chore of the run, oldest first.
    pub(crate) fn chores_of_run(&self, run_id: &str) -> Result<Vec<ChangeRow>, OrchestratorError> {
        let conn = self.proposals_conn()?;
        let mut stmt = conn.prepare(&format!(
            "SELECT {ROW_COLS} FROM change_proposals
             WHERE run_id = ?1 AND proposed_by != '' ORDER BY created_at, rowid"
        ))?;
        let rows = stmt.query_map(params![run_id], map_change_row)?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    /// GN-R68: the hosts an org admin approved for the run, `(host, decided_by)`, sorted by host.
    pub fn task_hosts_for_run(
        &self,
        run_id: &str,
    ) -> Result<Vec<(String, String)>, OrchestratorError> {
        let conn = self.proposals_conn()?;
        let mut stmt = conn.prepare(
            "SELECT target, decided_by FROM change_proposals
             WHERE run_id = ?1 AND scope = 'task' AND state = 'approved' ORDER BY target",
        )?;
        let rows = stmt
            .query_map(params![run_id], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Moves a pending task row to `deciding`; false if someone else holds it or it is closed.
    pub fn claim_task_row(&self, proposal_id: &str) -> bool {
        self.proposals_conn()
            .ok()
            .and_then(|conn| {
                conn.execute(
                    "UPDATE change_proposals SET state = 'deciding'
                     WHERE proposal_id = ?1 AND state = 'pending' AND scope = 'task'",
                    params![proposal_id],
                )
                .ok()
            })
            .unwrap_or(0)
            == 1
    }

    /// Gives a claimed task row back (the approval could not be decided).
    pub fn release_task_row(&self, proposal_id: &str) {
        if let Ok(conn) = self.proposals_conn() {
            let _ = conn.execute(
                "UPDATE change_proposals SET state = 'pending'
                 WHERE proposal_id = ?1 AND state = 'deciding' AND scope = 'task'",
                params![proposal_id],
            );
        }
    }

    /// Closes a claimed task row as `approved` (writing the allow in the same transaction) or
    /// `refused`. Returns false when the claim was lost (the run ended meanwhile); then no allow
    /// is written. Nothing is written to any agent permission. `answer_json`, when given, is
    /// stored as the answer the run reads in the same transaction that settles the row, so the
    /// answer and the allow cannot differ.
    pub fn settle_task_row(
        &self,
        proposal_id: &str,
        approve: bool,
        decided_by: &str,
        reason: &str,
        now: i64,
        answer_json: Option<&str>,
    ) -> Result<bool, OrchestratorError> {
        let conn = self.proposals_conn()?;
        let tx = conn.unchecked_transaction()?;
        let changed = tx.execute(
            "UPDATE change_proposals
             SET state = ?2, decided_by = ?3, decided_at = ?4, decision_reason = ?5
             WHERE proposal_id = ?1 AND state = 'deciding' AND scope = 'task'
               AND (?2 != 'approved' OR session_id != '')",
            params![
                proposal_id,
                if approve {
                    STATE_APPROVED
                } else {
                    STATE_REFUSED
                },
                decided_by,
                now,
                reason.chars().take(1000).collect::<String>()
            ],
        )?;
        if changed == 1 && approve {
            tx.execute(
                "INSERT OR IGNORE INTO session_egress_allows (session_id, host, decided_by, created_at)
                 SELECT session_id, target, ?2, ?3 FROM change_proposals WHERE proposal_id = ?1",
                params![proposal_id, decided_by, now],
            )?;
        }
        if let (1, Some(answer)) = (changed, answer_json) {
            tx.execute(
                "UPDATE approvals SET amended_args_json = ?2
                 WHERE request_id = ?1 AND kind = 'change_proposal'
                   AND decision IN ('SUBMITTED', 'REJECTED')",
                params![proposal_id, answer],
            )?;
        }
        tx.commit()?;
        Ok(changed == 1)
    }

    /// Moves the task-only rows of `run_id` (and the allows they wrote) from the session that
    /// asked to the session the run resumed on, so the egress gate of the new session sees the
    /// allow and the run's end still revokes it (GN-R60, GN-R64). Other runs' rows stay.
    pub fn move_task_allows_to_session(
        &self,
        run_id: &str,
        from_session: &str,
        to_session: &str,
    ) -> Result<(), OrchestratorError> {
        if from_session == to_session || from_session.is_empty() || to_session.is_empty() {
            return Ok(());
        }
        let conn = self.proposals_conn()?;
        let tx = conn.unchecked_transaction()?;
        tx.execute(
            "UPDATE OR IGNORE session_egress_allows SET session_id = ?3
             WHERE session_id = ?2 AND host IN (
                SELECT p.target FROM change_proposals p
                WHERE p.run_id = ?1 AND p.scope = 'task' AND p.state = 'approved'
                  AND p.session_id = ?2)",
            params![run_id, from_session, to_session],
        )?;
        tx.execute(
            "UPDATE change_proposals SET session_id = ?3
             WHERE run_id = ?1 AND scope = 'task' AND session_id = ?2",
            params![run_id, from_session, to_session],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// GN-R65, at start: drops the allows of sessions that are `TERMINATED`, `FAILED` or gone
    /// (except an approved allow of a run still parked: its session was taken down after the
    /// keep-warm window and the resume moves the allow), and closes the pending task rows whose
    /// run is terminal or whose session row is gone.
    pub fn sweep_task_allows(&self, now: i64) -> Result<usize, OrchestratorError> {
        let conn = self.proposals_conn()?;
        let dropped = conn.execute(
            &format!(
                "DELETE FROM session_egress_allows WHERE session_id NOT IN
                   (SELECT session_id FROM sessions WHERE observed_state NOT IN ('TERMINATED','FAILED'))
                 AND NOT EXISTS (
                   SELECT 1 FROM change_proposals p
                   WHERE p.scope = 'task' AND p.state = 'approved'
                     AND p.session_id = session_egress_allows.session_id
                     AND p.target = session_egress_allows.host
                     AND p.run_id IN (SELECT run_id FROM runs WHERE state NOT IN ({TERMINAL_RUN_STATES_SQL}))
                     AND p.session_id IN (SELECT session_id FROM sessions))"
            ),
            [],
        )?;
        let closed = conn.execute(
            &format!(
                "UPDATE change_proposals
                 SET state = 'failed', decided_by = '', decision_reason = ?2, decided_at = ?1
                 WHERE scope = 'task' AND state IN ('pending', 'deciding')
                   AND (run_id NOT IN (SELECT run_id FROM runs WHERE state NOT IN ({TERMINAL_RUN_STATES_SQL}))
                        OR session_id NOT IN (SELECT session_id FROM sessions))"
            ),
            params![now, TASK_ENDED_REASON],
        )?;
        conn.execute(RESOLVE_FAILED_TASK_NOTES, params![now])?;
        Ok(dropped + closed)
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
    /// [`SCOPE_LASTING`] or [`SCOPE_TASK`].
    pub scope: String,
    /// The `vam.change_proposal` card data.
    pub card: Value,
    /// Set only for what a person's own assistant asks for (`chores.rs`).
    pub chore: Option<crate::chores::Chore>,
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

/// The run's `human.proposeChange` switch from its stored spec. Missing is off.
pub(crate) fn run_has_propose_change(
    store: &SqliteWorkflowStore,
    run_id: &str,
) -> Result<bool, ToolFailure> {
    Ok(crate::tool_failure::run_harness(store, run_id)?.is_some_and(|h| h.human.propose_change))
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

/// (title, effect, risk) of a task-only host card (GN-R58): host text only.
fn task_template(target: &str) -> (String, &'static str, &'static str) {
    (
        format!("Allow this agent to reach {target} for this task only"),
        "This agent will reach this site until the task ends. Nothing is saved to its permissions.",
        "high",
    )
}

/// The host-written lines of a stored proposal's card (never the agent's words).
pub(crate) fn card_for_scope(change: &str, target: &str, scope: &str) -> Value {
    let (title, effect, risk) = if scope == SCOPE_TASK {
        task_template(target)
    } else {
        template(change, target)
    };
    json!({ "title": title, "effect": effect, "risk": risk })
}

/// The normalized host of a task-only ask, or the tool error (GN-R55).
pub(crate) fn check_task_host(target: &str) -> Result<String, String> {
    let host = normalize_host(target);
    vam_spec::connector_listing::check_public_dns_host("propose_change", &host).map_err(|_| {
        format!("propose_change: invalid_target: '{target}' is not a public site name, so it cannot be proposed.")
    })?;
    Ok(host)
}

/// Whether the session may be asked for a task-only site (GN-R56): a permissions-mode session
/// that is not an app session.
fn task_session_ok(store: &SqliteWorkflowStore, session_id: &str, permissions_mode: bool) -> bool {
    permissions_mode && store.session_origin(session_id).is_ok_and(|o| o != "app")
}

/// Whether a session can reach a host now.
pub(crate) enum Reach {
    Yes,
    /// Only the agent's own default refusal: one a task-only allow may widen.
    MayAsk,
    /// A rule refuses it, or an App's limit.
    Refused,
    Unknown,
}

pub(crate) fn reach(
    store: &SqliteWorkflowStore,
    session_id: &str,
    agent_urn: &str,
    host: &str,
) -> Reach {
    use vam_network::EgressAuthorizer;
    let Ok(app_limit) = crate::brokers::app_limit_for_session(store, session_id) else {
        return Reach::Unknown;
    };
    if app_limit.as_ref().is_some_and(|g| g.forbids_egress(host)) {
        return Reach::Refused;
    }
    let authorizer = crate::brokers::SessionEgressAuthorizer::build(
        store,
        session_id,
        Some(agent_urn).filter(|u| !u.is_empty()),
        crate::security::SessionPolicyMode::Permissions,
        &[],
    )
    .with_app_limit(app_limit);
    match authorizer.authorize(host) {
        vam_network::EgressAuthorization::Allow { .. } => Reach::Yes,
        vam_network::EgressAuthorization::Deny { rule, .. } => match rule.as_str() {
            "agent rule internet:*" | "no egress rule matched" => Reach::MayAsk,
            "egress policy unavailable" | "egress policy error" => Reach::Unknown,
            _ => Reach::Refused,
        },
    }
}

/// GN-R57: a host the session can already reach, or one a rule refuses, is not asked.
fn check_reachability(
    store: &SqliteWorkflowStore,
    session_id: &str,
    agent_urn: &str,
    host: &str,
) -> Result<(), ToolFailure> {
    match reach(store, session_id, agent_urn, host) {
        Reach::MayAsk => Ok(()),
        Reach::Yes => Err(format!(
            "propose_change: this agent can already reach '{host}'; nothing to ask."
        )
        .into()),
        Reach::Refused => Err(format!(
            "propose_change: a rule refuses '{host}' for this agent, and a task-only allow cannot override it."
        )
        .into()),
        Reach::Unknown => Err(ToolFailure::fault(
            "propose_change is unavailable right now.",
        )),
    }
}

/// The refusal of a run whose switch is off and whose agent has no rule for the tool.
pub(crate) fn switch_is_off() -> String {
    format!(
        "propose_change is not enabled for this run (the harness switch {} is off).",
        vam_spec::outbox::PROPOSE_CHANGE_SWITCH
    )
}

/// Check one `propose_change` call. `Err` is the message the model sees; nothing is written.
/// `permissions_mode` is whether the session runs under the agent's permissions.
pub fn plan(
    store: &SqliteWorkflowStore,
    session_id: &str,
    run_id: &str,
    args: &prost_types::Struct,
    now: i64,
    permissions_mode: bool,
) -> Result<Checked, ToolFailure> {
    use crate::chores::Way;
    let args = crate::playbook_activation::struct_to_json(args);
    let switch_on = run_has_propose_change(store, run_id)?;
    let way = crate::chores::way(store, session_id, run_id, &args, switch_on)?;
    let mut planned = plan_args(&args)?;
    let (declared, agent_urn) = declared(store, session_id)?;
    if let Way::Chore(asker) = &way {
        let facts = run_facts(store, run_id);
        let (planned, agent_urn, for_agent) = if args.get(AGENT_INPUT).is_some() {
            let (planned, urn) =
                crate::chores::allow::plan(store, session_id, asker, planned, &args)?;
            (planned, urn.clone(), urn)
        } else {
            let planned =
                crate::chores::plan(store, session_id, asker, planned, &args, &declared.bindings)?;
            (planned, asker.agent_urn.clone(), String::new())
        };
        let (change, target) = (&planned.change, &planned.target);
        store.check_proposal_limits(run_id, &facts, change, target, &for_agent, now)?;
        return Ok(Checked {
            planned,
            facts,
            agent_urn,
        });
    }
    // With only the rule, a site is always for this task, also one that a skill declares.
    let rule_only = matches!(way, Way::Today { rule_only: true });
    let task_host =
        planned.change == "ALLOW_HOST" && (rule_only || !declared.hosts.contains(&planned.target));
    if task_host {
        // An undeclared host: this task only (GN-R55..R57).
        check_task_host(&planned.target)?;
        if !task_session_ok(store, session_id, permissions_mode) {
            return Err(
                "propose_change: a site for this task can only be asked in an agent's own chat."
                    .into(),
            );
        }
        check_reachability(store, session_id, &agent_urn, &planned.target)?;
        planned.scope = SCOPE_TASK.to_string();
        let (title, effect, risk) = task_template(&planned.target);
        planned.card["title"] = json!(title);
        planned.card["effect"] = json!(effect);
        planned.card["risk"] = json!(risk);
    } else {
        check_declared(&planned.change, &planned.target, &declared)?;
    }
    let facts = run_facts(store, run_id);
    store.check_proposal_limits(run_id, &facts, &planned.change, &planned.target, "", now)?;
    if task_host {
        store.check_host_ask_cap(&facts.requester, &agent_urn, now)?;
    }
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
        scope: SCOPE_LASTING.to_string(),
        card,
        chore: None,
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
            .check_proposal_limits("run-2", &facts, &planned.change, &planned.target, "", 2)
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
            .check_proposal_limits("run-2", &facts, &planned.change, &planned.target, "", 2)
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
            scope: SCOPE_LASTING.into(),
            website: String::new(),
            for_whom: String::new(),
            proposed_by: String::new(),
            auth: String::new(),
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

    // ---- GN5: any public site, for this task only ----

    #[test]
    fn task_host_must_be_a_public_name() {
        for bad in [
            "localhost",
            "10.0.0.5",
            "0x7f.1",
            "[::1]",
            "printer.local",
            "db.internal",
            "*.example.com",
            "example.com:8443",
            "a/b",
            &format!("{}.example.com", "a".repeat(250)),
        ] {
            let err = check_task_host(bad).unwrap_err();
            assert!(err.contains("invalid_target"), "{bad}: {err}");
            assert!(err.contains("is not a public site name"), "{bad}: {err}");
        }
        assert_eq!(
            check_task_host(" Portal.Vendor.com. ").unwrap(),
            "portal.vendor.com"
        );
        assert!(check_task_host("xn--bcher-kva.example").is_ok());
        assert!(check_task_host("oversize.e2e.test").is_ok());
    }

    #[test]
    fn declared_hosts_keep_the_lasting_path() {
        let d = declared_fixture();
        let p = plan_args(
            &json!({"change": "ALLOW_HOST", "target": "API.example.com", "reason": "prices"}),
        )
        .unwrap();
        assert_eq!(p.scope, SCOPE_LASTING);
        assert!(d.hosts.contains(&p.target));
        assert!(check_declared(&p.change, &p.target, &d).is_ok());
        assert_eq!(p.card["title"], "Allow this agent to reach api.example.com");
        assert_eq!(
            card_for_scope("ALLOW_HOST", "api.example.com", SCOPE_LASTING)["effect"],
            "Changes the agent's draft permissions. It takes effect on the next release."
        );
        // An undeclared host is not on the lasting path.
        assert!(check_declared("ALLOW_HOST", "portal.vendor.com", &d).is_err());
    }

    #[test]
    fn task_card_names_the_risk() {
        let card = card_for_scope("ALLOW_HOST", "portal.vendor.com", SCOPE_TASK);
        assert_eq!(
            card["title"],
            "Allow this agent to reach portal.vendor.com for this task only"
        );
        assert_eq!(
            card["effect"],
            "This agent will reach this site until the task ends. Nothing is saved to its permissions."
        );
        assert_eq!(card["risk"], "high");
    }

    fn task_fixture() -> (SqliteWorkflowStore, RunFacts, Planned) {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        let mut planned = plan_args(
            &json!({"change": "ALLOW_HOST", "target": "portal.vendor.com", "reason": ""}),
        )
        .unwrap();
        planned.scope = SCOPE_TASK.into();
        let facts = RunFacts {
            requester: "u1".into(),
            thread_id: "th_1".into(),
        };
        (store, facts, planned)
    }

    fn park_task(
        store: &SqliteWorkflowStore,
        id: &str,
        run: &str,
        facts: &RunFacts,
        planned: &Planned,
    ) {
        store
            .insert_change_proposal_for_session(
                id,
                run,
                facts,
                "urn:vam:agent:h/o/a",
                planned,
                1,
                "sess-1",
            )
            .unwrap();
    }

    #[test]
    fn approving_a_task_row_writes_no_draft() {
        let (store, facts, planned) = task_fixture();
        park_task(&store, "p1", "run-1", &facts, &planned);
        let row = store.get_change_row("p1").unwrap().unwrap();
        assert_eq!(
            (row.routed_to.as_str(), row.scope.as_str()),
            ("org_admin", SCOPE_TASK)
        );
        assert!(store.is_task_proposal("p1"));
        assert!(!store.session_has_task_allow("sess-1", "portal.vendor.com"));
        assert!(store.claim_task_row("p1"));
        assert!(!store.claim_task_row("p1"), "one decider only");
        assert!(store
            .settle_task_row("p1", true, "admin", "", 5, None)
            .unwrap());
        let row = store.get_change_row("p1").unwrap().unwrap();
        assert_eq!(
            (row.state.as_str(), row.decided_by.as_str()),
            ("approved", "admin")
        );
        assert!(store.session_has_task_allow("sess-1", "portal.vendor.com"));
        assert!(!store.session_has_task_allow("sess-2", "portal.vendor.com"));
        // The agent's permissions are not written: the agent here does not even exist, and an
        // ALLOW_HOST decided the lasting way would have had to find its draft.
        assert_eq!(
            store.task_hosts_for_run("run-1").unwrap(),
            vec![("portal.vendor.com".to_string(), "admin".to_string())]
        );
    }

    #[test]
    fn refusing_a_task_row_allows_nothing_and_starts_the_cooldown() {
        let (store, facts, planned) = task_fixture();
        park_task(&store, "p1", "run-1", &facts, &planned);
        assert!(store.claim_task_row("p1"));
        assert!(store
            .settle_task_row("p1", false, "admin", "no", 5, None)
            .unwrap());
        assert!(!store.session_has_task_allow("sess-1", "portal.vendor.com"));
        assert!(store.task_hosts_for_run("run-1").unwrap().is_empty());
        let err = store
            .check_proposal_limits("run-2", &facts, "ALLOW_HOST", "portal.vendor.com", "", 10)
            .unwrap_err();
        assert!(err.contains("refused"), "{err}");
    }

    #[test]
    fn run_end_drops_task_allows_and_closes_pending_rows() {
        let (store, facts, planned) = task_fixture();
        park_task(&store, "p1", "run-1", &facts, &planned);
        assert!(store.claim_task_row("p1"));
        store
            .settle_task_row("p1", true, "admin", "", 5, None)
            .unwrap();
        let mut second = planned.clone();
        second.target = "other.vendor.com".into();
        park_task(&store, "p2", "run-1", &facts, &second);
        {
            let conn = store.proposals_conn().unwrap();
            // An org admin's open "change requested" note for the unanswered row.
            conn.execute(
                "INSERT INTO notifications (id, user_id, kind, severity, subject_key, title, body,
                    action, created_at, updated_at)
                 VALUES ('n1', 'admin', 'change.requested', 'action', 'p2', 't', 'b', '{}', 1, 1)",
                [],
            )
            .unwrap();
            close_task_rows_for_run(&conn, "run-1", 9).unwrap();
            let resolved: Option<i64> = conn
                .query_row(
                    "SELECT resolved_at FROM notifications WHERE id = 'n1'",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(resolved, Some(9), "the admin's note closes with the task");
        }
        assert!(!store.session_has_task_allow("sess-1", "portal.vendor.com"));
        let closed = store.get_change_row("p2").unwrap().unwrap();
        assert_eq!(closed.state, STATE_FAILED);
        assert_eq!(closed.decided_by, "");
        assert_eq!(closed.decision_reason, TASK_ENDED_REASON);
        // The approved row stays approved: the receipt still lists the host.
        assert_eq!(
            store.get_change_row("p1").unwrap().unwrap().state,
            STATE_APPROVED
        );
        assert_eq!(store.task_hosts_for_run("run-1").unwrap().len(), 1);
    }

    fn terminated_session(store: &SqliteWorkflowStore, id: &str) {
        use crate::session::ObservedState;
        store
            .create_session(id, None, &format!("vm-{id}"), "ws", "prof")
            .unwrap();
        for s in [ObservedState::Terminating, ObservedState::Terminated] {
            store.update_observed_state(id, s).unwrap();
        }
    }

    #[test]
    fn a_cold_resume_moves_the_task_allow_to_the_new_session_and_the_run_end_revokes_it() {
        let (store, facts, planned) = task_fixture();
        let run = "urn:vam:run:local.vam.dev/acme/run-cold";
        store
            .create_run(&vam_spec::v1::ResourceId { urn: run.into() })
            .unwrap();
        terminated_session(&store, "sess-1");
        park_task(&store, "p1", run, &facts, &planned);
        // Another run's allow on the same old session is not moved.
        let mut other = planned.clone();
        other.target = "other.vendor.com".into();
        store
            .insert_change_proposal_for_session("p2", "run-other", &facts, "a", &other, 1, "sess-1")
            .unwrap();
        assert!(store.claim_task_row("p1"));
        assert!(store
            .settle_task_row("p1", true, "admin", "", 5, None)
            .unwrap());
        assert!(store.claim_task_row("p2"));
        assert!(store
            .settle_task_row("p2", true, "admin", "", 5, None)
            .unwrap());
        // The sweep keeps the parked run's allow although its session is terminated.
        store.sweep_task_allows(9).unwrap();
        assert!(store.session_has_task_allow("sess-1", "portal.vendor.com"));

        store
            .move_task_allows_to_session(run, "sess-1", "sess-2")
            .unwrap();
        assert!(store.session_has_task_allow("sess-2", "portal.vendor.com"));
        assert!(!store.session_has_task_allow("sess-1", "portal.vendor.com"));
        assert!(!store.session_has_task_allow("sess-2", "other.vendor.com"));
        {
            let conn = store.proposals_conn().unwrap();
            close_task_rows_for_run(&conn, run, 9).unwrap();
        }
        assert!(!store.session_has_task_allow("sess-2", "portal.vendor.com"));
    }

    #[test]
    fn the_sweep_keeps_a_pending_row_of_a_parked_run_whose_session_was_terminated() {
        let (store, facts, planned) = task_fixture();
        let run = "urn:vam:run:local.vam.dev/acme/run-parked";
        store
            .create_run(&vam_spec::v1::ResourceId { urn: run.into() })
            .unwrap();
        terminated_session(&store, "sess-1");
        park_task(&store, "p1", run, &facts, &planned);
        store.sweep_task_allows(9).unwrap();
        assert_eq!(
            store.get_change_row("p1").unwrap().unwrap().state,
            STATE_PENDING
        );
        // A row whose session row is gone does close.
        let mut gone = planned.clone();
        gone.target = "gone.vendor.com".into();
        store
            .insert_change_proposal_for_session("p2", run, &facts, "a", &gone, 1, "no-such")
            .unwrap();
        store.sweep_task_allows(9).unwrap();
        assert_eq!(
            store.get_change_row("p2").unwrap().unwrap().state,
            STATE_FAILED
        );
        assert_eq!(
            store.get_change_row("p1").unwrap().unwrap().state,
            STATE_PENDING
        );
    }

    #[test]
    fn task_host_asks_share_the_daily_host_cap() {
        let (store, facts, planned) = task_fixture();
        let agent = "urn:vam:agent:h/o/a";
        for i in 0..crate::denial_fix::HOST_REQUESTS_PER_DAY {
            assert!(store.check_host_ask_cap("u1", agent, 100).is_ok(), "{i}");
            let mut p = planned.clone();
            p.target = format!("h{i}.vendor.com");
            let id = format!("p{i}");
            // Half of them are a denial card's ask, half a task-only proposal.
            if i % 2 == 0 {
                store
                    .insert_change_proposal(&id, "run-1", &facts, agent, &p, 100)
                    .unwrap();
            } else {
                store
                    .proposals_conn()
                    .unwrap()
                    .execute(
                        "INSERT INTO change_proposals (proposal_id, run_id, agent_urn, change, target,
                            state, requester_user_id, routed_to, created_at, source)
                         VALUES (?1, '', ?2, 'ALLOW_HOST', ?3, 'pending', 'u1', 'org_admin', 100, 'denial')",
                        params![id, agent, p.target],
                    )
                    .unwrap();
            }
        }
        let err = store.check_host_ask_cap("u1", agent, 101).unwrap_err();
        assert!(err.starts_with("propose_change: rate limited"), "{err}");
        assert!(store.check_host_ask_cap("u2", agent, 101).is_ok());
        assert!(store
            .check_host_ask_cap("u1", agent, 100 + crate::denial_fix::DEDUPE_SECS + 1)
            .is_ok());
    }
}
