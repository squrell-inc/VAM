//! The starter of queued messages (AR-3.8, owner decision D).
//!
//! A queued message is a `run_inbox` row plus a PENDING run with no session, created when the
//! message was taken in. When the task it waits behind has ended (any end but a user stop,
//! which discards it) and the workspace is free, the starter starts that run: it posts the
//! stored request through `create_run` as the person who sent it, naming the PENDING run's
//! id, and `create_run` adopts the row. One task does this, one run at a time per workspace,
//! so a message starts once. A pass is woken by every terminal write, ticks every few
//! seconds, and runs once when vamd starts (a message queued behind a run that ended while
//! vamd was down).

use std::collections::HashSet;
use std::time::Duration;

use axum::http::StatusCode;
use vam_spec::v1::{CreateRunRequest, RunSpec};

use super::run_start::{start_run, StartError, StartOpts};
use super::AppState;
use crate::inbox::QueuedStart;
use crate::inbox_store::InboxRow;
use crate::receipt::is_terminal;

/// How often a pass runs with no wake.
const TICK: Duration = Duration::from_secs(2);

/// One pass at a time, whoever asks (the task, a test).
static PASS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Spawns the starter. A pass also runs right away, for a restart.
pub fn spawn_queue_starter(state: AppState) {
    tokio::spawn(async move {
        loop {
            run_queue_pass(&state).await;
            tokio::select! {
                _ = state.store.queue_wake.notified() => {}
                _ = tokio::time::sleep(TICK) => {}
            }
        }
    });
}

/// Turns the steers of ended runs into queued tasks, then starts the oldest startable queued
/// message of each workspace. Returns how many runs it started.
pub async fn run_queue_pass(state: &AppState) -> usize {
    let _pass = PASS.lock().await;
    let store = &state.store;
    // Delegated children recorded by `delegate_run` (PA-3.5) start first, in the same pass.
    // Background jobs the owner approved are applied first (BG-R22): a job that waited for a
    // task is written before the pass starts queued work on its Space, and a job a crash left
    // `applying` is retried here at start (BG-R25).
    let machines = crate::page_data::turn::Machines {
        manager: state.manager.clone(),
        layout: crate::manager::drive9_layout(),
    };
    crate::background::apply_pending(store, crate::app_queue::queues(), &machines).await;
    let mut started = super::delegate_start::start_children(state).await;
    // Background jobs recorded by `background_start` (BG-R7) start in the same pass.
    started += super::delegate_start::start_backgrounds(state).await;
    // Report runs of ended children (PA-3.8) start in the same pass, before queued messages.
    started += super::delegate_start::start_reports(state).await;
    started += super::delegate_start::start_reply_reports(state).await;
    stop_discarded_backgrounds(state);
    crate::inbox::queue_ended_runs_steers(store);
    let queued = match store.list_queued() {
        Ok(rows) => rows,
        Err(err) => {
            tracing::warn!("queue: queued messages not listed: {err}");
            return 0;
        }
    };
    let mut seen: HashSet<String> = HashSet::new();
    for row in queued {
        // A triggered fire carries a window: past it the run ends EXPIRED and never starts,
        // wherever it stands in the line.
        if past_its_window(&row) {
            if let Some(queued_run) = row.started_run_id.as_deref() {
                expire(state, &row, queued_run);
            }
            continue;
        }
        // Oldest first, and only the oldest of a workspace is looked at: the others wait
        // their turn even when the oldest cannot start yet.
        if !seen.insert(row.workspace_id.clone()) {
            continue;
        }
        if start_queued(state, &row).await {
            started += 1;
        }
    }
    started
}

/// Background runs vamd discarded while they were live (BG-R30) are stopped here: the
/// permission check could only deny the call. One stop per run at a time; a stop that fails is
/// tried again by the next pass.
fn stop_discarded_backgrounds(state: &AppState) {
    static STOPPING: std::sync::Mutex<Option<HashSet<String>>> = std::sync::Mutex::new(None);
    for (run_id, owner) in crate::background::runs_to_stop(&state.store) {
        let fresh = STOPPING
            .lock()
            .map(|mut set| set.get_or_insert_with(HashSet::new).insert(run_id.clone()))
            .unwrap_or(false);
        if !fresh {
            continue;
        }
        let state = state.clone();
        tokio::spawn(async move {
            super::stop::stop_for_host(&state, &owner, &run_id).await;
            if let Ok(mut set) = STOPPING.lock() {
                if let Some(set) = set.as_mut() {
                    set.remove(&run_id);
                }
            }
        });
    }
}

/// What the starter does with a queued message now.
pub(crate) enum Next {
    /// It cannot start yet (the task it waits behind is live, the workspace is busy), or it
    /// is spent (started, cancelled, failed at a check).
    Nothing,
    /// Start it: the run to adopt, the re-checked caller and the request.
    Start {
        queued_run: String,
        caller: Box<super::run_start::RunCaller>,
        spec: Box<RunSpec>,
    },
}

/// Starts one queued message if it can start now. `true` when a run was started.
async fn start_queued(state: &AppState, row: &InboxRow) -> bool {
    let store = &state.store;
    let Next::Start {
        queued_run,
        caller,
        mut spec,
    } = prepare_queued(state, row)
    else {
        return false;
    };
    let opts = StartOpts {
        skip_if_busy: false,
        idempotency_key: spec.idempotency_key.clone(),
        traceparent: None,
    };

    let _starting = store.begin_queue_start(&queued_run);
    // A report that joined this one while it waited is in the stored message (PA-R228).
    crate::delegation::refresh_report_prompt(store, &queued_run, &mut spec);
    // The message's tags go to the run it starts, without a second check (the recipient is
    // re-checked when the assistant asks).
    let req = CreateRunRequest {
        spec: Some(*spec),
        mentions: row
            .mention_ids()
            .into_iter()
            .map(|user_id| vam_spec::v1::Mention { user_id })
            .collect(),
        ..Default::default()
    };
    match start_run(state, &caller, req, opts).await {
        Ok(_) => {
            if store
                .mark_queued_started(&row.run_id, row.seq)
                .unwrap_or(false)
            {
                crate::inbox::emit_started(store, &row.run_id, row.seq, &queued_run);
            }
            true
        }
        // The workspace was taken between the check and the start: it stays queued.
        Err(StartError::Busy { .. }) => false,
        Err(err) => {
            let err = err.into_api();
            // The same answer by status, for a refusal the HTTP path reports as a conflict.
            if (err.status == StatusCode::CONFLICT || err.status == StatusCode::TOO_MANY_REQUESTS)
                && err.retryable
            {
                return false;
            }
            // A delegated child refused at its start reads `not_started` (PA-R217).
            let reason =
                if err.status == StatusCode::FORBIDDEN || err.status == StatusCode::NOT_FOUND {
                    crate::delegation::REASON_NO_ACCESS
                } else {
                    crate::delegation::REASON_START_FAILED
                };
            fail(
                state,
                row,
                &queued_run,
                &format!("the queued message was not started: {}", err.message),
                reason,
            );
            false
        }
    }
}

/// Every check before a queued message starts, in order: its run is still a queued PENDING
/// row, the task it waits behind has ended, the workspace is free, its request reads, its
/// caller still stands (`to_caller`: a revoked key or a deactivated user starts nothing), a
/// fire's grant still stands, and a delegated child's Space and agent access still stand
/// (PA-R217). A failed check ends the run and spends the row.
pub(crate) fn prepare_queued(state: &AppState, row: &InboxRow) -> Next {
    let store = &state.store;
    let Some(queued_run) = row.started_run_id.clone() else {
        return Next::Nothing;
    };
    // What the run behind the message is now. A person may have cancelled it; a pass that
    // died after starting it left it started.
    match store.get_run_state(&queued_run).as_deref() {
        Ok("PENDING") if store.is_queued_run(&queued_run) => {}
        Ok("CANCELLED") => {
            let _ = store.mark_queued_discarded(&row.run_id, row.seq);
            crate::delegation::never_started(store, &queued_run, crate::delegation::REASON_STOPPED);
            return Next::Nothing;
        }
        Ok(_) => {
            if store
                .mark_queued_started(&row.run_id, row.seq)
                .unwrap_or(false)
            {
                crate::inbox::emit_started(store, &row.run_id, row.seq, &queued_run);
            }
            return Next::Nothing;
        }
        Err(_) => {
            let _ = store.mark_queued_discarded(&row.run_id, row.seq);
            return Next::Nothing;
        }
    }
    // The task it waits behind must have ended, and the workspace be free. A row behind an
    // app's machine waits for no task: its start tries again to put the machine away.
    if !super::inbox::is_app_machine(&row.run_id)
        && !store
            .get_run_state(&row.run_id)
            .map(|s| is_terminal(&s))
            .unwrap_or(false)
    {
        return Next::Nothing;
    }
    if super::inbox::workspace_busy(state, &row.workspace_id) {
        return Next::Nothing;
    }
    // A press runs there, or the app's machine is being put away: the start would wait for it,
    // and every other start on the node behind it. The next pass looks again.
    if crate::app_queue::queues().is_held(&row.workspace_id) {
        return Next::Nothing;
    }

    let Some(start) = row
        .queued_spec_json
        .as_deref()
        .and_then(|json| serde_json::from_str::<QueuedStart>(json).ok())
    else {
        fail(
            state,
            row,
            &queued_run,
            "the queued message has no request to start",
            crate::delegation::REASON_START_FAILED,
        );
        return Next::Nothing;
    };
    let caller = match start.caller.to_caller(store) {
        Ok(caller) => caller,
        // A store read decides nothing: the message stays queued for a later pass (DS-R5).
        Err(
            crate::error::OrchestratorError::StorageUnavailable
            | crate::error::OrchestratorError::Database(_),
        ) => {
            return Next::Nothing;
        }
        Err(err) => {
            fail(
                state,
                row,
                &queued_run,
                &format!("the queued message was not started: {err}"),
                crate::delegation::REASON_NO_ACCESS,
            );
            return Next::Nothing;
        }
    };
    // A fire starts only while its grant, its broker and its user's permission still stand.
    if let Some(why) =
        crate::gateway::recheck_queued_fire(store, &caller, &crate::keys::default_scopes_for_role)
    {
        fail(
            state,
            row,
            &queued_run,
            &why,
            crate::delegation::REASON_NO_ACCESS,
        );
        return Next::Nothing;
    }
    // A delegated child starts only while its Space stands and its person may still use the
    // agent (PA-R217).
    if let Some((reason, why)) =
        crate::delegation::recheck_queued_child(store, &caller, &queued_run)
    {
        fail(state, row, &queued_run, &why, reason);
        return Next::Nothing;
    }
    // A queued report starts only while it can be delivered (PA-R230).
    if let Some((reason, why)) = crate::delegation::recheck_queued_report(store, &queued_run) {
        fail(state, row, &queued_run, &why, reason);
        return Next::Nothing;
    }
    // The same for a queued reply report (AC-R52).
    if let Some((reason, why)) = crate::requests::recheck_queued_reply_report(store, &queued_run) {
        fail(state, row, &queued_run, &why, reason);
        return Next::Nothing;
    }
    let mut spec: RunSpec =
        match vam_spec::encoding::json_to_proto("vam.v1.RunSpec", &start.request) {
            Ok(spec) => spec,
            Err(err) => {
                fail(
                    state,
                    row,
                    &queued_run,
                    &format!("the queued request is unreadable: {err}"),
                    crate::delegation::REASON_START_FAILED,
                );
                return Next::Nothing;
            }
        };
    spec.run_id = Some(vam_spec::v1::ResourceId {
        urn: queued_run.clone(),
    });
    Next::Start {
        queued_run,
        caller: Box::new(caller),
        spec: Box::new(spec),
    }
}

/// Whether the queued message is a fire (or a queued delegated child, PA-R216) whose
/// `not_after` has passed.
pub(crate) fn past_its_window(row: &InboxRow) -> bool {
    row.queued_spec_json
        .as_deref()
        .and_then(|json| serde_json::from_str::<QueuedStart>(json).ok())
        .and_then(|start| start.caller.not_after)
        .is_some_and(|not_after| now_secs() > not_after)
}

/// Unix seconds now.
fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// The queued fire's window passed: its run ends EXPIRED and the row is spent. A delegated
/// child reads `not_started`, reason `expired` (PA-R216).
pub(crate) fn expire(state: &AppState, row: &InboxRow, queued_run: &str) {
    tracing::info!("queue: {queued_run}: not started, its window passed");
    let _ = state.store.expire_queued_run(
        queued_run,
        "the queued fire was not started before its not_after",
    );
    let _ = state.store.mark_queued_discarded(&row.run_id, row.seq);
    crate::delegation::never_started(&state.store, queued_run, crate::delegation::REASON_EXPIRED);
}

/// The message cannot start: its run ends FAILED with the message and the row is spent. A
/// delegated child reads `not_started` with the short `reason` (PA-R217, decision 15); a report
/// puts the undelivered event on its child run (PA-R230).
fn fail(state: &AppState, row: &InboxRow, queued_run: &str, message: &str, reason: &str) {
    tracing::warn!("queue: {queued_run}: {message}");
    let failed = state
        .store
        .fail_queued_run(queued_run, message)
        .unwrap_or(false);
    let _ = state.store.mark_queued_discarded(&row.run_id, row.seq);
    crate::delegation::never_started(&state.store, queued_run, reason);
    if failed {
        crate::delegation::report_not_delivered(&state.store, queued_run, reason);
        crate::requests::reply_report_not_delivered(&state.store, queued_run, reason);
    }
}
