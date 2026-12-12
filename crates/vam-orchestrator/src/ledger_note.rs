//! The host plan note (ledger views LV2, `design/ledger-views.md`): with `context.ledgerNote` on,
//! vamd writes the board note the model sees, from the thread's plan rows and the run's background
//! jobs waiting for review. The inference broker adds it to each main request after the thread
//! recorder has seen the request, so it is never stored (LV-R14).
//!
//! Renderer rule (N6, LV-R17): this module reads only plan rows and background job rows. It never
//! reaches the memory tool, the memory broker or the pinned brief; a unit test checks its imports.

use rusqlite::{params, Connection};
use vam_spec::compaction::NOTE_PLAN_CAP;

use crate::error::OrchestratorError;
use crate::task_board::BoardStep;
use crate::workflow::SqliteWorkflowStore;

/// Most bytes of one step's content in the note (LV-R16).
pub const CONTENT_CAP: usize = 120;

/// The note for the run now bound to `session_id`, or `None` when the run has the switch off,
/// has no thread board, or is not bound. Read for every request, never cached.
pub fn note_for_session(
    store: &SqliteWorkflowStore,
    session_id: &str,
) -> Result<Option<String>, OrchestratorError> {
    let on = crate::thread_recorder::session_harness(store, session_id)
        .map(|h| h.context.ledger_note)
        .unwrap_or(false);
    if !on {
        return Ok(None);
    }
    let Some(scope) = crate::task_board::scope_for_session(store, session_id) else {
        return Ok(None);
    };
    let Some(board) = crate::task_board::read_board(store, &scope.space_id, &scope.thread_id)?
    else {
        return Ok(None);
    };
    let waiting = {
        let conn = store
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        jobs_in_review(&conn, &scope.run_id)?
    };
    Ok(Some(render(board.version, &board.steps, &waiting)))
}

/// Plan steps of the run's background jobs that are ready for review.
fn jobs_in_review(conn: &Connection, run_id: &str) -> Result<Vec<String>, OrchestratorError> {
    let mut statement = conn.prepare(
        "SELECT COALESCE(plan_step, '') FROM background_jobs
         WHERE parent_run_id = ?1 AND state = ?2 ORDER BY created_at, job_id",
    )?;
    let rows = statement.query_map(params![run_id, crate::background::STATE_REVIEW], |r| {
        r.get::<_, String>(0)
    })?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

fn cut(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Fixed-shape lines (LV-R16): a header, one line per step, one line per job in review. At most
/// [`NOTE_PLAN_CAP`] bytes: completed steps go first, then the last lines; no line is cut.
pub fn render(version: i64, steps: &[BoardStep], waiting: &[String]) -> String {
    let header = format!("Board v{version} (from vamd):");
    let step_line = |s: &BoardStep| {
        let content = one_line(&s.content);
        format!(
            "{}. [{}] {} ({})",
            s.position,
            s.state,
            cut(&content, CONTENT_CAP),
            cut(&one_line(&s.assignee), 64)
        )
    };
    let wait_line = |step: &String| {
        let step = one_line(step);
        if step.is_empty() {
            "Waiting: a background job is ready for review".to_string()
        } else {
            format!(
                "Waiting: background job for step {} is ready for review",
                cut(&step, 32)
            )
        }
    };
    let mut kept: Vec<(bool, String)> = steps
        .iter()
        .map(|s| (s.state == "completed", step_line(s)))
        .chain(waiting.iter().map(|w| (false, wait_line(w))))
        .collect();
    let size = |lines: &[(bool, String)]| {
        header.len() + lines.iter().map(|(_, l)| l.len() + 1).sum::<usize>()
    };
    while size(&kept) > NOTE_PLAN_CAP {
        if let Some(i) = kept.iter().position(|(done, _)| *done) {
            kept.remove(i);
        } else {
            kept.pop();
        }
    }
    let mut out = header;
    for (_, line) in kept {
        out.push('\n');
        out.push_str(&line);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(position: i64, state: &str, content: &str) -> BoardStep {
        BoardStep {
            id: position.to_string(),
            position,
            content: content.to_string(),
            state: state.to_string(),
            assignee: "self".to_string(),
            note: None,
            agent_state: state.to_string(),
            link: None,
            updated_at: 0,
        }
    }

    #[test]
    fn the_note_has_fixed_lines() {
        let note = render(
            3,
            &[
                step(1, "completed", "Load ledger"),
                step(2, "in_progress", "Match\ninvoices"),
            ],
            &["2".to_string()],
        );
        assert_eq!(
            note,
            "Board v3 (from vamd):\n1. [completed] Load ledger (self)\n2. [in_progress] Match invoices (self)\nWaiting: background job for step 2 is ready for review"
        );
    }

    #[test]
    fn the_note_drops_done_rows_first_and_never_cuts_a_line() {
        let long = "é".repeat(200);
        let mut steps: Vec<BoardStep> = (1..=60)
            .map(|n| step(n, if n <= 30 { "completed" } else { "pending" }, &long))
            .collect();
        steps.push(step(61, "pending", "last"));
        let note = render(1, &steps, &[]);
        assert!(note.len() <= NOTE_PLAN_CAP, "{}", note.len());
        assert!(!note.contains("[completed]"), "done rows go first");
        for line in note.lines().skip(1) {
            assert!(line.ends_with("(self)"), "cut line: {line}");
            assert!(line.len() <= CONTENT_CAP + 40);
        }
    }

    #[test]
    fn the_renderer_imports_no_memory_path() {
        let source = include_str!("ledger_note.rs");
        let code = source.split("#[cfg(test)]").next().unwrap_or_default();
        for line in code.lines().filter(|l| l.trim_start().starts_with("use ")) {
            assert!(!line.contains("memory"), "N6: {line}");
        }
        for banned in ["memory_tool", "memory_broker", "pinned_brief", "vam_memory"] {
            assert!(!code.contains(banned), "N6: {banned}");
        }
    }
}
