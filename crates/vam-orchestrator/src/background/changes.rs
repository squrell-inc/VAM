//! Background agents, BG2: Ask for changes (spec BG-R39 to R50, R67).
//!
//! The owner answers a `background_review` gate with SUBMITTED and `{choice: "changes",
//! message}`. [`parse_request`] checks the response before anything is touched. [`ask`] then
//! rebuilds the copy's file list over the main Space's latest saved files
//! (`vam_storage::rebuild_copy`: the job's changes win, overlaps are listed), commits that
//! manifest under the copy Space, and in one store step sets the job `running` with the new base,
//! records a PENDING run on the same background thread whose message is the owner's words plus a
//! host note, settles the gate as SUBMITTED and writes the host record. The copy's HEAD does not
//! move here: the start step ([`move_rebuilt_head`], called by `prepare_start`) moves it by
//! compare-and-set before the run starts, so a crash leaves either the job in `review` with its
//! files unchanged, or the job `running` whose run starts only on the fresh files.
//!
//! The run is an ordinary background run: the queue pass starts it from `jobs_to_start`, its
//! final reply raises a new review gate (BG-R19) against the refreshed base.

use super::apply::{note_on_card, FAILED_REFUSAL, REVOKED_LINE};
use super::review::{
    append_json, display_path, end_gate, event_run, now, owner_may_run, plural, publish, sides_at,
    Decision, GateEnd, EVENT_RECORD, MAX_LISTED_PATHS,
};
use super::*;
use vam_storage::{ChunkStore, Drive9Layout, ManifestManager, MerkleManifest, Rebuilt};

/// The `choice` of an Ask for changes.
const CHOICE: &str = "changes";

/// The most bytes the overlap path list may take in the run's message, so the owner's message
/// and the rest of the request fit the guest's single frame.
pub(crate) const MAX_LIST_BYTES: usize = 16 * 1024;

/// The host note's first line (BG-R46).
const NOTE_LINE: &str = "Note from VAM: your files now start from the main Space's latest saved \
     files, with your changes kept.";

/// What the job's `changed_files` holds while a rebuilt copy waits for its run (BG-R45).
struct Rebuilding {
    /// The rebuilt manifest's hash.
    to: String,
    /// The copy's HEAD the rebuild read; the move is a compare-and-set from it.
    from: Option<String>,
}

fn read_rebuilding(job: &JobRow) -> Option<Rebuilding> {
    let v: serde_json::Value = serde_json::from_str(job.changed_files.as_deref()?).ok()?;
    let at = v.get("rebuilding")?;
    Some(Rebuilding {
        to: at.get("to")?.as_str()?.to_string(),
        from: at.get("from").and_then(|f| f.as_str()).map(str::to_string),
    })
}

/// The owner's message from a SUBMITTED `response`, only when it is exactly `{choice: "changes",
/// message}` with a message of 1 byte to 8 KiB that is not white space only (BG-R39). Any other
/// response is an invalid decision. The message is not trimmed.
pub(super) fn parse_request(response_json: Option<&str>) -> Result<String, OrchestratorError> {
    let bad = |why: &str| {
        OrchestratorError::InvalidContract(format!(
            "a background review is sent back with SUBMITTED and a response of exactly \
             {{choice: \"{CHOICE}\", message}}: {why}"
        ))
    };
    if response_json.is_some_and(|j| j.len() > vam_spec::outbox::MAX_ANSWER_BYTES) {
        return Err(bad("the response is longer than 16 KiB"));
    }
    let value: serde_json::Value = response_json
        .and_then(|j| serde_json::from_str(j).ok())
        .ok_or_else(|| bad("the response is missing"))?;
    let Some(object) = value.as_object() else {
        return Err(bad("the response is not an object"));
    };
    if object.len() != 2 || object.get("choice").and_then(|c| c.as_str()) != Some(CHOICE) {
        return Err(bad("the response has other keys or another choice"));
    }
    let Some(message) = object.get("message").and_then(|m| m.as_str()) else {
        return Err(bad("the message is missing"));
    };
    if message.trim().is_empty() {
        return Err(bad("the message is empty"));
    }
    if message.len() > MAX_MESSAGE_BYTES {
        return Err(bad("the message is longer than 8 KiB"));
    }
    Ok(message.to_string())
}

/// The run's only new user message: the owner's words, then the host's note (BG-R46). The paths
/// are the agent's own (it chose them), so each is escaped as the card's are.
pub(crate) fn changes_message(message: &str, overlaps: &[String]) -> String {
    let mut out = format!("{message}\n\n{NOTE_LINE}");
    if !overlaps.is_empty() {
        out.push_str("\nThese files were also changed in the main Space; your version was kept:\n");
        let mut listed = 0usize;
        let mut bytes = 0usize;
        for path in overlaps.iter().take(MAX_LISTED_PATHS) {
            let line = format!("  {}\n", display_path(path));
            if bytes + line.len() > MAX_LIST_BYTES {
                break;
            }
            bytes += line.len();
            out.push_str(&line);
            listed += 1;
        }
        if overlaps.len() > listed {
            out.push_str(&format!("  and {} more\n", overlaps.len() - listed));
        }
    }
    out
}

/// The host record's line (BG-R49): who sent it back, when and the counts. Never the message,
/// paths or file contents.
fn record_line(job: &JobRow, by: &str, kept: usize, overlaps: usize, at: i64) -> String {
    let title = crate::task_board::line_text(&job.title, 80);
    format!(
        "Background job \"{title}\" sent back for changes by {} at {at} (unix seconds): {} kept, \
         {overlaps} also changed in the main Space",
        display_path(by),
        plural(kept, "file", "files"),
    )
}

/// The rebuilt copy: its new manifest (committed under the copy Space), the HEADs the rebuild
/// read and the lists.
struct Built {
    to: String,
    copy_head: Option<String>,
    main_head: Option<String>,
    rebuilt: Rebuilt,
}

/// Reads base, copy and main now and commits the copy's new manifest (BG-R42, R43, R45). No
/// chunk is written and no HEAD moves.
fn rebuild(
    store: &SqliteWorkflowStore,
    manifests: &ManifestManager,
    job: &JobRow,
) -> Result<Built, OrchestratorError> {
    let unavailable = |what: &str, e: &dyn std::fmt::Display| {
        OrchestratorError::Core(format!("the copy's files were not rebuilt: {what}: {e}"))
    };
    let main_head = manifests
        .read_head(&job.main_space_id)
        .map_err(|e| unavailable("main HEAD", &e))?;
    let copy_head = manifests
        .read_head(&job.copy_space_id)
        .map_err(|e| unavailable("copy HEAD", &e))?;
    let sides = sides_at(store, manifests, job, main_head.as_deref())
        .map_err(|e| unavailable("files", &e))?;
    let rebuilt = vam_storage::rebuild_copy(&sides.base, &sides.copy, &sides.main);
    let mut manifest = MerkleManifest::new(job.copy_space_id.clone(), copy_head.clone());
    manifest.files = rebuilt.files.clone();
    manifest.files.extend(sides.copy_data);
    manifest.files.sort_by(|a, b| a.path.cmp(&b.path));
    let to = manifests
        .commit_manifest(&manifest)
        .map_err(|e| unavailable("manifest", &e))?;
    Ok(Built {
        to,
        copy_head,
        main_head,
        rebuilt,
    })
}

/// The request of the new run: the job's previous run's agent, pinned version, model and
/// budgets, on the same Space and thread, with `prompt` as the user message (BG-R47). Its
/// `idempotency_key` differs from the run row's key, as the first run's does, so the starter's
/// start adopts the row.
fn changes_spec(
    store: &SqliteWorkflowStore,
    job: &JobRow,
    run_id: &str,
    start_key: &str,
    prompt: &str,
) -> Result<vam_spec::v1::RunSpec, OrchestratorError> {
    let earlier = store
        .get_run_spec_context(&job.run_id)
        .ok()
        .and_then(|(json, _, _)| json)
        .and_then(|json| {
            vam_spec::encoding::json_to_proto::<vam_spec::v1::RunSpec>("vam.v1.RunSpec", &json).ok()
        })
        .ok_or_else(|| {
            OrchestratorError::CorruptState("the background run's request is unreadable".into())
        })?;
    let mut inputs = Struct::default();
    inputs.fields.insert(
        "prompt".to_string(),
        prost_types::Value {
            kind: Some(Kind::StringValue(prompt.to_string())),
        },
    );
    let model = crate::run_context::extract_model(&earlier);
    if !model.trim().is_empty() {
        inputs.fields.insert(
            "model".to_string(),
            prost_types::Value {
                kind: Some(Kind::StringValue(model)),
            },
        );
    }
    Ok(vam_spec::v1::RunSpec {
        run_id: Some(vam_spec::v1::ResourceId {
            urn: run_id.to_string(),
        }),
        agent_ref: earlier.agent_ref.clone(),
        workspace_ref_uri: format!("volume://{}", job.copy_space_id),
        space_id: job.copy_space_id.clone(),
        thread_id: job.copy_thread_id.clone(),
        thread_ref: job.copy_thread_id.clone(),
        inputs: Some(inputs),
        idempotency_key: start_key.to_string(),
        max_duration: earlier.max_duration,
        max_financial_budget: earlier.max_financial_budget.clone(),
        ..Default::default()
    })
}

/// The principal the job's run starts as: the stored caller's.
fn caller_principal(store: &SqliteWorkflowStore, job: &JobRow) -> Option<String> {
    let json: Option<String> = store
        .connection
        .lock()
        .ok()?
        .query_row(
            "SELECT caller_json FROM background_jobs WHERE job_id = ?1",
            [&job.job_id],
            |r| r.get(0),
        )
        .optional()
        .ok()
        .flatten()
        .flatten();
    json.and_then(|j| serde_json::from_str::<crate::inbox::QueuedCaller>(&j).ok())
        .map(|c| c.principal)
}

/// Ask for changes on a job's review gate, after the owner and revision checks and the check of
/// `response` (BG-R40 to R50, R67): refused with the gate left open for a failed job (409), a
/// job no longer in `review` (409, already decided) and an agent the owner may no longer run
/// (403, with the reason on the card). Otherwise the copy is rebuilt and, in one store step, the
/// job goes back to `running` with a new run and the gate is settled as SUBMITTED; the queue pass
/// is woken to start the run.
pub(super) fn ask(
    store: &SqliteWorkflowStore,
    layout: &Drive9Layout,
    job: &JobRow,
    d: &Decision<'_>,
    message: &str,
) -> Result<(), OrchestratorError> {
    if job.state == STATE_FAILED {
        return Err(OrchestratorError::Conflict(FAILED_REFUSAL.into()));
    }
    if job.state != STATE_REVIEW {
        return Err(OrchestratorError::ApprovalAlreadyDecided(
            d.request_id.to_string(),
        ));
    }
    if !owner_may_run(store, job)? {
        note_on_card(store, d.request_id, REVOKED_LINE);
        return Err(OrchestratorError::PermissionDenied(REVOKED_LINE.into()));
    }
    let manifests = ManifestManager::new(layout.clone(), ChunkStore::new(layout.clone()));
    let built = rebuild(store, &manifests, job)?;
    let (kept, overlaps) = (built.rebuilt.kept, built.rebuilt.overlaps.len());

    let ask_key = format!("background-ask:{}", d.request_id);
    let start_key = format!("background-ask-start:{}", d.request_id);
    let run_id = format!(
        "urn:vam:run:local.vam.dev/acme/run-{}",
        crate::spaces::mint_id("b").to_lowercase()
    );
    let prompt = changes_message(message, &built.rebuilt.overlaps);
    let spec = changes_spec(store, job, &run_id, &start_key, &prompt)?;
    let spec_json = vam_spec::encoding::proto_to_json("vam.v1.RunSpec", &spec)
        .map_err(OrchestratorError::Core)?;
    let principal = caller_principal(store, job).unwrap_or_else(|| d.principal.to_string());
    let source = crate::api::run_start::RunSource::Background {
        job_id: job.job_id.clone(),
    }
    .record();
    let rebuilding = json!({ "rebuilding": {
        "to": built.to,
        "from": built.copy_head,
        "main": built.main_head,
    }});
    let at = now();

    let events = {
        let c = store
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        let tx = c.unchecked_transaction()?;
        // The job leaves `review` only if it is still there with this gate (BG-R44, R67).
        let moved = tx.execute(
            "UPDATE background_jobs SET state = 'running', base_manifest = ?2, review_at = NULL,
                    changed_files = ?3, conflicts = NULL, run_id = ?4, review_approval_id = NULL
             WHERE job_id = ?1 AND state = 'review' AND review_approval_id = ?5",
            params![
                job.job_id,
                built.main_head.clone().unwrap_or_default(),
                rebuilding.to_string(),
                run_id,
                d.request_id
            ],
        )?;
        if moved == 0 {
            return Err(OrchestratorError::ApprovalAlreadyDecided(
                d.request_id.to_string(),
            ));
        }
        // A PENDING run with no session, keyed by the gate: a repeated decision makes no second.
        tx.execute(
            "INSERT INTO runs (run_id, state, revision, spec_json, session_id, agent_urn, \
             idempotency_key, owner_principal, owner_user_id, source, created_at) \
             VALUES (?1, 'PENDING', 0, ?2, NULL, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                run_id,
                spec_json,
                job.agent_urn,
                ask_key,
                principal,
                crate::owner::resolved_owner(&job.owner_user_id),
                source,
                at
            ],
        )?;
        crate::workflow::append_outbox(&tx, &run_id, "vam.v1.run.created", "queued")?;
        end_gate(
            &tx,
            d.request_id,
            &GateEnd::Submitted {
                principal: d.principal,
                user_id: d.user_id,
                surface: d.surface,
                response: d.response_json.unwrap_or("{}"),
            },
            at,
        )?;
        // One host record to the run the job's events name; never the message or any path.
        let event = append_json(
            &tx,
            &event_run(&tx, job),
            EVENT_RECORD,
            &json!({
                "jobId": job.job_id,
                "threadId": job.copy_thread_id,
                "title": job.title,
                "state": STATE_RUNNING,
                "by": d.user_id,
                "at": at,
                "files": kept,
                "overlaps": overlaps,
                "line": record_line(job, d.user_id, kept, overlaps, at),
            }),
        )?;
        tx.commit()?;
        vec![event]
    };
    publish(store, events);
    crate::task_board::on_background_state(store, job, STATE_RUNNING);
    store.queue_wake.notify_one();
    Ok(())
}

/// The start step of a sent-back job (BG-R45): moves the copy's HEAD to the rebuilt manifest by
/// compare-and-set from the HEAD the rebuild read, then drops the `rebuilding` key. A HEAD
/// already at the rebuilt manifest counts as moved; any other HEAD is an error, and the caller
/// fails the job as BG-R17 does. A job with no `rebuilding` key is not touched.
pub(super) fn move_rebuilt_head(
    store: &SqliteWorkflowStore,
    layout: &Drive9Layout,
    job: &JobRow,
) -> Result<(), String> {
    let Some(rebuilding) = read_rebuilding(job) else {
        return Ok(());
    };
    let manifests = ManifestManager::new(layout.clone(), ChunkStore::new(layout.clone()));
    let head = manifests
        .read_head(&job.copy_space_id)
        .map_err(|e| format!("the copy's HEAD was not read: {e}"))?;
    if head.as_deref() != Some(rebuilding.to.as_str()) {
        match manifests.compare_and_set_head(
            &job.copy_space_id,
            rebuilding.from.as_deref(),
            &rebuilding.to,
        ) {
            Ok(true) => {}
            Ok(false) => return Err("the copy's files changed after they were rebuilt".to_string()),
            Err(e) => return Err(format!("the copy's HEAD was not moved: {e}")),
        }
    }
    let dropped = store.connection.lock().map(|c| {
        c.execute(
            "UPDATE background_jobs SET changed_files = NULL
             WHERE job_id = ?1 AND state = 'running'",
            [&job.job_id],
        )
    });
    if !matches!(dropped, Ok(Ok(_))) {
        // The key stays; the next start finds the HEAD already moved.
        tracing::warn!("background: {}: rebuilding key not dropped", job.job_id);
    }
    Ok(())
}
