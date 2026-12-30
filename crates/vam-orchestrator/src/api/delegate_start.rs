//! The starter of delegated child runs (PA-3.5, PA-R210, R213) and of their report runs
//! (PA-3.8, PA-R224).
//!
//! A child recorded behind a live task in its Space is not started here: it waits in the
//! queue (`api/queue.rs`) as a whole run and starts when the Space frees (PA-3.7, PA-R215).
//!
//! `delegate_run` records the child (thread, PENDING run, `delegations` row) before it answers
//! and wakes the queue starter, whose pass calls [`start_children`]. The pass also runs on a
//! tick and once when vamd starts, so a child starts even if the asking run's VM died, or vamd
//! restarted, after the tool answered.

use axum::http::StatusCode;
use vam_spec::v1::CreateRunRequest;

use super::run_start::{start_run, StartError, StartOpts};
use super::AppState;

/// Starts every recorded child that can start now. Returns how many started. Called inside the
/// queue starter's pass, so one pass at a time.
pub async fn start_children(state: &AppState) -> usize {
    let store = &state.store;
    let mut started = 0;
    for child in crate::delegation::children_to_start(store) {
        if store.queue_start_in_progress(&child) {
            continue;
        }
        // The caller copy is re-checked here (owner decision 14); `start_run` then re-checks
        // agent access with it and loads only the target agent's spec and policies (PA-R214).
        let Some(prepared) = crate::delegation::prepare_child_start(store, &child) else {
            continue;
        };
        if held(&prepared.spec) {
            continue;
        }
        let opts = StartOpts {
            skip_if_busy: false,
            idempotency_key: prepared.spec.idempotency_key.clone(),
            traceparent: None,
        };
        let req = CreateRunRequest {
            spec: Some(prepared.spec),
            ..Default::default()
        };
        // Marks the PENDING row as being started, so `start_run` adopts it and a busy Space
        // answers Busy instead of steering or queueing the message.
        let starting = store.begin_queue_start(&child);
        match start_run(state, &prepared.caller, req, opts).await {
            Ok(_) => started += 1,
            // A task took the target Space after the tool answered `started`: the child is
            // queued behind it as a whole run with its 24-hour window, never steered into it
            // (PA-R215, R216). If the Space freed meanwhile it stays as it is and the next
            // pass starts it.
            Err(StartError::Busy { .. }) => {
                drop(starting);
                crate::delegation::queue_after_busy_start(store, &child);
            }
            Err(err) => {
                let err = err.into_api();
                if (err.status == StatusCode::CONFLICT
                    || err.status == StatusCode::TOO_MANY_REQUESTS)
                    && err.retryable
                {
                    continue;
                }
                let reason =
                    if err.status == StatusCode::FORBIDDEN || err.status == StatusCode::NOT_FOUND {
                        crate::delegation::REASON_NO_ACCESS
                    } else {
                        crate::delegation::REASON_START_FAILED
                    };
                crate::delegation::child_not_started(
                    store,
                    &child,
                    reason,
                    &format!("the delegated run was not started: {}", err.message),
                );
            }
        }
    }
    started
}

/// A Space whose line is held is left for the next pass. The start would wait for the press
/// there, up to 90 s, and every other start on the node behind it.
fn held(spec: &vam_spec::v1::RunSpec) -> bool {
    crate::app_queue::queues().is_held(&spec.space_id)
}

/// Starts every recorded background job whose run has not started yet (BG-R7): as the person
/// who asked (the caller copy, re-checked), in the job's hidden copy Space, so it runs beside the
/// main Space's live task in its own VM. Returns how many started. Called inside the queue
/// starter's pass, which also runs once when vamd starts, so a job starts even if the asking
/// run's VM died, or vamd restarted, after the tool answered (BG-R18).
pub async fn start_backgrounds(state: &AppState) -> usize {
    let store = &state.store;
    let mut started = 0;
    for job in crate::background::jobs_to_start(store) {
        let Some(prepared) = crate::background::prepare_start(store, &job) else {
            continue;
        };
        if store.queue_start_in_progress(&prepared.run_id) {
            continue;
        }
        let opts = StartOpts {
            skip_if_busy: false,
            idempotency_key: prepared.spec.idempotency_key.clone(),
            traceparent: None,
        };
        let req = CreateRunRequest {
            spec: Some(prepared.spec),
            ..Default::default()
        };
        // Marks the PENDING row as being started, so `start_run` adopts it.
        let starting = store.begin_queue_start(&prepared.run_id);
        match start_run(state, &prepared.caller, req, opts).await {
            Ok(_) => started += 1,
            // Nothing else runs in a fresh copy Space; a busy answer means a start of this very
            // run is in flight. The next pass looks again.
            Err(StartError::Busy { .. }) => drop(starting),
            Err(err) => {
                let err = err.into_api();
                if (err.status == StatusCode::CONFLICT
                    || err.status == StatusCode::TOO_MANY_REQUESTS)
                    && err.retryable
                {
                    continue;
                }
                if let Ok(Some(row)) = store.get_background_job(&job) {
                    crate::background::not_started(
                        store,
                        &row,
                        &format!("the background run was not started: {}", err.message),
                    );
                }
            }
        }
    }
    started
}

/// Starts every recorded report run that can start now (PA-3.8, PA-R224), as the person (the
/// delegation's caller copy, re-checked) and the parent Space's agent. A busy parent Space
/// queues the report behind its live task as a whole run, never a steer (W7 joins waiting
/// reports, PA-R228). Returns how many started. Called inside the queue starter's pass.
pub async fn start_reports(state: &AppState) -> usize {
    let store = &state.store;
    let mut started = 0;
    for report in crate::delegation::reports_to_start(store) {
        if store.queue_start_in_progress(&report) {
            continue;
        }
        // The start is marked before the request is read, so a report joining this one after
        // the read finds it starting and makes its own run (PA-R228).
        let starting = store.begin_queue_start(&report);
        let Some(prepared) = crate::delegation::prepare_report_start(store, &report) else {
            continue;
        };
        if held(&prepared.spec) {
            continue;
        }
        let opts = StartOpts {
            skip_if_busy: false,
            idempotency_key: prepared.spec.idempotency_key.clone(),
            traceparent: None,
        };
        let req = CreateRunRequest {
            spec: Some(prepared.spec),
            ..Default::default()
        };
        match start_run(state, &prepared.caller, req, opts).await {
            Ok(_) => started += 1,
            Err(StartError::Busy { .. }) => {
                drop(starting);
                crate::delegation::queue_report_after_busy_start(store, &report);
            }
            Err(err) => {
                let err = err.into_api();
                if (err.status == StatusCode::CONFLICT
                    || err.status == StatusCode::TOO_MANY_REQUESTS)
                    && err.retryable
                {
                    continue;
                }
                let reason =
                    if err.status == StatusCode::FORBIDDEN || err.status == StatusCode::NOT_FOUND {
                        crate::delegation::REASON_NO_ACCESS
                    } else {
                        crate::delegation::REASON_START_FAILED
                    };
                crate::delegation::report_not_started(
                    store,
                    &report,
                    reason,
                    &format!("the report was not started: {}", err.message),
                );
            }
        }
    }
    started
}

/// Starts every recorded reply report (AC-R50), in the order their requests ended, as the asker
/// (the request's caller copy, re-checked) and the asking Space's assistant. A busy Space
/// queues the report behind its live task as a whole run, never a steer. Returns how many
/// started. Called inside the queue starter's pass.
pub async fn start_reply_reports(state: &AppState) -> usize {
    let store = &state.store;
    let mut started = 0;
    for report in crate::requests::reply_reports_to_start(store) {
        if store.queue_start_in_progress(&report) {
            continue;
        }
        let starting = store.begin_queue_start(&report);
        let Some(prepared) = crate::requests::prepare_reply_report_start(store, &report) else {
            continue;
        };
        if held(&prepared.spec) {
            continue;
        }
        let opts = StartOpts {
            skip_if_busy: false,
            idempotency_key: prepared.spec.idempotency_key.clone(),
            traceparent: None,
        };
        let req = CreateRunRequest {
            spec: Some(prepared.spec),
            ..Default::default()
        };
        match start_run(state, &prepared.caller, req, opts).await {
            Ok(_) => started += 1,
            Err(StartError::Busy { .. }) => {
                drop(starting);
                crate::requests::queue_reply_report_after_busy_start(store, &report);
            }
            Err(err) => {
                let err = err.into_api();
                if (err.status == StatusCode::CONFLICT
                    || err.status == StatusCode::TOO_MANY_REQUESTS)
                    && err.retryable
                {
                    continue;
                }
                let reason =
                    if err.status == StatusCode::FORBIDDEN || err.status == StatusCode::NOT_FOUND {
                        crate::delegation::REASON_NO_ACCESS
                    } else {
                        crate::delegation::REASON_START_FAILED
                    };
                crate::requests::reply_report_not_started(
                    store,
                    &report,
                    reason,
                    &format!("the reply was not started: {}", err.message),
                );
            }
        }
    }
    started
}
