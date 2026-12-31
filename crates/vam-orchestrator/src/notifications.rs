//! The notification record (docs: orchestrator/notifications): one row per event and
//! recipient user, written by `vamd` inside the transaction of the fact it reports.
//!
//! Host facts only: titles and bodies come from fixed templates over ids, tool names and step
//! ids. Agent-written text is never copied into a row; the API attaches it at read time.

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};

use crate::error::OrchestratorError;
use crate::spaces::mint_id;
use crate::workflow::SqliteWorkflowStore;

pub const MAX_TITLE_CHARS: usize = 120;
pub const MAX_BODY_CHARS: usize = 500;
/// Rows kept per user (oldest resolved first).
pub const MAX_ROWS_PER_USER: i64 = 2000;
const INFO_RETENTION_SECS: i64 = 30 * 86_400;
const WARN_RETENTION_SECS: i64 = 90 * 86_400;
pub const METRIC_NOTIFICATIONS_TOTAL: &str = "vam_notifications_total";
/// Prefix of the `runs.source` of a delegated child run (`delegate:<parentRunId>`, PA-R219).
/// Neither a child nor a report gets `run.finished` (owner decision 12).
pub const DELEGATE_RUN_SOURCE_PREFIX: &str = crate::delegation::DELEGATE_SOURCE_PREFIX;
/// Prefix of the `runs.source` of a report run (`report:<childRunId>`, PA-R219). Never a
/// person's run and never a trigger's.
pub const REPORT_RUN_SOURCE_PREFIX: &str = crate::delegation::REPORT_SOURCE_PREFIX;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Action,
    Warn,
    Info,
}

impl Severity {
    pub fn as_str(self) -> &'static str {
        match self {
            Severity::Action => "action",
            Severity::Warn => "warn",
            Severity::Info => "info",
        }
    }
}

/// Every kind of design section 2.2. Only the first three have producers in slice 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    ApprovalPending,
    QuestionAsked,
    GateOpened,
    RunFinished,
    ReportArrived,
    DelegationStopped,
    DelegationExpired,
    GrantExpiring,
    BudgetHit,
    TriggerFired,
    TriggerSkipped,
    ConnectionNeedsReauth,
    AccessRequested,
    AccessDecided,
    AgentUpdated,
    ChangeRequested,
    ChangeDecided,
    /// A colleague's request reached the recipient's request thread (ask-colleague AC1).
    RequestReceived,
    /// The colleague answered a request the asker made (ask-colleague AC2).
    RequestReplied,
    /// A request ended without an answer: declined, expired or closed (ask-colleague AC2).
    RequestDeclined,
    /// The newest change to an app's data is not saved, or the data can't be read (DS-R335).
    AppDataNotSaved,
    /// Copies of app data elsewhere have failed for an hour, or were taken over (DS-R640).
    CopiesStopped,
    /// A workspace, or an app's data, that someone deleted can't be removed (DS-R445).
    WorkspaceRemovalStuck,
    /// Someone was given a level on an app by name (team-apps TA-R59).
    AppShared,
    AppPassedOn,
}

impl Kind {
    pub const ALL: [Kind; 25] = [
        Kind::ApprovalPending,
        Kind::QuestionAsked,
        Kind::GateOpened,
        Kind::RunFinished,
        Kind::ReportArrived,
        Kind::DelegationStopped,
        Kind::DelegationExpired,
        Kind::GrantExpiring,
        Kind::BudgetHit,
        Kind::TriggerFired,
        Kind::TriggerSkipped,
        Kind::ConnectionNeedsReauth,
        Kind::AccessRequested,
        Kind::AccessDecided,
        Kind::AgentUpdated,
        Kind::ChangeRequested,
        Kind::ChangeDecided,
        Kind::RequestReceived,
        Kind::RequestReplied,
        Kind::RequestDeclined,
        Kind::AppDataNotSaved,
        Kind::CopiesStopped,
        Kind::WorkspaceRemovalStuck,
        Kind::AppShared,
        Kind::AppPassedOn,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Kind::ApprovalPending => "approval.pending",
            Kind::QuestionAsked => "question.asked",
            Kind::GateOpened => "gate.opened",
            Kind::RunFinished => "run.finished",
            Kind::ReportArrived => "report.arrived",
            Kind::DelegationStopped => "delegation.stopped",
            Kind::DelegationExpired => "delegation.expired",
            Kind::GrantExpiring => "grant.expiring",
            Kind::BudgetHit => "budget.hit",
            Kind::TriggerFired => "trigger.fired",
            Kind::TriggerSkipped => "trigger.skipped",
            Kind::ConnectionNeedsReauth => "connection.needs_reauth",
            Kind::AccessRequested => "access.requested",
            Kind::AccessDecided => "access.decided",
            Kind::AgentUpdated => "agent.updated",
            Kind::ChangeRequested => "change.requested",
            Kind::ChangeDecided => "change.decided",
            Kind::RequestReceived => "request.received",
            Kind::RequestReplied => "request.replied",
            Kind::RequestDeclined => "request.declined",
            Kind::AppDataNotSaved => "app_data.not_saved",
            Kind::CopiesStopped => "copies.stopped",
            Kind::WorkspaceRemovalStuck => "workspace.removal_stuck",
            Kind::AppShared => "app.shared",
            Kind::AppPassedOn => "app.passed_on",
        }
    }

    pub fn parse(s: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|k| k.as_str() == s)
    }

    /// Default severity; `run.finished` and `report.arrived` become `warn` when the run failed
    /// (the caller says so).
    pub fn severity(self) -> Severity {
        match self {
            Kind::ApprovalPending
            | Kind::QuestionAsked
            | Kind::GateOpened
            | Kind::ConnectionNeedsReauth
            | Kind::AccessRequested
            | Kind::ChangeRequested
            | Kind::RequestReceived => Severity::Action,
            Kind::RunFinished
            | Kind::ReportArrived
            | Kind::TriggerFired
            | Kind::AccessDecided
            | Kind::ChangeDecided
            | Kind::RequestReplied
            | Kind::RequestDeclined
            | Kind::AgentUpdated
            | Kind::AppShared
            | Kind::AppPassedOn => Severity::Info,
            Kind::DelegationStopped
            | Kind::DelegationExpired
            | Kind::GrantExpiring
            | Kind::BudgetHit
            | Kind::AppDataNotSaved
            | Kind::CopiesStopped
            | Kind::WorkspaceRemovalStuck
            | Kind::TriggerSkipped => Severity::Warn,
        }
    }

    /// A decision kind is cleared only by deciding what it names: an approval, or for
    /// `access.requested` the access request (subject = request id). `request.received` is
    /// cleared only by the request's end (a reply, a decline, expiry or a close).
    pub fn is_decision(self) -> bool {
        matches!(
            self,
            Kind::ApprovalPending
                | Kind::QuestionAsked
                | Kind::GateOpened
                | Kind::AccessRequested
                | Kind::ChangeRequested
                | Kind::RequestReceived
        )
    }

    fn action_verb(self) -> &'static str {
        match self {
            Kind::ApprovalPending
            | Kind::GateOpened
            | Kind::AccessRequested
            | Kind::ChangeRequested => "decide",
            Kind::QuestionAsked => "answer",
            Kind::GrantExpiring => "renew",
            _ => "open",
        }
    }
}

pub(crate) fn clip(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
        out.push('\u{2026}');
        out
    }
}

/// Host-written title and body for a kind. `agent`, `detail` (tool name or step id) and
/// `expires_at` are ids and numbers the host owns.
pub fn render(kind: Kind, agent: &str, detail: &str, expires_at: Option<i64>) -> (String, String) {
    let agent = if agent.is_empty() { "An agent" } else { agent };
    let title = match kind {
        Kind::ApprovalPending => format!("{agent} waits for your approval"),
        Kind::QuestionAsked => format!("{agent} asks you a question"),
        Kind::GateOpened => format!("{agent} reached a gate and waits for you"),
        Kind::RunFinished => format!("{agent} finished"),
        Kind::ReportArrived => format!("{agent} reported back"),
        Kind::DelegationStopped => format!("{agent}: an asked run was stopped"),
        Kind::DelegationExpired => format!("{agent}: an asked run expired"),
        Kind::GrantExpiring => format!("{agent}: a grant is about to expire"),
        Kind::BudgetHit => format!("{agent} hit its budget"),
        Kind::TriggerFired => format!("{agent}: a scheduled run was queued"),
        Kind::TriggerSkipped => format!("{agent}: a scheduled run was skipped"),
        Kind::ConnectionNeedsReauth => format!("Reconnect {agent} to continue"),
        // `detail` is the requester's username (a host-owned id), never their message.
        Kind::AccessRequested => format!("{detail} asks to use {agent}"),
        // `detail` is `approved`, `denied` or `revoked`.
        Kind::AccessDecided => format!("Your access to {agent} was {detail}"),
        // `detail` is the version the Space now runs.
        Kind::AgentUpdated => format!("{agent} now runs version {detail}"),
        // `detail` is the change name (a closed list); the target is in the request.
        Kind::ChangeRequested => format!("{agent} proposes a change: {detail}"),
        // `detail` is `approved`, `refused` or `failed`.
        Kind::ChangeDecided => format!("Your proposed change for {agent} was {detail}"),
        // `detail` is the asker's label (a name the host owns), never the request text.
        Kind::RequestReceived => format!("Request from {detail}"),
        // `detail` is the colleague's label (a name the host owns), never her words.
        Kind::RequestReplied => format!("Reply from {detail}"),
        Kind::RequestDeclined => format!("{detail} declined your request"),
        // `detail` is a state of the register (a closed list), never a name from the app.
        Kind::AppDataNotSaved if detail == UNREADABLE => {
            format!("{agent}: the data of an app can't be read")
        }
        Kind::AppDataNotSaved => format!("{agent}: the last change in an app was not saved"),
        // Its `detail` is whole sentences of VAM's own (`CopiesNotice`).
        Kind::CopiesStopped => "Copies of app data have stopped".to_string(),
        Kind::WorkspaceRemovalStuck => format!("{agent}: something can't be deleted"),
        // `agent` is the owner's name and `detail` the app's title, each cut to one line.
        Kind::AppShared => format!("{agent} shared {detail} with you"),
        // `agent` is who passed it on and `detail` the app's title, each cut to one line.
        Kind::AppPassedOn => format!("{agent} passed {detail} on to you"),
    };
    let mut body = match kind {
        Kind::ApprovalPending => format!("Tool: {detail}"),
        Kind::QuestionAsked => "Open the question to answer it.".to_string(),
        Kind::GateOpened => format!("Step: {detail}"),
        Kind::AccessRequested => "Open the request to approve or deny it.".to_string(),
        Kind::AccessDecided => "Open the agent to see its access.".to_string(),
        Kind::AgentUpdated => "Open the Space to see the change.".to_string(),
        Kind::ChangeRequested => "Open the change request to approve or refuse it.".to_string(),
        Kind::ChangeDecided => "Open the change request to see the outcome.".to_string(),
        Kind::RequestReceived => "Open the request thread to read it and reply.".to_string(),
        Kind::RequestReplied => "Open the thread to read the reply.".to_string(),
        Kind::RequestDeclined => "Open the thread to see what happened.".to_string(),
        Kind::AppShared | Kind::AppPassedOn => "Open the app to see it.".to_string(),
        Kind::AppDataNotSaved if detail == UNREADABLE => {
            "The app's buttons are off. An administrator should look at this node.".to_string()
        }
        Kind::AppDataNotSaved => {
            "The app still has its data from before that change. Open it to see what is saved."
                .to_string()
        }
        _ => detail.to_string(),
    };
    if let Some(at) = expires_at {
        if kind.is_decision() {
            body.push_str(&format!(" Expires at {at} (unix seconds)."));
        }
    }
    (clip(&title, MAX_TITLE_CHARS), clip(&body, MAX_BODY_CHARS))
}

#[derive(Debug, Clone)]
pub struct NewNotification {
    pub user_id: String,
    pub kind: Kind,
    pub severity: Severity,
    pub subject_key: String,
    pub run_id: Option<String>,
    pub space_id: Option<String>,
    pub thread_id: Option<String>,
    pub approval_id: Option<String>,
    pub grant_id: Option<String>,
    pub receipt_digest: Option<String>,
    pub agent_urn: String,
    pub agent_label: String,
    pub via: Option<String>,
    pub title: String,
    pub body: String,
    /// `{verb, target:{kind,id}, api}`.
    pub action: Value,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecordOutcome {
    Inserted(String),
    /// The same subject recurred while unresolved: `count + 1`.
    Updated(String),
}

pub(crate) fn initialize_schema(connection: &Connection) -> Result<(), OrchestratorError> {
    connection.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS notifications (
            id TEXT PRIMARY KEY NOT NULL,
            user_id TEXT NOT NULL,
            kind TEXT NOT NULL,
            severity TEXT NOT NULL CHECK (severity IN ('action','warn','info')),
            subject_key TEXT NOT NULL,
            run_id TEXT,
            space_id TEXT,
            thread_id TEXT,
            approval_id TEXT,
            grant_id TEXT,
            receipt_digest TEXT,
            agent_urn TEXT NOT NULL DEFAULT '',
            agent_label TEXT NOT NULL DEFAULT '',
            via TEXT,
            title TEXT NOT NULL,
            body TEXT NOT NULL,
            action TEXT NOT NULL,
            count INTEGER NOT NULL DEFAULT 1,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL,
            first_shown_at INTEGER,
            read_at INTEGER,
            acted_at INTEGER,
            acted_by_user_id TEXT,
            acted_surface TEXT,
            resolved_at INTEGER,
            resolved_reason TEXT,
            UNIQUE (user_id, kind, subject_key)
        );
        CREATE INDEX IF NOT EXISTS idx_notifications_user_resolved
            ON notifications(user_id, resolved_at, created_at);
        CREATE INDEX IF NOT EXISTS idx_notifications_user_read
            ON notifications(user_id, read_at);
        CREATE INDEX IF NOT EXISTS idx_notifications_approval
            ON notifications(approval_id);
        CREATE INDEX IF NOT EXISTS idx_notifications_subject
            ON notifications(kind, subject_key);
        CREATE TABLE IF NOT EXISTS notification_migrations (
            name TEXT PRIMARY KEY NOT NULL
        );
        ",
    )?;
    migrate_key_scopes(connection)?;
    Ok(())
}

/// Once: stored API keys that hold `approvals:write` get the two notification scopes, so keys
/// minted before this change (the CLI's) can list. Marked done, so an admin who later removes a
/// scope is not overridden on the next start.
fn migrate_key_scopes(connection: &Connection) -> Result<(), OrchestratorError> {
    const NAME: &str = "api_key_notification_scopes_v1";
    let has_keys: bool = connection
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'api_keys'",
            [],
            |_| Ok(true),
        )
        .optional()?
        .unwrap_or(false);
    if !has_keys {
        return Ok(());
    }
    let done: bool = connection
        .query_row(
            "SELECT 1 FROM notification_migrations WHERE name = ?1",
            [NAME],
            |_| Ok(true),
        )
        .optional()?
        .unwrap_or(false);
    if done {
        return Ok(());
    }
    let rows: Vec<(String, String)> = {
        let mut stmt =
            connection.prepare("SELECT key_id, scopes FROM api_keys WHERE revoked_at IS NULL")?;
        let rows = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        rows
    };
    for (key_id, scopes_json) in rows {
        let Ok(mut scopes) = serde_json::from_str::<Vec<String>>(&scopes_json) else {
            continue;
        };
        if !scopes.iter().any(|s| s == "approvals:write") {
            continue;
        }
        let mut changed = false;
        for add in ["notifications:read", "notifications:write"] {
            if !scopes.iter().any(|s| s == add) {
                scopes.push(add.to_string());
                changed = true;
            }
        }
        if changed {
            let json = serde_json::to_string(&scopes)
                .map_err(|e| OrchestratorError::Core(e.to_string()))?;
            connection.execute(
                "UPDATE api_keys SET scopes = ?1 WHERE key_id = ?2",
                params![json, key_id],
            )?;
        }
    }
    connection.execute(
        "INSERT OR IGNORE INTO notification_migrations (name) VALUES (?1)",
        [NAME],
    )?;
    Ok(())
}

/// The detail of an `app_data.not_saved` record about data that can't be read.
const UNREADABLE: &str = "unreadable";
/// An app gets one `app_data.not_saved` record in this time (DS-R335).
const APP_DATA_EVERY_SECS: i64 = 86_400;

fn now() -> i64 {
    crate::catalog::unix_timestamp()
}

/// Writes the `app_data.not_saved` record of an app, unless it had one in the last 24 hours,
/// read or resolved ones included (DS-R335, DS-R336).
pub(crate) fn record_app_data_not_saved(
    tx: &Connection,
    page_id: &str,
    unreadable: bool,
) -> Result<bool, OrchestratorError> {
    let page: Option<(String, String, String, String)> = tx
        .query_row(
            "SELECT owner_user_id, agent_urn, space_id, title FROM pages WHERE page_id = ?1",
            [page_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    let Some((owner, agent_urn, space_id, app)) = page else {
        return Ok(false);
    };
    let kind = Kind::AppDataNotSaved;
    // A resolved record keeps its subject with its id behind it (`record`).
    let newest: Option<i64> = tx.query_row(
        "SELECT max(created_at) FROM notifications
         WHERE user_id = ?1 AND kind = ?2
           AND (subject_key = ?3 OR substr(subject_key, 1, length(?3) + 1) = ?3 || '#')",
        params![owner, kind.as_str(), page_id],
        |r| r.get(0),
    )?;
    if newest.is_some_and(|at| now() - at < APP_DATA_EVERY_SECS) {
        return Ok(false);
    }
    // An open one from an earlier day gives way to a new one.
    resolve_app_data_not_saved(tx, page_id, "superseded")?;
    write_not_saved(tx, page_id, (owner, agent_urn, space_id, app), unreadable)?;
    Ok(true)
}

/// The `app_data.not_saved` record itself: `page` is its owner, agent, place and title.
fn write_not_saved(
    tx: &Connection,
    page_id: &str,
    page: (String, String, String, String),
    unreadable: bool,
) -> Result<(), OrchestratorError> {
    let (owner, agent_urn, space_id, app) = page;
    let kind = Kind::AppDataNotSaved;
    let label = agent_label_of(&agent_urn);
    let detail = if unreadable { UNREADABLE } else { "" };
    // Of a moved app the text names the app, and no workspace (team-apps TA-R21).
    let place = crate::app_place::page_of_place_in(tx, &space_id)?.is_some();
    let named = match place {
        true => crate::use_app::card::one_line(&app, 60),
        false => label.clone(),
    };
    let (title, body) = render(kind, &named, detail, None);
    record(
        tx,
        &NewNotification {
            user_id: owner,
            kind,
            severity: kind.severity(),
            subject_key: page_id.to_string(),
            run_id: None,
            space_id: (!place).then_some(space_id),
            thread_id: None,
            approval_id: None,
            grant_id: None,
            receipt_digest: None,
            agent_urn,
            agent_label: label,
            via: None,
            title,
            body,
            action: json!({
                "verb": kind.action_verb(),
                "target": { "kind": "page", "id": page_id },
                "api": format!("GET /v1/pages/{page_id}/data"),
            }),
        },
    )?;
    Ok(())
}

/// After this many failed tries to finish a removal, people are told (DS-R445).
const STUCK_AFTER: i64 = 3;

/// Writes `workspace.removal_stuck` for the owner, the org admins and the operators when a removal
/// in the workspace has failed [`STUCK_AFTER`] times, at most once in 24 hours. `page_id` is the
/// app whose data can't be deleted, and `reason` a word of the API.
fn record_removal_stuck(
    tx: &Connection,
    space_id: &str,
    page_id: Option<&str>,
    reason: &str,
) -> Result<(), OrchestratorError> {
    let (tries, told): (Option<i64>, Option<i64>) = tx.query_row(
        "SELECT max(failed_tries), max(last_notice_at) FROM data_removals
         WHERE space_id = ?1 AND state = 'started'",
        [space_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let now_ms = crate::data_sets::now_ms();
    let lately = told.is_some_and(|at| (0..APP_DATA_EVERY_SECS * 1000).contains(&(now_ms - at)));
    if tries.unwrap_or(0) < STUCK_AFTER || lately {
        return Ok(());
    }
    tx.execute(
        "UPDATE data_removals SET last_notice_at = ?2 WHERE space_id = ?1 AND state = 'started'",
        params![space_id, now_ms],
    )?;
    resolve_removal_stuck(tx, space_id, "superseded")?;
    let (owner, agent_urn): (String, String) = tx.query_row(
        "SELECT d.owner_user_id,
                COALESCE(NULLIF(json_extract(d.facts, '$.agentUrn'), ''),
                         NULLIF((SELECT agent_urn FROM pages WHERE page_id = d.page_id), ''),
                         (SELECT agent_urn FROM spaces WHERE space_id = d.space_id), '')
         FROM data_removals d WHERE d.space_id = ?1 AND d.state = 'started'
         ORDER BY d.page_id <> '', d.id LIMIT 1",
        [space_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let mut people = vec![owner];
    {
        let mut stmt = tx.prepare(
            "SELECT user_id FROM users
             WHERE role IN ('org_admin', 'operator') AND deactivated_at IS NULL ORDER BY user_id",
        )?;
        for id in stmt.query_map([], |r| r.get::<_, String>(0))? {
            let id = id?;
            if !people.contains(&id) {
                people.push(id);
            }
        }
    }
    // An app's own place is never named: the app is (team-apps TA-R21).
    let app = crate::app_place::page_of_place_in(tx, space_id)?;
    let what = match (&app, page_id) {
        (Some(app), _) => format!("The data of app {app} can't be deleted"),
        (None, Some(page)) => {
            format!("The data of app {page} in workspace {space_id} can't be deleted")
        }
        (None, None) => format!("Workspace {space_id} can't be emptied or deleted"),
    };
    let why = match reason {
        "disk_full" => "the node's disk is full. Free some space on it",
        "unreadable" | "newer_format" | "read_failed" => {
            "some of its files can't be read. An administrator should look at the node's disk"
        }
        _ => "something could not be written. An administrator should look at the node's log",
    };
    let detail = format!("{what}: {why}. Until then it stays closed. VAM tries again every hour.");
    let kind = Kind::WorkspaceRemovalStuck;
    let label = agent_label_of(&agent_urn);
    let (title, body) = render(kind, &label, &detail, None);
    for user_id in people {
        record(
            tx,
            &NewNotification {
                user_id,
                kind,
                severity: kind.severity(),
                subject_key: space_id.to_string(),
                run_id: None,
                space_id: app.is_none().then(|| space_id.to_string()),
                thread_id: None,
                approval_id: None,
                grant_id: None,
                receipt_digest: None,
                agent_urn: agent_urn.clone(),
                agent_label: label.clone(),
                via: None,
                title: title.clone(),
                body: body.clone(),
                action: json!({
                    "verb": kind.action_verb(),
                    "target": match &app {
                        Some(app) => json!({ "kind": "page", "id": app }),
                        None => json!({ "kind": "space", "id": space_id }),
                    },
                    "api": "POST /v1/admin/reap",
                }),
            },
        )?;
    }
    Ok(())
}

fn resolve_removal_stuck(
    tx: &Connection,
    space_id: &str,
    reason: &str,
) -> Result<usize, OrchestratorError> {
    resolve_all_of(tx, Kind::WorkspaceRemovalStuck, space_id, reason)
}

/// Writes the `app.shared` record of a person who now has a level by name (team-apps TA-R59). An
/// open one from before gives way to it (TA-R60). It names no workspace and no agent.
pub(crate) fn record_app_shared(
    tx: &Connection,
    page_id: &str,
    user_id: &str,
) -> Result<(), OrchestratorError> {
    let (owner, app): (String, String) = tx.query_row(
        "SELECT COALESCE(NULLIF(u.display_name, ''), u.username, p.owner_user_id), p.title
         FROM pages p LEFT JOIN users u ON u.user_id = p.owner_user_id WHERE p.page_id = ?1",
        [page_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    resolve_app_shared(tx, page_id, Some(user_id), "superseded")?;
    let kind = Kind::AppShared;
    let one_line = crate::use_app::card::one_line;
    let (title, body) = render(kind, &one_line(&owner, 60), &one_line(&app, 60), None);
    record(
        tx,
        &NewNotification {
            user_id: user_id.to_string(),
            kind,
            severity: kind.severity(),
            subject_key: page_id.to_string(),
            run_id: None,
            space_id: None,
            thread_id: None,
            approval_id: None,
            grant_id: None,
            receipt_digest: None,
            agent_urn: String::new(),
            agent_label: String::new(),
            via: None,
            title,
            body,
            action: json!({
                "verb": kind.action_verb(),
                "target": { "kind": "page", "id": page_id },
                "api": format!("GET /v1/pages/{page_id}"),
            }),
        },
    )?;
    Ok(())
}

/// The notices of an app that was passed on, in the transaction of the change, which has written
/// the new owner already (team-apps TA-R205). An earlier "passed on to you" ends. The new owner
/// `to` is told, unless they are `by` who did it, and no longer told that it was shared with
/// them. An open "not saved" notice moves from the old owner to them.
pub(crate) fn record_app_passed_on(
    tx: &Connection,
    page_id: &str,
    by: &str,
    to: &str,
) -> Result<(), OrchestratorError> {
    resolve_app_passed_on(tx, page_id, "superseded")?;
    resolve_app_shared(tx, page_id, Some(to), "superseded")?;
    let page: (String, String, String, String) = tx.query_row(
        "SELECT owner_user_id, agent_urn, space_id, title FROM pages WHERE page_id = ?1",
        [page_id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )?;
    let app = page.3.clone();
    let not_saved: Option<String> = tx
        .query_row(
            "SELECT body FROM notifications
             WHERE kind = ?1 AND subject_key = ?2 AND resolved_at IS NULL",
            params![Kind::AppDataNotSaved.as_str(), page_id],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(body) = not_saved {
        // Written anew, not moved: the mails go to the new owner too, and an app that comes back
        // to an earlier owner finds no record in its way.
        let unreadable = body == render(Kind::AppDataNotSaved, "", UNREADABLE, None).1;
        resolve_app_data_not_saved(tx, page_id, "superseded")?;
        write_not_saved(tx, page_id, page, unreadable)?;
    }
    if by == to {
        return Ok(());
    }
    let name: Option<String> = tx
        .query_row(
            "SELECT COALESCE(NULLIF(display_name, ''), username) FROM users WHERE user_id = ?1",
            [by],
            |r| r.get(0),
        )
        .optional()?;
    let one_line = crate::use_app::card::one_line;
    let kind = Kind::AppPassedOn;
    let (title, body) = render(
        kind,
        &one_line(name.as_deref().unwrap_or(by), 60),
        &one_line(&app, 60),
        None,
    );
    record(
        tx,
        &NewNotification {
            user_id: to.to_string(),
            kind,
            severity: kind.severity(),
            subject_key: page_id.to_string(),
            run_id: None,
            space_id: None,
            thread_id: None,
            approval_id: None,
            grant_id: None,
            receipt_digest: None,
            agent_urn: String::new(),
            agent_label: String::new(),
            via: None,
            title,
            body,
            action: json!({
                "verb": kind.action_verb(),
                "target": { "kind": "page", "id": page_id },
                "api": format!("GET /v1/pages/{page_id}"),
            }),
        },
    )?;
    Ok(())
}

/// Resolves the open `app.passed_on` record of an app.
pub(crate) fn resolve_app_passed_on(
    tx: &Connection,
    page_id: &str,
    reason: &str,
) -> Result<usize, OrchestratorError> {
    resolve_all_of(tx, Kind::AppPassedOn, page_id, reason)
}

/// Resolves the open `app.shared` records of an app: of one person, or of everybody.
pub(crate) fn resolve_app_shared(
    tx: &Connection,
    page_id: &str,
    user_id: Option<&str>,
    reason: &str,
) -> Result<(), OrchestratorError> {
    let ids: Vec<String> = {
        let mut stmt = tx.prepare_cached(
            "SELECT id FROM notifications
             WHERE kind = ?1 AND subject_key = ?2 AND resolved_at IS NULL
                 AND (?3 IS NULL OR user_id = ?3)",
        )?;
        let rows = stmt.query_map(params![Kind::AppShared.as_str(), page_id, user_id], |r| {
            r.get(0)
        })?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    resolve_ids(tx, &ids, reason)
}

/// Resolves the open `app_data.not_saved` record of an app (DS-R337).
pub(crate) fn resolve_app_data_not_saved(
    tx: &Connection,
    page_id: &str,
    reason: &str,
) -> Result<usize, OrchestratorError> {
    resolve_all_of(tx, Kind::AppDataNotSaved, page_id, reason)
}

/// Resolves the open records of one kind and subject, whoever has them.
fn resolve_all_of(
    tx: &Connection,
    kind: Kind,
    subject: &str,
    reason: &str,
) -> Result<usize, OrchestratorError> {
    let ids: Vec<String> = {
        let mut stmt = tx.prepare_cached(
            "SELECT id FROM notifications
             WHERE kind = ?1 AND subject_key = ?2 AND resolved_at IS NULL",
        )?;
        let rows = stmt.query_map([kind.as_str(), subject], |r| r.get(0))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    resolve_ids(tx, &ids, reason)?;
    Ok(ids.len())
}

fn resolve_ids(tx: &Connection, ids: &[String], reason: &str) -> Result<(), OrchestratorError> {
    for id in ids {
        tx.execute(
            "UPDATE notifications SET resolved_at = ?2, resolved_reason = ?3, updated_at = ?2
             WHERE id = ?1",
            params![id, now(), reason],
        )?;
        crate::notify_delivery::on_resolved(
            tx,
            crate::notify_delivery::Resolved::Notification(id),
        )?;
    }
    Ok(())
}

/// What an open `copies.stopped` record is about. There is one set of settings.
const COPIES: &str = "copies";

/// What the operator and the admins are told about the copies. No address and no app's name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CopiesNotice {
    Stopped {
        why: &'static str,
        apps: i64,
        deletions: bool,
    },
    TakenOver,
    /// The copy this machine was restored from has changes that it doesn't have (DS-R712).
    NewerInOldCopy,
}

impl CopiesNotice {
    fn text(&self) -> String {
        match self {
            CopiesNotice::Stopped {
                why,
                apps,
                deletions,
            } => {
                let mut text = why.to_string();
                match apps {
                    0 => text.push_str(" No new changes are copied."),
                    1 => text.push_str(" 1 app waits."),
                    n => text.push_str(&format!(" {n} apps wait.")),
                }
                if *deletions {
                    text.push_str(" Deleted app data is still in the copies.");
                }
                text
            }
            CopiesNotice::NewerInOldCopy => {
                "Copies go on. But the copies this VAM was restored from changed after the \
                 restore: newer data came there, or an app was deleted there. The apps are named \
                 under Copies. The old copy stays until somebody decides."
                    .to_string()
            }
            CopiesNotice::TakenOver => {
                "This machine's copies were restored on another machine, so it sends nothing more. \
                 If this machine should go on, start new copies in its settings. If not, turn \
                 copies off."
                    .to_string()
            }
        }
    }
}

/// Writes one `copies.stopped` record for every active operator and org admin (DS-R640).
pub(crate) fn record_copies_stopped(
    tx: &Connection,
    notice: &CopiesNotice,
) -> Result<(), OrchestratorError> {
    let users: Vec<String> = {
        let mut stmt = tx.prepare(
            "SELECT user_id FROM users
             WHERE role IN ('operator', 'org_admin') AND deactivated_at IS NULL ORDER BY user_id",
        )?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        rows.collect::<rusqlite::Result<_>>()?
    };
    let kind = Kind::CopiesStopped;
    let (mut title, body) = render(kind, "", &notice.text(), None);
    if matches!(notice, CopiesNotice::NewerInOldCopy) {
        title = "Newer app data is only in an old copy".to_string();
    }
    for user_id in users {
        record(
            tx,
            &NewNotification {
                user_id,
                kind,
                severity: kind.severity(),
                subject_key: COPIES.to_string(),
                run_id: None,
                space_id: None,
                thread_id: None,
                approval_id: None,
                grant_id: None,
                receipt_digest: None,
                agent_urn: String::new(),
                agent_label: String::new(),
                via: None,
                title: title.clone(),
                body: body.clone(),
                action: json!({
                    "verb": kind.action_verb(),
                    "target": { "kind": "node_setting", "id": COPIES },
                    "api": "GET /v1/node/copies",
                }),
            },
        )?;
    }
    Ok(())
}

/// Resolves every open `copies.stopped` record.
pub(crate) fn resolve_copies_stopped(
    tx: &Connection,
    reason: &str,
) -> Result<usize, OrchestratorError> {
    resolve_all_of(tx, Kind::CopiesStopped, COPIES, reason)
}

/// Inserts or updates by `(user_id, kind, subject_key)`. Call it on the transaction that
/// holds the fact; a failure fails the caller.
pub fn record(tx: &Connection, n: &NewNotification) -> Result<RecordOutcome, OrchestratorError> {
    let ts = now();
    let existing: Option<(String, Option<i64>)> = tx
        .query_row(
            "SELECT id, resolved_at FROM notifications
             WHERE user_id = ?1 AND kind = ?2 AND subject_key = ?3",
            params![n.user_id, n.kind.as_str(), n.subject_key],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let action = n.action.to_string();
    match existing {
        Some((id, None)) => {
            tx.execute(
                "UPDATE notifications SET count = count + 1, approval_id = ?2, title = ?3,
                    body = ?4, action = ?5, updated_at = ?6
                 WHERE id = ?1",
                params![id, n.approval_id, n.title, n.body, action, ts],
            )?;
            Ok(RecordOutcome::Updated(id))
        }
        other => {
            if let Some((old_id, Some(_))) = other {
                // A resolved record never reopens: it gives up its subject, a new row takes it.
                tx.execute(
                    "UPDATE notifications SET subject_key = subject_key || '#' || id
                     WHERE id = ?1",
                    [old_id],
                )?;
            }
            let id = mint_id("nt_");
            tx.execute(
                "INSERT INTO notifications (
                    id, user_id, kind, severity, subject_key, run_id, space_id, thread_id,
                    approval_id, grant_id, receipt_digest, agent_urn, agent_label, via,
                    title, body, action, count, created_at, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14,
                           ?15, ?16, ?17, 1, ?18, ?18)",
                params![
                    id,
                    n.user_id,
                    n.kind.as_str(),
                    n.severity.as_str(),
                    n.subject_key,
                    n.run_id,
                    n.space_id,
                    n.thread_id,
                    n.approval_id,
                    n.grant_id,
                    n.receipt_digest,
                    n.agent_urn,
                    n.agent_label,
                    n.via,
                    n.title,
                    n.body,
                    action,
                    ts
                ],
            )?;
            let _ = vam_telemetry::VamMetricsRegistry::global().record_counter(
                METRIC_NOTIFICATIONS_TOTAL,
                1,
                &[("kind", n.kind.as_str())],
            );
            // NT-2.3: delivery rows in the record's own transaction; a failure fails the caller.
            crate::notify_delivery::on_recorded(tx, &id)?;
            Ok(RecordOutcome::Inserted(id))
        }
    }
}

/// Records the decision notification for the approval row `request_id`, which the caller has
/// just inserted on `tx`. A `reauth` park gets none (tracker question 7).
pub(crate) fn record_for_approval(
    tx: &Connection,
    request_id: &str,
) -> Result<Option<RecordOutcome>, OrchestratorError> {
    let row = tx
        .query_row(
            "SELECT run_id, COALESCE(kind, 'tool_call'), tool_name, args_digest,
                    approver_user_id, expires_at, step_id
             FROM approvals WHERE request_id = ?1",
            [request_id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, Option<i64>>(5)?,
                    r.get::<_, String>(6)?,
                ))
            },
        )
        .optional()?;
    let Some((run_id, approval_kind, tool_name, args_digest, approver, expires_at, step_id)) = row
    else {
        return Ok(None);
    };
    let (kind, detail, subject) = match approval_kind.as_str() {
        "gate" => (
            Kind::GateOpened,
            step_id.clone(),
            format!("{run_id}/gate/{step_id}"),
        ),
        "question" => (
            Kind::QuestionAsked,
            tool_name.clone(),
            format!("{run_id}|{tool_name}|{args_digest}"),
        ),
        "tool_call" => (
            Kind::ApprovalPending,
            tool_name.clone(),
            format!("{run_id}|{tool_name}|{args_digest}"),
        ),
        _ => return Ok(None),
    };
    let user_id = crate::owner::resolved_owner(approver.as_deref().unwrap_or("")).to_string();
    let (agent_urn, space_id, thread_id) = run_place(tx, &run_id);
    let agent_label = agent_urn
        .rsplit('/')
        .next()
        .unwrap_or("")
        .rsplit(':')
        .next()
        .unwrap_or("")
        .to_string();
    let (title, body) = render(kind, &agent_label, &detail, expires_at);
    let api = format!("POST /v1/approvals/{request_id}/decide");
    record(
        tx,
        &NewNotification {
            user_id,
            kind,
            severity: kind.severity(),
            subject_key: subject,
            run_id: Some(run_id),
            space_id,
            thread_id,
            approval_id: Some(request_id.to_string()),
            grant_id: None,
            receipt_digest: None,
            agent_urn,
            agent_label,
            via: None,
            title,
            body,
            action: json!({
                "verb": kind.action_verb(),
                "target": { "kind": "approval", "id": request_id },
                "api": api,
            }),
        },
    )
    .map(Some)
}

/// `connection.needs_reauth`: `action`, verb `open` on the connector, to the connection's owner
/// only. The subject is the connector id, so one row is open per transition to needs-reconnect
/// (a repeat while open only counts); a connect resolves it. Fixed text over the display name.
pub fn record_connection_needs_reauth(
    tx: &Connection,
    owner: &str,
    connector_id: &str,
    display_name: &str,
) -> Result<RecordOutcome, OrchestratorError> {
    let kind = Kind::ConnectionNeedsReauth;
    let (title, _) = render(kind, display_name, "", None);
    let body = format!(
        "{display_name} no longer accepts your saved connection. Reconnect it so your agents can use it again."
    );
    record(
        tx,
        &NewNotification {
            user_id: crate::owner::resolved_owner(owner).to_string(),
            kind,
            severity: kind.severity(),
            subject_key: connector_id.to_string(),
            run_id: None,
            space_id: None,
            thread_id: None,
            approval_id: None,
            grant_id: None,
            receipt_digest: None,
            agent_urn: String::new(),
            agent_label: String::new(),
            via: None,
            title,
            body: clip(&body, MAX_BODY_CHARS),
            action: connection_needs_reauth_action(tx, owner, kind, connector_id),
        },
    )
}

/// The action of a `connection.needs_reauth` row. It carries the typed denial
/// (CONNECTOR_NOT_CONNECTED, fix CONNECT_CONNECTOR by the member) so a client draws the connect
/// card from the same type a refused tool call carries. It lives in the action JSON: no column.
fn connection_needs_reauth_action(
    tx: &Connection,
    owner: &str,
    kind: Kind,
    connector_id: &str,
) -> Value {
    let mut action = json!({
        "verb": kind.action_verb(),
        "target": { "kind": "connector", "id": connector_id },
        "api": "GET /v1/connectors",
    });
    let mut denial = crate::denials::connector_not_connected_denial(connector_id);
    // A stored row, so the card's Fix answers it like any other refusal.
    crate::denials::offer_row_on(
        tx,
        crate::owner::resolved_owner(owner),
        None,
        "",
        "",
        &mut denial,
    );
    if let (Some(denial), Some(object)) =
        (crate::denials::denial_json(&denial), action.as_object_mut())
    {
        object.insert("denial".to_string(), denial);
    }
    action
}

/// Resolves the owner's open `connection.needs_reauth` row for a connector (`acted` on a
/// connect). A no-op when there is none.
pub fn resolve_connection_needs_reauth(
    tx: &Connection,
    owner: &str,
    connector_id: &str,
    reason: &str,
) -> Result<usize, OrchestratorError> {
    let ts = now();
    Ok(tx.execute(
        "UPDATE notifications SET resolved_at = ?3, resolved_reason = ?4, updated_at = ?3,
            acted_at = CASE WHEN ?4 = 'acted' THEN ?3 ELSE NULL END
         WHERE kind = 'connection.needs_reauth' AND user_id = ?1 AND subject_key = ?2
           AND resolved_at IS NULL",
        params![
            crate::owner::resolved_owner(owner).to_string(),
            connector_id,
            ts,
            reason
        ],
    )?)
}

// ---- agent access (design/agent-access.md section 4) -----------------------------------------

/// The agent as a notification names it: its display name, else the last URN segment.
fn access_agent_label(tx: &Connection, urn: &str) -> String {
    crate::agent_access::agent_display_name_on(tx, urn).unwrap_or_else(|| access_urn_tail(urn))
}

/// The last URN segment: what names an agent the reader may not see.
fn access_urn_tail(urn: &str) -> String {
    urn.rsplit('/')
        .next()
        .unwrap_or(urn)
        .rsplit(':')
        .next()
        .unwrap_or(urn)
        .to_string()
}

/// Who is told of a new request for `urn`: its active agent admins, and when it has none, the
/// active users with role `org_admin` or `operator`. Never a member, never a deactivated user.
/// The requester is never a recipient. When the admin list changes, [`reconcile_access_requested`]
/// brings the copies of the pending requests back to this set.
fn access_request_recipients(
    tx: &Connection,
    urn: &str,
    requester: &str,
) -> Result<Vec<String>, OrchestratorError> {
    let requester = crate::owner::resolved_owner(requester).to_string();
    let collect =
        |sql: &str, p: &[&dyn rusqlite::ToSql]| -> Result<Vec<String>, OrchestratorError> {
            let mut stmt = tx.prepare(sql)?;
            let rows = stmt
                .query_map(p, |r| r.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(rows)
        };
    let admins = collect(
        "SELECT a.user_id FROM agent_admins a JOIN users u ON u.user_id = a.user_id
         WHERE a.urn = ?1 AND u.deactivated_at IS NULL ORDER BY a.user_id",
        &[&urn],
    )?;
    let people = if admins.is_empty() {
        collect(
            "SELECT user_id FROM users
             WHERE role IN ('org_admin', 'operator') AND deactivated_at IS NULL ORDER BY user_id",
            &[],
        )?
    } else {
        admins
    };
    Ok(people.into_iter().filter(|id| *id != requester).collect())
}

/// `access.requested` for a request that was just inserted `pending`: `action`, verb `decide`,
/// subject = the request id, one record per recipient. The title is the fixed template over the
/// requester's username and the agent; the member's message is never copied. Runs on the
/// transaction that holds the request, so a replayed request records nothing twice.
pub(crate) fn record_access_requested(
    tx: &Connection,
    request_id: &str,
    urn: &str,
    requester: &str,
) -> Result<usize, OrchestratorError> {
    let recipients = access_request_recipients(tx, urn, requester)?;
    for user_id in &recipients {
        record_access_requested_copy(tx, request_id, urn, requester, user_id)?;
    }
    Ok(recipients.len())
}

fn record_access_requested_copy(
    tx: &Connection,
    request_id: &str,
    urn: &str,
    requester: &str,
    user_id: &str,
) -> Result<RecordOutcome, OrchestratorError> {
    let kind = Kind::AccessRequested;
    let username = crate::users::get_user_on(tx, requester)
        .map(|u| u.username)
        .unwrap_or_else(|_| requester.to_string());
    let agent_label = access_agent_label(tx, urn);
    let (title, body) = render(kind, &agent_label, &username, None);
    record(
        tx,
        &NewNotification {
            user_id: user_id.to_string(),
            kind,
            severity: kind.severity(),
            subject_key: request_id.to_string(),
            run_id: None,
            space_id: None,
            thread_id: None,
            approval_id: None,
            grant_id: None,
            receipt_digest: None,
            agent_urn: urn.to_string(),
            agent_label,
            via: None,
            title,
            body,
            action: json!({
                "verb": kind.action_verb(),
                "target": { "kind": "access_request", "id": request_id },
                "api": format!("POST /v1/access-requests/{request_id}/decide"),
            }),
        },
    )
}

/// `request.received` for a request that was just stored: `action`, verb `open`, subject = the
/// request id, target the request thread. The stored title and body are host text; the asker's
/// message is never copied (reads attach it, fenced). Not a decision kind here. Runs on the
/// transaction that holds the request, so it records nothing twice.
pub(crate) fn record_request_received(
    tx: &Connection,
    request_id: &str,
    asker_user_id: &str,
    recipient_user_id: &str,
    space_id: &str,
    thread_id: &str,
    agent_urn: &str,
) -> Result<RecordOutcome, OrchestratorError> {
    let kind = Kind::RequestReceived;
    let asker = crate::users::person_on(tx, asker_user_id)
        .map(|p| p.label)
        .unwrap_or_else(|| "a colleague".to_string());
    let agent_label = access_agent_label(tx, agent_urn);
    let (title, body) = render(kind, &agent_label, &asker, None);
    record(
        tx,
        &NewNotification {
            user_id: recipient_user_id.to_string(),
            kind,
            severity: kind.severity(),
            subject_key: request_id.to_string(),
            run_id: None,
            space_id: Some(space_id.to_string()),
            thread_id: Some(thread_id.to_string()),
            approval_id: None,
            grant_id: None,
            receipt_digest: None,
            agent_urn: agent_urn.to_string(),
            agent_label,
            via: None,
            title,
            body,
            action: json!({
                "verb": kind.action_verb(),
                "target": { "kind": "thread", "id": thread_id },
            }),
        },
    )
}

/// Points her unresolved `request.received` for `request_id` at `thread_id`, the thread that now
/// holds the request after an upgrade continued the old one (AC-R301).
pub(crate) fn move_request_received(
    tx: &Connection,
    request_id: &str,
    thread_id: &str,
) -> Result<usize, OrchestratorError> {
    let action = json!({
        "verb": Kind::RequestReceived.action_verb(),
        "target": { "kind": "thread", "id": thread_id },
    });
    Ok(tx.execute(
        "UPDATE notifications SET thread_id = ?2, action = ?3
         WHERE kind = 'request.received' AND subject_key = ?1 AND resolved_at IS NULL",
        params![request_id, thread_id, action.to_string()],
    )?)
}

/// `request.replied` or `request.declined` for the asker of a request that just ended: `info`,
/// verb `open`, subject the request id, `run_id` the asking run, target the asker's thread. The
/// stored title and body are host text with the recipient's label read now; her reply and reason
/// are never copied (the detail read attaches them). Runs on the end's transaction.
pub(crate) fn record_request_ended(
    tx: &Connection,
    request: &crate::requests::RequestRow,
    recipient_label: &str,
) -> Result<RecordOutcome, OrchestratorError> {
    let kind = if request.state == crate::requests::STATE_REPLIED {
        Kind::RequestReplied
    } else {
        Kind::RequestDeclined
    };
    let agent_urn: String = tx
        .query_row(
            "SELECT COALESCE(agent_urn, '') FROM runs WHERE run_id = ?1",
            [&request.from_run_id],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or_default();
    let agent_label = if agent_urn.is_empty() {
        String::new()
    } else {
        access_agent_label(tx, &agent_urn)
    };
    let (_, body) = render(kind, &agent_label, recipient_label, None);
    let title = crate::requests::end_title(&request.state, recipient_label);
    record(
        tx,
        &NewNotification {
            user_id: request.from_user_id.clone(),
            kind,
            severity: kind.severity(),
            subject_key: request.request_id.clone(),
            run_id: Some(request.from_run_id.clone()),
            space_id: Some(request.from_space_id.clone()),
            thread_id: Some(request.from_thread_id.clone()),
            approval_id: None,
            grant_id: None,
            receipt_digest: None,
            agent_urn,
            agent_label,
            via: None,
            title,
            body,
            action: json!({
                "verb": kind.action_verb(),
                "target": { "kind": "thread", "id": request.from_thread_id },
            }),
        },
    )
}

/// Closes the recipient's open `request.received` for a request that ended, with `resolvedReason`
/// the end state; its delivery rows follow. Idempotent. Returns how many rows closed.
pub(crate) fn resolve_request_received(
    tx: &Connection,
    request_id: &str,
    end_state: &str,
) -> Result<usize, OrchestratorError> {
    let ids: Vec<String> = {
        let mut stmt = tx.prepare(
            "SELECT id FROM notifications
             WHERE kind = 'request.received' AND subject_key = ?1 AND resolved_at IS NULL",
        )?;
        let rows = stmt
            .query_map([request_id], |r| r.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        rows
    };
    let ts = now();
    for id in &ids {
        tx.execute(
            "UPDATE notifications SET resolved_at = ?2, resolved_reason = ?3, updated_at = ?2
             WHERE id = ?1 AND resolved_at IS NULL",
            params![id, ts, end_state],
        )?;
        crate::notify_delivery::on_resolved(
            tx,
            crate::notify_delivery::Resolved::Notification(id),
        )?;
    }
    Ok(ids.len())
}

/// Brings the `access.requested` copies of every pending request on `urn` in line with who can
/// decide now, after the admin list changed: a copy held by a user who is no longer a recipient
/// closes as `expired` (delivery rows follow), and a recipient with no open copy gets one. With
/// no active admin left the recipients are the org admins and operators. Idempotent, so a PUT
/// that changes nothing emits nothing. Runs on the caller's transaction.
pub(crate) fn reconcile_access_requested(
    tx: &Connection,
    urn: &str,
) -> Result<(), OrchestratorError> {
    let pending: Vec<(String, String)> = {
        let mut stmt = tx.prepare(
            "SELECT request_id, user_id FROM agent_access
             WHERE urn = ?1 AND state = 'pending' ORDER BY requested_at, request_id",
        )?;
        let rows = stmt
            .query_map([urn], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        rows
    };
    for (request_id, requester) in pending {
        let recipients = access_request_recipients(tx, urn, &requester)?;
        let open: Vec<(String, String)> = {
            let mut stmt = tx.prepare(
                "SELECT id, user_id FROM notifications
                 WHERE kind = 'access.requested' AND subject_key = ?1 AND resolved_at IS NULL",
            )?;
            let rows = stmt
                .query_map([&request_id], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<Result<Vec<_>, _>>()?;
            rows
        };
        for (id, holder) in &open {
            if !recipients.contains(holder) {
                close_access_requested_row(tx, id, "expired")?;
            }
        }
        for user_id in &recipients {
            if !open.iter().any(|(_, holder)| holder == user_id) {
                record_access_requested_copy(tx, &request_id, urn, &requester, user_id)?;
            }
        }
    }
    Ok(())
}

/// Closes one `access.requested` copy without an actor and ends its delivery.
fn close_access_requested_row(
    tx: &Connection,
    id: &str,
    reason: &str,
) -> Result<(), OrchestratorError> {
    let ts = now();
    tx.execute(
        "UPDATE notifications SET resolved_at = ?2, resolved_reason = ?3, updated_at = ?2
         WHERE id = ?1 AND resolved_at IS NULL",
        params![id, ts, reason],
    )?;
    crate::notify_delivery::on_resolved(tx, crate::notify_delivery::Resolved::Notification(id))?;
    Ok(())
}

/// Whether the user can still decide requests for `urn`: active, and an agent admin of it or an
/// `org_admin`/`operator` (the roles whose keys can hold `users:admin`).
fn can_still_decide(tx: &Connection, urn: &str, user_id: &str) -> Result<bool, OrchestratorError> {
    let active_role: Option<String> = tx
        .query_row(
            "SELECT role FROM users WHERE user_id = ?1 AND deactivated_at IS NULL",
            [user_id],
            |r| r.get(0),
        )
        .optional()?;
    let Some(role) = active_role else {
        return Ok(false);
    };
    Ok(role == "org_admin"
        || role == "operator"
        || crate::agent_access::is_admin_on(tx, urn, user_id)?)
}

/// Closes every open `access.requested` record of a request, whoever holds it: `acted` when an
/// admin decided it (by the decider, from `api`), `withdrawn` when the member took it back. The
/// delivery rows follow in the same transaction. Returns how many records closed.
pub(crate) fn resolve_access_requested(
    tx: &Connection,
    request_id: &str,
    reason: &str,
    acted: Option<Acted<'_>>,
) -> Result<usize, OrchestratorError> {
    let ids: Vec<String> = {
        let mut stmt = tx.prepare(
            "SELECT id FROM notifications
             WHERE kind = 'access.requested' AND subject_key = ?1 AND resolved_at IS NULL",
        )?;
        let rows = stmt
            .query_map([request_id], |r| r.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        rows
    };
    let ts = now();
    let (surface, by) = match &acted {
        Some(a) => (Some(a.surface), Some(a.by_user_id)),
        None => (None, None),
    };
    for id in &ids {
        tx.execute(
            "UPDATE notifications SET resolved_at = ?2, resolved_reason = ?3, updated_at = ?2,
                acted_at = CASE WHEN ?4 IS NULL THEN NULL ELSE ?2 END,
                acted_surface = ?4, acted_by_user_id = ?5
             WHERE id = ?1 AND resolved_at IS NULL",
            params![id, ts, reason, surface, by],
        )?;
        crate::notify_delivery::on_resolved(
            tx,
            crate::notify_delivery::Resolved::Notification(id),
        )?;
    }
    Ok(ids.len())
}

/// `access.decided` to the requester: `info`, verb `open`. `outcome` is `approved`, `denied` or
/// `revoked`. The subject holds the outcome, so a later revoke of an approved request is a new
/// record, not a count on the first. The admin's reason is left out of the text.
pub(crate) fn record_access_decided(
    tx: &Connection,
    row: &crate::agent_access::AccessRow,
    outcome: &str,
) -> Result<RecordOutcome, OrchestratorError> {
    let kind = Kind::AccessDecided;
    // Match `/v1/me/access`: a denied or revoked member on a restricted agent no longer sees it,
    // so the notice carries the URN tail and not the current display name.
    let hidden = matches!(outcome, "denied" | "revoked")
        && crate::agent_access::read_policy(tx, &row.urn)
            .map(|p| p.is_some_and(|p| p.visibility == crate::agent_access::Visibility::Restricted))
            .unwrap_or(false);
    let agent_label = if hidden {
        access_urn_tail(&row.urn)
    } else {
        access_agent_label(tx, &row.urn)
    };
    let (title, body) = render(kind, &agent_label, outcome, None);
    record(
        tx,
        &NewNotification {
            user_id: crate::owner::resolved_owner(&row.user_id).to_string(),
            kind,
            severity: kind.severity(),
            subject_key: format!("{}:{outcome}", row.request_id),
            run_id: None,
            space_id: None,
            thread_id: None,
            approval_id: None,
            grant_id: None,
            receipt_digest: None,
            agent_urn: row.urn.clone(),
            agent_label,
            via: None,
            title,
            body,
            action: json!({
                "verb": kind.action_verb(),
                "target": { "kind": "access_request", "id": row.request_id },
                "api": "GET /v1/me/access",
            }),
        },
    )
}

impl SqliteWorkflowStore {
    /// `change.requested` to the people a queued proposal went to. Best effort.
    pub fn raise_change_requested(&self, proposal_id: &str) {
        let Ok(Some(row)) = self.get_change_row(proposal_id) else {
            return;
        };
        let who = if row.routed_to == "org_admin" {
            vam_spec::v1::FixWho::OrgAdmin
        } else {
            vam_spec::v1::FixWho::AgentOwner
        };
        let mut recipients =
            crate::denials::fix_recipients(self, who, &row.agent_urn).unwrap_or_default();
        if who == vam_spec::v1::FixWho::AgentOwner {
            recipients.retain(|u| *u != row.requester_user_id);
        }
        let Ok(mut c) = self.connection.lock() else {
            return;
        };
        let kind = Kind::ChangeRequested;
        let agent_label = agent_label_of(&row.agent_urn);
        let (title, body) = render(kind, &agent_label, &row.change, None);
        for user in recipients {
            let note = NewNotification {
                user_id: crate::owner::resolved_owner(&user).to_string(),
                kind,
                severity: kind.severity(),
                subject_key: row.proposal_id.clone(),
                run_id: Some(row.run_id.clone()).filter(|r| !r.is_empty()),
                space_id: None,
                thread_id: None,
                approval_id: None,
                grant_id: None,
                receipt_digest: None,
                agent_urn: row.agent_urn.clone(),
                agent_label: agent_label.clone(),
                via: None,
                title: title.clone(),
                body: body.clone(),
                action: json!({
                    "verb": kind.action_verb(),
                    "target": { "kind": "change_request", "id": row.proposal_id },
                    "api": "GET /v1/change-requests",
                }),
            };
            let r = c
                .transaction()
                .map_err(OrchestratorError::from)
                .and_then(|tx| {
                    record(&tx, &note)?;
                    tx.commit().map_err(OrchestratorError::from)
                });
            if let Err(e) = r {
                tracing::warn!(proposal_id, "change.requested not recorded: {e}");
            }
        }
    }

    /// `change.decided` to the requester, and closes every admin's `change.requested`.
    pub fn raise_change_decided(&self, row: &crate::change_proposal::ChangeRow) {
        let Ok(mut c) = self.connection.lock() else {
            return;
        };
        let kind = Kind::ChangeDecided;
        let agent_label = agent_label_of(&row.agent_urn);
        let (title, body) = render(kind, &agent_label, &row.state, None);
        let note = NewNotification {
            user_id: crate::owner::resolved_owner(&row.requester_user_id).to_string(),
            kind,
            severity: kind.severity(),
            subject_key: format!("{}:{}", row.proposal_id, row.state),
            run_id: None,
            space_id: None,
            thread_id: None,
            approval_id: None,
            grant_id: None,
            receipt_digest: None,
            agent_urn: row.agent_urn.clone(),
            agent_label,
            via: None,
            title,
            body,
            action: json!({
                "verb": kind.action_verb(),
                "target": { "kind": "change_request", "id": row.proposal_id },
                "api": "GET /v1/change-requests?scope=mine",
            }),
        };
        let r = c
            .transaction()
            .map_err(OrchestratorError::from)
            .and_then(|tx| {
                let _ = tx.execute(
                    "UPDATE notifications SET resolved_at = ?2, resolved_reason = 'acted', updated_at = ?2
                     WHERE kind = 'change.requested' AND subject_key = ?1 AND resolved_at IS NULL",
                    params![row.proposal_id, now()],
                );
                record(&tx, &note)?;
                tx.commit().map_err(OrchestratorError::from)
            });
        if let Err(e) = r {
            tracing::warn!(proposal_id = %row.proposal_id, "change.decided not recorded: {e}");
        }
    }

    /// `agent.updated` to a Space owner after its agent version moved: `info`, verb `open`, so a
    /// second app window or Slack refreshes. One record per change (the subject holds the
    /// version and a timestamp). Best effort: a failure is logged and never fails the upgrade.
    pub fn raise_agent_updated(&self, owner: &str, space_id: &str, agent_urn: &str, version: &str) {
        let Ok(mut c) = self.connection.lock() else {
            return;
        };
        let kind = Kind::AgentUpdated;
        let agent_label = agent_label_of(agent_urn);
        let (title, body) = render(kind, &agent_label, version, None);
        let note = NewNotification {
            user_id: crate::owner::resolved_owner(owner).to_string(),
            kind,
            severity: kind.severity(),
            subject_key: format!("{space_id}:{version}:{}", crate::catalog::unix_timestamp()),
            run_id: None,
            space_id: Some(space_id.to_string()),
            thread_id: None,
            approval_id: None,
            grant_id: None,
            receipt_digest: None,
            agent_urn: agent_urn.to_string(),
            agent_label,
            via: None,
            title,
            body,
            action: json!({
                "verb": kind.action_verb(),
                "target": { "kind": "space", "id": space_id },
                "api": format!("GET /v1/spaces/{space_id}"),
            }),
        };
        let r = c
            .transaction()
            .map_err(OrchestratorError::from)
            .and_then(|tx| {
                record(&tx, &note)?;
                tx.commit().map_err(OrchestratorError::from)
            });
        if let Err(e) = r {
            tracing::warn!(space_id, "agent.updated not recorded: {e}");
        }
    }

    /// Raises `connection.needs_reauth` for the owner of a connector connection that just moved
    /// to needs-reconnect. Best effort: a failure is logged, never fails the caller.
    pub fn raise_connection_needs_reauth(&self, owner: &str, connector_id: &str, name: &str) {
        let Ok(mut c) = self.connection.lock() else {
            return;
        };
        let r = c
            .transaction()
            .map_err(OrchestratorError::from)
            .and_then(|tx| {
                record_connection_needs_reauth(&tx, owner, connector_id, name)?;
                tx.commit().map_err(OrchestratorError::from)
            });
        if let Err(e) = r {
            tracing::warn!(connector_id, "connection.needs_reauth not recorded: {e}");
        }
    }

    /// Ties the owner's open `connection.needs_reauth` row to the run that parked on it (the run
    /// the member should expect to continue), when the row has no run yet.
    pub fn attach_run_to_connection_needs_reauth(
        &self,
        owner: &str,
        connector_id: &str,
        run_id: &str,
    ) {
        let Ok(c) = self.connection.lock() else {
            return;
        };
        let (_, space_id, thread_id) = run_place(&c, run_id);
        let r = c.execute(
            "UPDATE notifications SET run_id = ?3, space_id = ?4, thread_id = ?5
             WHERE kind = 'connection.needs_reauth' AND user_id = ?1 AND subject_key = ?2
               AND resolved_at IS NULL AND run_id IS NULL",
            params![
                crate::owner::resolved_owner(owner).to_string(),
                connector_id,
                run_id,
                space_id,
                thread_id
            ],
        );
        if let Err(e) = r {
            tracing::warn!(
                connector_id,
                "connection.needs_reauth not tied to its run: {e}"
            );
        }
    }

    /// Tells the owner how an app's data is doing, or clears what they were told. Best effort: a
    /// failure is logged and never fails the save or the press (DS-R338).
    pub(crate) fn tell_about_app_data(&self, page_id: &str, state: crate::data_sets::State) {
        use crate::data_sets::State;
        self.app_data_notice(page_id, |tx| match state {
            State::Safe => resolve_app_data_not_saved(tx, page_id, "saved").map(|_| ()),
            bad => record_app_data_not_saved(tx, page_id, bad == State::Unreadable).map(|_| ()),
        });
    }

    /// The data or the app is deleted: clears what its owner was told.
    pub(crate) fn clear_app_data_notice(&self, page_id: &str) {
        self.app_data_notice(page_id, |tx| {
            resolve_app_data_not_saved(tx, page_id, "deleted").map(|_| ())
        });
    }

    /// Tells the owner and the admins of a removal that keeps failing (DS-R445). Best effort.
    pub(crate) fn tell_of_stuck_removal(
        &self,
        space_id: &str,
        page_id: Option<&str>,
        reason: &str,
    ) {
        self.app_data_notice(space_id, |tx| {
            record_removal_stuck(tx, space_id, page_id, reason)
        });
    }

    /// Clears what people were told, once no removal in the workspace is open any more.
    pub(crate) fn resolve_stuck_removal(&self, space_id: &str) {
        self.app_data_notice(space_id, |tx| {
            let open: bool = tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM data_removals
                     WHERE space_id = ?1 AND state = 'started')",
                [space_id],
                |r| r.get(0),
            )?;
            match open {
                true => Ok(()),
                false => resolve_removal_stuck(tx, space_id, "done").map(|_| ()),
            }
        });
    }

    fn app_data_notice(
        &self,
        subject: &str,
        write: impl FnOnce(&Connection) -> Result<(), OrchestratorError>,
    ) {
        let done = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)
            .and_then(|mut c| {
                let tx = c.transaction()?;
                write(&tx)?;
                Ok(tx.commit()?)
            });
        if let Err(e) = done {
            tracing::warn!(subject, "a notice about app data was not written: {e}");
        }
    }

    /// Resolves the owner's open `connection.needs_reauth` row for a connector.
    pub fn resolve_connection_needs_reauth(&self, owner: &str, connector_id: &str, reason: &str) {
        let Ok(mut c) = self.connection.lock() else {
            return;
        };
        let r = c
            .transaction()
            .map_err(OrchestratorError::from)
            .and_then(|tx| {
                resolve_connection_needs_reauth(&tx, owner, connector_id, reason)?;
                tx.commit().map_err(OrchestratorError::from)
            });
        if let Err(e) = r {
            tracing::warn!(connector_id, "connection.needs_reauth not resolved: {e}");
        }
    }
}

/// Whether a run's end is a notification (docs: orchestrator/notifications). Pure over host
/// facts: `source` (`runs.source`), `state`, `result_json`, and whether a published approval row
/// exists (the run waited on a person).
pub fn run_finished_wanted(
    source: Option<&str>,
    state: &str,
    result_json: Option<&str>,
    waited: bool,
) -> bool {
    if let Some(src) = source {
        if src.starts_with(DELEGATE_RUN_SOURCE_PREFIX)
            || src.starts_with(REPORT_RUN_SOURCE_PREFIX)
            || src.starts_with(crate::requests::REQUEST_SOURCE_PREFIX)
        {
            return false;
        }
    }
    // A user stop (also a trigger run its owner stopped) ends FAILED with reason `stopped`.
    let stopped = result_json
        .and_then(|j| serde_json::from_str::<Value>(j).ok())
        .and_then(|v| {
            v.get("reason")
                .and_then(Value::as_str)
                .map(|r| r == crate::session_end::STOPPED_REASON)
        })
        .unwrap_or(false);
    if stopped {
        return false;
    }
    // The duration stop has `budget.hit` and no `run.finished` (section 2.3).
    if is_duration_stop(result_json) {
        return false;
    }
    let trigger = source.is_some_and(|s| s.starts_with("broker:"));
    let failed = matches!(state, "FAILED" | "TIMED_OUT" | "EXPIRED" | "REJECTED");
    trigger || waited || failed
}

type RunRow = (String, Option<String>, Option<String>, Option<String>);

/// Writes the `run.finished` record of a run that ended, when section 2.3 says so. Idempotent: a
/// run has at most one, and a later call only fills a missing receipt digest. Call it on the
/// transaction that stores the receipt, or from the sweeper for a run whose receipt cannot be
/// signed (`digest` None). Returns whether a record was inserted.
pub fn record_run_finished(
    tx: &Connection,
    run_id: &str,
    digest: Option<&str>,
) -> Result<bool, OrchestratorError> {
    let existing: Option<String> = tx
        .query_row(
            "SELECT id FROM notifications WHERE kind = 'run.finished' AND run_id = ?1 LIMIT 1",
            [run_id],
            |r| r.get(0),
        )
        .optional()?;
    if existing.is_some() {
        if let Some(d) = digest {
            tx.execute(
                "UPDATE notifications SET receipt_digest = ?2, updated_at = ?3
                 WHERE kind = 'run.finished' AND run_id = ?1 AND receipt_digest IS NULL",
                params![run_id, d, now()],
            )?;
        }
        return Ok(false);
    }
    let row: Option<RunRow> = tx
        .query_row(
            "SELECT state, source, result_json, owner_user_id FROM runs WHERE run_id = ?1",
            [run_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    let Some((state, source, result_json, owner)) = row else {
        return Ok(false);
    };
    if !crate::receipt::is_terminal(&state) {
        return Ok(false);
    }
    let waited: bool = tx
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM approvals WHERE run_id = ?1 AND published = 1)",
            [run_id],
            |r| r.get(0),
        )
        .unwrap_or(false);
    if !run_finished_wanted(source.as_deref(), &state, result_json.as_deref(), waited) {
        return Ok(false);
    }
    let user_id = crate::owner::resolved_owner(owner.as_deref().unwrap_or("")).to_string();
    let (agent_urn, space_id, thread_id) = run_place(tx, run_id);
    let agent_label = agent_label_of(&agent_urn);
    let kind = Kind::RunFinished;
    let severity = if state == "SUCCEEDED" {
        Severity::Info
    } else {
        Severity::Warn
    };
    let detail = if state == "SUCCEEDED" {
        "The run succeeded.".to_string()
    } else {
        format!("The run ended {state}.")
    };
    let (title, body) = render(kind, &agent_label, &detail, None);
    record(
        tx,
        &NewNotification {
            user_id,
            kind,
            severity,
            subject_key: run_id.to_string(),
            run_id: Some(run_id.to_string()),
            space_id,
            thread_id,
            approval_id: None,
            grant_id: None,
            receipt_digest: digest.map(str::to_string),
            agent_urn,
            agent_label,
            via: None,
            title,
            body,
            action: json!({
                "verb": "open",
                "target": { "kind": "receipt", "id": run_id },
                "api": format!("GET /v1/runs/{run_id}/receipt"),
            }),
        },
    )?;
    Ok(true)
}

pub(crate) fn agent_label_of(agent_urn: &str) -> String {
    agent_urn
        .rsplit('/')
        .next()
        .unwrap_or("")
        .rsplit(':')
        .next()
        .unwrap_or("")
        .to_string()
}

/// Facts of a report back or an asked run that sends none.
/// Nothing calls these functions yet; a future report-back task will.
#[derive(Debug, Clone)]
pub struct DelegationFacts {
    pub asking_user_id: String,
    pub child_run_id: String,
    pub by_run_id: String,
    pub by_agent_urn: String,
    pub thread_id: String,
    pub space_id: Option<String>,
    pub child_agent_urn: String,
    pub receipt_digest: Option<String>,
    /// For `report.arrived`: whether the asked run succeeded.
    pub succeeded: bool,
}

fn record_delegation(
    tx: &Connection,
    kind: Kind,
    severity: Severity,
    f: &DelegationFacts,
) -> Result<RecordOutcome, OrchestratorError> {
    let agent_label = agent_label_of(&f.child_agent_urn);
    let (title, body) = render(kind, &agent_label, "", None);
    record(
        tx,
        &NewNotification {
            user_id: crate::owner::resolved_owner(&f.asking_user_id).to_string(),
            kind,
            severity,
            subject_key: f.child_run_id.clone(),
            run_id: Some(f.child_run_id.clone()),
            space_id: f.space_id.clone(),
            thread_id: Some(f.thread_id.clone()),
            approval_id: None,
            grant_id: None,
            receipt_digest: f.receipt_digest.clone(),
            agent_urn: f.child_agent_urn.clone(),
            agent_label,
            via: Some(
                json!({"delegation": {
                    "byRunId": f.by_run_id,
                    "byAgentUrn": f.by_agent_urn,
                    "threadId": f.thread_id,
                }})
                .to_string(),
            ),
            title,
            body,
            action: json!({
                "verb": "open",
                "target": { "kind": "thread", "id": f.thread_id },
            }),
        },
    )
}

/// `report.arrived`: idempotent by child run id (a repeat only counts). Info when the asked run
/// succeeded, warn otherwise.
pub fn record_report(
    tx: &Connection,
    f: &DelegationFacts,
) -> Result<RecordOutcome, OrchestratorError> {
    let severity = if f.succeeded {
        Severity::Info
    } else {
        Severity::Warn
    };
    record_delegation(tx, Kind::ReportArrived, severity, f)
}

/// `delegation.stopped` or `delegation.expired`: an asked run that will send no report. Warn.
pub fn record_delegation_end(
    tx: &Connection,
    kind: Kind,
    f: &DelegationFacts,
) -> Result<RecordOutcome, OrchestratorError> {
    if !matches!(kind, Kind::DelegationStopped | Kind::DelegationExpired) {
        return Err(OrchestratorError::InvalidContract(
            "record_delegation_end takes a delegation.* kind".into(),
        ));
    }
    record_delegation(tx, kind, Severity::Warn, f)
}

/// The run's agent, Space and thread, from facts the host stored.
fn run_place(tx: &Connection, run_id: &str) -> (String, Option<String>, Option<String>) {
    let row: Option<(Option<String>, Option<String>)> = tx
        .query_row(
            "SELECT agent_urn, spec_json FROM runs WHERE run_id = ?1",
            [run_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .ok()
        .flatten();
    let Some((agent, spec_json)) = row else {
        return (String::new(), None, None);
    };
    let (mut space, mut thread) = (None, None);
    if let Some(json) = spec_json {
        if let Ok(spec) =
            vam_spec::encoding::json_to_proto::<vam_spec::v1::RunSpec>("vam.v1.RunSpec", &json)
        {
            if !spec.space_id.is_empty() {
                space = Some(spec.space_id);
            }
            if !spec.thread_id.is_empty() {
                thread = Some(spec.thread_id);
            }
        }
    }
    (agent.unwrap_or_default(), space, thread)
}

/// Who closed a record, for `acted`.
pub struct Acted<'a> {
    pub surface: &'a str,
    pub by_user_id: &'a str,
}

/// Closes the open decision record of `approval_id`. A no-op when there is none (a reauth park).
pub fn resolve(
    tx: &Connection,
    approval_id: &str,
    reason: &str,
    acted: Option<Acted<'_>>,
) -> Result<usize, OrchestratorError> {
    let ts = now();
    let (surface, by) = match &acted {
        Some(a) => (Some(a.surface), Some(a.by_user_id)),
        None => (None, None),
    };
    let changed = tx.execute(
        "UPDATE notifications SET resolved_at = ?2, resolved_reason = ?3, updated_at = ?2,
            acted_at = CASE WHEN ?4 IS NULL THEN NULL ELSE ?2 END,
            acted_surface = ?4, acted_by_user_id = ?5
         WHERE approval_id = ?1 AND resolved_at IS NULL
           AND kind IN ('approval.pending', 'question.asked', 'gate.opened')",
        params![approval_id, ts, reason, surface, by],
    )?;
    // NT-2.3: an update for every sent post, the unsent ones suppressed (same transaction).
    crate::notify_delivery::on_resolved(
        tx,
        crate::notify_delivery::Resolved::Approval(approval_id),
    )?;
    Ok(changed)
}

/// Closes every open decision record of a run (the run ended with them unresolved).
pub fn resolve_for_run(
    tx: &Connection,
    run_id: &str,
    reason: &str,
) -> Result<usize, OrchestratorError> {
    let ts = now();
    let changed = tx.execute(
        "UPDATE notifications SET resolved_at = ?2, resolved_reason = ?3, updated_at = ?2
         WHERE run_id = ?1 AND resolved_at IS NULL
           AND kind IN ('approval.pending', 'question.asked', 'gate.opened')",
        params![run_id, ts, reason],
    )?;
    crate::notify_delivery::on_resolved(tx, crate::notify_delivery::Resolved::Run(run_id))?;
    Ok(changed)
}

// ---- reads and marks, always by (user_id, id) ------------------------------------------------

const COLUMNS: &str = "id, kind, severity, subject_key, run_id, space_id, thread_id, approval_id,
    grant_id, receipt_digest, agent_urn, agent_label, via, title, body, action, count,
    created_at, updated_at, first_shown_at, read_at, acted_at, acted_by_user_id, acted_surface,
    resolved_at, resolved_reason";

#[derive(Debug, Clone)]
pub struct Row {
    pub id: String,
    pub kind: String,
    pub severity: String,
    pub run_id: Option<String>,
    pub space_id: Option<String>,
    pub thread_id: Option<String>,
    pub approval_id: Option<String>,
    pub grant_id: Option<String>,
    pub receipt_digest: Option<String>,
    pub agent_urn: String,
    pub agent_label: String,
    pub via: Option<String>,
    pub title: String,
    pub body: String,
    pub action: String,
    pub count: i64,
    pub created_at: i64,
    pub updated_at: i64,
    pub first_shown_at: Option<i64>,
    pub read_at: Option<i64>,
    pub acted_at: Option<i64>,
    pub acted_by_user_id: Option<String>,
    pub acted_surface: Option<String>,
    pub resolved_at: Option<i64>,
    pub resolved_reason: Option<String>,
}

fn map_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Row> {
    Ok(Row {
        id: r.get(0)?,
        kind: r.get(1)?,
        severity: r.get(2)?,
        // 3 = subject_key, never shown
        run_id: r.get(4)?,
        space_id: r.get(5)?,
        thread_id: r.get(6)?,
        approval_id: r.get(7)?,
        grant_id: r.get(8)?,
        receipt_digest: r.get(9)?,
        agent_urn: r.get(10)?,
        agent_label: r.get(11)?,
        via: r.get(12)?,
        title: r.get(13)?,
        body: r.get(14)?,
        action: r.get(15)?,
        count: r.get(16)?,
        created_at: r.get(17)?,
        updated_at: r.get(18)?,
        first_shown_at: r.get(19)?,
        read_at: r.get(20)?,
        acted_at: r.get(21)?,
        acted_by_user_id: r.get(22)?,
        acted_surface: r.get(23)?,
        resolved_at: r.get(24)?,
        resolved_reason: r.get(25)?,
    })
}

impl Row {
    /// 0: unresolved action (oldest first), 1: unread (newest first), 2: read (newest first).
    fn tier(&self) -> i64 {
        if self.severity == "action" && self.resolved_at.is_none() {
            0
        } else if self.read_at.is_none() {
            1
        } else {
            2
        }
    }

    fn sort_key(&self) -> (i64, i64, String) {
        let t = self.tier();
        let ts = if t == 0 {
            self.created_at
        } else {
            -self.created_at
        };
        (t, ts, self.id.clone())
    }

    pub fn is_decision(&self) -> bool {
        Kind::parse(&self.kind).is_some_and(Kind::is_decision)
    }

    pub fn to_json(&self) -> Value {
        let mut m = serde_json::Map::new();
        let mut put = |k: &str, v: Value| {
            if !v.is_null() {
                m.insert(k.to_string(), v);
            }
        };
        put("id", json!(self.id));
        put("kind", json!(self.kind));
        put("severity", json!(self.severity));
        put("runId", json!(self.run_id));
        put("spaceId", json!(self.space_id));
        put("threadId", json!(self.thread_id));
        put("approvalId", json!(self.approval_id));
        put("grantId", json!(self.grant_id));
        put("receiptDigest", json!(self.receipt_digest));
        // A share names no agent (team-apps TA-R59): the two are left out, not empty.
        if self.kind != Kind::AppShared.as_str() && self.kind != Kind::AppPassedOn.as_str() {
            put("agentUrn", json!(self.agent_urn));
            put("agentLabel", json!(self.agent_label));
        }
        put(
            "via",
            self.via
                .as_deref()
                .and_then(|v| serde_json::from_str::<Value>(v).ok())
                .unwrap_or(Value::Null),
        );
        put("title", json!(self.title));
        put("body", json!(self.body));
        // A typed denial in the action is lifted to its own field, so a client reads it at
        // `denial` and the action keeps the verb, target and route it always had.
        let mut action = serde_json::from_str::<Value>(&self.action).unwrap_or(Value::Null);
        if let Some(denial) = action.as_object_mut().and_then(|a| a.remove("denial")) {
            put("denial", denial);
        }
        put("action", action);
        put("count", json!(self.count));
        put("createdAt", json!(self.created_at));
        put("updatedAt", json!(self.updated_at));
        put("firstShownAt", json!(self.first_shown_at));
        put("readAt", json!(self.read_at));
        put("actedAt", json!(self.acted_at));
        put("actedByUserId", json!(self.acted_by_user_id));
        put("actedSurface", json!(self.acted_surface));
        put("resolvedAt", json!(self.resolved_at));
        put("resolvedReason", json!(self.resolved_reason));
        Value::Object(m)
    }
}

#[derive(Debug, Clone, Default)]
pub struct ListFilter {
    pub open_only: bool,
    pub unread_only: bool,
    pub kind: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Counts {
    pub action: i64,
    pub warn: i64,
    pub unread: i64,
}

fn not_found() -> OrchestratorError {
    OrchestratorError::NotFound("notification not found".into())
}

impl SqliteWorkflowStore {
    /// One page in list order. `after` is the keyset of the last row of the previous page.
    /// Sets `first_shown_at` on the rows returned.
    pub fn list_notifications(
        &self,
        user_id: &str,
        filter: &ListFilter,
        after: Option<(i64, i64, String)>,
        limit: usize,
    ) -> Result<Vec<Row>, OrchestratorError> {
        let connection = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        let mut stmt = connection.prepare(&format!(
            "SELECT {COLUMNS} FROM notifications WHERE user_id = ?1
               AND (?2 IS NULL OR kind = ?2)
               AND (?3 = 0 OR resolved_at IS NULL)
               AND (?4 = 0 OR read_at IS NULL)"
        ))?;
        let mut rows = stmt
            .query_map(
                params![
                    user_id,
                    filter.kind,
                    i64::from(filter.open_only),
                    i64::from(filter.unread_only)
                ],
                map_row,
            )?
            .collect::<Result<Vec<_>, _>>()?;
        rows.sort_by_key(Row::sort_key);
        if let Some(cursor) = after {
            rows.retain(|r| r.sort_key() > cursor);
        }
        rows.truncate(limit);
        let ts = now();
        for r in &mut rows {
            if r.first_shown_at.is_none() {
                connection.execute(
                    "UPDATE notifications SET first_shown_at = ?3
                     WHERE user_id = ?1 AND id = ?2 AND first_shown_at IS NULL",
                    params![user_id, r.id, ts],
                )?;
                r.first_shown_at = Some(ts);
            }
        }
        Ok(rows)
    }

    /// The keyset of a row, for the page token.
    pub fn notification_keyset(row: &Row) -> (i64, i64, String) {
        row.sort_key()
    }

    /// What waits for `user_id`: unresolved AND unread rows, in list order, at most `limit`.
    /// A SELECT only. It sets neither `first_shown_at` nor `read_at` (the agent tool reads
    /// through this, and an agent reading must not change what the person has seen).
    pub fn peek_waiting_notifications(
        &self,
        user_id: &str,
        kinds: &[String],
        limit: usize,
    ) -> Result<Vec<Row>, OrchestratorError> {
        let connection = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        let mut stmt = connection.prepare(&format!(
            "SELECT {COLUMNS} FROM notifications WHERE user_id = ?1
               AND resolved_at IS NULL AND read_at IS NULL"
        ))?;
        let mut rows = stmt
            .query_map(params![user_id], map_row)?
            .collect::<Result<Vec<_>, _>>()?;
        if !kinds.is_empty() {
            rows.retain(|r| kinds.iter().any(|k| k == &r.kind));
        }
        rows.sort_by_key(Row::sort_key);
        rows.truncate(limit);
        Ok(rows)
    }

    /// The only lookup by id: `(user_id, id)`; a foreign id is not found. Sets `first_shown_at`.
    pub fn get_notification(&self, user_id: &str, id: &str) -> Result<Row, OrchestratorError> {
        let connection = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        connection.execute(
            "UPDATE notifications SET first_shown_at = ?3
             WHERE user_id = ?1 AND id = ?2 AND first_shown_at IS NULL",
            params![user_id, id, now()],
        )?;
        connection
            .query_row(
                &format!("SELECT {COLUMNS} FROM notifications WHERE user_id = ?1 AND id = ?2"),
                params![user_id, id],
                map_row,
            )
            .optional()?
            .ok_or_else(not_found)
    }

    /// The badge. Marks the action and warn rows it counted as shown.
    pub fn notification_summary(
        &self,
        user_id: &str,
    ) -> Result<(Counts, String), OrchestratorError> {
        let connection = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        connection.execute(
            "UPDATE notifications SET first_shown_at = ?2
             WHERE user_id = ?1 AND first_shown_at IS NULL AND resolved_at IS NULL
               AND severity IN ('action', 'warn')",
            params![user_id, now()],
        )?;
        let (action, warn, unread, total, max_updated): (i64, i64, i64, i64, i64) = connection
            .query_row(
                "SELECT
                    COALESCE(SUM(severity = 'action' AND resolved_at IS NULL), 0),
                    COALESCE(SUM(severity = 'warn' AND resolved_at IS NULL AND read_at IS NULL), 0),
                    COALESCE(SUM(read_at IS NULL AND NOT (severity = 'action'
                                                          AND resolved_at IS NOT NULL)), 0),
                    COUNT(*), COALESCE(MAX(updated_at), 0)
                 FROM notifications WHERE user_id = ?1",
                [user_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )?;
        let etag = format!("\"{action}-{warn}-{unread}-{total}-{max_updated}\"");
        Ok((
            Counts {
                action,
                warn,
                unread,
            },
            etag,
        ))
    }

    /// Idempotent. A foreign id is not found.
    pub fn mark_notification_read(
        &self,
        user_id: &str,
        id: &str,
    ) -> Result<Row, OrchestratorError> {
        {
            let connection = self
                .connection
                .lock()
                .map_err(|_| OrchestratorError::StorageUnavailable)?;
            let n = connection.execute(
                "UPDATE notifications SET read_at = COALESCE(read_at, ?3)
                 WHERE user_id = ?1 AND id = ?2",
                params![user_id, id, now()],
            )?;
            if n == 0 {
                return Err(not_found());
            }
        }
        self.get_notification(user_id, id)
    }

    /// Bulk read by ids or by `created_at <= before`; only the caller's rows. Returns the count
    /// of rows that changed.
    pub fn mark_notifications_read(
        &self,
        user_id: &str,
        ids: &[String],
        before: Option<i64>,
    ) -> Result<usize, OrchestratorError> {
        let connection = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        let ts = now();
        let mut changed = 0;
        for id in ids {
            changed += connection.execute(
                "UPDATE notifications SET read_at = ?3
                 WHERE user_id = ?1 AND id = ?2 AND read_at IS NULL",
                params![user_id, id, ts],
            )?;
        }
        if let Some(before) = before {
            changed += connection.execute(
                "UPDATE notifications SET read_at = ?3
                 WHERE user_id = ?1 AND created_at <= ?2 AND read_at IS NULL",
                params![user_id, before, ts],
            )?;
        }
        Ok(changed)
    }

    /// Marks a non-decision record acted from `surface`. Idempotent. A decision kind is
    /// refused with `decide_required`; a foreign id is not found.
    pub fn mark_notification_acted(
        &self,
        user_id: &str,
        id: &str,
        surface: &str,
    ) -> Result<Row, OrchestratorError> {
        let row = self.get_notification(user_id, id)?;
        if row.kind == "access.requested" && row.resolved_at.is_none() {
            // A copy the holder can no longer decide (removed admin, demoted org admin) is
            // theirs to clear; one they still can decide stays until the decision.
            let mut connection = self
                .connection
                .lock()
                .map_err(|_| OrchestratorError::StorageUnavailable)?;
            let tx = connection.transaction()?;
            let closed = !can_still_decide(&tx, &row.agent_urn, user_id)?;
            if closed {
                close_access_requested_row(&tx, &row.id, "expired")?;
            }
            tx.commit()?;
            drop(connection);
            if closed {
                return self.get_notification(user_id, id);
            }
        }
        if row.is_decision() {
            let hint = match (&row.approval_id, row.kind.as_str()) {
                (Some(approval), _) => {
                    format!("decide the approval with POST /v1/approvals/{approval}/decide")
                }
                (None, "access.requested") => {
                    let target = serde_json::from_str::<Value>(&row.action)
                        .ok()
                        .and_then(|a| {
                            a.pointer("/target/id")
                                .and_then(Value::as_str)
                                .map(String::from)
                        })
                        .unwrap_or_else(|| "{id}".to_string());
                    format!("decide the request with POST /v1/access-requests/{target}/decide")
                }
                (None, "request.received") => {
                    "answer or decline it in the request thread".to_string()
                }
                (None, _) => "decide the approval with POST /v1/approvals/{id}/decide".to_string(),
            };
            return Err(OrchestratorError::Conflict(format!(
                "decide_required: {hint}"
            )));
        }
        {
            let connection = self
                .connection
                .lock()
                .map_err(|_| OrchestratorError::StorageUnavailable)?;
            let ts = now();
            connection.execute(
                "UPDATE notifications SET acted_at = ?3, acted_surface = ?4,
                    acted_by_user_id = ?1, resolved_at = ?3, resolved_reason = 'acted',
                    read_at = COALESCE(read_at, ?3), updated_at = ?3
                 WHERE user_id = ?1 AND id = ?2 AND resolved_at IS NULL",
                params![user_id, id, ts, surface],
            )?;
        }
        self.get_notification(user_id, id)
    }

    /// Retention (design 4.4). Returns the rows removed.
    pub fn prune_notifications(&self, now: i64) -> Result<usize, OrchestratorError> {
        let connection = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        let mut removed = connection.execute(
            "DELETE FROM notifications
             WHERE NOT (severity = 'action' AND resolved_at IS NULL)
               AND MAX(COALESCE(resolved_at, 0), COALESCE(read_at, 0)) > 0
               AND MAX(COALESCE(resolved_at, 0), COALESCE(read_at, 0)) <=
                   ?1 - CASE WHEN severity = 'warn' THEN ?3 ELSE ?2 END",
            params![now, INFO_RETENTION_SECS, WARN_RETENTION_SECS],
        )?;
        removed += connection.execute(
            "DELETE FROM notifications WHERE id IN (
                SELECT id FROM (
                    SELECT id, ROW_NUMBER() OVER (
                        PARTITION BY user_id
                        ORDER BY (resolved_at IS NULL) DESC, COALESCE(resolved_at, created_at) DESC
                    ) AS rn
                    FROM notifications
                ) WHERE rn > ?1
             ) AND NOT (severity = 'action' AND resolved_at IS NULL)",
            [MAX_ROWS_PER_USER],
        )?;
        Ok(removed)
    }
}

// ---- grant, budget and trigger producers (NT-2.7) -----------------------------------------

/// The `error` of a run the active-duration budget stopped (`expire_over_active_budget`). A run
/// with this result has `budget.hit` and no `run.finished`.
pub const DURATION_STOP_ERROR: &str = "run exceeded max_duration of active time";

fn is_duration_stop(result_json: Option<&str>) -> bool {
    result_json
        .and_then(|j| serde_json::from_str::<Value>(j).ok())
        .and_then(|v| v.get("error").and_then(Value::as_str).map(str::to_string))
        .is_some_and(|e| e == DURATION_STOP_ERROR)
}

/// `grant.expiring`: `warn`, action `renew` on the grant, to its owner; one per grant (the
/// subject is the grant id, and the sweeper claims each grant once). Call it on the
/// transaction that claims the grant.
pub fn record_grant_expiring(
    tx: &Connection,
    grant_id: &str,
    owner: &str,
    tool: &str,
    source_run_id: &str,
    expires_at: i64,
) -> Result<RecordOutcome, OrchestratorError> {
    let (agent_urn, space_id, thread_id) = run_place(tx, source_run_id);
    let agent_label = agent_label_of(&agent_urn);
    let kind = Kind::GrantExpiring;
    let detail =
        format!("Tool {tool}: expires at {expires_at} (unix seconds). Renew it to keep it.");
    let (title, body) = render(kind, &agent_label, &detail, None);
    record(
        tx,
        &NewNotification {
            user_id: crate::owner::resolved_owner(owner).to_string(),
            kind,
            severity: kind.severity(),
            subject_key: grant_id.to_string(),
            // The run that issued the grant.
            run_id: Some(source_run_id.to_string()),
            space_id,
            thread_id,
            approval_id: None,
            grant_id: Some(grant_id.to_string()),
            receipt_digest: None,
            agent_urn,
            agent_label,
            via: None,
            title,
            body,
            action: json!({
                "verb": kind.action_verb(),
                "target": { "kind": "grant", "id": grant_id },
                "api": "GET /v1/keys",
            }),
        },
    )
}

/// Closes the open `grant.expiring` record of `grant_id` (`acted` on revoke or renewal,
/// `expired` at expiry). A no-op when there is none.
pub fn resolve_grant_expiring(
    tx: &Connection,
    grant_id: &str,
    reason: &str,
) -> Result<usize, OrchestratorError> {
    let ts = now();
    Ok(tx.execute(
        "UPDATE notifications SET resolved_at = ?2, resolved_reason = ?3, updated_at = ?2,
            acted_at = CASE WHEN ?3 = 'acted' THEN ?2 ELSE NULL END
         WHERE kind = 'grant.expiring' AND grant_id = ?1 AND resolved_at IS NULL",
        params![grant_id, ts, reason],
    )?)
}

/// `expired` for every open `grant.expiring` record whose grant has reached its expiry.
pub fn resolve_expired_grants(tx: &Connection, at: i64) -> Result<usize, OrchestratorError> {
    Ok(tx.execute(
        "UPDATE notifications SET resolved_at = ?1, resolved_reason = 'expired', updated_at = ?1
         WHERE kind = 'grant.expiring' AND resolved_at IS NULL
           AND grant_id IN (SELECT key_id FROM api_keys
                            WHERE expires_at IS NOT NULL AND expires_at <= ?1)",
        [at],
    )?)
}

/// Where a run met its budget.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BudgetPoint {
    /// The active-duration budget stopped the run.
    Duration,
    /// The spend budget refused a model call.
    Spend,
    /// The run's token ceiling refused a model call (HH-R80).
    Tokens,
}

/// `budget.hit`: `warn`, action `open` on the run's receipt, to the run owner; one per run
/// (idempotent by run id, so a second refusal or both points leave one record). Returns whether
/// a record was inserted.
pub fn record_budget_hit(
    tx: &Connection,
    run_id: &str,
    point: BudgetPoint,
) -> Result<bool, OrchestratorError> {
    let existing: Option<String> = tx
        .query_row(
            "SELECT id FROM notifications WHERE kind = 'budget.hit' AND run_id = ?1 LIMIT 1",
            [run_id],
            |r| r.get(0),
        )
        .optional()?;
    if existing.is_some() {
        return Ok(false);
    }
    let owner: Option<Option<String>> = tx
        .query_row(
            "SELECT owner_user_id FROM runs WHERE run_id = ?1",
            [run_id],
            |r| r.get(0),
        )
        .optional()?;
    let Some(owner) = owner else {
        return Ok(false);
    };
    let (agent_urn, space_id, thread_id) = run_place(tx, run_id);
    let agent_label = agent_label_of(&agent_urn);
    let kind = Kind::BudgetHit;
    let detail = match point {
        BudgetPoint::Duration => "The run was stopped: it used its active-time budget.",
        BudgetPoint::Spend => "A model call was refused: the run used its spend budget.",
        BudgetPoint::Tokens => "A model call was refused: the run reached its token ceiling.",
    };
    let (title, body) = render(kind, &agent_label, detail, None);
    record(
        tx,
        &NewNotification {
            user_id: crate::owner::resolved_owner(owner.as_deref().unwrap_or("")).to_string(),
            kind,
            severity: kind.severity(),
            subject_key: run_id.to_string(),
            run_id: Some(run_id.to_string()),
            space_id,
            thread_id,
            approval_id: None,
            grant_id: None,
            receipt_digest: None,
            agent_urn,
            agent_label,
            via: None,
            title,
            body,
            action: json!({
                "verb": kind.action_verb(),
                "target": { "kind": "run", "id": run_id },
                "api": format!("GET /v1/runs/{run_id}/receipt"),
            }),
        },
    )?;
    Ok(true)
}

/// What a trigger fire told the gateway, for the grant owner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TriggerNotice {
    /// The fire was queued behind a live task.
    Queued,
    /// The fire started nothing; the text names why (host words, not agent text).
    Skipped(&'static str),
}

impl SqliteWorkflowStore {
    /// The spend-budget point of `budget.hit`, from the callback `vamd` installs on the
    /// inference broker. A run that is unknown, or already has a record, adds nothing.
    pub fn record_spend_budget_hit(&self, run_id: &str) -> Result<bool, OrchestratorError> {
        self.record_budget_point(run_id, BudgetPoint::Spend)
    }

    /// The token-ceiling point of `budget.hit` (HH-R80), from the broker's ceiling refusal. As
    /// for the spend point, a run has at most one `budget.hit`, whichever point came first.
    pub fn record_token_budget_hit(&self, run_id: &str) -> Result<bool, OrchestratorError> {
        self.record_budget_point(run_id, BudgetPoint::Tokens)
    }

    fn record_budget_point(
        &self,
        run_id: &str,
        point: BudgetPoint,
    ) -> Result<bool, OrchestratorError> {
        let connection = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        let tx = connection.unchecked_transaction()?;
        let inserted = record_budget_hit(&tx, run_id, point)?;
        tx.commit()?;
        Ok(inserted)
    }

    /// `trigger.fired` (queued) or `trigger.skipped`: one record per grant and UTC day for the
    /// grant owner, `count` growing while it is unresolved. A grant the broker does not hold
    /// (unknown id) adds nothing.
    pub fn record_trigger_notice(
        &self,
        broker_id: &str,
        grant_id: &str,
        notice: TriggerNotice,
    ) -> Result<(), OrchestratorError> {
        let connection = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        let tx = connection.unchecked_transaction()?;
        let row: Option<(Option<String>, Option<String>, Option<String>)> = tx
            .query_row(
                "SELECT owner_user_id, tool_name, source_run_id FROM api_keys
                 WHERE key_id = ?1 AND holder = ?2",
                params![grant_id, format!("broker:{broker_id}")],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let Some((owner, tool, source_run)) = row else {
            return Ok(());
        };
        let (agent_urn, space_id, thread_id) = source_run
            .as_deref()
            .map(|r| run_place(&tx, r))
            .unwrap_or_default();
        let agent_label = agent_label_of(&agent_urn);
        let tool = tool.unwrap_or_default();
        let (kind, detail) = match notice {
            TriggerNotice::Queued => (
                Kind::TriggerFired,
                format!("Tool {tool}: the fire was queued behind a running task."),
            ),
            TriggerNotice::Skipped(why) => (
                Kind::TriggerSkipped,
                format!("Tool {tool}: skipped, {why}."),
            ),
        };
        let (title, body) = render(kind, &agent_label, &detail, None);
        let day = now().div_euclid(86_400);
        record(
            &tx,
            &NewNotification {
                user_id: crate::owner::resolved_owner(owner.as_deref().unwrap_or("")).to_string(),
                kind,
                severity: kind.severity(),
                subject_key: format!("{grant_id}:{day}"),
                // The run that issued the grant.
                run_id: source_run.clone(),
                space_id,
                thread_id,
                approval_id: None,
                grant_id: Some(grant_id.to_string()),
                receipt_digest: None,
                agent_urn,
                agent_label,
                via: None,
                title,
                body,
                action: json!({
                    "verb": kind.action_verb(),
                    "target": { "kind": "grant", "id": grant_id },
                    "api": "GET /v1/keys",
                }),
            },
        )?;
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> SqliteWorkflowStore {
        SqliteWorkflowStore::in_memory().expect("store")
    }

    fn new(user: &str, subject: &str, approval: &str) -> NewNotification {
        let (title, body) = render(Kind::ApprovalPending, "researcher", "write_file", None);
        NewNotification {
            user_id: user.into(),
            kind: Kind::ApprovalPending,
            severity: Severity::Action,
            subject_key: subject.into(),
            run_id: Some("run-1".into()),
            space_id: None,
            thread_id: None,
            approval_id: Some(approval.into()),
            grant_id: None,
            receipt_digest: None,
            agent_urn: String::new(),
            agent_label: "researcher".into(),
            via: None,
            title,
            body,
            action: json!({"verb": "decide"}),
        }
    }

    fn put(s: &SqliteWorkflowStore, n: &NewNotification) -> RecordOutcome {
        let c = s.connection.lock().unwrap();
        record(&c, n).unwrap()
    }

    // ---- app data that was not saved (DS-R335 to R338) ----

    use crate::data_sets::test_node::Node;
    use crate::data_sets::State;

    /// Every `app_data.not_saved` row, oldest first: id, body, created, resolved with.
    fn told(node: &Node) -> Vec<(String, String, i64, Option<String>)> {
        let c = node.store.connection.lock().unwrap();
        let mut rows = c
            .prepare(
                "SELECT id, body, created_at, resolved_reason FROM notifications
                 WHERE kind = 'app_data.not_saved' ORDER BY rowid",
            )
            .unwrap();
        let rows = rows
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .unwrap();
        rows.map(Result::unwrap).collect()
    }

    /// What people were told goes with the last open removal of the workspace, not before.
    #[test]
    fn a_finished_removal_clears_the_notice() {
        let store = store();
        let sql = |sql: &str| {
            let c = store.connection.lock().unwrap();
            c.execute_batch(sql).unwrap();
        };
        let open = || -> i64 {
            let c = store.connection.lock().unwrap();
            let sql = "SELECT count(*) FROM notifications
                       WHERE kind = 'workspace.removal_stuck' AND resolved_at IS NULL";
            c.query_row(sql, [], |r| r.get(0)).unwrap()
        };
        let told = open();
        for (id, space) in [(1, "sp_1"), (2, "sp_1"), (3, "sp_2")] {
            sql(&format!(
                "INSERT INTO data_removals (id, space_id, page_id, owner_user_id, kind, state, who,
                    created_at, failed_tries)
                 VALUES ({id}, '{space}', 'pg_{id}', 'alice', 'app', 'started', 'alice', 1, 3)"
            ));
        }
        store.tell_of_stuck_removal("sp_1", Some("pg_1"), "disk_full");
        let one = open() - told;
        assert!(one > 0);
        store.tell_of_stuck_removal("sp_2", None, "unreadable");
        assert_eq!(open(), told + 2 * one);
        sql("UPDATE data_removals SET state = 'done' WHERE id = 1");
        store.resolve_stuck_removal("sp_1");
        assert_eq!(open(), told + 2 * one);
        sql("UPDATE data_removals SET state = 'done' WHERE id = 2");
        store.resolve_stuck_removal("sp_1");
        assert_eq!(open(), told + one);
    }

    fn a_day_later(node: &Node) {
        let c = node.store.connection.lock().unwrap();
        c.execute(
            "UPDATE notifications SET created_at = created_at - ?1",
            [APP_DATA_EVERY_SECS],
        )
        .unwrap();
    }

    #[test]
    fn one_not_saved_notice_per_app_and_day() {
        let (node, page) = Node::with_bills(&[("a", b"one")]);
        let other = node.publish("other", Some("data"));
        for _ in 0..3 {
            node.store.tell_about_app_data(&page, State::NotSaved);
        }
        assert_eq!(told(&node).len(), 1);
        // Read or cleared, it still counts for the day.
        let c = node.store.connection.lock().unwrap();
        c.execute("UPDATE notifications SET read_at = 1", [])
            .unwrap();
        drop(c);
        node.store.tell_about_app_data(&page, State::NotSaved);
        node.store.tell_about_app_data(&page, State::Safe);
        node.store.tell_about_app_data(&page, State::NotSaved);
        assert_eq!(told(&node).len(), 1);
        // Another app has its own.
        node.store.tell_about_app_data(&other, State::NotSaved);
        assert_eq!(told(&node).len(), 2);
        // Unread for a day: the next failure is told again, and only one is open.
        a_day_later(&node);
        node.store.tell_about_app_data(&page, State::NotSaved);
        node.store.tell_about_app_data(&page, State::NotSaved);
        node.store.tell_about_app_data(&other, State::NotSaved);
        let rows = told(&node);
        assert_eq!(rows.len(), 4);
        let open = rows.iter().filter(|r| r.3.is_none()).count();
        assert_eq!(open, 2);
        let owner = node.store.get_page_any_owner(&page).unwrap().unwrap();
        let row = node
            .store
            .get_notification(&owner.owner_user_id, &rows[0].0);
        assert_eq!(row.unwrap().severity, "warn");
    }

    #[test]
    fn unreadable_data_uses_the_same_notice() {
        let (node, page) = Node::with_bills(&[("a", b"one")]);
        node.store.tell_about_app_data(&page, State::Unreadable);
        let rows = told(&node);
        assert_eq!(rows.len(), 1);
        assert!(rows[0].1.contains("buttons are off"), "{}", rows[0].1);
        assert!(rows[0].1.contains("administrator should look at this node"));
        // The same limit, whatever is wrong.
        node.store.tell_about_app_data(&page, State::NotSaved);
        node.store.tell_about_app_data(&page, State::Unreadable);
        assert_eq!(told(&node).len(), 1);
        a_day_later(&node);
        node.store.tell_about_app_data(&page, State::NotSaved);
        let rows = told(&node);
        assert_eq!(rows.len(), 2);
        assert!(!rows[1].1.contains("buttons are off"));

        // Found while the data moves in, and again by a press on another day: no session starts.
        let node = Node::new();
        let page = node.publish("bills", Some("data"));
        std::fs::create_dir_all(node.layout.data_sets_dir()).unwrap();
        node.damage(&page);
        node.move_all();
        let set = node.row(&page).unwrap();
        assert_eq!(set.state, State::Unreadable);
        assert_eq!(told(&node).len(), 1);
        a_day_later(&node);
        for _ in 0..2 {
            let layout = node.wm.layout();
            crate::data_sets::pressing::before_a_start(&node.store, layout, &page, Some(&set))
                .unwrap()
                .unwrap();
        }
        assert_eq!(told(&node).len(), 2);
    }

    #[test]
    fn a_good_save_clears_the_notice() {
        let (node, page) = Node::with_bills(&[("a", b"one")]);
        let other = node.publish("other", Some("data"));
        for page in [&page, &other] {
            node.store.tell_about_app_data(page, State::NotSaved);
        }
        node.store.tell_about_app_data(&page, State::Safe);
        let reasons = || -> Vec<_> { told(&node).into_iter().map(|r| r.3).collect() };
        assert_eq!(reasons(), [Some("saved".to_string()), None]);
        node.store.clear_app_data_notice(&other);
        let both = ["saved", "deleted"].map(|r| Some(r.to_string()));
        assert_eq!(reasons(), both);
    }

    #[test]
    fn the_notice_holds_no_app_text() {
        let node = Node::new();
        let page = node.publish("secret-folder", Some("private-data"));
        let c = node.store.connection.lock().unwrap();
        let sql = "UPDATE pages SET title = 'Salaries of everyone' WHERE page_id = ?1";
        assert_eq!(c.execute(sql, [&page]).unwrap(), 1);
        drop(c);
        let owner = node.store.get_page_any_owner(&page).unwrap().unwrap();
        for state in [State::NotSaved, State::Unreadable] {
            node.store.tell_about_app_data(&page, state);
            let id = told(&node).pop().unwrap().0;
            let row = node.store.get_notification(&owner.owner_user_id, &id);
            let row = row.unwrap().to_json();
            let target = json!({ "kind": "page", "id": page });
            assert_eq!(row["action"]["target"], target);
            let text = row.to_string();
            for word in ["Salaries", "secret-folder", "private-data"] {
                assert!(!text.contains(word), "{text}");
            }
            a_day_later(&node);
        }
    }

    #[tokio::test]
    async fn a_failed_notice_never_fails_a_press() {
        use crate::app_data::CheckpointOutcome;
        let (node, page) = Node::with_bills(&[("a", b"one")]);
        node.store.tell_about_app_data(&page, State::NotSaved);
        node.start("sess-1", None);
        // From now on no notice can be written, changed or read.
        {
            let c = node.store.connection.lock().unwrap();
            c.execute("DROP TABLE notifications", []).unwrap();
        }
        node.write("sess-1", "apps/bills/data/a", b"two");
        node.press("sess-1", None, &page, "call-1").await;
        let saved = CheckpointOutcome::Durable { version: 2 };
        assert_eq!(node.outcome("sess-1"), Some(saved));
        assert_eq!(node.newest(&page), [("a".to_string(), b"two".to_vec())]);
        node.store.tell_about_app_data(&page, State::Unreadable);
        node.store.clear_app_data_notice(&page);
    }

    #[test]
    fn an_unresolved_subject_recurring_counts_and_a_resolved_one_never_reopens() {
        let s = store();
        let RecordOutcome::Inserted(first) = put(&s, &new("u", "k", "a1")) else {
            panic!()
        };
        let RecordOutcome::Updated(same) = put(&s, &new("u", "k", "a2")) else {
            panic!()
        };
        assert_eq!(first, same);
        let row = s.get_notification("u", &first).unwrap();
        assert_eq!((row.count, row.approval_id.as_deref()), (2, Some("a2")));
        {
            let c = s.connection.lock().unwrap();
            assert_eq!(resolve(&c, "a2", "acted", None).unwrap(), 1);
        }
        let RecordOutcome::Inserted(second) = put(&s, &new("u", "k", "a3")) else {
            panic!()
        };
        assert_ne!(first, second);
        let old = s.get_notification("u", &first).unwrap();
        assert_eq!(old.resolved_reason.as_deref(), Some("acted"));
        assert_eq!(s.get_notification("u", &second).unwrap().count, 1);
    }

    fn put_run(
        s: &SqliteWorkflowStore,
        id: &str,
        source: Option<&str>,
        state: &str,
        result: Option<&str>,
    ) {
        s.persist_run_spec_with_origin(
            id,
            "{}",
            Some("sess"),
            "urn:vam:agent:local/acme/bot",
            None,
            "p",
            "local",
            source,
            None,
        )
        .unwrap();
        s.update_run_state(id, state).unwrap();
        if let Some(r) = result {
            let c = s.connection.lock().unwrap();
            c.execute(
                "UPDATE runs SET result_json = ?2 WHERE run_id = ?1",
                params![id, r],
            )
            .unwrap();
        }
    }

    fn put_waited(s: &SqliteWorkflowStore, id: &str) {
        let c = s.connection.lock().unwrap();
        c.execute(
            "INSERT INTO approvals (request_id, run_id, step_id, attempt_id, checkpoint_digest,
                continuation_generation, published, session_id)
             VALUES (?1, ?2, 'step', 'att', 'digest', 0, 1, 'sess')",
            params![format!("ap-{id}"), id],
        )
        .unwrap();
    }

    fn finished(s: &SqliteWorkflowStore, id: &str, digest: Option<&str>) -> bool {
        let c = s.connection.lock().unwrap();
        record_run_finished(&c, id, digest).unwrap()
    }

    fn count_finished(s: &SqliteWorkflowStore, id: &str) -> (i64, i64) {
        let c = s.connection.lock().unwrap();
        c.query_row(
            "SELECT COUNT(*), COALESCE(MAX(count), 0) FROM notifications
             WHERE kind = 'run.finished' AND run_id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap()
    }

    #[test]
    fn run_finished_follows_section_2_3() {
        let s = store();
        put_run(&s, "trig", Some("broker:vam.schedule"), "SUCCEEDED", None);
        put_run(&s, "parked", None, "SUCCEEDED", None);
        put_waited(&s, "parked");
        put_run(&s, "failed", None, "FAILED", Some(r#"{"error":"boom"}"#));
        put_run(&s, "chat", None, "SUCCEEDED", None);
        put_run(
            &s,
            "stop",
            None,
            "FAILED",
            Some(r#"{"error":"stopped by user","reason":"stopped"}"#),
        );
        put_run(
            &s,
            "trigstop",
            Some("broker:vam.schedule"),
            "FAILED",
            Some(r#"{"reason":"stopped"}"#),
        );
        put_run(&s, "asked", Some("delegate:parent"), "SUCCEEDED", None);
        put_run(&s, "askedfail", Some("delegate:parent"), "FAILED", None);
        put_waited(&s, "askedfail");
        put_run(&s, "report", Some("report:child"), "FAILED", None);
        put_run(&s, "reply", Some("request:rq_1"), "FAILED", None);
        for id in ["trig", "parked", "failed"] {
            assert!(finished(&s, id, Some("sha256:d")), "{id}");
        }
        for id in [
            "chat",
            "stop",
            "trigstop",
            "asked",
            "askedfail",
            "report",
            "reply",
        ] {
            assert!(!finished(&s, id, Some("sha256:d")), "{id}");
            assert_eq!(count_finished(&s, id).0, 0, "{id}");
        }
        let sev = |id: &str| -> String {
            let c = s.connection.lock().unwrap();
            c.query_row(
                "SELECT severity FROM notifications WHERE kind = 'run.finished' AND run_id = ?1",
                [id],
                |r| r.get(0),
            )
            .unwrap()
        };
        assert_eq!(
            (
                sev("trig").as_str(),
                sev("parked").as_str(),
                sev("failed").as_str()
            ),
            ("info", "info", "warn")
        );
    }

    #[test]
    fn a_run_not_yet_terminal_gets_no_run_finished() {
        let s = store();
        put_run(&s, "live", Some("broker:vam.schedule"), "RUNNING", None);
        assert!(!finished(&s, "live", None));
    }

    #[test]
    fn run_finished_is_idempotent_fills_the_digest_and_survives_run_end() {
        let s = store();
        put_run(&s, "t", Some("broker:vam.schedule"), "SUCCEEDED", None);
        assert!(finished(&s, "t", None));
        assert!(!finished(&s, "t", None));
        assert_eq!(count_finished(&s, "t"), (1, 1));
        assert!(!finished(&s, "t", Some("sha256:late")));
        assert!(!finished(&s, "t", Some("sha256:other")));
        assert_eq!(count_finished(&s, "t"), (1, 1));
        let c = s.connection.lock().unwrap();
        let d: Option<String> = c
            .query_row(
                "SELECT receipt_digest FROM notifications WHERE run_id = 't'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(d.as_deref(), Some("sha256:late"));
        resolve_for_run(&c, "t", "run_ended").unwrap();
        let open: i64 = c
            .query_row(
                "SELECT COUNT(*) FROM notifications WHERE run_id = 't' AND resolved_at IS NULL",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(open, 1);
    }

    fn facts(child: &str, succeeded: bool) -> DelegationFacts {
        DelegationFacts {
            asking_user_id: "u".into(),
            child_run_id: child.into(),
            by_run_id: "run-by".into(),
            by_agent_urn: "urn:vam:agent:local/acme/primary".into(),
            thread_id: "th-1".into(),
            space_id: None,
            child_agent_urn: "urn:vam:agent:local/acme/helper".into(),
            receipt_digest: Some("sha256:r".into()),
            succeeded,
        }
    }

    #[test]
    fn request_received_is_recorded_without_the_message() {
        let s = store();
        let asker = s.create_user("ada", "ada").unwrap().user_id;
        let to = s.create_user("bob", "bob").unwrap().user_id;
        s.set_display_name(&asker, Some("Ada Rao")).unwrap();
        let secret_text = "please send the contract";
        let c = s.connection.lock().unwrap();
        let RecordOutcome::Inserted(id) = record_request_received(
            &c,
            "rq_1",
            &asker,
            &to,
            "sp_b",
            "th_b",
            "urn:vam:agent:a/b/c",
        )
        .unwrap() else {
            panic!("inserted")
        };
        // The same request records nothing twice.
        assert!(matches!(
            record_request_received(&c, "rq_1", &asker, &to, "sp_b", "th_b", "urn:vam:agent:a/b/c")
                .unwrap(),
            RecordOutcome::Updated(u) if u == id
        ));
        drop(c);
        let j = s.get_notification(&to, &id).unwrap().to_json();
        assert_eq!(j["kind"], "request.received");
        assert_eq!(j["severity"], "action");
        assert_eq!(j["title"], "Request from Ada Rao");
        assert_eq!(j["action"]["verb"], "open");
        assert_eq!(j["action"]["target"]["id"], "th_b");
        assert_eq!(j["threadId"], "th_b");
        assert!(!j.to_string().contains(secret_text));
        assert!(Kind::ALL.contains(&Kind::RequestReceived));
        assert_eq!(Kind::parse("request.received"), Some(Kind::RequestReceived));
        // A decision kind (AC2): only the request's end clears it.
        assert!(Kind::RequestReceived.is_decision());
    }

    /// A stored open request from `ann` (asker) to `bob`, with bob's `request.received`.
    fn open_request(s: &SqliteWorkflowStore) -> (String, String) {
        let asker = s.create_user("ann", "ann").unwrap().user_id;
        let to = s.create_user("bob", "bob").unwrap().user_id;
        s.set_display_name(&to, Some("Bob Ray")).unwrap();
        let c = s.connection.lock().unwrap();
        crate::requests::insert_request_on(
            &c,
            &crate::requests::NewRequest {
                request_id: "rq_9".into(),
                from_user_id: asker.clone(),
                from_run_id: "run-ann".into(),
                from_space_id: "sp_a".into(),
                from_thread_id: "th_a".into(),
                to_user_id: to.clone(),
                to_space_id: "sp_b".into(),
                to_thread_id: "th_b".into(),
                message: "send me the contract".into(),
                message_digest: "sha256:00".into(),
                caller_json: None,
            },
        )
        .unwrap();
        record_request_received(
            &c,
            "rq_9",
            &asker,
            &to,
            "sp_b",
            "th_b",
            "urn:vam:agent:a/b/c",
        )
        .unwrap();
        (asker, to)
    }

    #[test]
    fn request_replied_and_declined_are_recorded_without_her_words() {
        use crate::requests::End;
        assert!(Kind::ALL.contains(&Kind::RequestReplied));
        assert!(Kind::ALL.contains(&Kind::RequestDeclined));
        assert_eq!(Kind::parse("request.replied"), Some(Kind::RequestReplied));
        assert_eq!(Kind::parse("request.declined"), Some(Kind::RequestDeclined));
        assert_eq!(Kind::ALL.len(), 25);
        let ends = [
            (
                End::Replied {
                    text: "SECRET-REPLY".into(),
                    run: "r".into(),
                },
                "request.replied",
                "Reply from Bob Ray",
            ),
            (
                End::Declined {
                    reason: Some("SECRET-REASON".into()),
                    run: "r".into(),
                },
                "request.declined",
                "Bob Ray declined your request",
            ),
            (
                End::Expired,
                "request.declined",
                "Your request to Bob Ray expired",
            ),
            (
                End::Closed,
                "request.declined",
                "Your request to Bob Ray could not be delivered",
            ),
        ];
        for (end, kind, title) in ends {
            let s = store();
            let (asker, _) = open_request(&s);
            {
                let c = s.connection.lock().unwrap();
                assert!(crate::requests::end_on(&c, "rq_9", &end, 100)
                    .unwrap()
                    .is_some());
            }
            let rows = s
                .list_notifications(&asker, &ListFilter::default(), None, 10)
                .unwrap();
            assert_eq!(rows.len(), 1, "{end:?}");
            let j = rows[0].to_json();
            assert_eq!(j["kind"], kind);
            assert_eq!(j["severity"], "info");
            assert_eq!(j["title"], title);
            assert_eq!(j["action"]["verb"], "open");
            assert_eq!(j["action"]["target"]["id"], "th_a");
            assert_eq!(j["runId"], "run-ann");
            let text = j.to_string();
            assert!(!text.contains("SECRET"), "{text}");
            assert!(!text.contains("send me the contract"), "{text}");
        }
    }

    #[test]
    fn request_received_is_a_decision_kind_cleared_only_by_the_end() {
        let s = store();
        let (asker, to) = open_request(&s);
        let id = s
            .list_notifications(&to, &ListFilter::default(), None, 10)
            .unwrap()[0]
            .id
            .clone();
        // `/acted` cannot clear it.
        let err = s.mark_notification_acted(&to, &id, "app").unwrap_err();
        assert!(
            err.to_string()
                .contains("decide_required: answer or decline it in the request thread"),
            "{err}"
        );
        assert!(s.get_notification(&to, &id).unwrap().resolved_at.is_none());
        // The end clears it, with the end state as the reason, once.
        {
            let c = s.connection.lock().unwrap();
            let end = crate::requests::End::Declined {
                reason: None,
                run: "r".into(),
            };
            assert!(crate::requests::end_on(&c, "rq_9", &end, 100)
                .unwrap()
                .is_some());
            assert!(crate::requests::end_on(&c, "rq_9", &end, 101)
                .unwrap()
                .is_none());
        }
        let row = s.get_notification(&to, &id).unwrap();
        assert!(row.resolved_at.is_some());
        assert_eq!(row.resolved_reason.as_deref(), Some("declined"));
        // The asker's notice is theirs to clear like any non-decision kind.
        let notice = s
            .list_notifications(&asker, &ListFilter::default(), None, 10)
            .unwrap()[0]
            .id
            .clone();
        assert!(s.mark_notification_acted(&asker, &notice, "app").is_ok());
    }

    #[test]
    fn report_and_delegation_records_are_idempotent_by_child_run() {
        let s = store();
        let c = s.connection.lock().unwrap();
        let RecordOutcome::Inserted(a) = record_report(&c, &facts("c1", true)).unwrap() else {
            panic!()
        };
        assert!(
            matches!(record_report(&c, &facts("c1", true)).unwrap(), RecordOutcome::Updated(id) if id == a)
        );
        let RecordOutcome::Inserted(w) = record_report(&c, &facts("c2", false)).unwrap() else {
            panic!()
        };
        let RecordOutcome::Inserted(d) =
            record_delegation_end(&c, Kind::DelegationStopped, &facts("c3", false)).unwrap()
        else {
            panic!()
        };
        let RecordOutcome::Inserted(e) =
            record_delegation_end(&c, Kind::DelegationExpired, &facts("c4", false)).unwrap()
        else {
            panic!()
        };
        assert!(record_delegation_end(&c, Kind::RunFinished, &facts("c5", false)).is_err());
        drop(c);
        let ok = s.get_notification("u", &a).unwrap();
        assert_eq!(ok.count, 2);
        let j = ok.to_json();
        assert_eq!(j["severity"], "info");
        assert_eq!(j["threadId"], "th-1");
        assert_eq!(j["action"]["verb"], "open");
        assert_eq!(j["action"]["target"]["id"], "th-1");
        assert_eq!(j["via"]["delegation"]["byRunId"], "run-by");
        assert_eq!(
            j["via"]["delegation"]["byAgentUrn"],
            "urn:vam:agent:local/acme/primary"
        );
        assert_eq!(j["via"]["delegation"]["threadId"], "th-1");
        for id in [&w, &d, &e] {
            assert_eq!(
                s.get_notification("u", id).unwrap().to_json()["severity"],
                "warn"
            );
        }
    }

    #[test]
    fn a_foreign_id_is_not_found_on_every_call() {
        let s = store();
        let RecordOutcome::Inserted(id) = put(&s, &new("u", "k", "a1")) else {
            panic!()
        };
        assert!(s.get_notification("bob", &id).is_err());
        assert!(s.mark_notification_read("bob", &id).is_err());
        assert!(s.mark_notification_acted("bob", &id, "api").is_err());
        let (counts, _) = s.notification_summary("bob").unwrap();
        assert_eq!((counts.action, counts.unread), (0, 0));
    }

    #[test]
    fn a_decision_kind_cannot_be_marked_acted() {
        let s = store();
        let RecordOutcome::Inserted(id) = put(&s, &new("u", "k", "a1")) else {
            panic!()
        };
        let err = s.mark_notification_acted("u", &id, "cli").unwrap_err();
        assert!(err.to_string().contains("decide_required"), "{err}");
    }

    #[test]
    fn a_failing_record_rolls_the_caller_back() {
        let s = store();
        let c = s.connection.lock().unwrap();
        let tx = c.unchecked_transaction().unwrap();
        tx.execute(
            "INSERT INTO notification_migrations (name) VALUES ('probe')",
            [],
        )
        .unwrap();
        let mut bad = new("u", "k", "a1");
        bad.user_id = String::new();
        // NOT NULL holds, so force a failure with an invalid severity through the table check.
        let r = tx.execute(
            "INSERT INTO notifications (id, user_id, kind, severity, subject_key, title, body, action, created_at, updated_at)
             VALUES ('x','u','k','bogus','s','t','b','{}',1,1)",
            [],
        );
        assert!(r.is_err());
        drop(tx);
        let n: i64 = c
            .query_row(
                "SELECT COUNT(*) FROM notification_migrations WHERE name = 'probe'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 0);
    }

    fn budget_hits(s: &SqliteWorkflowStore, id: &str) -> i64 {
        let c = s.connection.lock().unwrap();
        c.query_row(
            "SELECT COUNT(*) FROM notifications WHERE kind = 'budget.hit' AND run_id = ?1",
            [id],
            |r| r.get(0),
        )
        .unwrap()
    }

    #[test]
    fn budget_hit_duration_stop_is_one_record_and_no_run_finished() {
        let s = store();
        let spec = r#"{"maxDuration":"1s"}"#;
        put_run(&s, "r-dur", None, "RUNNING", None);
        {
            let c = s.connection.lock().unwrap();
            c.execute(
                "UPDATE runs SET spec_json = ?2, active_since = 1 WHERE run_id = ?1",
                params!["r-dur", spec],
            )
            .unwrap();
        }
        let stopped = s.expire_over_active_budget(1_000).unwrap();
        if stopped.is_empty() {
            // The spec shape differs: drive the same transaction by the field the store reads.
            panic!("the duration budget did not stop the run; fix the spec fixture");
        }
        assert_eq!(budget_hits(&s, "r-dur"), 1);
        // Another pass stops nothing and adds nothing.
        s.expire_over_active_budget(2_000).unwrap();
        assert_eq!(budget_hits(&s, "r-dur"), 1);
        // The run is FAILED, which would normally earn `run.finished`: the duration stop does not.
        assert!(!finished(&s, "r-dur", Some("digest")));
        assert_eq!(count_finished(&s, "r-dur"), (0, 0));
        let sev: String = s
            .connection
            .lock()
            .unwrap()
            .query_row(
                "SELECT severity FROM notifications WHERE kind = 'budget.hit'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(sev, "warn");
    }

    #[test]
    fn budget_hit_spend_refusal_is_one_record_per_run() {
        let s = store();
        put_run(&s, "r-spend", None, "RUNNING", None);
        assert!(s.record_spend_budget_hit("r-spend").unwrap());
        assert!(!s.record_spend_budget_hit("r-spend").unwrap());
        assert!(!s.record_spend_budget_hit("r-spend").unwrap());
        assert_eq!(budget_hits(&s, "r-spend"), 1);
        // A run the store does not know adds nothing.
        assert!(!s.record_spend_budget_hit("r-none").unwrap());
        // A spend refusal does not stop the run: its end still gets `run.finished` if wanted.
        s.update_run_state("r-spend", "FAILED").unwrap();
        assert!(finished(&s, "r-spend", None));
        // Both points on one run leave one record.
        let c = s.connection.lock().unwrap();
        assert!(!record_budget_hit(&c, "r-spend", BudgetPoint::Duration).unwrap());
    }

    fn put_grant(s: &SqliteWorkflowStore, owner: &str) -> String {
        let (rec, _) = s
            .insert_grant_credential(&crate::credentials::GrantInsert {
                name: "g".into(),
                owner_user_id: owner.into(),
                holder: "broker:b1".into(),
                target_kind: "agent".into(),
                target_id: "urn:a".into(),
                constraints_json: "{}".into(),
                issued_via: "approval".into(),
                source_run_id: None,
                tool_name: Some("t".into()),
                scopes: vec![],
                expires_at: now() + 86_400,
            })
            .unwrap();
        rec.key_id
    }

    fn expiring_state(s: &SqliteWorkflowStore, grant: &str) -> (Option<String>, bool) {
        let c = s.connection.lock().unwrap();
        c.query_row(
            "SELECT resolved_reason, acted_at IS NOT NULL FROM notifications
             WHERE kind = 'grant.expiring' AND grant_id = ?1",
            [grant],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap()
    }

    fn put_expiring(s: &SqliteWorkflowStore, owner: &str) -> String {
        let g = put_grant(s, owner);
        let c = s.connection.lock().unwrap();
        record_grant_expiring(&c, &g, owner, "t", "run-x", now() + 100).unwrap();
        g
    }

    #[test]
    fn grant_expiring_is_acted_when_the_grant_is_revoked() {
        let s = store();
        let owner = s.create_user("o", "o").unwrap().user_id;
        // The owner's revoke (and the broker's RevokeRunGrant, which calls it).
        let g = put_expiring(&s, &owner);
        assert_eq!(expiring_state(&s, &g), (None, false));
        s.revoke_api_key_for_owner(&g, &owner).unwrap();
        assert_eq!(expiring_state(&s, &g), (Some("acted".into()), true));
        // Revoking every key of a deactivated owner.
        let g2 = put_expiring(&s, &owner);
        s.revoke_api_keys_for_owner(&owner).unwrap();
        assert_eq!(expiring_state(&s, &g2), (Some("acted".into()), true));
    }

    #[test]
    fn grant_expiring_is_expired_by_the_sweep_at_expiry() {
        let s = store();
        let owner = s.create_user("o", "o").unwrap().user_id;
        let g = put_expiring(&s, &owner);
        s.sweep_expiring_grants(now() + 50).unwrap();
        assert_eq!(expiring_state(&s, &g), (None, false));
        s.sweep_expiring_grants(now() + 90_000).unwrap();
        assert_eq!(expiring_state(&s, &g), (Some("expired".into()), false));
    }

    #[test]
    fn trigger_notices_count_up_per_grant_and_day() {
        let s = store();
        let owner = s.create_user("o", "o").unwrap().user_id;
        let g = put_grant(&s, &owner);
        s.record_trigger_notice("b1", &g, TriggerNotice::Skipped("the workspace was busy"))
            .unwrap();
        s.record_trigger_notice("b1", &g, TriggerNotice::Skipped("the workspace was busy"))
            .unwrap();
        s.record_trigger_notice("b1", &g, TriggerNotice::Queued)
            .unwrap();
        // A grant of another broker, or none, adds nothing.
        s.record_trigger_notice("other", &g, TriggerNotice::Queued)
            .unwrap();
        s.record_trigger_notice("b1", "nope", TriggerNotice::Queued)
            .unwrap();
        let c = s.connection.lock().unwrap();
        let rows: Vec<(String, String, i64, String)> = c
            .prepare("SELECT kind, severity, count, user_id FROM notifications ORDER BY kind")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(
            rows,
            vec![
                (
                    "trigger.fired".to_string(),
                    "info".to_string(),
                    1,
                    owner.clone()
                ),
                ("trigger.skipped".to_string(), "warn".to_string(), 2, owner),
            ]
        );
    }

    #[test]
    fn titles_and_bodies_fit_and_carry_no_agent_text() {
        for kind in Kind::ALL {
            let (t, b) = render(kind, &"a".repeat(300), &"d".repeat(900), Some(5));
            assert!(t.chars().count() <= MAX_TITLE_CHARS);
            assert!(b.chars().count() <= MAX_BODY_CHARS);
        }
        assert_eq!(Kind::parse("run.finished"), Some(Kind::RunFinished));
    }

    #[test]
    fn the_list_is_ordered_in_three_tiers_and_pages() {
        let s = store();
        {
            let c = s.connection.lock().unwrap();
            for (i, (sev, read, resolved, at)) in [
                ("action", None, None, 10),
                ("action", None, None, 20),
                ("info", None, None, 30),
                ("info", None, None, 40),
                ("info", Some(5), None, 50),
                ("action", None, Some(9), 60),
            ]
            .into_iter()
            .enumerate()
            {
                c.execute(
                    "INSERT INTO notifications (id, user_id, kind, severity, subject_key, title,
                        body, action, created_at, updated_at, read_at, resolved_at)
                     VALUES (?1, 'u', 'approval.pending', ?2, ?1, 't', 'b', '{}', ?3, ?3, ?4, ?5)",
                    params![format!("n{i}"), sev, at, read, resolved],
                )
                .unwrap();
            }
        }
        let f = ListFilter::default();
        let all = s.list_notifications("u", &f, None, 100).unwrap();
        let ids: Vec<_> = all.iter().map(|r| r.id.as_str()).collect();
        // unresolved action oldest first, unread newest first, then read newest first
        assert_eq!(ids, ["n0", "n1", "n5", "n3", "n2", "n4"].map(|x| x));
        let page = s.list_notifications("u", &f, None, 2).unwrap();
        let cur = SqliteWorkflowStore::notification_keyset(page.last().unwrap());
        let next = s.list_notifications("u", &f, Some(cur), 2).unwrap();
        assert_eq!(next[0].id, "n5");
        assert!(all.iter().all(|r| !r.id.is_empty()));
        let open = s
            .list_notifications(
                "u",
                &ListFilter {
                    open_only: true,
                    ..Default::default()
                },
                None,
                100,
            )
            .unwrap();
        assert!(open.iter().all(|r| r.resolved_at.is_none()));
        assert!(s
            .get_notification("u", "n0")
            .unwrap()
            .first_shown_at
            .is_some());
    }

    #[test]
    fn prune_keeps_unresolved_actions_and_enforces_retention_and_cap() {
        let s = store();
        let day = 86_400;
        let now = 1_000 * day;
        {
            let c = s.connection.lock().unwrap();
            let ins = |id: &str, sev: &str, read: Option<i64>, resolved: Option<i64>| {
                c.execute(
                    "INSERT INTO notifications (id, user_id, kind, severity, subject_key, title,
                        body, action, created_at, updated_at, read_at, resolved_at)
                     VALUES (?1, 'u', 'run.finished', ?2, ?1, 't', 'b', '{}', 1, 1, ?3, ?4)",
                    params![id, sev, read, resolved],
                )
                .unwrap();
            };
            ins("keep-open", "action", None, None);
            ins("info-old", "info", Some(now - 31 * day), None);
            ins("info-new", "info", Some(now - 29 * day), None);
            ins("warn-60", "warn", Some(now - 60 * day), None);
            ins("warn-91", "warn", None, Some(now - 91 * day));
            ins("unread-info", "info", None, None);
        }
        assert_eq!(s.prune_notifications(now).unwrap(), 2);
        let left: Vec<String> = {
            let c = s.connection.lock().unwrap();
            let mut st = c
                .prepare("SELECT id FROM notifications ORDER BY id")
                .unwrap();
            let v = st
                .query_map([], |r| r.get(0))
                .unwrap()
                .collect::<Result<_, _>>();
            v.unwrap()
        };
        assert_eq!(left, ["info-new", "keep-open", "unread-info", "warn-60"]);
        {
            let c = s.connection.lock().unwrap();
            for i in 0..2_005 {
                c.execute(
                    "INSERT INTO notifications (id, user_id, kind, severity, subject_key, title,
                        body, action, created_at, updated_at, read_at, resolved_at)
                     VALUES (?1, 'cap', 'run.finished', 'info', ?1, 't', 'b', '{}', ?2, ?2, ?3, NULL)",
                    params![format!("c{i}"), i, now],
                )
                .unwrap();
            }
        }
        s.prune_notifications(now).unwrap();
        let n: i64 = {
            let c = s.connection.lock().unwrap();
            c.query_row(
                "SELECT COUNT(*) FROM notifications WHERE user_id = 'cap'",
                [],
                |r| r.get(0),
            )
            .unwrap()
        };
        assert_eq!(n, MAX_ROWS_PER_USER);
    }

    #[test]
    fn stored_keys_with_approvals_write_gain_the_notification_scopes_once() {
        let s = store();
        {
            let c = s.connection.lock().unwrap();
            c.execute("DELETE FROM notification_migrations", [])
                .unwrap();
            for (id, scopes, revoked) in [
                ("k1", r#"["approvals:write"]"#, None),
                ("k2", r#"["runs:write"]"#, None),
                ("k3", r#"["approvals:write"]"#, Some(1)),
            ] {
                c.execute(
                    "INSERT INTO api_keys (key_id, name, sha256_secret, principal, scopes, created_at, revoked_at)
                     VALUES (?1, 'n', ?1, 'p', ?2, 1, ?3)",
                    params![id, scopes, revoked],
                )
                .unwrap();
            }
            migrate_key_scopes(&c).unwrap();
            let get = |id: &str| -> String {
                c.query_row("SELECT scopes FROM api_keys WHERE key_id = ?1", [id], |r| {
                    r.get(0)
                })
                .unwrap()
            };
            assert!(get("k1").contains("notifications:read"));
            assert!(get("k1").contains("notifications:write"));
            assert!(!get("k2").contains("notifications"));
            assert!(!get("k3").contains("notifications"));
            c.execute(
                "UPDATE api_keys SET scopes = '[\"approvals:write\"]' WHERE key_id = 'k1'",
                [],
            )
            .unwrap();
            migrate_key_scopes(&c).unwrap();
            assert!(!get("k1").contains("notifications"));
        }
    }

    #[test]
    fn a_needs_reauth_notification_carries_the_connect_denial_in_one_field() {
        let s = store();
        let outcome = {
            let c = s.connection.lock().unwrap();
            record_connection_needs_reauth(&c, "u", "microsoft-365", "Microsoft 365").unwrap()
        };
        let RecordOutcome::Inserted(id) = outcome else {
            panic!("expected an insert")
        };
        let json = s.get_notification("u", &id).unwrap().to_json();
        let denial = &json["denial"];
        assert_eq!(denial["reason"], "CONNECTOR_NOT_CONNECTED");
        assert_eq!(denial["subject"], "microsoft-365");
        assert_eq!(denial["fix"]["change"], "CONNECT_CONNECTOR");
        assert_eq!(denial["fix"]["who"], "SELF");
        assert_eq!(denial["fix"]["callerCanApply"], true);
        // The action keeps what it always had; the denial is not repeated inside it.
        assert_eq!(json["action"]["verb"], "open");
        assert_eq!(json["action"]["target"]["id"], "microsoft-365");
        assert!(json["action"].get("denial").is_none());
        // A notification of another kind has no denial field.
        let other = s
            .get_notification("u", &{
                let RecordOutcome::Inserted(id) = put(&s, &new("u", "k", "a1")) else {
                    panic!()
                };
                id
            })
            .unwrap()
            .to_json();
        assert!(other.get("denial").is_none());
    }
}
