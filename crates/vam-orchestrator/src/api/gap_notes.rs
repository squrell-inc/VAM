//! `GET /v1/node/gap-notes`: what held agents back, grouped and counted (GN-R11 to GN-R14).

use std::collections::HashMap;

use axum::extract::{Query, State};
use axum::response::Response;

use crate::api::auth::AuthContext;
use crate::api::error::ApiError;
use crate::api::{json_http_response, AppState};
use crate::gap_notes::{parse_range, rfc3339};
use crate::keys::USERS_ADMIN_SCOPE;
use crate::model_usage::utc_today;
use vam_spec::v1::{GapNoteRow, GapNoteTotals, GetNodeGapNotesResponse};

/// Org admins (`users:admin`) read the notes of the last 30 UTC days, or `from` to `to`
/// (at most 92 days). The body holds no user id, email or name: the table has no such column.
pub async fn get_gap_notes(
    State(state): State<AppState>,
    auth: AuthContext,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Response, ApiError> {
    state
        .pdp
        .authorize(&auth, "GetNodeGapNotes", USERS_ADMIN_SCOPE)?;
    let (from, to) = parse_range(
        query.get("from").map(String::as_str),
        query.get("to").map(String::as_str),
        utc_today(),
    )?;
    let agent = query
        .get("agent")
        .map(|a| a.trim())
        .filter(|a| !a.is_empty());
    let report = state.store.gap_notes_report(from, to, agent)?;
    let response = GetNodeGapNotesResponse {
        from: from.to_string(),
        to: to.to_string(),
        rows: report
            .rows
            .into_iter()
            .map(|r| GapNoteRow {
                kind: r.kind,
                reason: r.reason,
                subject: r.subject,
                fix_change: r.fix_change,
                runs: r.runs,
                hits: r.hits,
                agents: r.agents,
                agent_urns: r.agent_urns,
                last_seen: rfc3339(r.last_seen),
            })
            .collect(),
        totals: Some(GapNoteTotals {
            runs: report.runs,
            notes: report.notes,
        }),
    };
    // Every key is written, empty ones too: a loop row has `"reason":"","subject":""`.
    let json = vam_spec::encoding::proto_to_json_with_defaults(
        "vam.v1.GetNodeGapNotesResponse",
        &response,
    )
    .map_err(crate::error::OrchestratorError::Core)?;
    Ok(json_http_response(axum::http::StatusCode::OK, json))
}
