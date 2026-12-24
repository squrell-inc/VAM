//! Model records HTTP: `GET /v1/models` (`node:read`), `PUT` and `DELETE /v1/node/models/{id}`
//! (`users:admin` or `brokers:admin`, `Idempotency-Key` required).

use std::collections::HashMap;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::put;

use crate::api::auth::{require_idempotency_key, AuthContext};
use crate::api::error::{json_response, parse_json_body, ApiError};
use crate::api::{ensure_ready, json_http_response, AppState};
use crate::error::OrchestratorError;
use crate::keys::BROKERS_ADMIN_SCOPE;
use crate::model_records::{
    DeleteOutcome, ModelRow, UnitPrice, OUTPUT_MODALITIES, SOURCE_OPERATOR,
};
use crate::model_usage::{parse_query, utc_today, UsageRow};
use vam_spec::v1::{
    GetNodeModelUsageResponse, ListModelsResponse, ModelPrices, ModelRecord, ModelUsageRow,
    ModelUsageTotals, PutNodeModelRequest,
};

pub fn node_model_route() -> axum::routing::MethodRouter<AppState> {
    put(put_model).delete(delete_model)
}

/// The record as `GET /v1/models` shows it. `allowed` is true when the record is enabled, reads
/// text (VI-R4) and the allowlist is empty or names its `modelName`.
fn to_record(row: &ModelRow, allowlist: &[String]) -> ModelRecord {
    let allowed = row.enabled
        && row.reads("text")
        && (allowlist.is_empty() || allowlist.contains(&row.model_name));
    ModelRecord {
        id: row.id.clone(),
        provider: row.provider.clone(),
        model_name: row.model_name.clone(),
        display_name: row.display_name.clone(),
        input_modalities: row.input_modalities.clone(),
        output_modalities: row.output_modalities.clone(),
        context_window: row.context_window,
        embedding_dimensions: row.embedding_dimensions,
        supports_tools: Some(row.supports_tools),
        supports_structured_output: Some(row.supports_structured_output),
        prices: Some(ModelPrices {
            input_micro: row.price_input_micro,
            output_micro: row.price_output_micro,
            cache_read_micro: row.price_cache_read_micro,
            cache_write_micro: row.price_cache_write_micro,
            cache_write_long_micro: row.price_cache_write_long_micro,
        }),
        enabled: Some(row.enabled),
        allowed: Some(allowed),
        source: row.source.clone(),
        unit_prices: row
            .unit_prices
            .iter()
            .map(|p| vam_spec::v1::UnitPrice {
                unit: p.unit.clone(),
                micro: p.micro,
            })
            .collect(),
    }
}

fn answer_record(state: &AppState, row: &ModelRow) -> Result<Response, ApiError> {
    let (allowlist, _) = state.store.node_model_settings()?;
    let (code, json) = json_response("vam.v1.ModelRecord", &to_record(row, &allowlist))?;
    Ok(json_http_response(code, json))
}

fn usage_row(row: &UsageRow) -> ModelUsageRow {
    ModelUsageRow {
        provider: row.provider.clone(),
        model_id: row.model_id.clone(),
        model: row.model.clone(),
        calls: row.calls,
        prompt_tokens: row.prompt_tokens,
        completion_tokens: row.completion_tokens,
        cost_micro: row.cost_micro,
        audio_seconds: row.audio_seconds,
    }
}

/// `GET /v1/node/model-usage` (`brokers:admin`): calls, tokens and cost by provider or model
/// over a UTC date range (MR-R26 to MR-R30).
pub async fn get_model_usage(
    State(state): State<AppState>,
    auth: AuthContext,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Response, ApiError> {
    state
        .pdp
        .authorize(&auth, "GetNodeModelUsage", BROKERS_ADMIN_SCOPE)?;
    let (from, to, by) = parse_query(
        query.get("from").map(String::as_str),
        query.get("to").map(String::as_str),
        query.get("by").map(String::as_str),
        utc_today(),
    )?;
    let report = state.store.model_usage(from, to, by)?;
    let response = GetNodeModelUsageResponse {
        from: report.from.to_string(),
        to: report.to.to_string(),
        by: report.by.as_str().to_string(),
        rows: report.rows.iter().map(usage_row).collect(),
        totals: Some(ModelUsageTotals {
            calls: report.totals.calls,
            prompt_tokens: report.totals.prompt_tokens,
            completion_tokens: report.totals.completion_tokens,
            cost_micro: report.totals.cost_micro,
            audio_seconds: report.totals.audio_seconds,
        }),
        unpriced_calls: report.unpriced_calls,
    };
    let (code, json) = json_response("vam.v1.GetNodeModelUsageResponse", &response)?;
    Ok(json_http_response(code, json))
}

pub async fn list_models(
    State(state): State<AppState>,
    auth: AuthContext,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Response, ApiError> {
    state.pdp.authorize(&auth, "ListModels", "node:read")?;
    let output = query
        .get("output")
        .map(|o| o.trim())
        .filter(|o| !o.is_empty());
    if let Some(modality) = output {
        if !OUTPUT_MODALITIES.contains(&modality) {
            return Err(OrchestratorError::InvalidContract(format!(
                "unknown output modality '{modality}': use {}",
                OUTPUT_MODALITIES.join(", ")
            ))
            .into());
        }
    }
    let (allowlist, _) = state.store.node_model_settings()?;
    let models = state
        .store
        .effective_models()?
        .iter()
        .filter(|row| output.is_none_or(|m| row.makes(m)))
        .map(|row| to_record(row, &allowlist))
        .collect();
    let (code, json) = json_response("vam.v1.ListModelsResponse", &ListModelsResponse { models })?;
    Ok(json_http_response(code, json))
}

/// The PUT body. A `unitPrices` that is not a list of `{unit, micro}` is named in the refusal: the
/// parser's own message gives only the inner field (VI-R1).
fn parse_put_model(body: &str) -> Result<PutNodeModelRequest, ApiError> {
    const PROTO: &str = "vam.v1.PutNodeModelRequest";
    parse_json_body(PROTO, body).map_err(|mut error: ApiError| {
        let without = serde_json::from_str::<serde_json::Value>(body)
            .ok()
            .and_then(|mut v| {
                let object = v.as_object_mut()?;
                object
                    .remove("unitPrices")
                    .or_else(|| object.remove("unit_prices"))?;
                Some(v.to_string())
            });
        if without.is_some_and(|b| parse_json_body::<PutNodeModelRequest>(PROTO, &b).is_ok()) {
            error.message = format!("unitPrices: {}", error.message);
        }
        error
    })
}

async fn put_model(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: String,
) -> Result<Response, ApiError> {
    ensure_ready(&state, true)?;
    state.pdp.authorize_model_change(&auth, "PutNodeModel")?;
    let _idempotency = require_idempotency_key(&headers).map_err(ApiError::from)?;
    let req = parse_put_model(&body)?;
    let prices = req.prices.unwrap_or_default();
    let row = ModelRow {
        id,
        source: SOURCE_OPERATOR.to_string(),
        provider: req.provider.trim().to_string(),
        model_name: req.model_name.trim().to_string(),
        display_name: req.display_name,
        endpoint: String::new(),
        secret_ref: String::new(),
        price_input_micro: prices.input_micro,
        price_output_micro: prices.output_micro,
        price_cache_read_micro: prices.cache_read_micro,
        price_cache_write_micro: prices.cache_write_micro,
        price_cache_write_long_micro: prices.cache_write_long_micro,
        context_window: req.context_window,
        embedding_dimensions: req.embedding_dimensions,
        supports_tools: req.supports_tools,
        supports_structured_output: req.supports_structured_output,
        enabled: req.enabled.unwrap_or(true),
        input_modalities: req.input_modalities,
        output_modalities: req.output_modalities,
        unit_prices: req
            .unit_prices
            .into_iter()
            .map(|p| UnitPrice {
                unit: p.unit,
                micro: p.micro,
            })
            .collect(),
    };
    let saved =
        state
            .store
            .put_operator_model(auth.owner_user_id(), row, state.e2e_mock_scripts)?;
    answer_record(&state, &saved)
}

async fn delete_model(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    ensure_ready(&state, true)?;
    state.pdp.authorize_model_change(&auth, "DeleteNodeModel")?;
    let _idempotency = require_idempotency_key(&headers).map_err(ApiError::from)?;
    match state
        .store
        .delete_operator_model(auth.owner_user_id(), &id)?
    {
        DeleteOutcome::Removed => Ok(StatusCode::NO_CONTENT.into_response()),
        DeleteOutcome::Restored(row) => answer_record(&state, &row),
    }
}
