//! The starter of delegated child runs (PA-3.5, PA-R210, R213).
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
        let _starting = store.begin_queue_start(&child);
        match start_run(state, &prepared.caller, req, opts).await {
            Ok(_) => started += 1,
            // The target Space has a live task: the child stays PENDING and starts when the
            // Space frees, never steered into the live task. W5 (PA-3.7, PA-R215) replaces this
            // with a real queue, the `queued` answer and the 24-hour window.
            Err(StartError::Busy { .. }) => {}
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
