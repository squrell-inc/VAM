//! Background agents, BG1 W2: review, Discard, Stop, expiry and erase (spec BG-R14 to R21, R23,
//! R28 to R32, R34, R36).
//!
//! When the background run ends, [`on_run_state`] (called beside `delegation::on_run_state`)
//! compares the copy's files with the base and the main Space ([`compare`], over
//! `vam_storage::three_way`) and, in one store step, sets the job `review` and raises an approval
//! of kind `gate` with step id `background_review` on the background run. The run has already
//! ended, so the gate never resumes it: [`decide`] takes it before the playbook path in
//! `api/decide.rs`, `workflow.rs` sends its timeout to [`on_review_timeout`] and skips the
//! playbook lookup, and `expire_stale_approvals` leaves it alone.
//!
//! The card is built from host facts only: the title, the agent's final reply cut to 4 KiB and
//! labelled as its own words, at most 200 changed paths and 200 conflicts with their totals, and
//! the expiry. Never file contents.
//!
//! Every end of a job (Discard, Stop, expiry, a revoked agent) goes through [`settle`]: one
//! store step that sets the state, settles the gate, writes the event and the host record and,
//! when the copy's run has ended, drops the copy's rows. The tree goes after the commit.

use super::*;
use crate::error::{ApprovalRecord, StoredApproval};
use vam_storage::{
    Change, ChunkStore, Drive9Error, Drive9Layout, ManifestFile, ManifestManager, ThreeWay,
};

/// Step id of the review gate (BG-R19).
pub const REVIEW_STEP: &str = "background_review";
/// How long an unreviewed copy lives: 7 days from `review_at` (locked decision 8).
pub const REVIEW_SECS: i64 = 7 * 24 * 60 * 60;
/// Most paths the card lists, per list; the total is always given (BG-R20).
pub const MAX_LISTED_PATHS: usize = 200;
/// The agent's final reply is cut to this many bytes on the card (BG-R20).
pub const CARD_REPLY_BYTES: u64 = 4 * 1024;
/// The card's first line for a job that failed (BG-R17).
pub const FAILED_LINE: &str = "The background job failed";
/// What the card calls the reply: the host relays it, it does not vouch for it.
pub const REPLY_LABEL: &str = "the background agent's own words, not checked by VAM";

/// The review is ready (or the job failed), the job was discarded, the job expired (BG-R32).
pub const EVENT_REVIEW_READY: &str = "vam.v1.background.review_ready";
pub const EVENT_DISCARDED: &str = "vam.v1.background.discarded";
pub const EVENT_EXPIRED: &str = "vam.v1.background.expired";
/// The host record of a decision, a stop or an expiry (BG-R36): a host-written line with the
/// board's form (`by: "host"`, `line`), written to the same run as the event.
pub const EVENT_RECORD: &str = "vam.v1.background.record";

pub(super) fn now() -> i64 {
    crate::catalog::unix_timestamp()
}

pub(super) fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

// ---------------------------------------------------------------------------------------------
// Events written in a store step and told to the event bus after it commits
// ---------------------------------------------------------------------------------------------

pub(super) struct Emitted {
    run_id: String,
    seq: i64,
    event_type: &'static str,
    payload: String,
}

pub(super) fn append_json(
    tx: &Connection,
    run_id: &str,
    event_type: &'static str,
    payload: &serde_json::Value,
) -> rusqlite::Result<Emitted> {
    let payload = payload.to_string();
    tx.execute(
        "INSERT INTO workflow_outbox (run_id, event_type, payload) VALUES (?1, ?2, ?3)",
        params![run_id, event_type, payload],
    )?;
    Ok(Emitted {
        run_id: run_id.to_string(),
        seq: tx.last_insert_rowid(),
        event_type,
        payload,
    })
}

fn raw_outbox(
    tx: &Connection,
    run_id: &str,
    event_type: &str,
    payload: &str,
) -> rusqlite::Result<()> {
    tx.execute(
        "INSERT INTO workflow_outbox (run_id, event_type, payload) VALUES (?1, ?2, ?3)",
        params![run_id, event_type, payload],
    )?;
    Ok(())
}

pub(super) fn publish(store: &SqliteWorkflowStore, events: Vec<Emitted>) {
    if let Some(bus) = store.event_bus() {
        for e in events {
            bus.publish(crate::events::cloud_event_from_raw(
                &e.run_id,
                e.seq,
                e.event_type,
                &e.payload,
            ));
        }
    }
}

/// Where a job's events go: the parent run while it lives, else the latest run of the main
/// thread (BG-R32), as the board's host ticks do (TB-R31). The parent run is the last resort.
pub(super) fn event_run(c: &Connection, job: &JobRow) -> String {
    let parent_live = c
        .query_row(
            "SELECT state FROM runs WHERE run_id = ?1",
            [&job.parent_run_id],
            |r| r.get::<_, String>(0),
        )
        .ok()
        .is_some_and(|state| !crate::receipt::is_terminal(&state));
    if parent_live {
        return job.parent_run_id.clone();
    }
    let latest = c
        .prepare(
            "SELECT run_id, spec_json FROM runs WHERE space_id = ?1 AND run_id <> ?2
             ORDER BY rowid DESC LIMIT 200",
        )
        .and_then(|mut stmt| {
            let rows = stmt.query_map(params![job.main_space_id, job.run_id], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
            })?;
            Ok(rows.filter_map(Result::ok).collect::<Vec<_>>())
        })
        .unwrap_or_default();
    for (run_id, spec_json) in latest {
        let thread = spec_json
            .and_then(|j| {
                vam_spec::encoding::json_to_proto::<vam_spec::v1::RunSpec>("vam.v1.RunSpec", &j)
                    .ok()
            })
            .map(|spec| spec.thread_id);
        if thread.as_deref() == Some(job.main_thread_id.as_str()) {
            return run_id;
        }
    }
    job.parent_run_id.clone()
}

/// An event of a job: ids, title, state and counts only, never contents (BG-R32).
pub(super) fn job_event(job: &JobRow, state: &str, counts: serde_json::Value) -> serde_json::Value {
    let mut payload = json!({
        "jobId": job.job_id,
        "title": job.title,
        "threadId": job.copy_thread_id,
        "state": state,
    });
    if let (Some(out), Some(extra)) = (payload.as_object_mut(), counts.as_object()) {
        out.extend(extra.clone());
    }
    payload
}

// ---------------------------------------------------------------------------------------------
// Compare (BG-R19, R23)
// ---------------------------------------------------------------------------------------------

/// The three file lists compared: base (the main Space's HEAD when the copy was made, named by
/// `base_manifest`), the copy's HEAD now and the main Space's HEAD now. Paths outside `.vam/`,
/// each by its chunk list (see `vam_storage::three_way`). W3's apply calls this again.
pub fn compare(
    store: &SqliteWorkflowStore,
    layout: &Drive9Layout,
    job: &JobRow,
) -> Result<ThreeWay, Drive9Error> {
    let manifests = ManifestManager::new(layout.clone(), ChunkStore::new(layout.clone()));
    let main_head = manifests.read_head(&job.main_space_id)?;
    compare_at(store, &manifests, job, main_head.as_deref())
}

/// [`compare`] with the main Space's HEAD named, so an apply compares the very HEAD it then
/// writes over (BG-R25).
pub(crate) fn compare_at(
    store: &SqliteWorkflowStore,
    manifests: &ManifestManager,
    job: &JobRow,
    main_head: Option<&str>,
) -> Result<ThreeWay, Drive9Error> {
    let sides = sides_at(store, manifests, job, main_head)?;
    Ok(vam_storage::three_way(
        &sides.base,
        &sides.copy,
        &sides.main,
    ))
}

/// Base, copy and main file lists, without app data: what a background agent did to its copy of
/// it is a test and never comes back (DS-R251).
pub(super) struct Sides {
    pub base: Vec<ManifestFile>,
    pub copy: Vec<ManifestFile>,
    pub main: Vec<ManifestFile>,
    /// The copy's own app data, as the agent left it (DS-R252).
    pub copy_data: Vec<ManifestFile>,
}

/// The three file lists of a job: base (named by `base_manifest`, read under the main Space),
/// the copy's HEAD now and the main Space's manifest `main_head` (empty when it has no HEAD).
pub(super) fn sides_at(
    store: &SqliteWorkflowStore,
    manifests: &ManifestManager,
    job: &JobRow,
    main_head: Option<&str>,
) -> Result<Sides, Drive9Error> {
    let base = if job.base_manifest.is_empty() {
        Vec::new()
    } else {
        manifests
            .get_manifest(&job.main_space_id, &job.base_manifest)?
            .files
    };
    let head_files = |space: &str| -> Result<Option<Vec<ManifestFile>>, Drive9Error> {
        manifests
            .read_head(space)?
            .map(|hash| manifests.get_manifest(space, &hash).map(|m| m.files))
            .transpose()
    };
    // A copy that had files at its start has a HEAD; one that lost it is not "all deleted".
    let copy = match head_files(&job.copy_space_id)? {
        Some(files) => files,
        None if base.is_empty() => Vec::new(),
        None => {
            return Err(Drive9Error::NotFound(format!(
                "the copy '{}' has no committed HEAD",
                job.copy_space_id
            )))
        }
    };
    let main = main_head
        .map(|hash| {
            manifests
                .get_manifest(&job.main_space_id, hash)
                .map(|m| m.files)
        })
        .transpose()?
        .unwrap_or_default();
    let hidden = crate::data_sets::copying::hidden_folders(
        store,
        manifests.chunk_store(),
        &job.main_space_id,
        job.created_at,
        &copy,
    )
    .map_err(|_| Drive9Error::Layout("the register of app data was not read".to_string()))?;
    let ordinary = |files| crate::data_sets::copying::split(files, &hidden);
    let (copy, copy_data) = ordinary(copy);
    Ok(Sides {
        base: ordinary(base).0,
        copy,
        main: ordinary(main).0,
        copy_data,
    })
}

/// Most characters of a path the card and the stored lists keep; a longer one is cut and ends
/// with an ellipsis.
pub const MAX_PATH_CHARS: usize = 256;

/// A path as the card shows it. The agent chooses file paths, so none goes in raw: a newline, a
/// carriage return or a tab becomes `\n`, `\r` or `\t`; any other control character (C0, DEL, C1)
/// and any Unicode bidirectional control becomes `\u{..}`; then the path is cut to
/// [`MAX_PATH_CHARS`] characters and ends with `…`. Applying it twice changes nothing more.
pub(crate) fn display_path(path: &str) -> String {
    let mut out = String::new();
    let mut chars = 0usize;
    for c in path.chars() {
        let piece = match c {
            '\n' => "\\n".to_string(),
            '\r' => "\\r".to_string(),
            '\t' => "\\t".to_string(),
            c if c.is_control() || is_bidi_control(c) => format!("\\u{{{:04x}}}", c as u32),
            c => c.to_string(),
        };
        for ch in piece.chars() {
            if chars == MAX_PATH_CHARS {
                out.push('…');
                return out;
            }
            out.push(ch);
            chars += 1;
        }
    }
    out
}

fn is_bidi_control(c: char) -> bool {
    matches!(c, '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

pub(super) fn listing_of_changes(changes: &[Change]) -> serde_json::Value {
    json!({
        "total": changes.len(),
        "files": changes.iter().take(MAX_LISTED_PATHS).map(|c| json!({
            "path": display_path(&c.path),
            "change": c.kind.as_str(),
            "size": c.size_bytes,
        })).collect::<Vec<_>>(),
    })
}

pub(super) fn listing_of_paths(paths: &[String]) -> serde_json::Value {
    json!({
        "total": paths.len(),
        "paths": paths.iter().take(MAX_LISTED_PATHS).map(|p| display_path(p)).collect::<Vec<_>>(),
    })
}

/// `total` of a stored listing (`changed_files`, `conflicts`); 0 when absent.
pub(super) fn total_of(stored: Option<&str>) -> usize {
    stored
        .and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok())
        .and_then(|v| v.get("total").and_then(serde_json::Value::as_u64))
        .unwrap_or(0) as usize
}

// ---------------------------------------------------------------------------------------------
// The review card (BG-R20)
// ---------------------------------------------------------------------------------------------

/// What the card is built from. Every field is a host fact except `reply`, which is the
/// background agent's own words and is labelled so.
pub struct CardFacts<'a> {
    pub title: &'a str,
    pub failed: bool,
    pub reply: &'a str,
    pub changed: &'a serde_json::Value,
    pub conflicts: &'a serde_json::Value,
    pub expires_at: i64,
}

/// The card's text and structured data. The text is the approval message; the data is the
/// approval's `requestedArgs`.
pub fn review_card(f: &CardFacts<'_>) -> (String, serde_json::Value) {
    let reply = crate::host_tools::cap_output_noted(f.reply, CARD_REPLY_BYTES);
    let total = |v: &serde_json::Value| v["total"].as_u64().unwrap_or(0) as usize;
    let (n_changed, n_conflicts) = (total(f.changed), total(f.conflicts));
    let mut text = format!("Background job \"{}\"\n\n", f.title);
    if f.failed {
        text.push_str(FAILED_LINE);
        text.push_str(".\n");
    } else {
        text.push_str(&format!(
            "Review ready: {} changed, {}.\n",
            plural(n_changed, "file", "files"),
            plural(n_conflicts, "conflict", "conflicts"),
        ));
        if let Some(files) = f.changed["files"].as_array().filter(|a| !a.is_empty()) {
            text.push_str(&format!("\nChanged files ({n_changed}):\n"));
            for file in files {
                text.push_str(&format!(
                    "  {} {} ({} bytes)\n",
                    file["change"].as_str().unwrap_or_default(),
                    display_path(file["path"].as_str().unwrap_or_default()),
                    file["size"].as_u64().unwrap_or(0),
                ));
            }
            if n_changed > files.len() {
                text.push_str(&format!("  and {} more\n", n_changed - files.len()));
            }
        }
        if let Some(paths) = f.conflicts["paths"].as_array().filter(|a| !a.is_empty()) {
            text.push_str(&format!(
                "\nConflicts ({n_conflicts}): the Space changed these files too, so they cannot be applied:\n"
            ));
            for path in paths {
                text.push_str(&format!(
                    "  {}\n",
                    display_path(path.as_str().unwrap_or_default())
                ));
            }
            if n_conflicts > paths.len() {
                text.push_str(&format!("  and {} more\n", n_conflicts - paths.len()));
            }
        }
        if !reply.trim().is_empty() {
            text.push_str(&format!("\nReply ({REPLY_LABEL}):\n{reply}\n"));
        }
    }
    text.push_str(&format!(
        "\nWithout a decision this expires at {} (unix seconds). Reject discards the job; \
         nothing in this Space changes.",
        f.expires_at
    ));
    let mut data = json!({
        "kind": REVIEW_STEP,
        "title": f.title,
        "state": if f.failed { STATE_FAILED } else { STATE_REVIEW },
        "expiresAt": f.expires_at,
    });
    if let Some(out) = data.as_object_mut() {
        if f.failed {
            out.insert("line".to_string(), json!(FAILED_LINE));
        } else {
            out.insert("changedFiles".to_string(), f.changed.clone());
            out.insert("conflicts".to_string(), f.conflicts.clone());
            if !reply.trim().is_empty() {
                out.insert(
                    "reply".to_string(),
                    json!({ "text": reply, "label": REPLY_LABEL }),
                );
            }
        }
    }
    (text, data)
}

// ---------------------------------------------------------------------------------------------
// The end of the background run (BG-R16, R17, R19)
// ---------------------------------------------------------------------------------------------

/// The run-end hook, beside `delegation::on_run_state` (`catalog.rs`). On a terminal state of a
/// background job's run: a stop discards the job; success opens the review; any other end
/// opens the Discard-only gate of a failed job; a job already discarded or expired (its run was
/// still live then) drops its copy now.
pub fn on_run_state(store: &SqliteWorkflowStore, run_id: &str, run_state: &str) {
    if !crate::receipt::is_terminal(run_state) {
        return;
    }
    let Ok(Some(job)) = store.get_background_job_of_run(run_id) else {
        return;
    };
    on_run_end(store, &drive9_layout(), &job, run_state);
}

pub(crate) fn on_run_end(
    store: &SqliteWorkflowStore,
    layout: &Drive9Layout,
    job: &JobRow,
    run_state: &str,
) {
    match job.state.as_str() {
        STATE_RUNNING => {
            if run_was_stopped(store, &job.run_id, run_state) {
                let ending = Ending::discarded(&job.owner_user_id, "stopped");
                if let Err(e) = settle(store, layout, job, &ending) {
                    tracing::warn!("background: {}: stop not settled: {e}", job.job_id);
                }
            } else if run_state == "SUCCEEDED" {
                raise_review(store, layout, job);
            } else if let Err(e) = open_gate(store, job, GateKind::Failed) {
                tracing::warn!("background: {}: failed gate not raised: {e}", job.job_id);
            }
        }
        STATE_DISCARDED | STATE_EXPIRED => drop_copy_now(store, layout, job),
        _ => {}
    }
}

/// Whether the run ended because the person stopped it: `reason: stopped` in its result, or a
/// cancelled run.
fn run_was_stopped(store: &SqliteWorkflowStore, run_id: &str, run_state: &str) -> bool {
    run_state == "CANCELLED"
        || run_result(store, run_id)
            .and_then(|v| v.get("reason").and_then(|r| r.as_str()).map(str::to_string))
            .as_deref()
            == Some(crate::session_end::STOPPED_REASON)
}

fn run_result(store: &SqliteWorkflowStore, run_id: &str) -> Option<serde_json::Value> {
    let c = store.connection.lock().ok()?;
    let json: Option<String> = c
        .query_row(
            "SELECT result_json FROM runs WHERE run_id = ?1",
            [run_id],
            |r| r.get(0),
        )
        .ok()
        .flatten();
    json.and_then(|j| serde_json::from_str(&j).ok())
}

/// The background agent's final reply: the answer its result holds, empty when it has none.
pub(super) fn final_reply(store: &SqliteWorkflowStore, run_id: &str) -> String {
    run_result(store, run_id)
        .and_then(|v| v.get("answer").and_then(|a| a.as_str()).map(str::to_string))
        .unwrap_or_default()
}

fn raise_review(store: &SqliteWorkflowStore, layout: &Drive9Layout, job: &JobRow) {
    let kind = match compare(store, layout, job) {
        Ok(found) => GateKind::Review {
            reply: final_reply(store, &job.run_id),
            changes: found.changes,
            conflicts: found.conflicts,
        },
        Err(e) => {
            // No list can be shown, so the job cannot be applied: it reads as failed.
            tracing::warn!("background: {}: files not compared: {e}", job.job_id);
            GateKind::Failed
        }
    };
    if let Err(e) = open_gate(store, job, kind) {
        tracing::warn!("background: {}: review not raised: {e}", job.job_id);
    }
}

/// A job whose run could not start: `failed` with the Discard-only gate (BG-R17), so it can be
/// discarded and expires, freeing its cap slot.
pub(crate) fn open_failed(store: &SqliteWorkflowStore, job: &JobRow) {
    if let Err(e) = open_gate(store, job, GateKind::Failed) {
        tracing::warn!("background: {}: failed gate not raised: {e}", job.job_id);
    }
}

pub(crate) enum GateKind {
    Review {
        reply: String,
        changes: Vec<Change>,
        conflicts: Vec<String>,
    },
    Failed,
}

/// In one store step: the job leaves `running` for `review` (or `failed`) with `review_at` and
/// the lists, the gate is inserted on the background run with a decision record, the
/// `review_ready` event is written; then the board step moves (BG-R19, R20, R32, R34).
/// `Ok(false)` when the job was no longer `running` (another end got there first).
pub(crate) fn open_gate(
    store: &SqliteWorkflowStore,
    job: &JobRow,
    kind: GateKind,
) -> Result<bool, OrchestratorError> {
    let at = now();
    let expires_at = at.saturating_add(REVIEW_SECS);
    let failed = matches!(kind, GateKind::Failed);
    let state = if failed { STATE_FAILED } else { STATE_REVIEW };
    let (changed, conflicts, reply) = match &kind {
        GateKind::Review {
            reply,
            changes,
            conflicts,
        } => (
            listing_of_changes(changes),
            listing_of_paths(conflicts),
            reply.as_str(),
        ),
        GateKind::Failed => (json!({"total": 0}), json!({"total": 0}), ""),
    };
    let (text, data) = review_card(&CardFacts {
        title: &job.title,
        failed,
        reply,
        changed: &changed,
        conflicts: &conflicts,
        expires_at,
    });
    let request_id = format!("{}/gate/{REVIEW_STEP}", job.run_id);
    let digest = crate::events::args_digest_from_json(&data);

    let emitted = {
        let c = store
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        let tx = c.unchecked_transaction()?;
        let moved = tx.execute(
            "UPDATE background_jobs SET state = ?2, review_at = ?3, changed_files = ?4,
                    conflicts = ?5, review_approval_id = ?6
             WHERE job_id = ?1 AND state = 'running'",
            params![
                job.job_id,
                state,
                at,
                (!failed).then(|| changed.to_string()),
                (!failed).then(|| conflicts.to_string()),
                request_id
            ],
        )?;
        if moved == 0 {
            return Ok(false);
        }
        insert_gate(
            &tx,
            job,
            &GateRow {
                request_id: &request_id,
                text: &text,
                data: &data,
                digest: &digest,
                at,
                expires_at,
            },
        )?;
        crate::notifications::record_for_approval(&tx, &request_id)?;
        let counts = json!({
            "changedFiles": changed["total"],
            "conflicts": conflicts["total"],
        });
        let run = event_run(&tx, job);
        let event = append_json(
            &tx,
            &run,
            EVENT_REVIEW_READY,
            &job_event(job, state, counts),
        )?;
        tx.commit()?;
        event
    };
    publish(store, vec![emitted]);
    crate::task_board::on_background_state(store, job, state);
    Ok(true)
}

/// A review gate row to insert.
pub(crate) struct GateRow<'a> {
    pub request_id: &'a str,
    pub text: &'a str,
    pub data: &'a serde_json::Value,
    pub digest: &'a str,
    pub at: i64,
    pub expires_at: i64,
}

/// Inserts a review gate on the background run, approver = owner, with the notification record
/// the caller adds after it.
pub(crate) fn insert_gate(
    tx: &Connection,
    job: &JobRow,
    gate: &GateRow<'_>,
) -> Result<(), OrchestratorError> {
    tx.execute(
        "INSERT INTO approvals (
            request_id, run_id, step_id, attempt_id, checkpoint_digest,
            continuation_generation, approval_message, tool_name, requested_args_json,
            amendable_schema_json, args_digest, required_roles_json, created_at,
            expires_at, decision_revision, published, session_id, owner_user_id,
            approver_user_id, kind
         ) VALUES (
            ?1, ?2, ?3, ?4, '', 0, ?5, '', ?6, '{}', ?7, '[]', ?8, ?9, 0, 1,
            (SELECT session_id FROM runs WHERE run_id = ?2), ?10, ?10, 'gate'
         )",
        params![
            gate.request_id,
            job.run_id,
            REVIEW_STEP,
            format!("gate:{REVIEW_STEP}"),
            gate.text,
            gate.data.to_string(),
            gate.digest,
            gate.at,
            gate.expires_at,
            crate::owner::resolved_owner(&job.owner_user_id),
        ],
    )?;
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Settling a job: Discard, Stop, expiry, a revoked agent (BG-R14, R16, R28 to R30, R36)
// ---------------------------------------------------------------------------------------------

/// How an open gate ends with its job.
pub(crate) enum GateEnd<'a> {
    /// The owner approved it (Apply): the job goes on to `applying`.
    Approved {
        principal: &'a str,
        user_id: &'a str,
        surface: &'a str,
    },
    /// The owner (or a stop) rejected it.
    Rejected {
        principal: &'a str,
        surface: &'a str,
        reason: &'a str,
    },
    /// The owner sent it back with a message (Ask for changes, BG-R67): the response is stored
    /// as a gate's SUBMITTED response is.
    Submitted {
        principal: &'a str,
        user_id: &'a str,
        surface: &'a str,
        response: &'a str,
    },
    /// Seven days passed.
    Expired,
}

/// How a job ends.
pub(crate) struct Ending<'a> {
    /// `discarded` or `expired`.
    pub state: &'static str,
    pub gate: GateEnd<'a>,
    /// The person who decided; `None` when the host did (expiry, a revoked agent).
    pub by: Option<&'a str>,
    /// `discarded`, `stopped`, `revoked` or `expired`: the words of the host record.
    pub why: &'static str,
}

impl<'a> Ending<'a> {
    pub(crate) fn discarded(by: &'a str, why: &'static str) -> Self {
        Self {
            state: STATE_DISCARDED,
            gate: GateEnd::Rejected {
                principal: by,
                surface: "api",
                reason: crate::session_end::STOPPED_BY_USER,
            },
            by: Some(by),
            why,
        }
    }
}

/// The host record's line (BG-R36): who decided or that it expired, when, the title and the
/// files count. Never file contents.
fn record_line(job: &JobRow, end: &Ending<'_>, files: usize, at: i64) -> String {
    let title = crate::task_board::line_text(&job.title, 80);
    let what = match (end.why, end.by) {
        ("expired", _) => "expired".to_string(),
        ("revoked", _) => "discarded: its owner may no longer use the agent".to_string(),
        ("stopped", Some(by)) => format!("stopped and discarded by {by}"),
        (_, Some(by)) => format!("discarded by {by}"),
        (_, None) => "discarded".to_string(),
    };
    format!(
        "Background job \"{title}\" {what} at {at} (unix seconds): {}",
        plural(files, "file", "files")
    )
}

/// Ends a job in one store step. `Ok(false)` when the job was no longer open (another end won).
pub(crate) fn settle(
    store: &SqliteWorkflowStore,
    layout: &Drive9Layout,
    job: &JobRow,
    end: &Ending<'_>,
) -> Result<bool, OrchestratorError> {
    let at = now();
    let (events, before, dropped) = {
        let c = store
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        let tx = c.unchecked_transaction()?;
        let Some(before) = tx
            .query_row(
                &format!("SELECT {COLUMNS} FROM background_jobs WHERE job_id = ?1"),
                [&job.job_id],
                row_from,
            )
            .optional()?
        else {
            return Ok(false);
        };
        let moved = tx.execute(
            "UPDATE background_jobs SET state = ?2, decided_at = ?3
             WHERE job_id = ?1 AND state IN ('running', 'review', 'failed')
               AND run_id = ?4 AND (?5 IS NULL OR review_approval_id = ?5)",
            params![
                job.job_id,
                end.state,
                at,
                job.run_id,
                job.review_approval_id
            ],
        )?;
        if moved == 0 {
            return Ok(false);
        }
        // A run that never started has no end to wait for: it ends now so it can never start.
        // In this step, so a failure leaves the job open and reaches the caller.
        crate::inbox_store::fail_queued_run_in(
            &tx,
            &job.run_id,
            "the background job was discarded",
        )?;
        let mut events = Vec::new();
        if let Some(gate) = before.review_approval_id.as_deref() {
            end_gate(&tx, gate, &end.gate, at)?;
        }
        let files = total_of(before.changed_files.as_deref());
        let run = event_run(&tx, &before);
        let (event_type, state) = if end.state == STATE_EXPIRED {
            (EVENT_EXPIRED, STATE_EXPIRED)
        } else {
            (EVENT_DISCARDED, STATE_DISCARDED)
        };
        events.push(append_json(
            &tx,
            &run,
            event_type,
            &job_event(&before, state, json!({ "changedFiles": files })),
        )?);
        let line = record_line(&before, end, files, at);
        events.push(append_json(
            &tx,
            &run,
            EVENT_RECORD,
            &json!({
                "jobId": before.job_id,
                "threadId": before.copy_thread_id,
                "title": before.title,
                "state": state,
                "by": end.by.unwrap_or("host"),
                "at": at,
                "files": files,
                "line": line,
            }),
        )?);
        // The copy goes with the job; a copy whose run is still live goes when that run ends.
        let run_live = tx
            .query_row(
                "SELECT state FROM runs WHERE run_id = ?1",
                [&before.run_id],
                |r| r.get::<_, String>(0),
            )
            .optional()?
            .is_some_and(|s| !crate::receipt::is_terminal(&s));
        if !run_live {
            drop_copy_rows_in(&tx, &before.copy_space_id)?;
        }
        tx.commit()?;
        (events, before, !run_live)
    };
    if dropped {
        crate::app_retention::remove_space_tree_in(store, layout, &before.copy_space_id);
    }
    publish(store, events);
    // A failed job's step was already canceled when it failed.
    if before.state != STATE_FAILED {
        crate::task_board::on_background_state(store, &before, end.state);
    }
    // A live run of a discarded job is stopped by the queue pass.
    store.queue_wake.notify_one();
    Ok(true)
}

/// Settles the job's gate in the same step: `decision` set by compare-and-set, its decision
/// record closed, the event written.
pub(crate) fn end_gate(
    tx: &Connection,
    request_id: &str,
    how: &GateEnd<'_>,
    at: i64,
) -> Result<(), OrchestratorError> {
    let row = tx
        .query_row(
            "SELECT run_id, step_id, attempt_id, args_digest, decision_revision
             FROM approvals WHERE request_id = ?1 AND decision IS NULL",
            [request_id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, i64>(4)?,
                ))
            },
        )
        .optional()?;
    let Some((run_id, step_id, attempt_id, digest, revision)) = row else {
        return Ok(()); // already decided: the job's state says how it ended
    };
    let revision = revision + 1;
    let sequence: i64 = tx.query_row(
        "SELECT IFNULL(MAX(sequence), 0) + 1 FROM workflow_outbox WHERE run_id = ?1",
        [&run_id],
        |r| r.get(0),
    )?;
    match how {
        GateEnd::Approved {
            principal,
            user_id,
            surface,
        } => {
            tx.execute(
                "UPDATE approvals SET decision = 'APPROVED', decision_revision = ?2,
                        reviewer_principal = ?3, decided_at = ?4,
                        decided_surface = ?5, decided_by_user_id = ?6, resume_state = 'delivered'
                 WHERE request_id = ?1 AND decision IS NULL",
                params![request_id, revision, principal, at, surface, user_id],
            )?;
            crate::notifications::resolve(
                tx,
                request_id,
                "acted",
                Some(crate::notifications::Acted {
                    surface,
                    by_user_id: user_id,
                }),
            )?;
            if let Ok(json) = crate::events::hitl_decided_json(
                &run_id, sequence, request_id, "APPROVED", principal, &digest, revision,
            ) {
                raw_outbox(tx, &run_id, "vam.v1.hitl.decided", &json)?;
            }
        }
        GateEnd::Submitted {
            principal,
            user_id,
            surface,
            response,
        } => {
            let answer_digest = serde_json::from_str::<serde_json::Value>(response)
                .map(|v| crate::events::args_digest_from_json(&v))
                .unwrap_or_else(|_| digest.clone());
            tx.execute(
                "UPDATE approvals SET decision = 'SUBMITTED', decision_revision = ?2,
                        reviewer_principal = ?3, amended_args_json = ?4, amended_args_digest = ?5,
                        decided_at = ?6, decided_surface = ?7, decided_by_user_id = ?8,
                        resume_state = 'delivered'
                 WHERE request_id = ?1 AND decision IS NULL",
                params![
                    request_id,
                    revision,
                    principal,
                    response,
                    answer_digest,
                    at,
                    surface,
                    user_id
                ],
            )?;
            crate::notifications::resolve(
                tx,
                request_id,
                "acted",
                Some(crate::notifications::Acted {
                    surface,
                    by_user_id: user_id,
                }),
            )?;
            if let Ok(json) = crate::events::hitl_decided_json(
                &run_id,
                sequence,
                request_id,
                "SUBMITTED",
                principal,
                &answer_digest,
                revision,
            ) {
                raw_outbox(tx, &run_id, "vam.v1.hitl.decided", &json)?;
            }
        }
        GateEnd::Rejected {
            principal,
            surface,
            reason,
            ..
        } => {
            tx.execute(
                "UPDATE approvals SET decision = 'REJECTED', decision_revision = ?2,
                        reviewer_principal = ?3, rejection_reason = ?4, decided_at = ?5,
                        decided_surface = ?6, decided_by_user_id = ?7, resume_state = 'delivered'
                 WHERE request_id = ?1 AND decision IS NULL",
                params![request_id, revision, principal, reason, at, surface, principal],
            )?;
            crate::notifications::resolve(
                tx,
                request_id,
                "acted",
                Some(crate::notifications::Acted {
                    surface,
                    by_user_id: principal,
                }),
            )?;
            if let Ok(json) = crate::events::hitl_decided_json(
                &run_id, sequence, request_id, "REJECTED", principal, &digest, revision,
            ) {
                raw_outbox(tx, &run_id, "vam.v1.hitl.decided", &json)?;
            }
        }
        GateEnd::Expired => {
            tx.execute(
                "UPDATE approvals SET decision = 'EXPIRED', decision_revision = ?2,
                        decided_at = ?3, decided_surface = 'system', resume_state = 'delivered'
                 WHERE request_id = ?1 AND decision IS NULL",
                params![request_id, revision, at],
            )?;
            crate::notifications::resolve(tx, request_id, "expired", None)?;
            if let Ok(json) = crate::events::hitl_expired_json(
                &run_id,
                sequence,
                request_id,
                &step_id,
                &attempt_id,
            ) {
                raw_outbox(tx, &run_id, "vam.v1.hitl.expired", &json)?;
            }
        }
    }
    Ok(())
}

/// A PENDING run with no session: recorded but never started.
fn run_is_unstarted(store: &SqliteWorkflowStore, run_id: &str) -> bool {
    store.connection.lock().is_ok_and(|c| {
        c.query_row(
            "SELECT state = 'PENDING' AND session_id IS NULL FROM runs WHERE run_id = ?1",
            [run_id],
            |r| r.get::<_, bool>(0),
        )
        .unwrap_or(false)
    })
}

// ---------------------------------------------------------------------------------------------
// Dropping a copy (BG-R14)
// ---------------------------------------------------------------------------------------------

/// Removes the copy Space's rows: the Space, its threads, snapshots and turn commits (the run
/// rows stay, as any erased Space's do, for usage). The files' chunks are left to the existing
/// garbage collector; the tree goes with [`crate::app_retention::remove_space_tree_in`] after
/// the commit.
pub(crate) fn drop_copy_rows_in(
    tx: &Connection,
    copy_space_id: &str,
) -> Result<(), OrchestratorError> {
    tx.execute(
        "DELETE FROM snapshots WHERE workspace_id = ?1",
        [copy_space_id],
    )?;
    tx.execute(
        "DELETE FROM turn_commits
         WHERE run_id IN (SELECT run_id FROM runs WHERE space_id = ?1)",
        [copy_space_id],
    )?;
    crate::app_retention::erase_space_rows(tx, copy_space_id)
}

/// Drops the copy of a job that ended while its run was live, now that the run has ended.
fn drop_copy_now(store: &SqliteWorkflowStore, layout: &Drive9Layout, job: &JobRow) {
    let dropped = store
        .connection
        .lock()
        .ok()
        .and_then(|c| {
            let tx = c.unchecked_transaction().ok()?;
            let exists: bool = tx
                .query_row(
                    "SELECT COUNT(*) > 0 FROM spaces WHERE space_id = ?1",
                    [&job.copy_space_id],
                    |r| r.get(0),
                )
                .ok()?;
            if exists {
                drop_copy_rows_in(&tx, &job.copy_space_id).ok()?;
            }
            tx.commit().ok()?;
            Some(())
        })
        .is_some();
    if dropped {
        crate::app_retention::remove_space_tree_in(store, layout, &job.copy_space_id);
    }
}

/// The copy Spaces of a main Space's jobs, for a caller that removes their trees after an erase.
pub(crate) fn copies_of(conn: &Connection, main_space_id: &str) -> rusqlite::Result<Vec<String>> {
    let mut stmt =
        conn.prepare("SELECT copy_space_id FROM background_jobs WHERE main_space_id = ?1")?;
    let rows = stmt.query_map([main_space_id], |r| r.get::<_, String>(0))?;
    rows.collect()
}

/// Erasing the main Space erases its copies, their job rows and open review gates in the same
/// transaction (BG-R31). The copies' trees go with [`copies_of`] after the commit.
pub(crate) fn erase_copies_in(
    conn: &Connection,
    main_space_id: &str,
) -> Result<(), OrchestratorError> {
    let jobs: Vec<(String, String, String)> = {
        let mut stmt = conn.prepare(
            "SELECT job_id, copy_space_id, run_id FROM background_jobs WHERE main_space_id = ?1",
        )?;
        let rows = stmt.query_map([main_space_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        rows.collect::<Result<_, _>>()?
    };
    for (job_id, copy, run_id) in jobs {
        conn.execute(
            "DELETE FROM notifications WHERE approval_id IN
                (SELECT request_id FROM approvals
                 WHERE run_id = ?1 AND step_id = ?2 AND kind = 'gate' AND decision IS NULL)",
            params![run_id, REVIEW_STEP],
        )?;
        conn.execute(
            "DELETE FROM approvals
             WHERE run_id = ?1 AND step_id = ?2 AND kind = 'gate' AND decision IS NULL",
            params![run_id, REVIEW_STEP],
        )?;
        drop_copy_rows_in(conn, &copy)?;
        conn.execute("DELETE FROM background_jobs WHERE job_id = ?1", [&job_id])?;
    }
    Ok(())
}

/// The file the copy step writes in a copy's tree before any of its files, so the sweep can tell
/// a copy's tree from any other. It sits in the tree's root, beside `HEAD` and `manifests/`,
/// outside every manifest.
pub(crate) const COPY_MARKER: &str = ".background-copy";

/// Writes [`COPY_MARKER`] for a tree the copy step is about to fill.
pub(crate) fn mark_copy_tree(layout: &Drive9Layout, copy_space_id: &str) -> std::io::Result<()> {
    let dir = layout.workspace_dir(copy_space_id);
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join(COPY_MARKER), b"background copy\n")
}

/// At start: removes every tree the background copy step created that has no Space row and no
/// job. A copy's files are written before its rows, so a crash between the two leaves a marked
/// tree with neither (BG-R6). A tree without the marker is never touched, whatever it holds.
/// Returns how many went. A failed lookup keeps the tree: only a clear "no row" deletes.
pub fn sweep_orphan_copies(store: &SqliteWorkflowStore, layout: &Drive9Layout) -> usize {
    let Ok(entries) = std::fs::read_dir(layout.workspaces_dir()) else {
        return 0;
    };
    let mut removed = 0;
    for entry in entries.flatten() {
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if !crate::spaces::is_space_id(&name) {
            continue;
        }
        let marked = entry.path().join(COPY_MARKER);
        if !std::fs::symlink_metadata(&marked).is_ok_and(|m| m.is_file()) {
            continue;
        }
        let known = store.connection.lock().ok().and_then(|c| {
            c.query_row(
                "SELECT (SELECT COUNT(*) FROM spaces WHERE space_id = ?1)
                      + (SELECT COUNT(*) FROM background_jobs WHERE copy_space_id = ?1)",
                [&name],
                |r| r.get::<_, i64>(0),
            )
            .ok()
        });
        if known == Some(0) {
            crate::app_retention::remove_space_tree_in(store, layout, &name);
            removed += 1;
        }
    }
    if removed > 0 {
        tracing::info!(removed, "orphan copy trees removed at start");
    }
    removed
}

// ---------------------------------------------------------------------------------------------
// Deciding the review gate (BG-R21, R28)
// ---------------------------------------------------------------------------------------------

/// A decision on an approval, as `api/decide.rs` has it.
pub struct Decision<'a> {
    pub request_id: &'a str,
    pub user_id: &'a str,
    pub principal: &'a str,
    pub surface: &'a str,
    /// `APPROVED`, `REJECTED`, `AMENDED` or `SUBMITTED`.
    pub decision: &'a str,
    /// A standing rule was asked for.
    pub remember: bool,
    pub rejection_reason: &'a str,
    pub expected_revision: Option<i64>,
    /// The `response` of a SUBMITTED decision, as sent (BG-R39).
    pub response_json: Option<&'a str>,
}

/// Whether `stored` could be a background review gate by its kind and step id. A playbook may
/// use the same step id, so a gate is the host's only when a job row names it
/// ([`gate_has_job`]).
pub fn is_review_gate(stored: &StoredApproval) -> bool {
    stored.kind == crate::hitl::APPROVAL_KIND_GATE && stored.step_id == REVIEW_STEP
}

/// Whether `request_id` is a gate of a background job: a job's row names it, or it belongs to a
/// run the host started for a job (a gate the job has since left, by Ask for changes, is still
/// the host's).
pub(crate) fn gate_has_job(c: &Connection, request_id: &str) -> bool {
    c.query_row(
        "SELECT 1 FROM approvals a LEFT JOIN runs r ON r.run_id = a.run_id
         WHERE a.request_id = ?1
           AND (substr(COALESCE(r.source, ''), 1, length(?2)) = ?2
                OR EXISTS (SELECT 1 FROM background_jobs j WHERE j.review_approval_id = ?1))",
        params![request_id, format!("{SOURCE_PREFIX}{JOB_PREFIX}")],
        |_| Ok(()),
    )
    .optional()
    .ok()
    .flatten()
    .is_some()
}

pub(crate) fn is_host_gate(
    store: &SqliteWorkflowStore,
    request_id: &str,
) -> Result<bool, OrchestratorError> {
    let c = store
        .connection
        .lock()
        .map_err(|_| OrchestratorError::StorageUnavailable)?;
    Ok(gate_has_job(&c, request_id))
}

/// Takes a decision on a review gate before anything is recorded; `None` when `request_id` is
/// not one, so the playbook path decides it as before (BG-R21).
///
/// The owner only (the store's approver check). REJECTED discards the job. APPROVED starts the
/// apply ([`super::apply::approve`]): refused with the gate left open for a failed job or an agent
/// the owner may no longer run. SUBMITTED with `{choice: "changes", message}` sends the job back
/// ([`super::changes::ask`], BG-R39); any other SUBMITTED, and AMENDED, are invalid and leave
/// the gate open. The gate never claims or resumes the run: it has ended.
pub fn decide(
    store: &SqliteWorkflowStore,
    layout: &Drive9Layout,
    d: &Decision<'_>,
) -> Result<Option<(ApprovalRecord, StoredApproval)>, OrchestratorError> {
    let stored = match store.get_approval_for_owner(d.request_id, d.user_id) {
        Ok(stored) if is_review_gate(&stored) && is_host_gate(store, d.request_id)? => stored,
        // Not a review gate, or not there for this person: the playbook path decides it.
        Ok(_) | Err(OrchestratorError::ApprovalNotFound(_)) => return Ok(None),
        // A store error is not "not found": it must not send a gate down the playbook path.
        Err(e) => return Err(e),
    };
    if !stored.published {
        return Err(OrchestratorError::ApprovalNotFound(
            d.request_id.to_string(),
        ));
    }
    if !crate::hitl::HitlApprover::parse(&stored.approver_user_id).allows_decider(d.user_id) {
        return Err(OrchestratorError::PermissionDenied(
            "caller is not the selected HITL approver".into(),
        ));
    }
    if d.remember {
        return Err(OrchestratorError::InvalidContract(
            "a review has no standing rule; decide it each time".into(),
        ));
    }
    let changes = match d.decision {
        "REJECTED" | "APPROVED" => None,
        "SUBMITTED" => Some(super::changes::parse_request(d.response_json)?),
        _ => {
            return Err(OrchestratorError::InvalidContract(
                "a background review is decided with APPROVED (Apply), REJECTED (Discard) or \
                 SUBMITTED with {choice: \"changes\", message} (Ask for changes)"
                    .into(),
            ))
        }
    };
    if stored.decision.is_some() {
        return Err(OrchestratorError::ApprovalAlreadyDecided(
            d.request_id.to_string(),
        ));
    }
    if let Some(expected) = d.expected_revision {
        if expected != stored.decision_revision {
            return Err(OrchestratorError::StaleDecisionRevision {
                expected,
                actual: stored.decision_revision,
            });
        }
    }
    let job = store
        .get_background_job_of_gate(d.request_id)?
        .ok_or_else(|| OrchestratorError::ApprovalNotFound(d.request_id.to_string()))?;
    if changes.is_some() || d.decision == "APPROVED" {
        store.refuse_if_space_is_going(&job.main_space_id)?;
    }
    if let Some(message) = changes {
        // Ask for changes: the job goes back to `running` on a fresh copy, with a new run that
        // carries the message (BG-R39 to R50).
        super::changes::ask(store, layout, &job, d, &message)?;
    } else if d.decision == "APPROVED" {
        // Apply: the job goes on to `applying` and the decision is answered at once; the apply
        // itself is a host step the queue pass runs (BG-R22).
        super::apply::approve(store, &job, d)?;
    } else {
        let reason = if d.rejection_reason.is_empty() {
            "discarded"
        } else {
            d.rejection_reason
        };
        let ending = Ending {
            state: STATE_DISCARDED,
            gate: GateEnd::Rejected {
                principal: d.principal,
                surface: d.surface,
                reason,
            },
            by: Some(d.user_id),
            why: "discarded",
        };
        if !settle(store, layout, &job, &ending)? {
            return Err(OrchestratorError::ApprovalAlreadyDecided(
                d.request_id.to_string(),
            ));
        }
    }
    let after = store.get_approval(d.request_id)?;
    let record = ApprovalRecord {
        request_id: after.request_id.clone(),
        run_id: after.run_id.clone(),
        step_id: after.step_id.clone(),
        attempt_id: after.attempt_id.clone(),
        session_id: after.session_id.clone(),
        checkpoint_digest: stored.checkpoint_digest.clone(),
        continuation_generation: stored.continuation_generation,
        tool_name: String::new(),
        args_digest: after.args_digest.clone(),
        decision_revision: after.decision_revision,
    };
    Ok(Some((record, after)))
}

// ---------------------------------------------------------------------------------------------
// Stop (BG-R16)
// ---------------------------------------------------------------------------------------------

/// Stop on the background run of a job that is in review or failed: the run has ended, so there
/// is nothing to stop; the stop discards the job and cancels its gate instead (tracker open
/// question 10). `true` when it did. Any other run is not touched.
pub fn stop_ended_job(store: &SqliteWorkflowStore, run_id: &str, owner: &str) -> bool {
    stop_ended_job_with(store, &drive9_layout(), run_id, owner)
}

pub(crate) fn stop_ended_job_with(
    store: &SqliteWorkflowStore,
    layout: &Drive9Layout,
    run_id: &str,
    owner: &str,
) -> bool {
    let Ok(Some(job)) = store.get_background_job_of_run(run_id) else {
        return false;
    };
    if job.state != STATE_REVIEW && job.state != STATE_FAILED {
        return false;
    }
    let ending = Ending::discarded(owner, "stopped");
    settle(store, layout, &job, &ending).unwrap_or_else(|e| {
        tracing::warn!("background: {}: stop not settled: {e}", job.job_id);
        false
    })
}

/// Stop on a background run that was recorded but has not started: it never will, and the job
/// is discarded. `true` when it did.
pub fn stop_before_start(store: &SqliteWorkflowStore, run_id: &str, owner: &str) -> bool {
    let Ok(Some(job)) = store.get_background_job_of_run(run_id) else {
        return false;
    };
    if job.state != STATE_RUNNING || !run_is_unstarted(store, run_id) {
        return false;
    }
    let ending = Ending::discarded(owner, "stopped");
    settle(store, &drive9_layout(), &job, &ending).unwrap_or(false)
}

/// Runs of jobs vamd discarded while the run was live (a revoked agent): the queue pass stops
/// them. Run id and owner.
pub fn runs_to_stop(store: &SqliteWorkflowStore) -> Vec<(String, String)> {
    let Ok(c) = store.connection.lock() else {
        return Vec::new();
    };
    let Ok(mut stmt) = c.prepare(
        "SELECT j.run_id, j.owner_user_id FROM background_jobs j JOIN runs r ON r.run_id = j.run_id
         WHERE j.state IN ('discarded', 'expired')
           AND r.state IN ('RUNNING', 'PAUSED') AND r.session_id IS NOT NULL",
    ) else {
        return Vec::new();
    };
    stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .map(|rows| rows.filter_map(Result::ok).collect())
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------------------------
// Expiry (BG-R29)
// ---------------------------------------------------------------------------------------------

/// A review gate reached 7 days from `review_at` with no decision (called by
/// `apply_gate_timeouts` before the playbook lookup, which a background run has none of): a job
/// in `review` becomes `expired`, a `failed` one `discarded`; the copy is dropped, the event and
/// the notice are written, and nothing resumes.
pub fn on_review_timeout(store: &SqliteWorkflowStore, request_id: &str) {
    on_review_timeout_with(store, &drive9_layout(), request_id)
}

pub(crate) fn on_review_timeout_with(
    store: &SqliteWorkflowStore,
    layout: &Drive9Layout,
    request_id: &str,
) {
    let Ok(Some(job)) = store.get_background_job_of_gate(request_id) else {
        return;
    };
    let (state, why) = match job.state.as_str() {
        STATE_REVIEW => (STATE_EXPIRED, "expired"),
        STATE_FAILED => (STATE_DISCARDED, "expired"),
        _ => return,
    };
    let ending = Ending {
        state,
        gate: GateEnd::Expired,
        by: None,
        why,
    };
    if let Err(e) = settle(store, layout, &job, &ending) {
        tracing::warn!("background: {}: expiry not settled: {e}", job.job_id);
    }
}

// ---------------------------------------------------------------------------------------------
// A revoked agent (BG-R30)
// ---------------------------------------------------------------------------------------------

/// Whether the job's owner may still run its agent: the person as they are now, the agent as a
/// start reads it. A store error is `Err`; the caller fails open on the check, since the next
/// tool call asks again.
pub(super) fn owner_may_run(
    store: &SqliteWorkflowStore,
    job: &JobRow,
) -> Result<bool, OrchestratorError> {
    let stored: Option<String> = store
        .connection
        .lock()
        .map_err(|_| OrchestratorError::StorageUnavailable)?
        .query_row(
            "SELECT caller_json FROM background_jobs WHERE job_id = ?1",
            [&job.job_id],
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    let Some(stored) =
        stored.and_then(|j| serde_json::from_str::<crate::inbox::QueuedCaller>(&j).ok())
    else {
        return Ok(false);
    };
    let owner = crate::owner::resolved_owner(&job.owner_user_id).to_string();
    match stored.to_caller(store) {
        Ok(caller) => {
            crate::delegation::agent_usable(store, &job.agent_urn, &owner, caller.users_admin)
        }
        Err(OrchestratorError::PermissionDenied(_) | OrchestratorError::Unauthenticated) => {
            Ok(false)
        }
        Err(e) => Err(e),
    }
}

/// The permission check of a tool call from a `background:` run (`security.rs`): `Some(text)`
/// denies the call. When the owner may no longer run the agent, the job is discarded, its copy
/// is dropped once the run has ended and a notice is written; the queue pass stops the run. A
/// call from any other run is `None`.
pub fn revoked_refusal(store: &SqliteWorkflowStore, run_id: &str) -> Option<String> {
    revoked_refusal_with(store, &drive9_layout(), run_id)
}

pub(crate) fn revoked_refusal_with(
    store: &SqliteWorkflowStore,
    layout: &Drive9Layout,
    run_id: &str,
) -> Option<String> {
    let job = store.get_background_job_of_run(run_id).ok().flatten()?;
    let refusal = || {
        refuse(
            "background_revoked",
            "the person may no longer use this agent, so the background job was stopped",
        )
    };
    match job.state.as_str() {
        STATE_RUNNING => {}
        STATE_DISCARDED | STATE_EXPIRED => return Some(refusal()),
        _ => return None,
    }
    match owner_may_run(store, &job) {
        Ok(true) => None,
        Ok(false) => {
            let ending = Ending {
                state: STATE_DISCARDED,
                gate: GateEnd::Rejected {
                    principal: "system",
                    surface: "system",
                    reason: "the person may no longer use the agent",
                },
                by: None,
                why: "revoked",
            };
            if let Err(e) = settle(store, layout, &job, &ending) {
                tracing::warn!("background: {}: revoke not settled: {e}", job.job_id);
            }
            Some(refusal())
        }
        Err(e) => {
            tracing::warn!("background: {}: access not checked: {e}", job.job_id);
            None
        }
    }
}
