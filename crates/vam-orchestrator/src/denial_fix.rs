//! The fix on a typed denial's card (built-in jig `vam.fix`).
//!
//! A refusal carries a typed denial with a suggested fix and, for a fix the card can answer, a
//! stored denial row whose id is the denial's `decisionRef` (`denials.rs`). The card's two
//! buttons are plain Jig submits; the app sends the answer to the existing
//! `POST /v1/change-requests/{decisionRef}/decide` (`api/change_requests.rs`). Nothing the client
//! sends names the change: the host re-reads the stored row and decides with the clicker's rights:
//!
//! - it applies the fix itself (an allow into the agent's draft, a Space moved to a version);
//! - it records the answer and tells the app which of its existing forms finishes the fix
//!   (`next`: connect, secret or enable), as an agent proposal's guided changes are recorded;
//! - or, when someone else holds the right, it writes a pending row of the change-requests queue
//!   routed to the agent's owner or the org admins, and they decide it there.
//!
//! Every row is a `change_proposals` row with `source = 'denial'` and the denial id as its id, so
//! one denial is answered once.

use rusqlite::params;
use serde_json::{json, Value};
use vam_spec::v1::{FixChange, FixWho};

use crate::change_proposal::{ChangeRow, STATE_APPROVED, STATE_PENDING};
use crate::denials::{self, StoredDenial};
use crate::error::OrchestratorError;
use crate::workflow::SqliteWorkflowStore;

/// The `source` of a row made from a denial's card.
pub const SOURCE_DENIAL: &str = "denial";
/// A `decisionRef` older than this is stale context and answers like a missing row.
pub const STALE_AFTER_SECS: i64 = 30 * 24 * 60 * 60;
/// A repeat of (requester, change, target) sent to someone inside this window answers with the
/// earlier row and notifies nobody.
pub const DEDUPE_SECS: i64 = 24 * 60 * 60;
/// A claim (`deciding`) older than this was left by an answer that failed part way (a settle or
/// release that could not be written). The next click making the same decision takes it over.
/// Every effect a click can have is idempotent (a draft allow already present, a Space already
/// on that version, a form recorded again), so taking over never applies a change twice.
pub const CLAIM_STALE_SECS: i64 = 120;
/// `ALLOW_HOST` rows one requester may send for one agent per [`DEDUPE_SECS`]: the host is
/// chosen by the guest, so distinct hosts must not become distinct notifications without bound.
pub const HOST_REQUESTS_PER_DAY: i64 = 10;

/// A stored denial the caller may answer, with the fix it names.
#[derive(Debug, Clone)]
pub struct Offered {
    pub den: StoredDenial,
    pub change: FixChange,
    pub who: FixWho,
    /// The queue row's target: the tool name of an `ALLOW_TOOL` (the session names its
    /// permission target), the host of an `ALLOW_HOST`, `{space}#{version}` for a Space version,
    /// the connector or binding id otherwise.
    pub target: String,
}

/// Whether `den` is `user`'s to answer at `now`, and for what. `None` for another caller's row, a
/// stale one, a change the card cannot answer, and an empty or unfit target: the route answers
/// every one of them with the same 404.
pub fn offered(den: StoredDenial, user: &str, now: i64) -> Option<Offered> {
    if den.caller_user_id != crate::owner::resolved_owner(user)
        || now.saturating_sub(den.created_at) > STALE_AFTER_SECS
    {
        return None;
    }
    let change = FixChange::from_str_name(&den.change)?;
    let who = FixWho::from_str_name(&den.who)?;
    if !denials::fixable(change) {
        return None;
    }
    let target = match change {
        FixChange::AllowTool => denials::sanitize_subject(&den.subject),
        FixChange::AllowHost if denials::is_fixable_host(&den.target) => den.target.clone(),
        FixChange::AllowHost => return None,
        _ => den.target.clone(),
    };
    if target.is_empty()
        || (matches!(change, FixChange::AllowTool | FixChange::AllowHost)
            && den.agent_urn.is_empty())
    {
        return None;
    }
    Some(Offered {
        den,
        change,
        who,
        target,
    })
}

/// The form of the app that finishes a recorded fix: `connect` (the member's own connection),
/// `secret` (a value only a person types; `scope` user or org) or `enable` (the node's connector
/// settings). A closed list: the app opens its own form for it and never a path from the body.
pub fn next_for(change: &str, target: &str, routed_to: &str) -> Option<Value> {
    match change {
        "CONNECT_CONNECTOR" => Some(json!({ "form": "connect", "target": target })),
        "SET_SECRET" => Some(json!({
            "form": "secret",
            "target": target,
            "scope": if routed_to == "org_admin" { "org" } else { "user" },
        })),
        "ENABLE_CONNECTOR" => Some(json!({ "form": "enable", "target": target })),
        _ => None,
    }
}

/// The `next` of a row a person just approved, when a form finishes it.
pub fn next_for_row(row: &ChangeRow) -> Option<Value> {
    if row.state != STATE_APPROVED {
        return None;
    }
    next_for(&row.change, &row.target, &row.routed_to)
}

impl SqliteWorkflowStore {
    /// Claims `o`'s row before anything is applied: inserted as `deciding` with the decision it
    /// is making, so a second click on the same card (or a retry) cannot act twice. Answers the
    /// claim's time, which fences [`Self::settle_denial_fix`] and [`Self::release_denial_fix`]
    /// to this claim, or `None` when the denial was answered already or another click is
    /// answering it now.
    ///
    /// A claim older than [`CLAIM_STALE_SECS`] that makes the same decision is taken over: the
    /// answer that made it failed part way (its settle or release could not be written). Every
    /// effect a click can have is idempotent, so redoing it never applies a change twice, and the
    /// fence keeps the old answer, should it still be running, from settling or releasing the
    /// new claim. A stuck claim for the other decision is never taken over, so a retry cannot
    /// refuse what an approval already applied.
    pub fn claim_denial_fix(
        &self,
        o: &Offered,
        now: i64,
        approve: bool,
    ) -> Result<Option<i64>, OrchestratorError> {
        let decision = if approve { "approve" } else { "refuse" };
        let conn = self.proposals_conn()?;
        // One statement: the takeover moves the claim's time to this answer, so the old
        // decision is never absent from the row, however the answer stops.
        let taken = conn.execute(
            "UPDATE change_proposals SET created_at = ?4
             WHERE proposal_id = ?1 AND source = 'denial' AND state = 'deciding'
               AND created_at < ?2 AND decision_reason = ?3",
            params![o.den.id, now - CLAIM_STALE_SECS, decision, now],
        )?;
        if taken == 1 {
            return Ok(Some(now));
        }
        let n = conn.execute(
            "INSERT OR IGNORE INTO change_proposals
               (proposal_id, run_id, thread_id, agent_urn, change, target, reason, state,
                requester_user_id, routed_to, session_id, created_at, source, decision_reason)
             VALUES (?1, ?2, '', ?3, ?4, ?5, '', 'deciding', ?6, 'self', ?7, ?8, ?9, ?10)",
            params![
                o.den.id,
                o.den.run_id.clone().unwrap_or_default(),
                o.den.agent_urn,
                o.change.as_str_name(),
                o.target,
                o.den.caller_user_id,
                o.den.session_id,
                now,
                SOURCE_DENIAL,
                decision
            ],
        )?;
        Ok((n == 1).then_some(now))
    }

    /// Drops this claim (made at `claim`) when its fix could not be applied, so the card can be
    /// answered again. Another claim, or a settled row, is left alone.
    pub fn release_denial_fix(&self, id: &str, claim: i64) {
        if let Ok(conn) = self.proposals_conn() {
            let _ = conn.execute(
                "DELETE FROM change_proposals
                 WHERE proposal_id = ?1 AND source = 'denial' AND state = 'deciding'
                   AND created_at = ?2",
                params![id, claim],
            );
        }
    }

    /// Settles this claim (made at `claim`): decided by the caller (`routed_to` self), or
    /// `pending` and routed to `routed_to` for someone else to decide in the queue. A claim that
    /// was taken over in the meantime is not this one: that answers `Conflict`.
    #[allow(clippy::too_many_arguments)]
    pub fn settle_denial_fix(
        &self,
        id: &str,
        claim: i64,
        state: &str,
        routed_to: &str,
        user: &str,
        now: i64,
    ) -> Result<(), OrchestratorError> {
        let conn = self.proposals_conn()?;
        let decided = state != STATE_PENDING;
        let n = conn.execute(
            "UPDATE change_proposals
             SET state = ?2, routed_to = ?3, decision_reason = '',
                 decided_by = CASE WHEN ?6 THEN ?4 ELSE '' END,
                 decided_at = CASE WHEN ?6 THEN ?5 ELSE NULL END
             WHERE proposal_id = ?1 AND source = 'denial' AND state = 'deciding'
               AND created_at = ?7",
            params![id, state, routed_to, user, now, decided, claim],
        )?;
        if n == 0 {
            return Err(OrchestratorError::Conflict(format!(
                "change request '{id}' is already decided"
            )));
        }
        Ok(())
    }

    /// The newest row of the same (requester, change, target) still waiting in the queue, sent in
    /// the last [`DEDUPE_SECS`]: a repeat answers with it. An allow is per agent, so for
    /// `ALLOW_TOOL` and `ALLOW_HOST` the agent is part of the match.
    pub fn waiting_denial_fix(
        &self,
        o: &Offered,
        now: i64,
    ) -> Result<Option<ChangeRow>, OrchestratorError> {
        let id: Option<String> = {
            let conn = self.proposals_conn()?;
            conn.query_row(
                "SELECT proposal_id FROM change_proposals
                 WHERE requester_user_id = ?1 AND change = ?2 AND target = ?3
                   AND state = 'pending' AND routed_to != 'self' AND created_at >= ?4
                   AND scope != 'task'
                   AND (?5 = 0 OR agent_urn = ?6)
                 ORDER BY created_at DESC, proposal_id DESC LIMIT 1",
                params![
                    o.den.caller_user_id,
                    o.change.as_str_name(),
                    o.target,
                    now - DEDUPE_SECS,
                    matches!(o.change, FixChange::AllowTool | FixChange::AllowHost),
                    o.den.agent_urn
                ],
                |r| r.get(0),
            )
            .ok()
        };
        match id {
            Some(id) => self.get_change_row(&id),
            None => Ok(None),
        }
    }

    /// `ALLOW_HOST` rows `o`'s requester sent for the agent in the last [`DEDUPE_SECS`].
    pub fn sent_host_fixes(&self, o: &Offered, now: i64) -> Result<i64, OrchestratorError> {
        let conn = self.proposals_conn()?;
        Ok(conn.query_row(
            "SELECT COUNT(*) FROM change_proposals
             WHERE requester_user_id = ?1 AND agent_urn = ?2 AND change = 'ALLOW_HOST'
               AND (source = 'denial' OR scope = 'task') AND routed_to != 'self'
               AND created_at >= ?3",
            params![o.den.caller_user_id, o.den.agent_urn, now - DEDUPE_SECS],
            |r| r.get(0),
        )?)
    }
}

/// Moves what the removed fix-request store held into the change-requests queue, once, then drops
/// it. A request of the last 14 days becomes a pending row routed to whoever it asked (its id is
/// the denial's, as a card answer's is) and its `fix.requested` notifications become
/// `change.requested` ones on that row, so deciding it in the queue closes them. Older requests
/// and their notifications are dropped. A node that never had the table does nothing.
pub(crate) fn migrate_fix_requests(
    connection: &rusqlite::Connection,
) -> Result<(), OrchestratorError> {
    let had: i64 = connection.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'fix_requests'",
        [],
        |r| r.get(0),
    )?;
    if had == 0 {
        return Ok(());
    }
    let since = crate::catalog::unix_timestamp() - MIGRATE_WINDOW_SECS;
    connection.execute_batch(&format!(
        "BEGIN IMMEDIATE;
         INSERT OR IGNORE INTO change_proposals
           (proposal_id, run_id, thread_id, agent_urn, change, target, reason, state,
            requester_user_id, routed_to, session_id, created_at, source)
         SELECT f.denial_id, COALESCE(f.run_id, ''), '', f.agent_urn, f.change,
                CASE f.change
                  WHEN 'ALLOW_TOOL' THEN COALESCE(d.subject, '')
                  WHEN 'ALLOW_HOST' THEN COALESCE(d.target, '')
                  ELSE f.target END,
                '', 'pending', f.requester_user_id,
                CASE f.who WHEN 'ORG_ADMIN' THEN 'org_admin' ELSE 'agent_owner' END,
                COALESCE(d.session_id, ''), f.created_at, 'denial'
         FROM fix_requests f LEFT JOIN denials d ON d.id = f.denial_id
         WHERE f.created_at >= {since};
         UPDATE OR IGNORE notifications
            SET kind = 'change.requested',
                subject_key = (SELECT f.denial_id FROM fix_requests f
                               WHERE f.id = notifications.subject_key),
                action = '{{\"verb\":\"decide\",\"target\":{{\"kind\":\"change_request\",\"id\":\"'
                         || (SELECT f.denial_id FROM fix_requests f
                             WHERE f.id = notifications.subject_key)
                         || '\"}},\"api\":\"GET /v1/change-requests\"}}'
          WHERE kind = 'fix.requested'
            AND subject_key IN (SELECT f.id FROM fix_requests f
                                JOIN change_proposals c
                                  ON c.proposal_id = f.denial_id AND c.source = 'denial'
                                WHERE f.created_at >= {since});
         DELETE FROM notifications WHERE kind = 'fix.requested';
         DROP TABLE fix_requests;
         COMMIT;"
    ))?;
    Ok(())
}

/// Fix requests of this age or younger move into the queue when the store is migrated.
pub const MIGRATE_WINDOW_SECS: i64 = 14 * 24 * 60 * 60;

/// The active users a fix routed to `who` reaches, never the requester.
pub fn recipients(
    store: &SqliteWorkflowStore,
    who: FixWho,
    agent_urn: &str,
    requester: &str,
) -> Result<Vec<String>, OrchestratorError> {
    let candidates = match denials::fix_recipients(store, who, agent_urn) {
        Ok(ids) => ids,
        Err(OrchestratorError::NotFound(_)) => Vec::new(),
        Err(e) => return Err(e),
    };
    let mut out: Vec<String> = Vec::new();
    for id in candidates {
        if id == requester || out.contains(&id) {
            continue;
        }
        match store.get_user(&id) {
            Ok(user) if !user.is_deactivated() => out.push(id),
            Ok(_) | Err(OrchestratorError::NotFound(_)) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const URN: &str = "urn:vam:agent:hub.example.dev/acme/helper";
    const NOW: i64 = 1_800_000_000;

    fn den(change: FixChange, who: FixWho, target: &str, subject: &str) -> StoredDenial {
        StoredDenial {
            id: "dnl_x".into(),
            run_id: Some("run-1".into()),
            session_id: "s1".into(),
            caller_user_id: "alice".into(),
            agent_urn: URN.into(),
            reason: "POLICY_RULE".into(),
            subject: subject.into(),
            target: target.into(),
            change: change.as_str_name().into(),
            who: who.as_str_name().into(),
            created_at: NOW,
        }
    }

    #[test]
    fn a_stuck_claim_is_taken_over_for_the_same_decision_and_fenced() {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        let o = offered(
            den(FixChange::SetSecret, FixWho::Self_, "K", "K"),
            "alice",
            NOW,
        )
        .expect("offered");
        let first = store
            .claim_denial_fix(&o, NOW, true)
            .expect("claim")
            .unwrap();
        // Another click while the first is answering: refused.
        assert!(store
            .claim_denial_fix(&o, NOW + 1, true)
            .expect("second")
            .is_none());
        // A stuck approval is never taken over by a dismiss.
        let late = NOW + CLAIM_STALE_SECS + 1;
        assert!(store
            .claim_denial_fix(&o, late, false)
            .expect("refuse")
            .is_none());
        // The same decision, once the claim is old enough, takes it over.
        let second = store
            .claim_denial_fix(&o, late, true)
            .expect("take over")
            .unwrap();
        // The takeover keeps the row and its decision: a later dismiss still cannot take it.
        assert!(store
            .claim_denial_fix(&o, late + CLAIM_STALE_SECS + 1, false)
            .expect("refuse after takeover")
            .is_none());
        // The first answer, still running, can neither settle nor release the new claim.
        assert!(store
            .settle_denial_fix("dnl_x", first, STATE_APPROVED, "self", "alice", late)
            .is_err());
        store.release_denial_fix("dnl_x", first);
        assert_eq!(
            store.get_change_row("dnl_x").unwrap().unwrap().state,
            "deciding"
        );
        store
            .settle_denial_fix("dnl_x", second, STATE_APPROVED, "self", "alice", late)
            .expect("settle");
        // A settled row is never taken over.
        assert!(store
            .claim_denial_fix(&o, NOW + 10 * CLAIM_STALE_SECS, true)
            .expect("settled")
            .is_none());
    }

    #[test]
    fn only_the_caller_may_answer_a_fresh_fixable_denial() {
        let d = den(
            FixChange::AllowTool,
            FixWho::AgentOwner,
            "builtin:write_file",
            "write_file",
        );
        let o = offered(d.clone(), "alice", NOW).expect("the caller's");
        assert_eq!(o.target, "write_file");
        assert!(offered(d.clone(), "bob", NOW).is_none());
        assert!(offered(d, "alice", NOW + STALE_AFTER_SECS + 1).is_none());
        let text_only = den(FixChange::RaiseLimit, FixWho::Self_, "x", "x");
        assert!(offered(text_only, "alice", NOW).is_none());
        let bad_host = den(
            FixChange::AllowHost,
            FixWho::AgentOwner,
            "Bad Host",
            "Bad Host",
        );
        assert!(offered(bad_host, "alice", NOW).is_none());
    }

    #[test]
    fn next_names_one_of_three_forms() {
        assert_eq!(
            next_for("CONNECT_CONNECTOR", "jira", "self").unwrap()["form"],
            "connect"
        );
        let s = next_for("SET_SECRET", "jira-token", "org_admin").unwrap();
        assert_eq!(
            (s["form"].as_str(), s["scope"].as_str()),
            (Some("secret"), Some("org"))
        );
        assert_eq!(
            next_for("SET_SECRET", "t", "self").unwrap()["scope"],
            "user"
        );
        assert_eq!(
            next_for("ENABLE_CONNECTOR", "m365", "org_admin").unwrap()["form"],
            "enable"
        );
        assert!(next_for("ALLOW_TOOL", "x", "self").is_none());
    }

    #[test]
    fn a_denial_is_claimed_once_and_released_on_failure() {
        let st = SqliteWorkflowStore::in_memory().expect("store");
        let o = offered(
            den(FixChange::ConnectConnector, FixWho::Self_, "jira", "jira"),
            "alice",
            NOW,
        )
        .unwrap();
        let c = st.claim_denial_fix(&o, NOW, true).unwrap().unwrap();
        assert!(st.claim_denial_fix(&o, NOW, true).unwrap().is_none());
        st.release_denial_fix(&o.den.id, c);
        let c = st.claim_denial_fix(&o, NOW, true).unwrap().unwrap();
        st.settle_denial_fix(&o.den.id, c, STATE_APPROVED, "self", "alice", NOW)
            .unwrap();
        let row = st.get_change_row(&o.den.id).unwrap().unwrap();
        assert_eq!(
            (row.state.as_str(), row.source.as_str()),
            ("approved", "denial")
        );
        // A settled row is never released.
        st.release_denial_fix(&o.den.id, c);
        assert!(st.get_change_row(&o.den.id).unwrap().is_some());
    }

    #[test]
    fn a_waiting_row_answers_a_repeat() {
        let st = SqliteWorkflowStore::in_memory().expect("store");
        let o = offered(
            den(FixChange::EnableConnector, FixWho::OrgAdmin, "m365", "m365"),
            "alice",
            NOW,
        )
        .unwrap();
        assert!(st.waiting_denial_fix(&o, NOW).unwrap().is_none());
        let c = st.claim_denial_fix(&o, NOW, true).unwrap().unwrap();
        st.settle_denial_fix(&o.den.id, c, STATE_PENDING, "org_admin", "alice", NOW)
            .unwrap();
        let mut again = o.clone();
        again.den.id = "dnl_y".into();
        let w = st.waiting_denial_fix(&again, NOW + 10).unwrap().unwrap();
        assert_eq!(w.proposal_id, "dnl_x");
        assert!(st
            .waiting_denial_fix(&again, NOW + DEDUPE_SECS + 1)
            .unwrap()
            .is_none());
    }

    #[test]
    fn recent_fix_requests_move_into_the_queue_and_the_table_goes() {
        let st = SqliteWorkflowStore::in_memory().expect("store");
        let now = crate::catalog::unix_timestamp();
        {
            let conn = st.connection.lock().unwrap();
            conn.execute_batch(&format!(
                "CREATE TABLE fix_requests (
                   id TEXT PRIMARY KEY NOT NULL, denial_id TEXT NOT NULL,
                   requester_user_id TEXT NOT NULL, agent_urn TEXT NOT NULL DEFAULT '',
                   run_id TEXT, change TEXT NOT NULL, target TEXT NOT NULL, who TEXT NOT NULL,
                   created_at INTEGER NOT NULL);
                 INSERT INTO denials (id, run_id, session_id, caller_user_id, agent_urn, reason,
                   subject, deciding_scope, target, change, who, created_at)
                 VALUES ('dnl_new', 'run-1', 's1', 'alice', '{URN}', 'POLICY_RULE', 'write_file',
                   'org', 'builtin:write_file', 'ALLOW_TOOL', 'AGENT_OWNER', {now});
                 INSERT INTO fix_requests VALUES
                   ('frq_new', 'dnl_new', 'alice', '{URN}', 'run-1', 'ALLOW_TOOL',
                    '{URN}#write_file', 'AGENT_OWNER', {now}),
                   ('frq_old', 'dnl_old', 'alice', '{URN}', NULL, 'ENABLE_CONNECTOR',
                    'm365', 'ORG_ADMIN', {old});
                 INSERT INTO notifications (id, user_id, kind, severity, subject_key, agent_urn,
                   agent_label, title, body, action, count, created_at, updated_at)
                 VALUES
                   ('n1', 'owner1', 'fix.requested', 'action', 'frq_new', '{URN}', 'helper',
                    't', 'b', '{{}}', 1, {now}, {now}),
                   ('n2', 'admin1', 'fix.requested', 'action', 'frq_old', '', '', 't', 'b',
                    '{{}}', 1, {old}, {old});",
                old = now - MIGRATE_WINDOW_SECS - 10
            ))
            .unwrap();
            migrate_fix_requests(&conn).expect("migrate");
            let left: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE name = 'fix_requests'",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(left, 0);
            let kinds: Vec<(String, String, String)> = conn
                .prepare("SELECT kind, subject_key, action FROM notifications ORDER BY id")
                .unwrap()
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap();
            assert_eq!(kinds.len(), 1, "{kinds:?}");
            assert_eq!(kinds[0].0, "change.requested");
            assert_eq!(kinds[0].1, "dnl_new");
            let action: Value = serde_json::from_str(&kinds[0].2).unwrap();
            assert_eq!(action["target"]["id"], "dnl_new");
            // Running it again does nothing.
            migrate_fix_requests(&conn).expect("again");
        }
        let row = st.get_change_row("dnl_new").unwrap().expect("row");
        assert_eq!(
            (
                row.state.as_str(),
                row.routed_to.as_str(),
                row.target.as_str()
            ),
            ("pending", "agent_owner", "write_file")
        );
        assert_eq!(
            (row.source.as_str(), row.session_id.as_str()),
            ("denial", "s1")
        );
        assert!(st.get_change_row("dnl_old").unwrap().is_none());
    }
}
