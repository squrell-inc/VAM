//! The person's own words of a run: its text without a frame VAM put in front of it
//! (spec/features/assistant/5-prepared-threads.md, TM-R510). Memory asks here, and so
//! should each new reader of what the person said.
//!
//! Two frames can stand there: the question of a prepared thread and the request in a
//! colleague's request thread. A frame is cut only at the very start, and only from a run VAM
//! put it in, so a tag a person typed stays theirs. A tag further down is never looked for.

use rusqlite::{params, OptionalExtension};

use crate::whose_words::FIRST_RUN_OF_CHAT;
use crate::workflow::SqliteWorkflowStore;

/// Which of a run's texts the caller holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Text {
    /// The one stored with the run. It never holds a prepared thread's question.
    Stored,
    /// The words as the agent got them, with a prepared thread's question in front (not the
    /// replay of older turns around them).
    Given,
}

/// What the person typed. `None` when that can't be told, so the caller has nothing of theirs.
pub fn own_words<'a>(
    store: &SqliteWorkflowStore,
    run_id: &str,
    which: Text,
    text: &'a str,
) -> Option<&'a str> {
    let (spec_json, _, _) = store.get_run_spec_context(run_id).ok()?;
    let spec =
        vam_spec::encoding::json_to_proto::<vam_spec::v1::RunSpec>("vam.v1.RunSpec", &spec_json?)
            .ok()?;
    if which == Text::Given {
        if let Some(question) =
            crate::open_thread::question(store, &spec.space_id, &spec.thread_id).ok()?
        {
            let rest = text
                .strip_prefix(&question)
                .and_then(|rest| rest.strip_prefix("\n\n"));
            if let Some(rest) = rest {
                return Some(rest);
            }
        }
    }
    let connection = store.connection.lock().ok()?;
    let request_id: Option<String> = connection
        .query_row(
            "SELECT origin_request_id FROM threads WHERE space_id = ?1 AND thread_id = ?2",
            params![spec.space_id, spec.thread_id],
            |row| row.get(0),
        )
        .optional()
        .ok()?
        .flatten();
    let Some(request_id) = request_id else {
        return Some(text);
    };
    // VAM puts the request in front in the thread's first run only.
    let first: Option<String> = connection
        .query_row(
            FIRST_RUN_OF_CHAT,
            params![spec.space_id, spec.thread_id],
            |row| row.get(0),
        )
        .optional()
        .ok()?;
    if first.as_deref() != Some(run_id) {
        return Some(text);
    }
    Some(after_request(text, &request_id).unwrap_or(text))
}

/// The text behind the frame of this request (`requests::fence`), when the text starts with one.
/// The request's words can't close the frame early: `neutralise` saw them.
fn after_request<'a>(text: &'a str, request_id: &str) -> Option<&'a str> {
    let (frame, rest) = text.split_once("\n</vam:request>\n\n")?;
    let names_it = frame.contains(&format!("\" request=\"{request_id}\" sent=\""));
    (frame.starts_with("<vam:request from=\"") && names_it).then_some(rest)
}
