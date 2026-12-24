//! Operator-published node model allowlist and default model.
//!
//! Empty list means unrestricted (operator has not published yet). A non-empty
//! list is exclusive: a model the caller names must match an entry exactly.
//! That is the only refusal. An agent's preferred models are a hint and never
//! block a run (see [`resolve_run_model`]).

use std::collections::HashSet;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::params;
use vam_spec::v1::{AgentSpec, RunSpec};

use crate::error::OrchestratorError;
use crate::model_records::ModelRow;
use crate::run_context::extract_model;
use crate::workflow::SqliteWorkflowStore;

const MAX_MODEL_LEN: usize = 256;
const SETTINGS_ROW_ID: i64 = 1;

/// Operator default for tool-level HITL approval lifetime. Replaces the
/// hardcoded one-hour wait.
pub const DEFAULT_TOOL_HITL_TIMEOUT_SECS: i64 = 3600;

/// Same ceiling as a playbook gate timeout.
pub const MAX_TOOL_HITL_TIMEOUT_SECS: i64 = 30 * 24 * 60 * 60;

/// The money limit per run, in micro-USD, when the operator set none: 5 USD.
pub const DEFAULT_RUN_COST_LIMIT_MICRO: i64 = 5_000_000;
/// The smallest and largest limit a PUT takes, beside 0 (no limit): $0.01 and $10,000.
pub const MIN_RUN_COST_LIMIT_MICRO: i64 = 10_000;
pub const MAX_RUN_COST_LIMIT_MICRO: i64 = 10_000_000_000;

/// 0 (no limit), or $0.01 to $10,000; anything else is refused.
pub fn validate_run_cost_limit(micro: i64) -> Result<i64, OrchestratorError> {
    if micro == 0 || (MIN_RUN_COST_LIMIT_MICRO..=MAX_RUN_COST_LIMIT_MICRO).contains(&micro) {
        return Ok(micro);
    }
    Err(OrchestratorError::InvalidContract(format!(
        "runCostLimitMicro must be 0 (no limit) or between {MIN_RUN_COST_LIMIT_MICRO} and \
         {MAX_RUN_COST_LIMIT_MICRO}"
    )))
}

/// The limit a stored value stands for: itself when valid, else the default.
fn effective_run_cost_limit(stored: Option<i64>) -> i64 {
    stored
        .filter(|micro| validate_run_cost_limit(*micro).is_ok())
        .unwrap_or(DEFAULT_RUN_COST_LIMIT_MICRO)
}

pub fn normalize_tool_hitl_timeout_secs(secs: i64) -> Result<i64, OrchestratorError> {
    if secs <= 0 {
        return Err(OrchestratorError::InvalidContract(
            "tool HITL timeout must be a positive number of seconds".into(),
        ));
    }
    if secs > MAX_TOOL_HITL_TIMEOUT_SECS {
        return Err(OrchestratorError::InvalidContract(
            "tool HITL timeout must be at most 30 days".into(),
        ));
    }
    Ok(secs)
}

impl SqliteWorkflowStore {
    pub fn initialize_operator_allowed_models_schema(&self) -> Result<(), OrchestratorError> {
        let connection = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        connection.execute_batch(
            "
            CREATE TABLE IF NOT EXISTS node_operator_settings (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                allowed_models_json TEXT NOT NULL DEFAULT '[]',
                updated_at INTEGER NOT NULL
            );
            ",
        )?;
        let _ = connection.execute(
            "ALTER TABLE node_operator_settings ADD COLUMN tool_hitl_timeout_secs INTEGER",
            [],
        );
        let _ = connection.execute(
            "ALTER TABLE node_operator_settings ADD COLUMN default_model TEXT",
            [],
        );
        let _ = connection.execute(
            "ALTER TABLE node_operator_settings ADD COLUMN default_gateway TEXT",
            [],
        );
        let _ = connection.execute(
            "ALTER TABLE node_operator_settings ADD COLUMN legacy_default_image TEXT",
            [],
        );
        let _ = connection.execute(
            "ALTER TABLE node_operator_settings ADD COLUMN default_primary_agent_urn TEXT",
            [],
        );
        let _ = connection.execute(
            "ALTER TABLE node_operator_settings ADD COLUMN document_reader_model TEXT",
            [],
        );
        let _ = connection.execute(
            "ALTER TABLE node_operator_settings ADD COLUMN run_cost_limit_micro INTEGER",
            [],
        );
        Ok(())
    }

    /// The image this node booted before agents named one (`vam/node:1`, say), recorded on the
    /// first start that knew about images. An agent version released before then has no
    /// `imageRef` and boots this image. `None` until recorded.
    pub fn legacy_default_image(&self) -> Result<Option<String>, OrchestratorError> {
        let connection = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        let stored: Option<Option<String>> = connection
            .query_row(
                "SELECT legacy_default_image FROM node_operator_settings WHERE id = ?1",
                params![SETTINGS_ROW_ID],
                |row| row.get(0),
            )
            .optional_not_found()?;
        Ok(stored.flatten().filter(|n| !n.is_empty()))
    }

    /// Record the default image once, on the first start that knows about images. Later starts
    /// keep the first answer, so changing the node's default later cannot move old versions.
    /// Returns the image on record.
    pub fn record_legacy_default_image(&self, name: &str) -> Result<String, OrchestratorError> {
        if let Some(existing) = self.legacy_default_image()? {
            return Ok(existing);
        }
        let updated_at = unix_now_secs()?;
        let connection = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        connection.execute(
            "
            INSERT INTO node_operator_settings (id, allowed_models_json, updated_at, legacy_default_image)
            VALUES (?1, '[]', ?2, ?3)
            ON CONFLICT(id) DO UPDATE SET
                legacy_default_image = COALESCE(NULLIF(legacy_default_image, ''), excluded.legacy_default_image),
                updated_at = excluded.updated_at
            ",
            params![SETTINGS_ROW_ID, updated_at, name],
        )?;
        drop(connection);
        Ok(self
            .legacy_default_image()?
            .unwrap_or_else(|| name.to_string()))
    }

    /// Tool-level HITL lifetime in seconds. Missing or invalid rows use
    /// [`DEFAULT_TOOL_HITL_TIMEOUT_SECS`].
    pub fn tool_hitl_timeout_secs(&self) -> Result<i64, OrchestratorError> {
        let connection = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        let stored: Option<i64> = connection
            .query_row(
                "SELECT tool_hitl_timeout_secs FROM node_operator_settings WHERE id = ?1",
                params![SETTINGS_ROW_ID],
                |row| row.get(0),
            )
            .optional_not_found()?;
        Ok(match stored {
            Some(secs) if normalize_tool_hitl_timeout_secs(secs).is_ok() => secs,
            _ => DEFAULT_TOOL_HITL_TIMEOUT_SECS,
        })
    }

    /// Persist the operator tool-level HITL timeout. Non-positive values and
    /// values above 30 days are rejected so the previous setting stays.
    pub fn set_tool_hitl_timeout_secs(&self, secs: i64) -> Result<(), OrchestratorError> {
        let secs = normalize_tool_hitl_timeout_secs(secs)?;
        let updated_at = unix_now_secs()?;
        let connection = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        connection.execute(
            "
            INSERT INTO node_operator_settings (id, allowed_models_json, updated_at, tool_hitl_timeout_secs)
            VALUES (?1, '[]', ?2, ?3)
            ON CONFLICT(id) DO UPDATE SET
                tool_hitl_timeout_secs = excluded.tool_hitl_timeout_secs,
                updated_at = excluded.updated_at
            ",
            params![SETTINGS_ROW_ID, updated_at, secs],
        )?;
        Ok(())
    }

    /// The money limit per run in micro-USD (0 is none). An empty, unreadable or out of range
    /// value is [`DEFAULT_RUN_COST_LIMIT_MICRO`].
    pub fn run_cost_limit_micro(&self) -> i64 {
        let stored = self.connection.lock().ok().and_then(|connection| {
            connection
                .query_row(
                    "SELECT run_cost_limit_micro FROM node_operator_settings WHERE id = ?1",
                    params![SETTINGS_ROW_ID],
                    |row| row.get::<_, Option<i64>>(0),
                )
                .ok()
                .flatten()
        });
        effective_run_cost_limit(stored)
    }

    /// The money limit of a session's run, `None` for no limit: the run's own
    /// `maxFinancialBudget` alone when set, else the node's limit. A session with no run, or a
    /// run whose spec cannot be read, gets the node's limit.
    pub fn session_money_limit(&self, session_id: &str) -> Option<vam_spec::v1::Cost> {
        let own = self
            .find_run_id_for_session(session_id)
            .ok()
            .flatten()
            .and_then(|run_id| self.get_run_spec_context(&run_id).ok())
            .and_then(|(spec_json, _, _)| spec_json)
            .and_then(|json| {
                vam_spec::encoding::json_to_proto::<RunSpec>("vam.v1.RunSpec", &json).ok()
            })
            .and_then(|spec| spec.max_financial_budget);
        own.or_else(|| {
            let micro_amount = self.run_cost_limit_micro();
            (micro_amount != 0).then(|| vam_spec::v1::Cost {
                currency: "USD".to_string(),
                micro_amount,
            })
        })
    }

    pub fn list_operator_allowed_models(&self) -> Result<Vec<String>, OrchestratorError> {
        let connection = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        let json: Option<String> = connection
            .query_row(
                "SELECT allowed_models_json FROM node_operator_settings WHERE id = ?1",
                params![SETTINGS_ROW_ID],
                |row| row.get(0),
            )
            .optional_not_found()?;
        match json {
            Some(raw) => parse_models_json(&raw),
            None => Ok(Vec::new()),
        }
    }

    pub fn replace_operator_allowed_models(
        &self,
        models: &[String],
    ) -> Result<Vec<String>, OrchestratorError> {
        let normalized = normalize_allowed_models(models)?;
        let json = serde_json::to_string(&normalized)
            .map_err(|e| OrchestratorError::Core(e.to_string()))?;
        let updated_at = unix_now_secs()?;
        let connection = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        connection.execute(
            "
            INSERT INTO node_operator_settings (id, allowed_models_json, updated_at)
            VALUES (?1, ?2, ?3)
            ON CONFLICT(id) DO UPDATE SET
                allowed_models_json = excluded.allowed_models_json,
                updated_at = excluded.updated_at
            ",
            params![SETTINGS_ROW_ID, json, updated_at],
        )?;
        Ok(normalized)
    }

    /// The operator's node default model, if one is set.
    pub fn get_operator_default_model(&self) -> Result<Option<String>, OrchestratorError> {
        let connection = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        let stored: Option<Option<String>> = connection
            .query_row(
                "SELECT default_model FROM node_operator_settings WHERE id = ?1",
                params![SETTINGS_ROW_ID],
                |row| row.get(0),
            )
            .optional_not_found()?;
        Ok(stored.flatten().filter(|m| !m.trim().is_empty()))
    }

    /// The node default primary agent URN, `None` when the operator set none.
    pub fn get_node_primary_agent(&self) -> Result<Option<String>, OrchestratorError> {
        let connection = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        let stored: Option<Option<String>> = connection
            .query_row(
                "SELECT default_primary_agent_urn FROM node_operator_settings WHERE id = ?1",
                params![SETTINGS_ROW_ID],
                |row| row.get(0),
            )
            .optional_not_found()?;
        Ok(stored.flatten().filter(|u| !u.trim().is_empty()))
    }

    /// Stores the node default primary agent, or clears it for `None`. The caller validates
    /// the agent first.
    pub fn set_node_primary_agent(&self, urn: Option<&str>) -> Result<(), OrchestratorError> {
        let updated_at = unix_now_secs()?;
        let connection = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        connection.execute(
            "
            INSERT INTO node_operator_settings (id, allowed_models_json, updated_at, default_primary_agent_urn)
            VALUES (?1, '[]', ?2, ?3)
            ON CONFLICT(id) DO UPDATE SET
                default_primary_agent_urn = excluded.default_primary_agent_urn,
                updated_at = excluded.updated_at
            ",
            params![SETTINGS_ROW_ID, updated_at, urn],
        )?;
        Ok(())
    }

    /// The gateway a slash model id the catalog does not know is sent to: `vercel` unless the
    /// operator set `openrouter`.
    pub fn get_operator_default_gateway(&self) -> Result<String, OrchestratorError> {
        let connection = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        let stored: Option<Option<String>> = connection
            .query_row(
                "SELECT default_gateway FROM node_operator_settings WHERE id = ?1",
                params![SETTINGS_ROW_ID],
                |row| row.get(0),
            )
            .optional_not_found()?;
        Ok(stored
            .flatten()
            .filter(|g| validate_gateway(g).is_ok())
            .unwrap_or_else(|| DEFAULT_GATEWAY.to_string()))
    }

    /// Persists the node default gateway (`vercel` or `openrouter`); anything else is refused
    /// and the stored value stays.
    pub fn set_operator_default_gateway(&self, gateway: &str) -> Result<String, OrchestratorError> {
        let gateway = validate_gateway(gateway)?;
        let updated_at = unix_now_secs()?;
        let connection = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        connection.execute(
            "
            INSERT INTO node_operator_settings (id, allowed_models_json, updated_at, default_gateway)
            VALUES (?1, '[]', ?2, ?3)
            ON CONFLICT(id) DO UPDATE SET
                default_gateway = excluded.default_gateway,
                updated_at = excluded.updated_at
            ",
            params![SETTINGS_ROW_ID, updated_at, gateway],
        )?;
        Ok(gateway)
    }

    /// The node's document reader (JA-R29), if one is set.
    pub fn get_operator_document_reader(&self) -> Result<Option<String>, OrchestratorError> {
        let connection = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        let stored: Option<Option<String>> = connection
            .query_row(
                "SELECT document_reader_model FROM node_operator_settings WHERE id = ?1",
                params![SETTINGS_ROW_ID],
                |row| row.get(0),
            )
            .optional_not_found()?;
        Ok(stored.flatten().filter(|m| !m.trim().is_empty()))
    }

    /// Replaces the allowlist and, when `default` is `Some`, the node default (`Some("")`
    /// clears it). The pair is validated first: a default must be on a non-empty list, and
    /// the stored default is checked against the new list when `default` is `None`.
    /// Nothing is written when the pair is refused. The stored document reader is checked
    /// against the new list too.
    pub fn replace_operator_models(
        &self,
        models: &[String],
        default: Option<&str>,
    ) -> Result<(Vec<String>, Option<String>), OrchestratorError> {
        let saved = self.replace_operator_model_settings(models, default, None, None, &[])?;
        Ok((saved.models, saved.default_model))
    }

    /// [`Self::replace_operator_models`] with the document reader (JA-R29): `reader` `Some`
    /// names a new one (`Some("")` clears it) and is checked against `records`; `None` keeps
    /// the stored one, which must still be on the new list. `run_cost_limit` `Some` sets the
    /// money limit per run, `None` keeps it. Nothing is written on a refusal.
    pub fn replace_operator_model_settings(
        &self,
        models: &[String],
        default: Option<&str>,
        reader: Option<&str>,
        run_cost_limit: Option<i64>,
        records: &[ModelRow],
    ) -> Result<OperatorModelSettings, OrchestratorError> {
        let normalized = normalize_allowed_models(models)?;
        let run_cost_limit = run_cost_limit.map(validate_run_cost_limit).transpose()?;
        // The stored values are read, checked and replaced under one lock, so two PUTs at once
        // never overwrite each other's settings.
        let connection = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        let stored: Option<(Option<String>, Option<String>)> = connection
            .query_row(
                "SELECT default_model, document_reader_model FROM node_operator_settings WHERE id = ?1",
                params![SETTINGS_ROW_ID],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional_not_found()?;
        let (stored_default, stored_reader) = stored.unwrap_or_default();
        let stored_default = stored_default.filter(|m| !m.trim().is_empty());
        let stored_reader = stored_reader.filter(|m| !m.trim().is_empty());
        let wanted = match default {
            Some(d) => Some(d.trim().to_string()).filter(|d| !d.is_empty()),
            None => stored_default,
        };
        if let Some(d) = &wanted {
            validate_default_model(d, &normalized)?;
        }
        let wanted_reader = match reader {
            Some(r) => match r.trim() {
                "" => None,
                r => Some(validate_document_reader(r, &normalized, records)?),
            },
            None => match stored_reader {
                Some(stored) => {
                    if normalized.is_empty() || !normalized.contains(&stored) {
                        return Err(OrchestratorError::InvalidContract(format!(
                            "documentReaderModel '{stored}' is not on the new list; clear it first (documentReaderModel: \"\")"
                        )));
                    }
                    Some(stored)
                }
                None => None,
            },
        };
        let json = serde_json::to_string(&normalized)
            .map_err(|e| OrchestratorError::Core(e.to_string()))?;
        let updated_at = unix_now_secs()?;
        connection.execute(
            "
            INSERT INTO node_operator_settings (id, allowed_models_json, updated_at, default_model, document_reader_model, run_cost_limit_micro)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6)
            ON CONFLICT(id) DO UPDATE SET
                allowed_models_json = excluded.allowed_models_json,
                default_model = excluded.default_model,
                document_reader_model = excluded.document_reader_model,
                run_cost_limit_micro = COALESCE(excluded.run_cost_limit_micro, run_cost_limit_micro),
                updated_at = excluded.updated_at
            ",
            params![
                SETTINGS_ROW_ID,
                json,
                updated_at,
                wanted,
                wanted_reader,
                run_cost_limit
            ],
        )?;
        let stored_limit: Option<i64> = connection
            .query_row(
                "SELECT run_cost_limit_micro FROM node_operator_settings WHERE id = ?1",
                params![SETTINGS_ROW_ID],
                |row| row.get(0),
            )
            .ok()
            .flatten();
        Ok(OperatorModelSettings {
            run_cost_limit_micro: effective_run_cost_limit(stored_limit),
            models: normalized,
            default_model: wanted,
            document_reader_model: wanted_reader,
        })
    }
}

/// What a PUT of the node's model settings saved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OperatorModelSettings {
    pub models: Vec<String>,
    pub default_model: Option<String>,
    pub document_reader_model: Option<String>,
    /// The effective money limit per run after the write (0 is none).
    pub run_cost_limit_micro: i64,
}

/// The record a document reader may use (JA-R29): enabled, reads `image` and text, makes text. Matched
/// by model name or record id.
pub fn reader_record<'a>(records: &'a [ModelRow], wanted: &str) -> Option<&'a ModelRow> {
    records.iter().find(|r| {
        (r.model_name == wanted || r.id == wanted) && r.enabled && r.reads("image") && r.can_chat()
    })
}

/// A new document reader (JA-R29): needs a published list, a record that passes
/// [`reader_record`], and that record's model name on the list. Answers the model name.
pub fn validate_document_reader(
    wanted: &str,
    allowlist: &[String],
    records: &[ModelRow],
) -> Result<String, OrchestratorError> {
    if allowlist.is_empty() {
        return Err(OrchestratorError::InvalidContract(
            "documentReaderModel needs a published allowlist".into(),
        ));
    }
    let Some(record) = reader_record(records, wanted) else {
        return Err(OrchestratorError::InvalidContract(format!(
            "documentReaderModel '{wanted}' must name an enabled model record that reads images and text and makes text"
        )));
    };
    if !allowlist.contains(&record.model_name) {
        return Err(OrchestratorError::InvalidContract(format!(
            "documentReaderModel '{wanted}' is not on the operator allowlist (allowed: {})",
            allowlist.join(", ")
        )));
    }
    Ok(record.model_name.clone())
}

/// Gateway an unknown slash model id goes to when the operator set none.
pub const DEFAULT_GATEWAY: &str = "vercel";

/// The two gateways a node default can name.
pub const GATEWAYS: [&str; 2] = ["vercel", "openrouter"];

/// `vercel` or `openrouter`, trimmed; anything else is refused.
pub fn validate_gateway(gateway: &str) -> Result<String, OrchestratorError> {
    let g = gateway.trim();
    if GATEWAYS.contains(&g) {
        return Ok(g.to_string());
    }
    Err(OrchestratorError::InvalidContract(format!(
        "default gateway '{g}' is not supported (use one of: {})",
        GATEWAYS.join(", ")
    )))
}

/// A node default must be a plain model id and, when the list is non-empty, be on it.
pub fn validate_default_model(
    default: &str,
    allowlist: &[String],
) -> Result<(), OrchestratorError> {
    normalize_allowed_models(&[default.to_string()])?;
    if !allowlist.is_empty() && !allowlist.iter().any(|m| m == default) {
        return Err(OrchestratorError::InvalidContract(format!(
            "default model '{default}' is not on the operator allowlist (allowed: {})",
            allowlist.join(", ")
        )));
    }
    Ok(())
}

trait OptionalNotFound<T> {
    fn optional_not_found(self) -> Result<Option<T>, OrchestratorError>;
}

impl<T> OptionalNotFound<T> for rusqlite::Result<T> {
    fn optional_not_found(self) -> Result<Option<T>, OrchestratorError> {
        match self {
            Ok(v) => Ok(Some(v)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }
}

fn unix_now_secs() -> Result<i64, OrchestratorError> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .map_err(|e| OrchestratorError::Core(e.to_string()))
}

fn parse_models_json(raw: &str) -> Result<Vec<String>, OrchestratorError> {
    let parsed: Vec<String> =
        serde_json::from_str(raw).map_err(|e| OrchestratorError::Core(e.to_string()))?;
    Ok(parsed)
}

pub fn normalize_allowed_models(models: &[String]) -> Result<Vec<String>, OrchestratorError> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for model in models {
        let trimmed = model.trim();
        if trimmed.is_empty() {
            return Err(OrchestratorError::InvalidContract(
                "allowed model ids must not be empty".into(),
            ));
        }
        if trimmed.len() > MAX_MODEL_LEN {
            return Err(OrchestratorError::InvalidContract(format!(
                "allowed model id exceeds {MAX_MODEL_LEN} characters"
            )));
        }
        if trimmed.chars().any(|c| c.is_control()) {
            return Err(OrchestratorError::InvalidContract(
                "allowed model ids must not contain control characters".into(),
            ));
        }
        if seen.insert(trimmed.to_string()) {
            out.push(trimmed.to_string());
        }
    }
    Ok(out)
}

/// The scripted mock model id. A node answers it only when it loaded scripts from
/// `VAMD_E2E_MOCK_SCRIPTS`; test only.
pub const MOCK_MODEL: &str = "mock-model";

/// Refuses `mock-model` on a node without loaded scripts. Every other model passes unchanged.
/// Used both when the operator publishes an allowlist and when a run resolves its model.
pub fn require_scripted_mode_for_model(
    model: &str,
    scripted_mode: bool,
) -> Result<(), OrchestratorError> {
    if !scripted_mode && model.trim() == MOCK_MODEL {
        return Err(OrchestratorError::InvalidContract(
            "mock-model is available only on a node started with VAMD_E2E_MOCK_SCRIPTS".into(),
        ));
    }
    Ok(())
}

impl SqliteWorkflowStore {
    /// The allowlist and the node default a run is resolved against. A process-guest node
    /// serves one model, which is its default unless the operator set another.
    pub fn node_model_settings(&self) -> Result<(Vec<String>, Option<String>), OrchestratorError> {
        let allowlist = self.list_operator_allowed_models()?;
        let default = self.get_operator_default_model()?;
        #[cfg(feature = "process-guest")]
        let default = default.or_else(|| {
            crate::process_mode::is_active().then(|| crate::process_mode::ONLY_MODEL.to_string())
        });
        Ok((allowlist, default))
    }
}

/// The model a run gets when nothing names one: the default, else the first listed model,
/// else the catalog default.
pub fn effective_default_model(
    allowlist: &[String],
    default: Option<&str>,
    catalog_default: &str,
) -> String {
    default
        .filter(|d| !d.trim().is_empty())
        .or_else(|| allowlist.first().map(String::as_str))
        .unwrap_or(catalog_default)
        .to_string()
}

/// The model settings a run is resolved against.
#[derive(Debug, Clone, Default)]
pub struct NodeModels<'a> {
    /// Operator allowlist. Empty is unrestricted.
    pub allowlist: &'a [String],
    /// Operator default model (on a process-guest node: the one model it serves).
    pub default: Option<&'a str>,
    /// The catalog's default, the last resort.
    pub catalog_default: &'a str,
    /// The effective model records (MR-R18 to R21). A model with no record is not gated.
    pub records: &'a [ModelRow],
}

/// Why a run got the model it got.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelSource {
    Caller,
    Preference,
    NodeDefault,
    Allowlist,
    CatalogDefault,
}

impl ModelSource {
    pub fn as_str(self) -> &'static str {
        match self {
            ModelSource::Caller => "caller",
            ModelSource::Preference => "preference",
            ModelSource::NodeDefault => "node-default",
            ModelSource::Allowlist => "allowlist",
            ModelSource::CatalogDefault => "catalog-default",
        }
    }
}

/// The model a run resolved to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedModel {
    pub model: String,
    pub source: ModelSource,
    /// Set when the agent named preferred models and none could be used.
    pub note: Option<String>,
}

/// Pins `inputs.model` on the run spec. A model is a preference, never a gate.
///
/// Order: the caller's `inputs.model`; else the agent's first preferred model that is
/// on the allowlist; else the node default; else the allowlist's first entry; else the
/// catalog default. The only refusal is a caller-named model that is not on a non-empty
/// allowlist. `inputs.model` is always written.
pub fn resolve_run_model(
    spec: &mut RunSpec,
    agent: &AgentSpec,
    node: &NodeModels<'_>,
) -> Result<ResolvedModel, OrchestratorError> {
    let requested = extract_model(spec);
    let requested = requested.trim();
    let resolved = if !requested.is_empty() {
        if !node.allowlist.is_empty() && !node.allowlist.iter().any(|m| m == requested) {
            return Err(OrchestratorError::InvalidContract(format!(
                "model '{requested}' is not on the operator allowlist (allowed: {})",
                node.allowlist.join(", ")
            )));
        }
        if let Some(why) = record_refusal(node.records, requested) {
            return Err(OrchestratorError::InvalidContract(
                why.message(requested, false),
            ));
        }
        ResolvedModel {
            model: requested.to_string(),
            source: ModelSource::Caller,
            note: None,
        }
    } else if let Some(model) = first_allowed_preferred(agent, node.allowlist, node.records) {
        ResolvedModel {
            model,
            source: ModelSource::Preference,
            note: None,
        }
    } else {
        let (model, source) = if let Some(d) = node.default.filter(|d| !d.trim().is_empty()) {
            (d.trim().to_string(), ModelSource::NodeDefault)
        } else if let Some(first) = node.allowlist.first() {
            (first.clone(), ModelSource::Allowlist)
        } else {
            (
                node.catalog_default.to_string(),
                ModelSource::CatalogDefault,
            )
        };
        if let Some(why) = record_refusal(node.records, &model) {
            return Err(OrchestratorError::InvalidContract(
                why.message(&model, true),
            ));
        }
        let named_any = agent
            .preferred_models
            .iter()
            .any(|p| !p.model_name.trim().is_empty());
        ResolvedModel {
            note: named_any.then(|| format!("preference not allowed, used {model}")),
            model,
            source,
        }
    };
    set_input_model(spec, &resolved.model);
    // Host-written, never the caller's: whether the caller pinned the model decides if a failing
    // model may fall back (AR-4.8).
    set_input_string(spec, INPUT_MODEL_SOURCE, resolved.source.as_str());
    Ok(resolved)
}

/// `inputs` key the host writes with how the run's model was chosen (`ModelSource::as_str`).
pub const INPUT_MODEL_SOURCE: &str = "model_source";

/// The fallback options of a run (AR-4.8), or `None` when it has none: the switch
/// `reliability.fallback` is off, the caller pinned the model, or the operator has not published
/// an allowlist (nothing to move to). The candidates are the allowlist in its order; the broker
/// skips the failing model and any without a credential. The agent has no way to exclude a model
/// yet, so none is left out for that. One whose record a run could not name is left out
/// ([`usable_candidates`]). `serve_as_mock` is for a process-guest test node.
pub fn fallback_plan_for(
    spec: &RunSpec,
    allowlist: &[String],
    serve_as_mock: bool,
) -> Option<vam_inference::FallbackPlan> {
    let harness = vam_spec::harness::Harness::from_inputs(spec.inputs.as_ref()).ok()?;
    if !harness.reliability.fallback || allowlist.is_empty() {
        return None;
    }
    let source = input_string(spec, INPUT_MODEL_SOURCE);
    // No recorded source (an older run) is treated as pinned: it never falls back.
    if source.is_none_or(|s| s == ModelSource::Caller.as_str()) {
        return None;
    }
    Some(vam_inference::FallbackPlan {
        candidates: allowlist.to_vec(),
        serve_as_mock,
    })
}

/// The allowlist without the models a run could not name: disabled, or not for chat (VI-R4).
fn usable_candidates(records: &[ModelRow], allowlist: Vec<String>) -> Vec<String> {
    allowlist
        .into_iter()
        .filter(|model| record_refusal(records, model).is_none())
        .collect()
}

impl SqliteWorkflowStore {
    /// [`fallback_plan_for`] for the run now bound to `session_id`, read for every request from
    /// the stored spec and the current allowlist. `None` on any failure to read them.
    pub fn fallback_plan_for_session(
        &self,
        session_id: &str,
    ) -> Option<vam_inference::FallbackPlan> {
        let run_id = self.find_run_id_for_session(session_id).ok().flatten()?;
        let (json, _, _) = self.get_run_spec_context(&run_id).ok()?;
        let spec = vam_spec::encoding::json_to_proto::<RunSpec>("vam.v1.RunSpec", &json?).ok()?;
        let (allowlist, _) = self.node_model_settings().ok()?;
        let allowlist = usable_candidates(&self.effective_models().ok()?, allowlist);
        #[cfg(feature = "process-guest")]
        let as_mock = crate::process_mode::is_active();
        #[cfg(not(feature = "process-guest"))]
        let as_mock = false;
        fallback_plan_for(&spec, &allowlist, as_mock)
    }
}

fn input_string(spec: &RunSpec, key: &str) -> Option<String> {
    spec.inputs
        .as_ref()
        .and_then(|i| i.fields.get(key))
        .and_then(|v| match &v.kind {
            Some(prost_types::value::Kind::StringValue(s)) => Some(s.clone()),
            _ => None,
        })
}

fn set_input_string(spec: &mut RunSpec, key: &str, value: &str) {
    let mut inputs = spec.inputs.take().unwrap_or_default();
    inputs.fields.insert(
        key.to_string(),
        prost_types::Value {
            kind: Some(prost_types::value::Kind::StringValue(value.to_string())),
        },
    );
    spec.inputs = Some(inputs);
}

/// Why a model's record bars it from a run (MR-R18 to R20).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RecordRefusal {
    Disabled,
    NotChat,
}

impl RecordRefusal {
    fn message(self, model: &str, is_default: bool) -> String {
        match (self, is_default) {
            (RecordRefusal::Disabled, false) => format!("model '{model}' is disabled on this node"),
            (RecordRefusal::Disabled, true) => {
                format!("the node's default model '{model}' is disabled")
            }
            (RecordRefusal::NotChat, _) => format!("model '{model}' can't be used for chat"),
        }
    }
}

/// The one rule every run's model passes: the records named `model` (by model name or id)
/// are all disabled, or none of the enabled ones both reads and makes `text` (VI-R4). No record,
/// no refusal.
fn record_refusal(records: &[ModelRow], model: &str) -> Option<RecordRefusal> {
    let mut matching = records
        .iter()
        .filter(|r| r.model_name == model || r.id == model)
        .peekable();
    matching.peek()?;
    let enabled: Vec<&ModelRow> = matching.filter(|r| r.enabled).collect();
    if enabled.is_empty() {
        Some(RecordRefusal::Disabled)
    } else if enabled.iter().all(|r| !r.can_chat()) {
        Some(RecordRefusal::NotChat)
    } else {
        None
    }
}

fn first_allowed_preferred(
    agent: &AgentSpec,
    allowlist: &[String],
    records: &[ModelRow],
) -> Option<String> {
    agent.preferred_models.iter().find_map(|pref| {
        let name = pref.model_name.trim();
        if name.is_empty() {
            return None;
        }
        // A preference the node would refuse (disabled, or it can't read and make text) is skipped,
        // like an off-allowlist one.
        if record_refusal(records, name).is_some() {
            return None;
        }
        if allowlist.is_empty() || allowlist.iter().any(|allowed| allowed == name) {
            Some(name.to_string())
        } else {
            None
        }
    })
}

/// The provider a run's model goes to, decided on the host so the guest never guesses.
///
/// Order: the caller's `inputs.model_provider` (must be a provider the catalog knows); the
/// agent's preferred-models entry for this model that names a provider; the catalog (a
/// static entry's provider, else `vercel` when the gateway covers the id); for a slash id
/// the catalog does not know, the node's default gateway; a bare id the catalog does not
/// know is refused. Always writes `inputs.model_provider` and returns it.
pub fn resolve_model_provider(
    spec: &mut RunSpec,
    agent: &AgentSpec,
    model: &str,
    catalog: &vam_inference::ModelCatalog,
    default_gateway: &str,
) -> Result<String, OrchestratorError> {
    let model = model.trim();
    let caller = spec
        .inputs
        .as_ref()
        .and_then(|i| i.fields.get("model_provider"))
        .and_then(|v| match &v.kind {
            Some(prost_types::value::Kind::StringValue(s)) => Some(s.trim().to_string()),
            _ => None,
        })
        .filter(|s| !s.is_empty());
    let provider = if model == MOCK_MODEL {
        "mock".to_string()
    } else if let Some(p) = caller {
        if !catalog.knows_provider(&p) {
            return Err(OrchestratorError::InvalidContract(format!(
                "model_provider '{p}' is not a provider this node knows (known: {})",
                catalog.provider_names().join(", ")
            )));
        }
        p
    } else if let Some(p) = agent
        .preferred_models
        .iter()
        .find(|p| p.model_name.trim() == model && !p.provider.trim().is_empty())
    {
        p.provider.trim().to_string()
    } else if let Some(entry) = catalog.get(model) {
        entry.provider.clone()
    } else if catalog.gateway_entry(model).is_some() {
        "vercel".to_string()
    } else if model.contains('/') {
        default_gateway.to_string()
    } else {
        return Err(OrchestratorError::InvalidContract(format!(
            "model '{model}' is not in the model catalog and has no provider. Name it as \
             provider/model (for example anthropic/claude-sonnet-5.5) so it goes to the \
             node's default gateway, set model_provider on the run, or add it to the catalog"
        )));
    };
    let mut inputs = spec.inputs.take().unwrap_or_default();
    inputs.fields.insert(
        "model_provider".to_string(),
        prost_types::Value {
            kind: Some(prost_types::value::Kind::StringValue(provider.clone())),
        },
    );
    spec.inputs = Some(inputs);
    Ok(provider)
}

fn set_input_model(spec: &mut RunSpec, model: &str) {
    if model.is_empty() {
        return;
    }
    let mut inputs = spec.inputs.take().unwrap_or_default();
    inputs.fields.insert(
        "model".to_string(),
        prost_types::Value {
            kind: Some(prost_types::value::Kind::StringValue(model.to_string())),
        },
    );
    spec.inputs = Some(inputs);
}

// ---- model roles (design/judge-advisor.md, JA1) -------------------------------------------------

/// `inputs` key the host writes with the run's resolved model roles: `{helper, advisor}` model
/// names. Never the caller's: a value the caller sent is replaced or removed.
pub const INPUT_MODEL_ROLES: &str = "model_roles";
/// `inputs` key the host writes with one fixed line per role the run could not use.
pub const INPUT_MODEL_ROLE_NOTES: &str = "model_roles_notes";

/// The roles a run resolved to: model names, `None` for a role left out.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ResolvedRoles {
    pub helper: Option<String>,
    pub advisor: Option<String>,
    /// One fixed line per role left out.
    pub notes: Vec<String>,
}

/// Resolves the agent's `model_roles` against the node (JA-R4, JA-R5) and writes the host-only
/// inputs: `model_roles` (absent when no role is left) and `model_roles_notes`. Each role takes a
/// model name or record id, must match a record that is enabled and can chat, must be on a
/// published allowlist by exact model name, and the helper's record must support tools (its
/// request carries the run's tool definitions). A role equal to the run's model is left out. It
/// never refuses the run.
pub fn resolve_model_roles(
    spec: &mut RunSpec,
    roles: Option<&vam_spec::v1::ModelRoles>,
    run_model: &str,
    node: &NodeModels<'_>,
) -> ResolvedRoles {
    let mut out = ResolvedRoles::default();
    if let Some(roles) = roles {
        for (role, wanted) in [("helper", &roles.helper), ("advisor", &roles.advisor)] {
            let wanted = wanted.trim();
            if wanted.is_empty() {
                continue;
            }
            match resolve_one_role(role, wanted, run_model, node) {
                Ok(name) => match role {
                    "helper" => out.helper = Some(name),
                    _ => out.advisor = Some(name),
                },
                Err(note) => out.notes.push(note),
            }
        }
    }
    let mut inputs = spec.inputs.take().unwrap_or_default();
    inputs.fields.remove(INPUT_MODEL_ROLES);
    inputs.fields.remove(INPUT_MODEL_ROLE_NOTES);
    let mut fields = std::collections::BTreeMap::new();
    for (key, value) in [("helper", &out.helper), ("advisor", &out.advisor)] {
        if let Some(name) = value {
            fields.insert(
                key.to_string(),
                prost_types::Value {
                    kind: Some(prost_types::value::Kind::StringValue(name.clone())),
                },
            );
        }
    }
    if !fields.is_empty() {
        inputs.fields.insert(
            INPUT_MODEL_ROLES.to_string(),
            prost_types::Value {
                kind: Some(prost_types::value::Kind::StructValue(prost_types::Struct {
                    fields,
                })),
            },
        );
    }
    if !out.notes.is_empty() {
        inputs.fields.insert(
            INPUT_MODEL_ROLE_NOTES.to_string(),
            prost_types::Value {
                kind: Some(prost_types::value::Kind::ListValue(
                    prost_types::ListValue {
                        values: out
                            .notes
                            .iter()
                            .map(|n| prost_types::Value {
                                kind: Some(prost_types::value::Kind::StringValue(n.clone())),
                            })
                            .collect(),
                    },
                )),
            },
        );
    }
    spec.inputs = Some(inputs);
    out
}

/// Writes the node's document reader to host-only `inputs.model_roles.reader` (JA-R30) when its
/// record still passes [`reader_record`] and it is on the published list; otherwise the run has
/// no reader. Call after [`resolve_model_roles`], which already removed any caller value.
pub fn resolve_document_reader(
    spec: &mut RunSpec,
    reader: Option<&str>,
    node: &NodeModels<'_>,
) -> Option<String> {
    let wanted = reader.map(str::trim).filter(|r| !r.is_empty())?;
    let record = reader_record(node.records, wanted)?;
    if node.allowlist.is_empty() || !node.allowlist.contains(&record.model_name) {
        return None;
    }
    let name = record.model_name.clone();
    let mut inputs = spec.inputs.take().unwrap_or_default();
    let entry = inputs
        .fields
        .entry(INPUT_MODEL_ROLES.to_string())
        .or_insert_with(|| prost_types::Value {
            kind: Some(prost_types::value::Kind::StructValue(
                prost_types::Struct::default(),
            )),
        });
    if !matches!(entry.kind, Some(prost_types::value::Kind::StructValue(_))) {
        entry.kind = Some(prost_types::value::Kind::StructValue(
            prost_types::Struct::default(),
        ));
    }
    if let Some(prost_types::value::Kind::StructValue(roles)) = entry.kind.as_mut() {
        roles.fields.insert(
            "reader".to_string(),
            prost_types::Value {
                kind: Some(prost_types::value::Kind::StringValue(name.clone())),
            },
        );
    }
    spec.inputs = Some(inputs);
    Some(name)
}

/// One role's model name, or the fixed note that says why it is left out.
fn resolve_one_role(
    role: &str,
    wanted: &str,
    run_model: &str,
    node: &NodeModels<'_>,
) -> Result<String, String> {
    let not_allowed = || format!("{role} {wanted} is not allowed on this node; not used");
    let enabled: Vec<&ModelRow> = node
        .records
        .iter()
        .filter(|r| (r.model_name == wanted || r.id == wanted) && r.enabled)
        .collect();
    let usable = enabled
        .iter()
        .find(|r| r.can_chat() && (role != "helper" || r.supports_tools));
    let Some(record) = usable else {
        return Err(not_allowed());
    };
    let name = record.model_name.clone();
    if !node.allowlist.is_empty() && !node.allowlist.contains(&name) {
        return Err(not_allowed());
    }
    if name == run_model.trim() {
        return Err(format!("{role} {wanted} is the run's model; not used"));
    }
    Ok(name)
}

/// The agent's own `model_roles`, or the nearest set up its `extends` chain (JA-R3): a child that
/// sets roles uses them whole. At most `MAX_EXTENDS_DEPTH` hops; a parent that cannot be read
/// ends the walk with no roles.
pub fn effective_model_roles(
    store: &SqliteWorkflowStore,
    agent: &AgentSpec,
    owner_user_id: &str,
) -> Option<vam_spec::v1::ModelRoles> {
    let mut current = agent.clone();
    for _ in 0..=vam_spec::MAX_EXTENDS_DEPTH {
        if let Some(roles) = current.model_roles.as_ref() {
            return Some(roles.clone());
        }
        let parent = current.extends.as_ref()?;
        let urn = parent.resource_id.as_ref().map(|r| r.urn.clone())?;
        let next = match parent.version.as_ref() {
            Some(version) => store
                .get_agent_at_version_admitted(&urn, version, owner_user_id, true)
                .ok()?,
            None => store.get_agent_admitted(&urn, owner_user_id, true).ok()?,
        };
        current = next;
    }
    None
}

/// The run's role plan for the broker (JA-R6, JA-R8), read per request from the stored spec:
/// the run's model and provider and its resolved helper. `None` when the run cannot be read.
pub fn role_plan_for(spec: &RunSpec, serve_as_mock: bool) -> Option<vam_inference::RolePlan> {
    let run_model = extract_model(spec);
    let run_model = run_model.trim();
    if run_model.is_empty() {
        return None;
    }
    let role = |name: &str| {
        spec.inputs
            .as_ref()
            .and_then(|i| i.fields.get(INPUT_MODEL_ROLES))
            .and_then(|v| match &v.kind {
                Some(prost_types::value::Kind::StructValue(s)) => s.fields.get(name),
                _ => None,
            })
            .and_then(|v| match &v.kind {
                Some(prost_types::value::Kind::StringValue(s)) if !s.trim().is_empty() => {
                    Some(s.trim().to_string())
                }
                _ => None,
            })
    };
    Some(vam_inference::RolePlan {
        run_model: run_model.to_string(),
        run_provider: input_string(spec, "model_provider").unwrap_or_default(),
        helper: role("helper"),
        advisor: role("advisor"),
        reader: role("reader"),
        serve_as_mock,
        advisor_calls_recorded: 0,
        judge_calls_recorded: 0,
    })
}

/// The fixed notes vamd wrote for roles the run could not use (JA-R5), for the receipt.
pub fn role_notes(spec: &RunSpec) -> Vec<String> {
    spec.inputs
        .as_ref()
        .and_then(|i| i.fields.get(INPUT_MODEL_ROLE_NOTES))
        .and_then(|v| match &v.kind {
            Some(prost_types::value::Kind::ListValue(l)) => Some(
                l.values
                    .iter()
                    .filter_map(|v| match &v.kind {
                        Some(prost_types::value::Kind::StringValue(s)) => Some(s.clone()),
                        _ => None,
                    })
                    .collect(),
            ),
            _ => None,
        })
        .unwrap_or_default()
}

impl SqliteWorkflowStore {
    /// [`role_plan_for`] for the run now bound to `session_id`. `None` on any failure to read it.
    /// The run's model and roles for `session_id` (JA-R21): `NoRun` when no run is bound,
    /// `Unreadable` when one is bound but its spec or model cannot be read.
    pub fn role_plan_for_session(&self, session_id: &str) -> vam_inference::RoleLookup {
        use vam_inference::RoleLookup;
        let run_id = match self.find_run_id_for_session(session_id) {
            Ok(Some(run_id)) => run_id,
            Ok(None) => return RoleLookup::NoRun,
            Err(_) => return RoleLookup::Unreadable,
        };
        let Some(spec) = self
            .get_run_spec_context(&run_id)
            .ok()
            .and_then(|(json, _, _)| json)
            .and_then(|json| {
                vam_spec::encoding::json_to_proto::<RunSpec>("vam.v1.RunSpec", &json).ok()
            })
        else {
            return RoleLookup::Unreadable;
        };
        #[cfg(feature = "process-guest")]
        let as_mock = crate::process_mode::is_active();
        #[cfg(not(feature = "process-guest"))]
        let as_mock = false;
        let Some(mut plan) = role_plan_for(&spec, as_mock) else {
            return RoleLookup::Unreadable;
        };
        // The per-run caps count what the host recorded, so a park or a new session does not
        // reset them (JA-R18, JA-R24). A count that cannot be read fails closed.
        let (Ok(advisor), Ok(judge)) = (
            self.role_calls(&run_id, vam_inference::ROLE_ADVISOR),
            self.role_calls(&run_id, vam_inference::ROLE_JUDGE),
        ) else {
            return RoleLookup::Unreadable;
        };
        plan.advisor_calls_recorded = advisor;
        plan.judge_calls_recorded = judge;
        RoleLookup::Plan(plan)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vam_spec::v1::ModelPreference;

    fn run_with(source: Option<&str>, fallback: bool) -> RunSpec {
        let mut spec = RunSpec::default();
        if let Some(source) = source {
            set_input_string(&mut spec, INPUT_MODEL_SOURCE, source);
        }
        let mut overrides = serde_json::json!({});
        if fallback {
            overrides = serde_json::json!({"reliability": {"fallback": true}});
        }
        let mut inputs = spec.inputs.take().unwrap_or_default();
        inputs.fields.insert(
            vam_spec::harness::INPUT_KEY.to_string(),
            prost_types::Value {
                kind: Some(prost_types::value::Kind::StructValue(
                    vam_spec::harness::json_to_struct(&overrides).unwrap(),
                )),
            },
        );
        spec.inputs = Some(inputs);
        crate::run_context::resolve_harness(&mut spec).unwrap();
        spec
    }

    fn two() -> Vec<String> {
        vec!["a".to_string(), "b".to_string()]
    }

    #[test]
    fn fallback_plan_is_off_by_default_and_when_the_caller_pinned_the_model() {
        // Off by default, whatever else holds.
        assert!(fallback_plan_for(&run_with(Some("node-default"), false), &two(), false).is_none());
        // Pinned by the caller (or unknown, as an older run): never.
        assert!(fallback_plan_for(&run_with(Some("caller"), true), &two(), false).is_none());
        assert!(fallback_plan_for(&run_with(None, true), &two(), false).is_none());
        // No allowlist, no candidates.
        assert!(fallback_plan_for(&run_with(Some("node-default"), true), &[], false).is_none());
    }

    #[test]
    fn the_fallback_plan_of_a_run_leaves_a_voice_model_out() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        let mut voice = ModelRow::from_builtin(&vam_inference::ModelCatalogEntry::default());
        voice.id = "ears".into();
        voice.model_name = "ears".into();
        voice.display_name = "Ears".into();
        voice.provider = "openai".into();
        voice.input_modalities = vec!["audio".into()];
        voice.output_modalities = vec!["text".into()];
        store.put_operator_model("alice", voice, false).unwrap();
        store
            .replace_operator_models(&["ears".to_string(), "a/one".to_string()], None)
            .unwrap();
        let spec = run_with(Some("node-default"), true);
        let json = vam_spec::encoding::proto_to_json("vam.v1.RunSpec", &spec).unwrap();
        store
            .persist_run_spec("run-1", &json, Some("s1"), "agent", None, "User::\"t\"")
            .unwrap();
        let plan = store.fallback_plan_for_session("s1").expect("a plan");
        assert_eq!(plan.candidates, ["a/one"]);
    }

    #[test]
    fn fallback_plan_lists_the_allowlist_in_order_for_a_chosen_model() {
        for source in ["preference", "node-default", "allowlist", "catalog-default"] {
            let plan = fallback_plan_for(&run_with(Some(source), true), &two(), true)
                .unwrap_or_else(|| panic!("{source} falls back"));
            assert_eq!(plan.candidates, two());
            assert!(plan.serve_as_mock);
        }
    }

    #[test]
    fn the_resolved_source_is_written_by_the_host_over_a_caller_value() {
        let mut spec = RunSpec::default();
        set_input_string(&mut spec, INPUT_MODEL_SOURCE, "preference");
        set_input_string(&mut spec, "model", "a");
        let node = NodeModels {
            allowlist: &two(),
            default: None,
            catalog_default: "a",
            records: &[],
        };
        resolve_run_model(&mut spec, &AgentSpec::default(), &node).unwrap();
        assert_eq!(
            input_string(&spec, INPUT_MODEL_SOURCE).as_deref(),
            Some("caller")
        );
    }

    fn agent_with_preferred(names: &[&str]) -> AgentSpec {
        AgentSpec {
            preferred_models: names
                .iter()
                .map(|n| ModelPreference {
                    model_name: (*n).to_string(),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        }
    }

    fn spec_with_model(model: Option<&str>) -> RunSpec {
        let mut spec = RunSpec::default();
        if let Some(model) = model {
            set_input_model(&mut spec, model);
        }
        spec
    }

    #[test]
    fn normalize_trims_and_dedups() {
        let models = vec![
            "  openai/gpt-4o  ".into(),
            "openai/gpt-4o".into(),
            "anthropic/claude-sonnet-4".into(),
        ];
        let out = normalize_allowed_models(&models).unwrap();
        assert_eq!(out, vec!["openai/gpt-4o", "anthropic/claude-sonnet-4"]);
    }

    #[test]
    fn normalize_rejects_blank() {
        let err = normalize_allowed_models(&[" ".into()]).unwrap_err();
        assert!(matches!(err, OrchestratorError::InvalidContract(_)));
    }

    fn node<'a>(allowlist: &'a [String], default: Option<&'a str>) -> NodeModels<'a> {
        NodeModels {
            allowlist,
            default,
            catalog_default: "catalog/default",
            records: &[],
        }
    }

    fn rec(id: &str, enabled: bool, out: &[&str]) -> ModelRow {
        let mut row = ModelRow::from_builtin(&vam_inference::ModelCatalogEntry::default());
        row.id = id.into();
        row.model_name = id.into();
        row.enabled = enabled;
        row.output_modalities = out.iter().map(|s| s.to_string()).collect();
        row
    }

    #[test]
    fn records_gate_caller_default_and_preference() {
        let records = vec![
            rec("off", false, &["text"]),
            rec("emb", true, &["embedding"]),
            rec("ok", true, &["text"]),
        ];
        let with = |default| NodeModels {
            allowlist: &[],
            default,
            catalog_default: "ok",
            records: &records,
        };
        let run = |model: &str, agent: &AgentSpec, node: &NodeModels<'_>| {
            let mut spec = RunSpec::default();
            if !model.is_empty() {
                set_input_model(&mut spec, model);
            }
            resolve_run_model(&mut spec, agent, node)
        };
        let msg = |r: Result<ResolvedModel, OrchestratorError>| match r.unwrap_err() {
            OrchestratorError::InvalidContract(m) => m,
            e => panic!("{e:?}"),
        };
        let node = with(None);
        assert_eq!(
            msg(run("off", &AgentSpec::default(), &node)),
            "model 'off' is disabled on this node"
        );
        assert_eq!(
            msg(run("emb", &AgentSpec::default(), &node)),
            "model 'emb' can't be used for chat"
        );
        assert_eq!(run("ok", &AgentSpec::default(), &node).unwrap().model, "ok");
        assert_eq!(
            run("unrecorded", &AgentSpec::default(), &node)
                .unwrap()
                .model,
            "unrecorded"
        );
        assert_eq!(
            msg(run("", &AgentSpec::default(), &with(Some("off")))),
            "the node's default model 'off' is disabled"
        );
        let agent = AgentSpec {
            preferred_models: vec![
                vam_spec::v1::ModelPreference {
                    model_name: "off".into(),
                    ..Default::default()
                },
                vam_spec::v1::ModelPreference {
                    model_name: "emb".into(),
                    ..Default::default()
                },
                vam_spec::v1::ModelPreference {
                    model_name: "ok".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        assert_eq!(run("", &agent, &node).unwrap().model, "ok");
    }

    /// Reads only sound, makes text: a voice model.
    fn ears(id: &str) -> ModelRow {
        let mut row = rec(id, true, &["text"]);
        row.input_modalities = vec!["audio".into()];
        row.supports_tools = true;
        row
    }

    #[test]
    fn a_model_that_reads_no_text_is_never_chosen() {
        let mut no_input = rec("bare", true, &["text"]);
        no_input.input_modalities.clear();
        let mut both = ears("both");
        both.input_modalities.push("text".into());
        let mut eyes = ears("eyes");
        eyes.input_modalities = vec!["image".into()];
        let records = vec![
            ears("ears"),
            no_input,
            both,
            eyes,
            rec("ok", true, &["text"]),
        ];
        let allowlist = list(&["ears", "bare", "both", "eyes", "ok"]);
        let node = |default| NodeModels {
            allowlist: &allowlist,
            default,
            catalog_default: "ok",
            records: &records,
        };
        // Named by the caller, and as the default.
        for (asked, default) in [(Some("ears"), None), (None, Some("ears")), (None, None)] {
            let error = resolve_run_model(
                &mut spec_with_model(asked),
                &AgentSpec::default(),
                &node(default),
            )
            .unwrap_err();
            assert!(
                matches!(&error, OrchestratorError::InvalidContract(m)
                    if m == "model 'ears' can't be used for chat"),
                "{error:?}"
            );
        }
        // No list of what it reads counts as text; a chat model that also hears stays usable.
        for model in ["bare", "both"] {
            let mut spec = spec_with_model(Some(model));
            resolve_run_model(&mut spec, &AgentSpec::default(), &node(None)).unwrap();
        }
        // A preference is passed over.
        let agent = agent_with_preferred(&["ears", "ok"]);
        let picked = resolve_run_model(&mut spec_with_model(None), &agent, &node(None)).unwrap();
        assert_eq!(picked.model, "ok");
        // Neither a helper, an advisor nor a document reader.
        let roles = vam_spec::v1::ModelRoles {
            helper: "ears".into(),
            advisor: "ears".into(),
        };
        let resolved =
            resolve_model_roles(&mut RunSpec::default(), Some(&roles), "ok", &node(None));
        assert_eq!((resolved.helper, resolved.advisor), (None, None));
        assert_eq!(resolved.notes.len(), 2);
        assert!(reader_record(&records, "eyes").is_none());
    }

    #[test]
    fn a_fallback_skips_a_model_a_run_could_not_name() {
        let records = vec![
            ears("ears"),
            rec("off", false, &["text"]),
            rec("emb", true, &["embedding"]),
            rec("ok", true, &["text"]),
        ];
        let allowlist = list(&["ears", "off", "gateway/unrecorded", "emb", "ok"]);
        assert_eq!(
            usable_candidates(&records, allowlist),
            ["gateway/unrecorded", "ok"]
        );
    }

    fn list(models: &[&str]) -> Vec<String> {
        models.iter().map(|m| m.to_string()).collect()
    }

    #[test]
    fn empty_allowlist_does_not_reject() {
        let mut spec = spec_with_model(Some("openai/gpt-4o-mini"));
        let r = resolve_run_model(&mut spec, &AgentSpec::default(), &node(&[], None)).unwrap();
        assert_eq!(r.model, "openai/gpt-4o-mini");
        assert_eq!(r.source, ModelSource::Caller);
        assert_eq!(extract_model(&spec), "openai/gpt-4o-mini");
    }

    #[test]
    fn listed_caller_model_wins_over_preference_and_default() {
        let mut spec = spec_with_model(Some("openai/gpt-4o"));
        let allowlist = list(&["a/one", "openai/gpt-4o"]);
        let agent = agent_with_preferred(&["a/one"]);
        let r = resolve_run_model(&mut spec, &agent, &node(&allowlist, Some("a/one"))).unwrap();
        assert_eq!(
            (r.model.as_str(), r.source),
            ("openai/gpt-4o", ModelSource::Caller)
        );
        assert_eq!(r.note, None);
    }

    #[test]
    fn caller_model_off_the_list_is_the_only_refusal_and_names_the_list() {
        let mut spec = spec_with_model(Some("openai/gpt-4o-mini"));
        let allowlist = list(&["openai/gpt-4o", "mock-model"]);
        let err = resolve_run_model(&mut spec, &AgentSpec::default(), &node(&allowlist, None))
            .unwrap_err();
        match err {
            OrchestratorError::InvalidContract(msg) => {
                assert!(msg.contains("openai/gpt-4o-mini"), "{msg}");
                assert!(msg.contains("allowed: openai/gpt-4o, mock-model"), "{msg}");
            }
            other => panic!("expected InvalidContract, got {other:?}"),
        }
    }

    #[test]
    fn first_allowed_preference_is_used_when_the_caller_names_none() {
        let mut spec = spec_with_model(None);
        let agent = agent_with_preferred(&["blocked/model", "openai/gpt-4o", "a/one"]);
        let allowlist = list(&["a/one", "openai/gpt-4o"]);
        let r = resolve_run_model(&mut spec, &agent, &node(&allowlist, Some("a/one"))).unwrap();
        assert_eq!(
            (r.model.as_str(), r.source),
            ("openai/gpt-4o", ModelSource::Preference)
        );
        assert_eq!(r.note, None);
        assert_eq!(extract_model(&spec), "openai/gpt-4o");
    }

    #[test]
    fn preference_on_an_empty_list_is_used() {
        let mut spec = spec_with_model(None);
        let agent = agent_with_preferred(&["any/model"]);
        let r = resolve_run_model(&mut spec, &agent, &node(&[], Some("d/default"))).unwrap();
        assert_eq!(
            (r.model.as_str(), r.source),
            ("any/model", ModelSource::Preference)
        );
    }

    #[test]
    fn preferences_off_the_list_do_not_block_and_are_noted() {
        let mut spec = spec_with_model(None);
        let agent = agent_with_preferred(&["blocked/model"]);
        let allowlist = list(&["a/one", "b/two"]);
        let r = resolve_run_model(&mut spec, &agent, &node(&allowlist, Some("b/two"))).unwrap();
        assert_eq!(
            (r.model.as_str(), r.source),
            ("b/two", ModelSource::NodeDefault)
        );
        assert_eq!(
            r.note.as_deref(),
            Some("preference not allowed, used b/two")
        );
        assert_eq!(extract_model(&spec), "b/two");
    }

    #[test]
    fn node_default_beats_the_first_listed_model() {
        let mut spec = spec_with_model(None);
        let allowlist = list(&["a/one", "b/two"]);
        let r = resolve_run_model(
            &mut spec,
            &AgentSpec::default(),
            &node(&allowlist, Some("b/two")),
        )
        .unwrap();
        assert_eq!(
            (r.model.as_str(), r.source),
            ("b/two", ModelSource::NodeDefault)
        );
        assert_eq!(r.note, None);
    }

    #[test]
    fn first_listed_model_is_used_without_a_default() {
        let mut spec = spec_with_model(None);
        let allowlist = list(&["a/one", "b/two"]);
        let r =
            resolve_run_model(&mut spec, &AgentSpec::default(), &node(&allowlist, None)).unwrap();
        assert_eq!(
            (r.model.as_str(), r.source),
            ("a/one", ModelSource::Allowlist)
        );
    }

    #[test]
    fn catalog_default_is_the_last_resort_and_inputs_model_is_always_written() {
        let mut spec = spec_with_model(None);
        let r = resolve_run_model(&mut spec, &AgentSpec::default(), &node(&[], None)).unwrap();
        assert_eq!(
            (r.model.as_str(), r.source),
            ("catalog/default", ModelSource::CatalogDefault)
        );
        assert_eq!(extract_model(&spec), "catalog/default");
    }

    #[test]
    fn blank_default_is_ignored() {
        let mut spec = spec_with_model(None);
        let allowlist = list(&["a/one"]);
        let r = resolve_run_model(
            &mut spec,
            &AgentSpec::default(),
            &node(&allowlist, Some("  ")),
        )
        .unwrap();
        assert_eq!(r.source, ModelSource::Allowlist);
    }

    #[test]
    fn effective_default_follows_the_same_order() {
        let l = list(&["a/one", "b/two"]);
        assert_eq!(effective_default_model(&l, Some("b/two"), "c/d"), "b/two");
        assert_eq!(effective_default_model(&l, None, "c/d"), "a/one");
        assert_eq!(effective_default_model(&[], None, "c/d"), "c/d");
    }

    #[test]
    fn default_must_be_on_a_non_empty_list() {
        let l = list(&["a/one"]);
        assert!(validate_default_model("a/one", &l).is_ok());
        assert!(validate_default_model("x/y", &[]).is_ok());
        let err = validate_default_model("x/y", &l).unwrap_err();
        assert!(err.to_string().contains("allowed: a/one"), "{err}");
        assert!(validate_default_model(" ", &[]).is_err());
    }

    #[test]
    fn default_gateway_is_vercel_until_set_and_survives_a_model_replace() {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        store.initialize_operator_allowed_models_schema().unwrap();
        assert_eq!(store.get_operator_default_gateway().unwrap(), "vercel");
        assert!(store.set_operator_default_gateway("anthropic").is_err());
        assert_eq!(
            store.set_operator_default_gateway("openrouter").unwrap(),
            "openrouter"
        );
        store
            .replace_operator_models(&list(&["a/one"]), None)
            .unwrap();
        assert_eq!(store.get_operator_default_gateway().unwrap(), "openrouter");
    }

    #[test]
    fn stored_default_round_trips_and_is_validated_against_the_list() {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        store.initialize_operator_allowed_models_schema().unwrap();
        assert_eq!(store.get_operator_default_model().unwrap(), None);

        let (models, d) = store
            .replace_operator_models(&list(&["a/one", "b/two"]), Some("b/two"))
            .unwrap();
        assert_eq!(
            (models, d.as_deref()),
            (list(&["a/one", "b/two"]), Some("b/two"))
        );
        assert_eq!(
            store.get_operator_default_model().unwrap().as_deref(),
            Some("b/two")
        );

        // Omitted default keeps the stored one while it is still on the list.
        store
            .replace_operator_models(&list(&["b/two", "c/three"]), None)
            .unwrap();
        assert_eq!(
            store.get_operator_default_model().unwrap().as_deref(),
            Some("b/two")
        );

        // A list that drops the stored default is refused and nothing changes.
        assert!(store
            .replace_operator_models(&list(&["c/three"]), None)
            .is_err());
        assert_eq!(
            store.list_operator_allowed_models().unwrap(),
            list(&["b/two", "c/three"])
        );

        // A default off the list is refused; an empty string clears it.
        assert!(store
            .replace_operator_models(&list(&["b/two"]), Some("x/y"))
            .is_err());
        let (_, d) = store
            .replace_operator_models(&list(&["b/two"]), Some(""))
            .unwrap();
        assert_eq!(d, None);
        assert_eq!(store.get_operator_default_model().unwrap(), None);
    }

    #[test]
    fn mock_model_needs_scripted_mode() {
        let err = require_scripted_mode_for_model("mock-model", false).unwrap_err();
        match err {
            OrchestratorError::InvalidContract(msg) => {
                assert!(msg.contains("VAMD_E2E_MOCK_SCRIPTS"), "{msg}");
            }
            other => panic!("expected InvalidContract, got {other:?}"),
        }
        assert!(require_scripted_mode_for_model(" mock-model ", false).is_err());
        assert!(require_scripted_mode_for_model("mock-model", true).is_ok());
    }

    #[test]
    fn other_models_pass_without_scripted_mode() {
        for model in [
            "openai/gpt-4o",
            "anthropic/claude-sonnet-4",
            "mock-model-2",
            "",
        ] {
            assert!(
                require_scripted_mode_for_model(model, false).is_ok(),
                "{model}"
            );
        }
    }

    // ---- provider derivation (the host decides; the guest never guesses) ----

    fn provider_for(
        model: &str,
        caller_provider: Option<&str>,
        agent: &AgentSpec,
        gateway: &str,
    ) -> Result<String, OrchestratorError> {
        let mut spec = spec_with_model(Some(model));
        if let Some(p) = caller_provider {
            let mut inputs = spec.inputs.take().unwrap_or_default();
            inputs.fields.insert(
                "model_provider".to_string(),
                prost_types::Value {
                    kind: Some(prost_types::value::Kind::StringValue(p.to_string())),
                },
            );
            spec.inputs = Some(inputs);
        }
        let got = resolve_model_provider(
            &mut spec,
            agent,
            model,
            &vam_inference::ModelCatalog::new(),
            gateway,
        )?;
        // Always written, so the guest has nothing to decide.
        let written = match &spec.inputs.as_ref().unwrap().fields["model_provider"].kind {
            Some(prost_types::value::Kind::StringValue(s)) => s.clone(),
            other => panic!("model_provider not a string: {other:?}"),
        };
        assert_eq!(written, got);
        Ok(got)
    }

    #[test]
    fn provider_gateway_id_with_a_maker_entry_is_vercel() {
        let a = AgentSpec::default();
        for m in ["anthropic/claude-sonnet-5.5", "anthropic/claude-haiku-5.5"] {
            assert_eq!(
                provider_for(m, None, &a, "openrouter").unwrap(),
                "vercel",
                "{m}"
            );
        }
    }

    #[test]
    fn provider_static_entry_wins_over_the_gateway() {
        let a = AgentSpec::default();
        assert_eq!(
            provider_for("claude-3-5-sonnet-latest", None, &a, "vercel").unwrap(),
            "anthropic"
        );
        assert_eq!(
            provider_for("mock-model", None, &a, "vercel").unwrap(),
            "mock"
        );
    }

    #[test]
    fn provider_unknown_slash_id_goes_to_the_node_default_gateway() {
        let a = AgentSpec::default();
        assert_eq!(
            provider_for("someone/some-model", None, &a, "vercel").unwrap(),
            "vercel"
        );
        assert_eq!(
            provider_for("someone/some-model", None, &a, "openrouter").unwrap(),
            "openrouter"
        );
    }

    #[test]
    fn provider_unknown_bare_id_is_refused_naming_the_model() {
        let err = provider_for("no-such-model", None, &AgentSpec::default(), "vercel").unwrap_err();
        match err {
            OrchestratorError::InvalidContract(msg) => {
                assert!(msg.contains("no-such-model"), "{msg}");
                assert!(msg.contains("provider/model"), "{msg}");
            }
            other => panic!("expected InvalidContract, got {other:?}"),
        }
    }

    #[test]
    fn provider_preference_beats_the_catalog_and_rescues_a_bare_id() {
        let agent = AgentSpec {
            preferred_models: vec![
                ModelPreference {
                    model_name: "anthropic/claude-sonnet-5.5".into(),
                    provider: "openrouter".into(),
                    ..Default::default()
                },
                ModelPreference {
                    model_name: "bare-custom".into(),
                    provider: "vercel".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        assert_eq!(
            provider_for("anthropic/claude-sonnet-5.5", None, &agent, "vercel").unwrap(),
            "openrouter"
        );
        assert_eq!(
            provider_for("bare-custom", None, &agent, "vercel").unwrap(),
            "vercel"
        );
        // A preference for another model does not apply.
        assert_eq!(
            provider_for("anthropic/claude-haiku-5.5", None, &agent, "openrouter").unwrap(),
            "vercel"
        );
    }

    #[test]
    fn provider_caller_value_wins_when_known_and_is_refused_when_not() {
        let agent = AgentSpec {
            preferred_models: vec![ModelPreference {
                model_name: "anthropic/claude-sonnet-5.5".into(),
                provider: "openrouter".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        assert_eq!(
            provider_for(
                "anthropic/claude-sonnet-5.5",
                Some("vercel"),
                &agent,
                "openrouter"
            )
            .unwrap(),
            "vercel"
        );
        let err = provider_for("a/b", Some("nokey"), &agent, "vercel").unwrap_err();
        assert!(matches!(err, OrchestratorError::InvalidContract(m) if m.contains("nokey")));
    }

    #[test]
    fn gateway_values_are_validated() {
        assert_eq!(validate_gateway(" openrouter ").unwrap(), "openrouter");
        assert_eq!(validate_gateway("vercel").unwrap(), "vercel");
        assert!(validate_gateway("anthropic").is_err());
        assert!(validate_gateway("").is_err());
    }
}

#[cfg(test)]
mod legacy_default_image_tests {
    use super::*;

    #[test]
    fn the_first_recorded_default_stays() {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        store.initialize_operator_allowed_models_schema().unwrap();
        assert_eq!(store.legacy_default_image().unwrap(), None);
        assert_eq!(
            store.record_legacy_default_image("vam/node:1").unwrap(),
            "vam/node:1"
        );
        assert_eq!(
            store.record_legacy_default_image("vam/base:2").unwrap(),
            "vam/node:1"
        );
        assert_eq!(
            store.legacy_default_image().unwrap().as_deref(),
            Some("vam/node:1")
        );
    }
}

#[cfg(test)]
mod primary_agent_tests {
    use super::*;

    #[test]
    fn primary_agent_columns_are_added_and_read_null() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("legacy.db");
        {
            let conn = rusqlite::Connection::open(&path).unwrap();
            conn.execute_batch(
                "CREATE TABLE node_operator_settings (
                    id INTEGER PRIMARY KEY CHECK (id = 1),
                    allowed_models_json TEXT NOT NULL DEFAULT '[]',
                    updated_at INTEGER NOT NULL
                );
                INSERT INTO node_operator_settings (id, allowed_models_json, updated_at)
                VALUES (1, '[]', 1);",
            )
            .unwrap();
        }
        let store = SqliteWorkflowStore::open(&path).unwrap();
        assert_eq!(store.get_node_primary_agent().unwrap(), None);
        store
            .set_node_primary_agent(Some("urn:vam:agent:d/o/a"))
            .unwrap();
        assert_eq!(
            store.get_node_primary_agent().unwrap().as_deref(),
            Some("urn:vam:agent:d/o/a")
        );
        store.set_node_primary_agent(None).unwrap();
        assert_eq!(store.get_node_primary_agent().unwrap(), None);
    }
}

#[cfg(test)]
mod model_roles_tests {
    use super::*;

    fn rec(id: &str, enabled: bool, out: &[&str]) -> ModelRow {
        let mut row = ModelRow::from_builtin(&vam_inference::ModelCatalogEntry::default());
        row.id = id.into();
        row.model_name = id.into();
        row.enabled = enabled;
        row.output_modalities = out.iter().map(|s| s.to_string()).collect();
        row
    }

    // ---- judge-advisor JA1: model roles ----

    fn roles(helper: &str, advisor: &str) -> vam_spec::v1::ModelRoles {
        vam_spec::v1::ModelRoles {
            helper: helper.into(),
            advisor: advisor.into(),
        }
    }

    fn input_roles(spec: &RunSpec) -> Option<prost_types::Struct> {
        match spec
            .inputs
            .as_ref()?
            .fields
            .get(INPUT_MODEL_ROLES)?
            .kind
            .as_ref()?
        {
            prost_types::value::Kind::StructValue(s) => Some(s.clone()),
            _ => None,
        }
    }

    #[test]
    fn roles_resolve_by_name_or_id_and_are_written_by_the_host() {
        let mut gpt = rec("openai--gpt-4o", true, &["text"]);
        gpt.model_name = "openai/gpt-4o".into();
        gpt.supports_tools = true;
        let mut strong = rec("strong", true, &["text"]);
        strong.supports_tools = false;
        let records = vec![gpt, strong];
        let allow = vec![
            "main".to_string(),
            "openai/gpt-4o".to_string(),
            "strong".to_string(),
        ];
        let node = NodeModels {
            allowlist: &allow,
            default: None,
            catalog_default: "main",
            records: &records,
        };
        let mut spec = RunSpec::default();
        // A value the caller sent is replaced.
        set_input_string(&mut spec, INPUT_MODEL_ROLES, "caller wrote this");
        let out = resolve_model_roles(
            &mut spec,
            Some(&roles("openai--gpt-4o", "strong")),
            "main",
            &node,
        );
        assert_eq!(out.helper.as_deref(), Some("openai/gpt-4o"));
        // The advisor need not support tools: it gets none.
        assert_eq!(out.advisor.as_deref(), Some("strong"));
        assert!(out.notes.is_empty());
        let written = input_roles(&spec).expect("host-written roles");
        assert_eq!(written.fields.len(), 2);
        assert_eq!(role_notes(&spec), Vec::<String>::new());
        let plan = role_plan_for(
            &{
                let mut s = spec.clone();
                set_input_model(&mut s, "main");
                s
            },
            false,
        )
        .expect("plan");
        assert_eq!(plan.helper.as_deref(), Some("openai/gpt-4o"));
        assert_eq!(plan.run_model, "main");
    }

    #[test]
    fn roles_the_node_cannot_use_are_left_out_with_a_note_and_never_refuse() {
        let mut no_tools = rec("no-tools", true, &["text"]);
        no_tools.supports_tools = false;
        let mut off = rec("off", false, &["text"]);
        off.supports_tools = true;
        let mut listed = rec("listed", true, &["text"]);
        listed.supports_tools = true;
        let mut unlisted = rec("unlisted", true, &["text"]);
        unlisted.supports_tools = true;
        let records = vec![no_tools, off, listed, unlisted];
        let allow = vec![
            "main".to_string(),
            "listed".to_string(),
            "no-tools".to_string(),
        ];
        let node = NodeModels {
            allowlist: &allow,
            default: None,
            catalog_default: "main",
            records: &records,
        };
        let cases = [
            (
                "no-tools",
                "helper no-tools is not allowed on this node; not used",
            ),
            ("off", "helper off is not allowed on this node; not used"),
            (
                "unlisted",
                "helper unlisted is not allowed on this node; not used",
            ),
            (
                "no-record",
                "helper no-record is not allowed on this node; not used",
            ),
        ];
        for (helper, note) in cases {
            let mut spec = RunSpec::default();
            let out = resolve_model_roles(&mut spec, Some(&roles(helper, "")), "main", &node);
            assert_eq!(out.helper, None, "{helper}");
            assert_eq!(out.notes, vec![note.to_string()]);
            assert!(input_roles(&spec).is_none());
            assert_eq!(role_notes(&spec), vec![note.to_string()]);
        }
        let mut spec = RunSpec::default();
        let out = resolve_model_roles(&mut spec, Some(&roles("listed", "")), "listed", &node);
        assert_eq!(
            out.notes,
            vec!["helper listed is the run's model; not used".to_string()]
        );
        // No roles at all: nothing written, a caller's value removed.
        let mut spec = RunSpec::default();
        set_input_string(&mut spec, INPUT_MODEL_ROLES, "caller");
        let out = resolve_model_roles(&mut spec, None, "main", &node);
        assert_eq!(out, ResolvedRoles::default());
        assert!(!spec.inputs.unwrap().fields.contains_key(INPUT_MODEL_ROLES));
    }

    // ---- judge-advisor JA4: the document reader ----

    fn reader_rec(id: &str, enabled: bool, input: &[&str]) -> ModelRow {
        let mut row = rec(id, enabled, &["text"]);
        row.input_modalities = input.iter().map(|s| s.to_string()).collect();
        row
    }

    fn reader_records() -> Vec<ModelRow> {
        vec![
            reader_rec("eyes", true, &["text", "image"]),
            reader_rec("blind", true, &["text"]),
            reader_rec("off-eyes", false, &["text", "image"]),
        ]
    }

    fn strs(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    /// JA-R29: a reader is stored when its record reads images and makes text and it is on the
    /// list; omitted leaves it, `""` clears it, and a list that drops it is refused.
    #[test]
    fn an_operator_names_clears_and_keeps_the_document_reader() {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        let records = reader_records();
        let list = strs(&["main", "eyes"]);
        let saved = store
            .replace_operator_model_settings(&list, None, Some("eyes"), None, &records)
            .unwrap();
        assert_eq!(saved.document_reader_model.as_deref(), Some("eyes"));
        assert_eq!(
            store.get_operator_document_reader().unwrap().as_deref(),
            Some("eyes")
        );
        let kept = store
            .replace_operator_model_settings(&list, None, None, None, &records)
            .unwrap();
        assert_eq!(kept.document_reader_model.as_deref(), Some("eyes"));
        let dropped = store
            .replace_operator_models(&strs(&["main"]), None)
            .unwrap_err();
        assert!(
            dropped.to_string().contains("documentReaderModel"),
            "{dropped}"
        );
        assert_eq!(store.list_operator_allowed_models().unwrap(), list);
        let cleared = store
            .replace_operator_model_settings(&strs(&["main"]), None, Some(""), None, &records)
            .unwrap();
        assert_eq!(cleared.document_reader_model, None);
        assert_eq!(store.get_operator_document_reader().unwrap(), None);
    }

    /// JA-R29: a text-only, disabled, unknown or unlisted reader, or any reader with no list, is
    /// refused naming the field, and nothing is saved.
    #[test]
    fn a_bad_document_reader_is_refused_and_nothing_is_saved() {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        let records = reader_records();
        let list = strs(&["main", "eyes", "blind", "off-eyes"]);
        store.replace_operator_models(&list, None).unwrap();
        for bad in ["blind", "off-eyes", "nope"] {
            let err = store
                .replace_operator_model_settings(&list, None, Some(bad), None, &records)
                .unwrap_err();
            assert!(
                err.to_string().contains("documentReaderModel"),
                "{bad}: {err}"
            );
        }
        let err = store
            .replace_operator_model_settings(&strs(&["main"]), None, Some("eyes"), None, &records)
            .unwrap_err();
        assert!(
            err.to_string().contains("not on the operator allowlist"),
            "{err}"
        );
        let err = store
            .replace_operator_model_settings(&[], None, Some("eyes"), None, &records)
            .unwrap_err();
        assert_eq!(
            err.to_string(),
            OrchestratorError::InvalidContract(
                "documentReaderModel needs a published allowlist".into()
            )
            .to_string()
        );
        assert_eq!(store.list_operator_allowed_models().unwrap(), list);
        assert_eq!(store.get_operator_document_reader().unwrap(), None);
    }

    /// JA-R30: the reader is written to host-only `inputs.model_roles.reader` beside the roles,
    /// replacing a caller's value, and left out when its record no longer passes or it is off
    /// the list.
    #[test]
    fn a_run_gets_the_node_reader_only_while_it_still_passes() {
        let records = reader_records();
        let list = strs(&["main", "eyes", "blind"]);
        let node = NodeModels {
            allowlist: &list,
            default: None,
            catalog_default: "main",
            records: &records,
        };
        let mut spec = RunSpec::default();
        set_input_string(&mut spec, INPUT_MODEL_ROLES, "caller");
        resolve_model_roles(&mut spec, None, "main", &node);
        assert_eq!(
            resolve_document_reader(&mut spec, Some("eyes"), &node).as_deref(),
            Some("eyes")
        );
        let roles = input_roles(&spec).expect("roles written");
        assert_eq!(
            roles.fields.get("reader").and_then(|v| match &v.kind {
                Some(prost_types::value::Kind::StringValue(s)) => Some(s.as_str()),
                _ => None,
            }),
            Some("eyes")
        );
        set_input_string(&mut spec, "model", "main");
        let plan = role_plan_for(&spec, false).expect("plan");
        assert_eq!(plan.reader.as_deref(), Some("eyes"));
        for gone in ["blind", "off-eyes", "nope"] {
            let mut spec = RunSpec::default();
            assert_eq!(resolve_document_reader(&mut spec, Some(gone), &node), None);
            assert!(input_roles(&spec).is_none(), "{gone}");
        }
        let empty: Vec<String> = Vec::new();
        let unrestricted = NodeModels {
            allowlist: &empty,
            ..node
        };
        assert_eq!(
            resolve_document_reader(&mut RunSpec::default(), Some("eyes"), &unrestricted),
            None
        );
    }

    // ---- the money limit per run ----

    fn set_limit(store: &SqliteWorkflowStore, micro: i64) -> i64 {
        store
            .replace_operator_model_settings(&[], None, None, Some(micro), &[])
            .expect("limit saved")
            .run_cost_limit_micro
    }

    /// A run bound to `session` with the given `maxFinancialBudget`.
    fn bind_run(store: &SqliteWorkflowStore, session: &str, budget: Option<(&str, i64)>) {
        let spec = RunSpec {
            max_financial_budget: budget.map(|(currency, micro_amount)| vam_spec::v1::Cost {
                currency: currency.to_string(),
                micro_amount,
            }),
            ..Default::default()
        };
        let json = vam_spec::encoding::proto_to_json("vam.v1.RunSpec", &spec).expect("spec");
        store
            .persist_run_spec(
                &format!("run-{session}"),
                &json,
                Some(session),
                "agent",
                None,
                "User::\"tester\"",
            )
            .expect("run");
    }

    fn limit_of(store: &SqliteWorkflowStore, session: &str) -> Option<(String, i64)> {
        store
            .session_money_limit(session)
            .map(|c| (c.currency, c.micro_amount))
    }

    fn usd(micro: i64) -> Option<(String, i64)> {
        Some(("USD".to_string(), micro))
    }

    #[test]
    fn the_run_cost_limit_falls_back_to_five_dollars() {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        assert_eq!(store.run_cost_limit_micro(), 5_000_000);
        assert_eq!(limit_of(&store, "no-run"), usd(5_000_000));

        for valid in [10_000, 10_000_000_000, 2_500_000] {
            assert_eq!(set_limit(&store, valid), valid);
            assert_eq!(limit_of(&store, "no-run"), usd(valid));
        }
        // A write without the field keeps it; a value out of range saves nothing.
        store
            .replace_operator_models(&strs(&["a"]), None)
            .expect("models");
        assert_eq!(store.run_cost_limit_micro(), 2_500_000);
        for bad in [-1, 1, 9_999, 10_000_000_001] {
            let error = store
                .replace_operator_model_settings(&strs(&["b"]), None, None, Some(bad), &[])
                .unwrap_err();
            assert!(error.to_string().contains("runCostLimitMicro"), "{error}");
        }
        assert_eq!(store.run_cost_limit_micro(), 2_500_000);
        assert_eq!(store.list_operator_allowed_models().unwrap(), strs(&["a"]));

        // Out of range or unreadable in the database reads as the default.
        for stored in ["-1", "9999", "10000000001", "'five'", "NULL"] {
            store
                .connection
                .lock()
                .unwrap()
                .execute(
                    &format!("UPDATE node_operator_settings SET run_cost_limit_micro = {stored}"),
                    [],
                )
                .unwrap();
            assert_eq!(store.run_cost_limit_micro(), 5_000_000, "{stored}");
        }
        assert_eq!(set_limit(&store, 0), 0);
        assert_eq!(limit_of(&store, "no-run"), None);
    }

    #[test]
    fn a_runs_own_budget_replaces_the_node_limit() {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        bind_run(&store, "plain", None);
        bind_run(&store, "higher", Some(("USD", 9_000_000)));
        bind_run(&store, "lower", Some(("USD", 20_000)));
        bind_run(&store, "zero", Some(("USD", 0)));
        bind_run(&store, "euro", Some(("EUR", 3_000_000)));
        for node in [2_500_000, 0] {
            set_limit(&store, node);
            assert_eq!(
                limit_of(&store, "plain"),
                (node != 0).then(|| ("USD".into(), node))
            );
            assert_eq!(limit_of(&store, "higher"), usd(9_000_000));
            assert_eq!(limit_of(&store, "lower"), usd(20_000));
            assert_eq!(limit_of(&store, "zero"), usd(0));
            assert_eq!(limit_of(&store, "euro"), Some(("EUR".into(), 3_000_000)));
        }
    }

    #[test]
    fn a_delegated_run_gets_the_node_limit() {
        use crate::delegation::tests as delegation;
        let store = delegation::world();
        set_limit(&store, 2_500_000);
        let person = delegation::person_run(&store);
        delegation::busy_kid_space(&store);
        // The asking run has its own, much larger, budget.
        let parent = RunSpec {
            max_financial_budget: Some(vam_spec::v1::Cost {
                currency: "USD".to_string(),
                micro_amount: 90_000_000,
            }),
            ..stored_spec(&store, &person)
        };
        let json = vam_spec::encoding::proto_to_json("vam.v1.RunSpec", &parent).expect("spec");
        store
            .connection
            .lock()
            .unwrap()
            .execute(
                "UPDATE runs SET spec_json = ?2 WHERE run_id = ?1",
                params![person, json],
            )
            .unwrap();
        store
            .set_run_session_id(&person, "sess-parent")
            .expect("bind parent");

        let child = delegation::queued_child(&store, &person, "call-1");
        store
            .set_run_session_id(&child, "sess-child")
            .expect("bind child");

        assert_eq!(limit_of(&store, "sess-parent"), usd(90_000_000));
        assert_eq!(limit_of(&store, "sess-child"), usd(2_500_000));
    }

    fn stored_spec(store: &SqliteWorkflowStore, run_id: &str) -> RunSpec {
        let (json, _, _) = store.get_run_spec_context(run_id).expect("run");
        vam_spec::encoding::json_to_proto("vam.v1.RunSpec", &json.expect("spec")).expect("parse")
    }
}
