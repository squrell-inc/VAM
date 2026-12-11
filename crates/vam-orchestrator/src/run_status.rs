//! `GET /v1/runs/{id}/status`: "where are you?" answered from stored rows (TB-R33 to R37).
//!
//! No model is called and the guest is never started, woken or messaged. Everything here is read
//! from the host's own rows in one pass over the store: the run row, the thread's task board,
//! the run's last `tool.invoked` event, its pending approvals and questions, its open requests,
//! its live delegations, its model usage rows and the route of its last `choose_route` pick. The thread log is never read.
//!
//! Every line is a fixed template over those rows (a state, an assignee label, a time, a count).
//! A line never carries a tool result, model text or a board note; the only agent text in one is
//! a step's `content`, cut to 120 chars, as the plan lines of TB-R11 do.

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};

use crate::error::OrchestratorError;
use crate::task_board::{line_text, read_steps, BoardStep};
use crate::workflow::SqliteWorkflowStore;

/// Most lines the route returns (TB-R35).
pub const LINES_MAX: usize = 10;
/// The longest step text or label a line carries, in chars (TB-R35).
const CONTENT_MAX: usize = 120;
const LABEL_MAX: usize = 80;

pub(crate) fn initialize_schema(connection: &Connection) -> Result<(), OrchestratorError> {
    // When a trajectory event was written, for `lastTool.at`; null on rows from before.
    crate::spaces::add_column_if_missing(connection, "workflow_outbox", "at", "INTEGER")?;
    connection.execute_batch(
        "CREATE INDEX IF NOT EXISTS idx_outbox_tool_invoked
            ON workflow_outbox(run_id, sequence) WHERE event_type = 'vam.v1.tool.invoked';",
    )?;
    Ok(())
}

/// One thing the run waits on (TB-R34).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wait {
    /// `approval`, `question`, `request` or `delegation`.
    pub kind: &'static str,
    pub id: String,
    /// The tool name, the person's display name or the agent's label.
    pub label: String,
    pub since: i64,
}

/// A board step with the label of who has it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepFact {
    pub step: BoardStep,
    pub who: String,
}

/// What the route reads, before it is worded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Facts {
    pub run_id: String,
    pub state: String,
    pub elapsed_sec: i64,
    pub steps: Vec<StepFact>,
    pub last_tool: Option<(String, Option<i64>)>,
    pub waiting: Vec<Wait>,
    pub cost_micros: i64,
    pub tokens: i64,
    /// The route of the run's last `run_routes` row (highest `seq`), if it picked one (TR-R25).
    pub route: Option<String>,
}

fn rfc3339(secs: i64) -> String {
    chrono::DateTime::from_timestamp(secs, 0)
        .map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
        .unwrap_or_default()
}

fn clock(secs: i64) -> String {
    chrono::DateTime::from_timestamp(secs, 0)
        .map(|t| t.format("%H:%M UTC").to_string())
        .unwrap_or_default()
}

/// A span as a short phrase: `under a minute`, `12 min`, `2 h 5 min`.
fn span(secs: i64) -> String {
    let secs = secs.max(0);
    let minutes = secs / 60;
    match minutes {
        0 => "under a minute".to_string(),
        1..=59 => format!("{minutes} min"),
        _ if minutes % 60 == 0 => format!("{} h", minutes / 60),
        _ => format!("{} h {} min", minutes / 60, minutes % 60),
    }
}

/// Who has a step, as a label, from the stored assignee. Text after `agent:` is the label vamd or
/// the agent wrote; `person:` is resolved by the caller to a display name.
fn assignee_label(assignee: &str, person: impl Fn(&str) -> Option<String>) -> String {
    match assignee {
        "self" => "the agent".to_string(),
        "background" => "a background agent".to_string(),
        other => {
            if let Some(name) = other.strip_prefix("agent:") {
                line_text(&name.replace('_', " "), LABEL_MAX)
            } else if let Some(id) = other.strip_prefix("person:") {
                person(id)
                    .map(|name| line_text(&name, LABEL_MAX))
                    .filter(|name| !name.is_empty())
                    .unwrap_or_else(|| "a colleague".to_string())
            } else {
                "the agent".to_string()
            }
        }
    }
}

/// The line of one step (TB-R35): its state, who has it and when it last changed.
pub fn step_status_line(step: &BoardStep, who: &str, now: i64) -> String {
    match step.state.as_str() {
        "pending" => "Not started".to_string(),
        "in_progress" => format!("In progress, {who}, {}", span(now - step.updated_at)),
        "blocked" => format!("Blocked, {who}"),
        "completed" => format!("Done by {who}, {}", clock(step.updated_at)),
        "canceled" => "Canceled".to_string(),
        "failed" => format!("Failed, {who}"),
        _ => "Not started".to_string(),
    }
}

/// The line of the current step: `Step 2 of 5: vendor check, Finance agent, running 12 min`.
fn current_line(step: &StepFact, total: usize, now: i64) -> String {
    format!(
        "Step {} of {total}: {}, {}, running {}",
        step.step.position,
        line_text(&step.step.content, CONTENT_MAX),
        step.who,
        span(now - step.step.updated_at)
    )
}

fn wait_line(wait: &Wait, now: i64) -> String {
    let age = span(now - wait.since);
    let label = line_text(&wait.label, LABEL_MAX);
    match wait.kind {
        "approval" => format!("Waiting for your approval of {label}, {age}"),
        "question" => format!("Waiting for your answer, {age}"),
        "request" => format!("Waiting for {label} to reply, {age}"),
        _ => format!("Waiting for {label} to report back, {age}"),
    }
}

/// The route's body from the facts read (TB-R33, R35).
pub fn render(facts: &Facts, now: i64) -> Value {
    let total = facts.steps.len();
    let current = facts.steps.iter().find(|s| s.step.state == "in_progress");
    let mut lines: Vec<String> = Vec::new();
    // The route line comes first and is never the one cut (TR-R25).
    let route_line = facts
        .route
        .as_deref()
        .map(vam_spec::triage::status_line)
        .filter(|line| !line.is_empty());
    if let Some(step) = current {
        lines.push(current_line(step, total, now));
    }
    lines.extend(facts.waiting.iter().map(|w| wait_line(w, now)));
    lines.truncate(LINES_MAX - usize::from(route_line.is_some()));
    if let Some(line) = route_line {
        lines.insert(0, line.to_string());
    }
    json!({
        "runId": facts.run_id,
        "state": facts.state,
        "elapsedSec": facts.elapsed_sec,
        "currentStep": current.map(|s| json!({
            "id": s.step.id,
            "content": s.step.content,
            "since": rfc3339(s.step.updated_at),
        })),
        "lastTool": facts.last_tool.as_ref().map(|(name, at)| json!({
            "name": name,
            "at": at.map(rfc3339),
        })),
        "waitingOn": facts.waiting.iter().map(|w| json!({
            "kind": w.kind,
            "id": w.id,
            "label": line_text(&w.label, LABEL_MAX),
            "since": rfc3339(w.since),
        })).collect::<Vec<_>>(),
        "spend": {"costMicros": facts.cost_micros, "tokens": facts.tokens},
        "steps": facts.steps.iter().map(|s| json!({
            "id": s.step.id,
            "content": s.step.content,
            "state": s.step.state,
            "assignee": s.step.assignee,
            "line": step_status_line(&s.step, &s.who, now),
        })).collect::<Vec<_>>(),
        "lines": lines,
    })
}

/// The run state as the API names it: upper case, without a `RUN_STATE_` prefix.
fn state_name(stored: &str) -> String {
    let upper = stored.to_ascii_uppercase();
    upper
        .strip_prefix("RUN_STATE_")
        .unwrap_or(&upper)
        .to_string()
}

/// What a run waits on, oldest first (TB-R34): its pending approvals and questions, its open
/// requests and its live delegations. `None` agent labels are filled by the caller.
struct Raw {
    waits: Vec<Wait>,
    /// Delegations whose label is the agent's display name, resolved after the store lock.
    delegations: Vec<(usize, String, String)>,
}

fn read_waits(conn: &Connection, run_id: &str) -> Result<Raw, OrchestratorError> {
    let mut waits: Vec<Wait> = Vec::new();
    let mut delegations: Vec<(usize, String, String)> = Vec::new();
    {
        let mut stmt = conn.prepare(
            "SELECT request_id, kind, tool_name, created_at FROM approvals
             WHERE run_id = ?1 AND decision IS NULL AND published = 1",
        )?;
        let rows = stmt.query_map(params![run_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
            ))
        })?;
        for row in rows {
            let (id, kind, tool, since) = row?;
            waits.push(Wait {
                kind: if crate::hitl::is_answer_kind(&kind) {
                    "question"
                } else {
                    "approval"
                },
                id,
                label: tool,
                since,
            });
        }
    }
    {
        let mut stmt = conn.prepare(
            "SELECT request_id, to_user_id, created_at FROM requests
             WHERE from_run_id = ?1 AND state = 'open'",
        )?;
        let rows = stmt.query_map(params![run_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })?;
        for row in rows {
            let (id, to_user_id, since) = row?;
            let label = crate::users::person_on(conn, &to_user_id)
                .map(|p| p.label)
                .filter(|l| !l.trim().is_empty())
                .unwrap_or_else(|| "a colleague".to_string());
            waits.push(Wait {
                kind: "request",
                id,
                label,
                since,
            });
        }
    }
    {
        let mut stmt = conn.prepare(
            "SELECT child_run_id, agent_urn, owner_user_id, created_at FROM delegations
             WHERE parent_run_id = ?1 AND state IN ('queued', 'running')",
        )?;
        let rows = stmt.query_map(params![run_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
            ))
        })?;
        for row in rows {
            let (id, agent_urn, owner, since) = row?;
            delegations.push((waits.len(), agent_urn, owner));
            waits.push(Wait {
                kind: "delegation",
                id,
                label: String::new(),
                since,
            });
        }
    }
    Ok(Raw { waits, delegations })
}

/// Reads every fact the route needs in one pass over the store (TB-R37). `NotFound` for a run
/// that does not exist.
pub fn read_facts(
    store: &SqliteWorkflowStore,
    run_id: &str,
    now: i64,
) -> Result<Facts, OrchestratorError> {
    let (facts, delegations) = {
        let conn = store
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        let (stored_state, spec_json, closed, since): (String, Option<String>, i64, Option<i64>) =
            conn.query_row(
                "SELECT state, spec_json, IFNULL(active_elapsed_secs, 0), active_since
                 FROM runs WHERE run_id = ?1",
                params![run_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .optional()?
            .ok_or_else(|| OrchestratorError::NotFound(format!("run '{run_id}' not found")))?;
        let state = state_name(&stored_state);
        let elapsed_sec = closed.saturating_add(since.map(|s| (now - s).max(0)).unwrap_or(0));

        // The board of the run's thread, as last known (TB-R36).
        let place = spec_json
            .and_then(|json| {
                vam_spec::encoding::json_to_proto::<vam_spec::v1::RunSpec>("vam.v1.RunSpec", &json)
                    .ok()
            })
            .map(|spec| {
                (
                    spec.space_id.trim().to_string(),
                    spec.thread_id.trim().to_string(),
                )
            })
            .filter(|(space, thread)| !space.is_empty() && !thread.is_empty());
        let steps = match &place {
            Some((space, thread)) => read_steps(&conn, space, thread)?,
            None => Vec::new(),
        };
        let steps = steps
            .into_iter()
            .map(|step| {
                let who = assignee_label(&step.assignee, |id| {
                    crate::users::person_on(&conn, id).map(|p| p.label)
                });
                StepFact { step, who }
            })
            .collect();

        let last_tool: Option<(String, Option<i64>)> = conn
            .query_row(
                "SELECT payload, at FROM workflow_outbox
                 WHERE run_id = ?1 AND event_type = ?2 ORDER BY sequence DESC LIMIT 1",
                params![run_id, crate::trajectory::EVENT_TOOL_INVOKED],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<i64>>(1)?)),
            )
            .optional()?
            .and_then(|(payload, at)| {
                let name = serde_json::from_str::<Value>(&payload)
                    .ok()?
                    .get("tool_name")?
                    .as_str()?
                    .to_string();
                Some((line_text(&name, LABEL_MAX), at))
            });

        let (cost_micros, tokens): (i64, i64) = conn.query_row(
            "SELECT IFNULL(SUM(cost_micro), 0), IFNULL(SUM(prompt_tokens + completion_tokens), 0)
             FROM run_models WHERE run_id = ?1",
            params![run_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;

        // The last route is a host fact read in the same pass (TR-R25, TB-R37).
        let route: Option<String> = conn
            .query_row(
                "SELECT route FROM run_routes WHERE run_id = ?1 ORDER BY seq DESC LIMIT 1",
                params![run_id],
                |row| row.get(0),
            )
            .optional()?;

        // A finished run waits on nothing (TB-R36).
        let raw = if crate::receipt::is_terminal(&state) {
            Raw {
                waits: Vec::new(),
                delegations: Vec::new(),
            }
        } else {
            read_waits(&conn, run_id)?
        };
        (
            Facts {
                run_id: run_id.to_string(),
                state,
                elapsed_sec,
                steps,
                last_tool,
                waiting: raw.waits,
                cost_micros,
                tokens,
                route,
            },
            raw.delegations,
        )
    };
    let mut facts = facts;
    // Agent labels come from the catalog, which takes the store lock itself.
    for (index, agent_urn, owner) in delegations {
        facts.waiting[index].label = crate::delegation::agent_label(store, &owner, &agent_urn);
    }
    facts.waiting.sort_by(|a, b| {
        a.since
            .cmp(&b.since)
            .then_with(|| a.kind.cmp(b.kind))
            .then_with(|| a.id.cmp(&b.id))
    });
    Ok(facts)
}

/// The route's body for a run (TB-R33). The caller has already checked who may read the run.
pub fn status_json(
    store: &SqliteWorkflowStore,
    run_id: &str,
    now: i64,
) -> Result<Value, OrchestratorError> {
    Ok(render(&read_facts(store, run_id, now)?, now))
}

#[cfg(test)]
mod tests;
