//! Model records: the `models` table, its seed from the built-in catalog, the effective list,
//! validation of operator rows, and the one shared `ModelCatalog` vamd serves from them.
//!
//! The built-in list (`vam_inference::ModelCatalog::new()`) is only seed data. Every start
//! writes it as `source: builtin` rows, leaving the prices of a row that exists (the list holds
//! none); operators add, override, disable and remove records with `PUT` and
//! `DELETE /v1/node/models/{id}` (`source: operator`). An operator row wins over the built-in
//! row with the same id or model name. Every reader takes
//! [`SqliteWorkflowStore::model_catalog`] instead of building its own copy. Harness-only fields
//! (adapter, profile, cache mode, retention) never leave code: see
//! `ModelCatalog::from_records`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection};
use vam_inference::{builtin_record_id, ModelCatalog, ModelCatalogEntry};

use crate::allowed_models::require_scripted_mode_for_model;
use crate::error::OrchestratorError;
use crate::spaces::add_column_if_missing;
use crate::workflow::SqliteWorkflowStore;

pub const SOURCE_BUILTIN: &str = "builtin";
pub const SOURCE_OPERATOR: &str = "operator";

/// Providers an operator row may name: the ones the broker can call. `mock` only on a node in
/// scripted mock mode.
pub const OPERATOR_PROVIDERS: [&str; 4] = ["anthropic", "openai", "openrouter", "vercel"];
const MOCK_PROVIDER: &str = "mock";
/// What a record reads.
pub const INPUT_MODALITIES: [&str; 4] = ["text", "image", "audio", "video"];
/// What a record makes.
pub const OUTPUT_MODALITIES: [&str; 5] = ["text", "image", "audio", "video", "embedding"];
/// Micro-USD per million tokens: $10,000.
pub const MAX_PRICE_MICRO: i64 = 10_000_000_000;
pub const MAX_RECORDS: usize = 500;
pub const MAX_TEXT_LEN: usize = 256;
/// The one unit a [`UnitPrice`] may name: a minute of sound (VI-R1).
pub const UNIT_AUDIO_MINUTE: &str = "audio_minute";
const SEED_UPDATED_BY: &str = "vamd";

/// A price that is not per token: micro-USD per `unit` (VI-R1).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct UnitPrice {
    pub unit: String,
    pub micro: i64,
}

/// One stored model record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelRow {
    pub id: String,
    pub source: String,
    pub provider: String,
    pub model_name: String,
    pub display_name: String,
    pub endpoint: String,
    pub secret_ref: String,
    pub price_input_micro: i64,
    pub price_output_micro: i64,
    pub price_cache_read_micro: i64,
    pub price_cache_write_micro: i64,
    pub price_cache_write_long_micro: i64,
    pub context_window: i32,
    pub embedding_dimensions: i32,
    pub supports_tools: bool,
    pub supports_structured_output: bool,
    pub enabled: bool,
    pub input_modalities: Vec<String>,
    pub output_modalities: Vec<String>,
    pub unit_prices: Vec<UnitPrice>,
}

impl ModelRow {
    /// The row a built-in catalog entry seeds (MR-R2).
    pub fn from_builtin(entry: &ModelCatalogEntry) -> Self {
        Self {
            id: builtin_record_id(&entry.model_name),
            source: SOURCE_BUILTIN.to_string(),
            provider: entry.provider.clone(),
            model_name: entry.model_name.clone(),
            display_name: entry.model_name.clone(),
            endpoint: entry.endpoint.clone(),
            secret_ref: entry.secret_ref.clone(),
            price_input_micro: entry.price_prompt_micro,
            price_output_micro: entry.price_completion_micro,
            price_cache_read_micro: entry.price_cache_read_micro,
            price_cache_write_micro: entry.price_cache_write_micro,
            price_cache_write_long_micro: entry.price_cache_write_long_micro,
            context_window: entry.context_window,
            embedding_dimensions: 0,
            supports_tools: entry.supports_tools,
            supports_structured_output: entry.supports_structured_output,
            enabled: true,
            // The built-in Claude entries read images (read-anything RA-R25).
            input_modalities: if entry.input_image {
                vec!["text".to_string(), "image".to_string()]
            } else {
                vec!["text".to_string()]
            },
            output_modalities: vec!["text".to_string()],
            unit_prices: Vec::new(),
        }
    }

    pub fn makes(&self, modality: &str) -> bool {
        self.output_modalities.iter().any(|m| m == modality)
    }

    /// True when the record reads `modality`. A record that lists no input reads text.
    pub fn reads(&self, modality: &str) -> bool {
        if self.input_modalities.is_empty() {
            return modality == "text";
        }
        self.input_modalities.iter().any(|m| m == modality)
    }

    /// A chat model reads text and makes text (VI-R4).
    pub fn can_chat(&self) -> bool {
        self.reads("text") && self.makes("text")
    }

    /// The price of `unit` in micro-USD, if the record has one.
    pub fn unit_price(&self, unit: &str) -> Option<i64> {
        self.unit_prices
            .iter()
            .find(|p| p.unit == unit)
            .map(|p| p.micro)
    }

    /// The catalog entry the shared list carries for this row. Harness-only fields are filled
    /// by `ModelCatalog::from_records`.
    pub(crate) fn to_entry(&self) -> ModelCatalogEntry {
        ModelCatalogEntry {
            provider: self.provider.clone(),
            model_name: self.model_name.clone(),
            endpoint: self.endpoint.clone(),
            secret_ref: self.secret_ref.clone(),
            price_prompt_micro: self.price_input_micro,
            price_completion_micro: self.price_output_micro,
            price_cache_read_micro: self.price_cache_read_micro,
            price_cache_write_micro: self.price_cache_write_micro,
            price_cache_write_long_micro: self.price_cache_write_long_micro,
            context_window: self.context_window,
            supports_tools: self.supports_tools,
            supports_structured_output: self.supports_structured_output,
            // Code-only: the record's modalities decide whether the model reads images (RA-R25).
            input_image: self.input_modalities.iter().any(|m| m == "image"),
            ..Default::default()
        }
    }

    /// Names of the fields that differ from `other`, as the API spells them.
    fn changed_fields(&self, other: &ModelRow) -> Vec<&'static str> {
        let mut changed = Vec::new();
        let mut check = |name: &'static str, differs: bool| {
            if differs {
                changed.push(name);
            }
        };
        check("provider", self.provider != other.provider);
        check("modelName", self.model_name != other.model_name);
        check("displayName", self.display_name != other.display_name);
        check(
            "inputModalities",
            self.input_modalities != other.input_modalities,
        );
        check(
            "outputModalities",
            self.output_modalities != other.output_modalities,
        );
        check("contextWindow", self.context_window != other.context_window);
        check(
            "embeddingDimensions",
            self.embedding_dimensions != other.embedding_dimensions,
        );
        check("supportsTools", self.supports_tools != other.supports_tools);
        check(
            "supportsStructuredOutput",
            self.supports_structured_output != other.supports_structured_output,
        );
        check(
            "prices.inputMicro",
            self.price_input_micro != other.price_input_micro,
        );
        check(
            "prices.outputMicro",
            self.price_output_micro != other.price_output_micro,
        );
        check(
            "prices.cacheReadMicro",
            self.price_cache_read_micro != other.price_cache_read_micro,
        );
        check(
            "prices.cacheWriteMicro",
            self.price_cache_write_micro != other.price_cache_write_micro,
        );
        check(
            "prices.cacheWriteLongMicro",
            self.price_cache_write_long_micro != other.price_cache_write_long_micro,
        );
        check("unitPrices", self.unit_prices != other.unit_prices);
        check("enabled", self.enabled != other.enabled);
        changed
    }
}

/// True for `[a-z0-9][a-z0-9._-]{0,63}`.
pub fn valid_model_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 64
        && (bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit())
        && bytes[1..].iter().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-')
        })
}

/// The reasons an operator row is refused (MR-R11), each naming the field. Cross-record rules
/// (a name owned by another record, the record cap) are checked by the store.
/// `scripted_mocks` is true on a node that runs scripted mocks.
pub fn validate_row(row: &ModelRow, scripted_mocks: bool) -> Result<(), OrchestratorError> {
    let refuse = |msg: String| Err(OrchestratorError::InvalidContract(msg));
    if !valid_model_id(&row.id) {
        return refuse(format!(
            "model id '{}' is invalid: use a-z, 0-9, '.', '_' or '-', starting with a letter or \
             digit, at most 64 characters",
            row.id
        ));
    }
    if row.provider == MOCK_PROVIDER {
        if !scripted_mocks {
            return refuse(
                "provider 'mock' is available only on a node started with VAMD_E2E_MOCK_SCRIPTS"
                    .into(),
            );
        }
    } else if !OPERATOR_PROVIDERS.contains(&row.provider.as_str()) {
        return refuse(format!(
            "provider '{}' is not supported: use anthropic, openai, openrouter or vercel",
            row.provider
        ));
    }
    if row.model_name.trim().is_empty() {
        return refuse("modelName must not be empty".into());
    }
    require_scripted_mode_for_model(&row.model_name, scripted_mocks)?;
    if row.model_name.chars().count() > MAX_TEXT_LEN {
        return refuse(format!(
            "modelName must be at most {MAX_TEXT_LEN} characters"
        ));
    }
    if row.display_name.chars().count() > MAX_TEXT_LEN {
        return refuse(format!(
            "displayName must be at most {MAX_TEXT_LEN} characters"
        ));
    }
    for modality in &row.input_modalities {
        if modality == "embedding" {
            return refuse("inputModalities must not list embedding: a model reads text, image, audio or video".into());
        }
        if !INPUT_MODALITIES.contains(&modality.as_str()) {
            return refuse(format!(
                "inputModalities has unknown modality '{modality}': use text, image, audio or video"
            ));
        }
    }
    if row.output_modalities.is_empty() {
        return refuse("outputModalities must not be empty".into());
    }
    for modality in &row.output_modalities {
        if !OUTPUT_MODALITIES.contains(&modality.as_str()) {
            return refuse(format!(
                "outputModalities has unknown modality '{modality}': use text, image, audio, \
                 video or embedding"
            ));
        }
    }
    for (name, value) in [
        ("inputMicro", row.price_input_micro),
        ("outputMicro", row.price_output_micro),
        ("cacheReadMicro", row.price_cache_read_micro),
        ("cacheWriteMicro", row.price_cache_write_micro),
        ("cacheWriteLongMicro", row.price_cache_write_long_micro),
    ] {
        if !(0..=MAX_PRICE_MICRO).contains(&value) {
            return refuse(format!(
                "price {name} must be between 0 and {MAX_PRICE_MICRO} micro-USD per million tokens"
            ));
        }
    }
    for (index, price) in row.unit_prices.iter().enumerate() {
        if price.unit != UNIT_AUDIO_MINUTE {
            return refuse(format!(
                "unitPrices has unknown unit '{}': use {UNIT_AUDIO_MINUTE}",
                price.unit
            ));
        }
        if !(1..=MAX_PRICE_MICRO).contains(&price.micro) {
            return refuse(format!(
                "unitPrices micro for {UNIT_AUDIO_MINUTE} must be between 1 and {MAX_PRICE_MICRO} \
                 micro-USD per minute"
            ));
        }
        if row.unit_prices[..index]
            .iter()
            .any(|p| p.unit == price.unit)
        {
            return refuse(format!("unitPrices names {} twice", price.unit));
        }
    }
    if row.context_window < 0 {
        return refuse("contextWindow must not be negative".into());
    }
    if row.makes_embedding() {
        if row.embedding_dimensions <= 0 {
            return refuse(
                "embeddingDimensions must be above 0 for a model that makes embedding".into(),
            );
        }
    } else if row.embedding_dimensions != 0 {
        return refuse(
            "embeddingDimensions must be 0 for a model that does not make embedding".into(),
        );
    }
    Ok(())
}

impl ModelRow {
    fn makes_embedding(&self) -> bool {
        self.makes("embedding")
    }
}

/// The effective list of `rows` (MR-R3): per id the operator row when it validates, else the
/// built-in row. An invalid operator row is skipped with a warning. When two effective records
/// share a `modelName`, the operator's one stays and the other is skipped with a warning. Sorted
/// by id.
pub fn effective_rows(rows: Vec<ModelRow>) -> Vec<ModelRow> {
    let mut by_id: BTreeMap<String, (Option<ModelRow>, Option<ModelRow>)> = BTreeMap::new();
    for row in rows {
        let slot = by_id.entry(row.id.clone()).or_default();
        if row.source == SOURCE_OPERATOR {
            slot.1 = Some(row);
        } else {
            slot.0 = Some(row);
        }
    }
    let mut chosen: Vec<ModelRow> = Vec::new();
    for (id, (builtin, operator)) in by_id {
        // Mock rows are judged as on a scripted node: the node's mode is checked when the
        // record is written and again when a run names the model.
        let operator = operator.filter(|row| match validate_row(row, true) {
            Ok(()) => true,
            Err(error) => {
                tracing::warn!(model_id = %id, %error, "skipping an invalid operator model record");
                false
            }
        });
        if let Some(row) = operator.or(builtin) {
            chosen.push(row);
        }
    }
    // One effective record per modelName; operator rows first, then by id.
    chosen.sort_by(|a, b| {
        (a.source != SOURCE_OPERATOR, &a.id).cmp(&(b.source != SOURCE_OPERATOR, &b.id))
    });
    let mut seen: HashSet<String> = HashSet::new();
    let mut effective: Vec<ModelRow> = Vec::new();
    for row in chosen {
        if seen.insert(row.model_name.clone()) {
            effective.push(row);
        } else {
            tracing::warn!(
                model_id = %row.id,
                model_name = %row.model_name,
                "skipping a model record whose modelName belongs to another record"
            );
        }
    }
    effective.sort_by(|a, b| a.id.cmp(&b.id));
    effective
}

/// The endpoint and secret name of a provider's built-in entry (operator rows never choose
/// their own).
fn provider_defaults(provider: &str) -> Option<(String, String)> {
    ModelCatalog::new()
        .entries()
        .filter(|e| e.provider == provider)
        .min_by(|a, b| a.model_name.cmp(&b.model_name))
        .map(|e| (e.endpoint.clone(), e.secret_ref.clone()))
}

const COLUMNS: &str = "id, source, provider, model_name, display_name, endpoint, secret_ref, \
    price_input_micro, price_output_micro, price_cache_read_micro, price_cache_write_micro, \
    context_window, embedding_dimensions, supports_tools, supports_structured_output, enabled, \
    input_modalities, output_modalities, price_cache_write_long_micro, unit_prices";

fn row_from_sql(row: &rusqlite::Row<'_>) -> rusqlite::Result<ModelRow> {
    let modalities = |idx: usize| -> rusqlite::Result<Vec<String>> {
        let json: String = row.get(idx)?;
        Ok(serde_json::from_str(&json).unwrap_or_default())
    };
    Ok(ModelRow {
        id: row.get(0)?,
        source: row.get(1)?,
        provider: row.get(2)?,
        model_name: row.get(3)?,
        display_name: row.get(4)?,
        endpoint: row.get(5)?,
        secret_ref: row.get(6)?,
        price_input_micro: row.get(7)?,
        price_output_micro: row.get(8)?,
        price_cache_read_micro: row.get(9)?,
        price_cache_write_micro: row.get(10)?,
        context_window: row.get(11)?,
        embedding_dimensions: row.get(12)?,
        supports_tools: row.get::<_, i64>(13)? != 0,
        supports_structured_output: row.get::<_, i64>(14)? != 0,
        enabled: row.get::<_, i64>(15)? != 0,
        input_modalities: modalities(16)?,
        output_modalities: modalities(17)?,
        price_cache_write_long_micro: row.get(18)?,
        unit_prices: serde_json::from_str(&row.get::<_, String>(19)?).unwrap_or_default(),
    })
}

fn read_all_rows(connection: &Connection) -> Result<Vec<ModelRow>, OrchestratorError> {
    let mut statement = connection.prepare(&format!("SELECT {COLUMNS} FROM models"))?;
    let rows = statement
        .query_map([], row_from_sql)?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

fn unix_now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Who is writing a row: the seed leaves the prices of an existing row as they are.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Writer {
    Seed,
    Operator,
}

fn write_row(
    connection: &Connection,
    row: &ModelRow,
    updated_by: &str,
    writer: Writer,
) -> Result<(), OrchestratorError> {
    let prices = match writer {
        Writer::Seed => "",
        Writer::Operator => {
            "price_input_micro = excluded.price_input_micro,
             price_output_micro = excluded.price_output_micro,
             price_cache_read_micro = excluded.price_cache_read_micro,
             price_cache_write_micro = excluded.price_cache_write_micro,
             price_cache_write_long_micro = excluded.price_cache_write_long_micro,
             unit_prices = excluded.unit_prices,"
        }
    };
    connection.execute(
        &format!(
            "INSERT INTO models ({COLUMNS}, updated_at, updated_by)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22)
             ON CONFLICT(id, source) DO UPDATE SET
                provider = excluded.provider, model_name = excluded.model_name,
                display_name = excluded.display_name, endpoint = excluded.endpoint,
                secret_ref = excluded.secret_ref, {prices}
                context_window = excluded.context_window,
                embedding_dimensions = excluded.embedding_dimensions,
                supports_tools = excluded.supports_tools,
                supports_structured_output = excluded.supports_structured_output,
                enabled = excluded.enabled,
                input_modalities = excluded.input_modalities,
                output_modalities = excluded.output_modalities,
                updated_at = excluded.updated_at, updated_by = excluded.updated_by"
        ),
        params![
            row.id,
            row.source,
            row.provider,
            row.model_name,
            row.display_name,
            row.endpoint,
            row.secret_ref,
            row.price_input_micro,
            row.price_output_micro,
            row.price_cache_read_micro,
            row.price_cache_write_micro,
            row.context_window,
            row.embedding_dimensions,
            row.supports_tools as i64,
            row.supports_structured_output as i64,
            row.enabled as i64,
            serde_json::to_string(&row.input_modalities).unwrap_or_else(|_| "[]".into()),
            serde_json::to_string(&row.output_modalities).unwrap_or_else(|_| "[]".into()),
            row.price_cache_write_long_micro,
            serde_json::to_string(&row.unit_prices).unwrap_or_else(|_| "[]".into()),
            unix_now_secs(),
            updated_by,
        ],
    )?;
    Ok(())
}

/// What a DELETE did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeleteOutcome {
    /// An operator-only record is gone.
    Removed,
    /// An override is gone; the built-in record is in effect again.
    Restored(Box<ModelRow>),
}

impl SqliteWorkflowStore {
    /// Creates the `models` table, seeds it from the built-in list and builds the shared list.
    /// Runs on every start.
    pub fn initialize_models(&self) -> Result<(), OrchestratorError> {
        {
            let connection = self
                .connection
                .lock()
                .map_err(|_| OrchestratorError::StorageUnavailable)?;
            connection.execute_batch(
                "
                CREATE TABLE IF NOT EXISTS models (
                    id TEXT NOT NULL,
                    source TEXT NOT NULL CHECK (source IN ('builtin', 'operator')),
                    provider TEXT NOT NULL,
                    model_name TEXT NOT NULL,
                    display_name TEXT NOT NULL,
                    endpoint TEXT NOT NULL,
                    secret_ref TEXT NOT NULL,
                    price_input_micro INTEGER NOT NULL DEFAULT 0,
                    price_output_micro INTEGER NOT NULL DEFAULT 0,
                    price_cache_read_micro INTEGER NOT NULL DEFAULT 0,
                    price_cache_write_micro INTEGER NOT NULL DEFAULT 0,
                    context_window INTEGER NOT NULL DEFAULT 0,
                    embedding_dimensions INTEGER NOT NULL DEFAULT 0,
                    supports_tools INTEGER NOT NULL DEFAULT 0,
                    supports_structured_output INTEGER NOT NULL DEFAULT 0,
                    enabled INTEGER NOT NULL DEFAULT 1,
                    input_modalities TEXT NOT NULL DEFAULT '[\"text\"]',
                    output_modalities TEXT NOT NULL DEFAULT '[\"text\"]',
                    updated_at INTEGER NOT NULL,
                    updated_by TEXT NOT NULL,
                    PRIMARY KEY (id, source)
                );
                ",
            )?;
            add_column_if_missing(
                &connection,
                "models",
                "price_cache_write_long_micro",
                "INTEGER NOT NULL DEFAULT 0",
            )?;
            add_column_if_missing(
                &connection,
                "models",
                "unit_prices",
                "TEXT NOT NULL DEFAULT '[]'",
            )?;
        }
        self.seed_builtin_models()
    }

    /// Writes every built-in catalog entry as a `builtin` row in one transaction (insert or
    /// refresh, never touching the prices of a row that exists) and drops built-in rows the list
    /// no longer has. Operator rows are neither read nor changed. Then rebuilds the shared list.
    pub fn seed_builtin_models(&self) -> Result<(), OrchestratorError> {
        let mut connection = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        let seed: Vec<ModelRow> = ModelCatalog::new()
            .entries()
            .map(ModelRow::from_builtin)
            .collect();
        let transaction = connection.transaction()?;
        for row in &seed {
            write_row(&transaction, row, SEED_UPDATED_BY, Writer::Seed)?;
        }
        let keep: HashSet<&str> = seed.iter().map(|r| r.id.as_str()).collect();
        let stale: Vec<String> = {
            let mut statement =
                transaction.prepare("SELECT id FROM models WHERE source = 'builtin'")?;
            let ids = statement
                .query_map([], |row| row.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?;
            ids.into_iter()
                .filter(|id| !keep.contains(id.as_str()))
                .collect()
        };
        for id in stale {
            transaction.execute(
                "DELETE FROM models WHERE source = 'builtin' AND id = ?1",
                params![id],
            )?;
        }
        transaction.commit()?;
        self.rebuild_model_catalog_locked(&connection)
    }

    /// Every effective record, sorted by id (MR-R3).
    pub fn effective_models(&self) -> Result<Vec<ModelRow>, OrchestratorError> {
        let connection = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        Ok(effective_rows(read_all_rows(&connection)?))
    }

    /// The effective record with this id, if any.
    pub fn effective_model(&self, id: &str) -> Result<Option<ModelRow>, OrchestratorError> {
        Ok(self.effective_models()?.into_iter().find(|r| r.id == id))
    }

    /// The effective record whose `modelName` is `model_name`, if any.
    pub fn effective_model_by_name(
        &self,
        model_name: &str,
    ) -> Result<Option<ModelRow>, OrchestratorError> {
        Ok(self
            .effective_models()?
            .into_iter()
            .find(|r| r.model_name == model_name))
    }

    /// vamd's one shared model list (MR-R5). A cheap snapshot: a caller that keeps the `Arc`
    /// keeps the list as it was (MR-R6).
    pub fn model_catalog(&self) -> Arc<ModelCatalog> {
        self.model_catalog
            .read()
            .map(|guard| guard.clone())
            .unwrap_or_else(|poisoned| poisoned.into_inner().clone())
    }

    /// Rebuilds the shared list from the table. The connection stays locked by the caller, so
    /// two writers cannot swap their lists out of order.
    fn rebuild_model_catalog_locked(
        &self,
        connection: &Connection,
    ) -> Result<(), OrchestratorError> {
        let rows = effective_rows(read_all_rows(connection)?);
        let records: Vec<(String, ModelCatalogEntry)> =
            rows.iter().map(|r| (r.id.clone(), r.to_entry())).collect();
        let catalog = Arc::new(ModelCatalog::from_records(records));
        match self.model_catalog.write() {
            Ok(mut guard) => *guard = catalog,
            Err(poisoned) => *poisoned.into_inner() = catalog,
        }
        Ok(())
    }

    /// Saves an operator record (MR-R11, R12, R13): validates it, refuses a `modelName` owned
    /// by another effective record or a node past 500 records, writes it and rebuilds the
    /// shared list. `row` carries the fields; id comes from `row.id`, source, endpoint and
    /// secret name are set here. Writes an audit event naming `operator`, the id and the
    /// changed fields (MR-R15). Returns the record now in effect.
    pub fn put_operator_model(
        &self,
        operator: &str,
        mut row: ModelRow,
        scripted_mocks: bool,
    ) -> Result<ModelRow, OrchestratorError> {
        row.source = SOURCE_OPERATOR.to_string();
        validate_row(&row, scripted_mocks)?;
        let (endpoint, secret_ref) = provider_defaults(&row.provider).ok_or_else(|| {
            OrchestratorError::InvalidContract(format!(
                "provider '{}' has no built-in endpoint",
                row.provider
            ))
        })?;
        row.endpoint = endpoint;
        row.secret_ref = secret_ref;
        dedupe_modalities(&mut row.input_modalities);
        dedupe_modalities(&mut row.output_modalities);

        let (previous, saved) = {
            let connection = self
                .connection
                .lock()
                .map_err(|_| OrchestratorError::StorageUnavailable)?;
            let effective = effective_rows(read_all_rows(&connection)?);
            if let Some(other) = effective
                .iter()
                .find(|r| r.id != row.id && r.model_name == row.model_name)
            {
                return Err(OrchestratorError::InvalidContract(format!(
                    "modelName '{}' already belongs to model '{}'",
                    row.model_name, other.id
                )));
            }
            let held: HashSet<&str> = effective
                .iter()
                .map(|r| r.id.as_str())
                .chain([row.id.as_str()])
                .collect();
            if held.len() > MAX_RECORDS {
                return Err(OrchestratorError::InvalidContract(format!(
                    "a node holds at most {MAX_RECORDS} model records"
                )));
            }
            let previous = effective.into_iter().find(|r| r.id == row.id);
            write_row(&connection, &row, operator, Writer::Operator)?;
            self.rebuild_model_catalog_locked(&connection)?;
            (previous, row)
        };

        let (created, changed) = match &previous {
            Some(prev) => (false, saved.changed_fields(prev)),
            None => (true, Vec::new()),
        };
        let payload = serde_json::json!({
            "action": "put",
            "id": saved.id,
            "source": SOURCE_OPERATOR,
            "created": created,
            "overrides": previous.as_ref().is_some_and(|p| p.source == SOURCE_BUILTIN),
            "changedFields": changed,
        });
        self.record_identity_audit_event(
            operator,
            "vam.v1.model.put",
            payload.to_string().as_bytes(),
        )?;
        Ok(saved)
    }

    /// Removes an operator record (MR-R16, R17). An operator-only id is gone; an override
    /// leaves the built-in record in effect. A built-in id alone is a conflict (disable it
    /// instead); an unknown id is not found. Nothing changes on an error.
    pub fn delete_operator_model(
        &self,
        operator: &str,
        id: &str,
    ) -> Result<DeleteOutcome, OrchestratorError> {
        let outcome = {
            let connection = self
                .connection
                .lock()
                .map_err(|_| OrchestratorError::StorageUnavailable)?;
            let rows: Vec<ModelRow> = read_all_rows(&connection)?
                .into_iter()
                .filter(|r| r.id == id)
                .collect();
            let builtin = rows.iter().find(|r| r.source == SOURCE_BUILTIN).cloned();
            let has_operator = rows.iter().any(|r| r.source == SOURCE_OPERATOR);
            match (has_operator, builtin) {
                (false, Some(_)) => {
                    return Err(OrchestratorError::Conflict(format!(
                        "model '{id}' is built in and can't be removed: disable it instead \
                         (PUT with enabled false)"
                    )));
                }
                (false, None) => {
                    return Err(OrchestratorError::NotFound(format!(
                        "model '{id}' not found"
                    )));
                }
                (true, builtin) => {
                    connection.execute(
                        "DELETE FROM models WHERE source = 'operator' AND id = ?1",
                        params![id],
                    )?;
                    self.rebuild_model_catalog_locked(&connection)?;
                    match builtin {
                        Some(row) => DeleteOutcome::Restored(Box::new(row)),
                        None => DeleteOutcome::Removed,
                    }
                }
            }
        };
        let payload = serde_json::json!({
            "action": "delete",
            "id": id,
            "source": SOURCE_OPERATOR,
            "restoredBuiltin": matches!(outcome, DeleteOutcome::Restored(_)),
        });
        self.record_identity_audit_event(
            operator,
            "vam.v1.model.deleted",
            payload.to_string().as_bytes(),
        )?;
        Ok(outcome)
    }
}

fn dedupe_modalities(list: &mut Vec<String>) {
    let mut seen = HashMap::new();
    list.retain(|m| seen.insert(m.clone(), ()).is_none());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> SqliteWorkflowStore {
        SqliteWorkflowStore::in_memory().unwrap()
    }

    #[test]
    fn to_entry_maps_image_input_and_the_builtin_claude_entries_read_images() {
        let mut row = operator_row("team-haiku", "team-haiku");
        assert!(!row.to_entry().input_image);
        row.input_modalities.push("image".into());
        assert!(row.to_entry().input_image);
        let s = store();
        s.initialize_models().unwrap();
        let catalog = s.model_catalog();
        for claude in [
            "claude-sonnet-5-5",
            "claude-haiku-5-5",
            "claude-3-5-sonnet-latest",
        ] {
            assert!(catalog.get(claude).unwrap().input_image, "{claude}");
        }
        assert!(!catalog.get("mock-model").unwrap().input_image);
        assert!(!catalog.get("gpt-4o").unwrap().input_image);
    }

    fn operator_row(id: &str, model_name: &str) -> ModelRow {
        ModelRow {
            id: id.into(),
            source: SOURCE_OPERATOR.into(),
            provider: "anthropic".into(),
            model_name: model_name.into(),
            display_name: "Team Haiku".into(),
            endpoint: String::new(),
            secret_ref: String::new(),
            price_input_micro: 800_000,
            price_output_micro: 4_000_000,
            price_cache_read_micro: 80_000,
            price_cache_write_micro: 1_000_000,
            price_cache_write_long_micro: 1_600_000,
            context_window: 200_000,
            embedding_dimensions: 0,
            supports_tools: true,
            supports_structured_output: true,
            enabled: true,
            input_modalities: vec!["text".into()],
            output_modalities: vec!["text".into()],
            unit_prices: Vec::new(),
        }
    }

    fn rows(store: &SqliteWorkflowStore) -> Vec<ModelRow> {
        let connection = store.connection.lock().unwrap();
        read_all_rows(&connection).unwrap()
    }

    fn prices(row: &ModelRow) -> [i64; 5] {
        [
            row.price_input_micro,
            row.price_output_micro,
            row.price_cache_read_micro,
            row.price_cache_write_micro,
            row.price_cache_write_long_micro,
        ]
    }

    fn builtin_row(store: &SqliteWorkflowStore, id: &str) -> ModelRow {
        rows(store)
            .into_iter()
            .find(|r| r.id == id && r.source == SOURCE_BUILTIN)
            .unwrap()
    }

    #[test]
    fn a_restart_keeps_the_prices_in_the_database() {
        let store = store();
        let builtin = ModelCatalog::new().entries().count();
        assert_eq!(
            rows(&store)
                .iter()
                .filter(|r| r.source == SOURCE_BUILTIN)
                .count(),
            builtin
        );
        store
            .put_operator_model("operator", operator_row("team-haiku", "team-haiku"), false)
            .unwrap();
        let mut over = operator_row("gpt-4o", "gpt-4o");
        over.provider = "openai".into();
        over.price_input_micro = 424_242;
        store.put_operator_model("operator", over, false).unwrap();
        // A built-in row an earlier version priced, with a stale field beside the prices.
        {
            let connection = store.connection.lock().unwrap();
            connection
                .execute(
                    "UPDATE models SET price_input_micro = 1, price_output_micro = 2, \
                     price_cache_read_micro = 3, price_cache_write_micro = 4, \
                     price_cache_write_long_micro = 5, context_window = 1 \
                     WHERE source = 'builtin' AND id = 'gpt-4o'",
                    [],
                )
                .unwrap();
        }
        let before: Vec<ModelRow> = rows(&store)
            .into_iter()
            .filter(|r| r.source == SOURCE_OPERATOR)
            .collect();
        store.initialize_models().unwrap();
        let seeded = builtin_row(&store, "gpt-4o");
        assert_eq!(prices(&seeded), [1, 2, 3, 4, 5]);
        assert_eq!(seeded.context_window, 128_000);
        let operator_after: Vec<ModelRow> = rows(&store)
            .into_iter()
            .filter(|r| r.source == SOURCE_OPERATOR)
            .collect();
        assert_eq!(operator_after.len(), 2);
        for row in &before {
            assert!(operator_after.contains(row), "{} changed", row.id);
        }
    }

    #[test]
    fn a_fresh_node_starts_unpriced() {
        let store = store();
        let held = rows(&store);
        assert!(!held.is_empty());
        for row in &held {
            assert_eq!(prices(row), [0; 5], "{}", row.id);
        }
        let catalog = store.model_catalog();
        for name in ["claude-sonnet-5-5", "anthropic/claude-haiku-5.5", "gpt-4o"] {
            assert_eq!(catalog.pricing_record_id(name), None, "{name}");
        }
    }

    #[test]
    fn an_own_record_beats_a_built_in_one_with_the_same_name() {
        let store = store();
        // An own record under one id, and a built-in of the same name under another: what a
        // later built-in list can bring.
        store
            .put_operator_model("operator", operator_row("team-x", "team-x"), false)
            .unwrap();
        {
            let connection = store.connection.lock().unwrap();
            let mut later = ModelRow::from_builtin(&ModelCatalogEntry {
                provider: "anthropic".into(),
                model_name: "team-x".into(),
                ..Default::default()
            });
            later.id = "aaa-team-x".into();
            later.price_input_micro = 1;
            write_row(&connection, &later, SEED_UPDATED_BY, Writer::Seed).unwrap();
            store.rebuild_model_catalog_locked(&connection).unwrap();
        }
        let named: Vec<ModelRow> = store
            .effective_models()
            .unwrap()
            .into_iter()
            .filter(|r| r.model_name == "team-x")
            .collect();
        assert_eq!(named.len(), 1);
        assert_eq!(named[0].id, "team-x");
        let catalog = store.model_catalog();
        assert_eq!(
            catalog.pricing_record_id("team-x").as_deref(),
            Some("team-x")
        );
        assert_eq!(catalog.get("team-x").unwrap().price_prompt_micro, 800_000);
        // Saving the hidden built-in id under that name is still refused.
        let error = store
            .put_operator_model("operator", operator_row("aaa-team-x", "team-x"), false)
            .unwrap_err();
        assert!(matches!(error, OrchestratorError::InvalidContract(m) if m.contains("modelName")));
    }

    #[test]
    fn rows_from_before_get_no_long_cache_price() {
        let store = store();
        store
            .put_operator_model("operator", operator_row("team-haiku", "team-haiku"), false)
            .unwrap();
        store
            .connection
            .lock()
            .unwrap()
            .execute(
                "ALTER TABLE models DROP COLUMN price_cache_write_long_micro",
                [],
            )
            .unwrap();
        // The upgrade, and a second start.
        store.initialize_models().unwrap();
        store.initialize_models().unwrap();
        let held = rows(&store);
        assert!(held.iter().all(|r| r.price_cache_write_long_micro == 0));
        let team = store.effective_model("team-haiku").unwrap().unwrap();
        assert_eq!(team.price_input_micro, 800_000);
    }

    fn minute(micro: i64) -> Vec<UnitPrice> {
        vec![UnitPrice {
            unit: UNIT_AUDIO_MINUTE.into(),
            micro,
        }]
    }

    #[test]
    fn rows_from_before_get_no_unit_prices() {
        let store = store();
        store
            .put_operator_model("operator", operator_row("team-haiku", "team-haiku"), false)
            .unwrap();
        store
            .connection
            .lock()
            .unwrap()
            .execute("ALTER TABLE models DROP COLUMN unit_prices", [])
            .unwrap();
        // The upgrade, and a second start.
        store.initialize_models().unwrap();
        store.initialize_models().unwrap();
        assert!(rows(&store).iter().all(|r| r.unit_prices.is_empty()));
        let team = store.effective_model("team-haiku").unwrap().unwrap();
        assert_eq!(team.price_input_micro, 800_000);
    }

    #[test]
    fn a_restart_keeps_unit_prices() {
        let store = store();
        let mut row = operator_row("team-ears", "team-ears");
        row.unit_prices = minute(6_402);
        store.put_operator_model("operator", row, false).unwrap();
        store
            .connection
            .lock()
            .unwrap()
            .execute(
                "UPDATE models SET unit_prices = '[{\"unit\":\"audio_minute\",\"micro\":7}]' \
                 WHERE source = 'builtin' AND id = 'gpt-4o'",
                [],
            )
            .unwrap();
        store.initialize_models().unwrap();
        assert_eq!(builtin_row(&store, "gpt-4o").unit_prices, minute(7));
        let team = store.effective_model("team-ears").unwrap().unwrap();
        assert_eq!(team.unit_price(UNIT_AUDIO_MINUTE), Some(6_402));
    }

    #[test]
    fn left_out_unit_prices_are_cleared_and_audited() {
        let mut row = operator_row("team-ears", "team-ears");
        row.unit_prices = minute(6_402);
        let request: vam_spec::v1::PutNodeModelRequest = crate::api::error::parse_json_body(
            "vam.v1.PutNodeModelRequest",
            r#"{"provider":"anthropic","modelName":"team-ears"}"#,
        )
        .unwrap();
        assert!(request.unit_prices.is_empty());
        let store = store();
        let ledger = Arc::new(vam_telemetry::PartitionedAuditLedger::new());
        store.set_audit_ledger(ledger.clone());
        store
            .put_operator_model("alice", row.clone(), false)
            .unwrap();
        row.unit_prices.clear();
        store.put_operator_model("alice", row, false).unwrap();
        let saved = store.effective_model("team-ears").unwrap().unwrap();
        assert!(saved.unit_prices.is_empty());
        let key = vam_telemetry::tenant::TenantContext::partition_key(
            vam_telemetry::current_tenant_id().as_str(),
            crate::workflow::IDENTITY_AUDIT_PARTITION,
        );
        use sha2::{Digest, Sha256};
        let expected = serde_json::json!({
            "action": "put",
            "id": "team-ears",
            "source": SOURCE_OPERATOR,
            "created": false,
            "overrides": false,
            "changedFields": ["unitPrices"],
        });
        assert_eq!(
            ledger.read_partition(&key)[1].payload_digest,
            format!("{:x}", Sha256::digest(expected.to_string().as_bytes()))
        );
    }

    #[test]
    fn a_bad_unit_price_is_refused_by_name() {
        let refused = |prices: Vec<UnitPrice>| {
            let mut row = operator_row("team-ears", "team-ears");
            row.unit_prices = prices;
            validate_row(&row, false).unwrap_err().to_string()
        };
        let unit = |unit: &str| {
            vec![UnitPrice {
                unit: unit.into(),
                micro: 1,
            }]
        };
        let twice = [minute(1), minute(2)].concat();
        for prices in [
            unit("image"),
            unit(""),
            minute(0),
            minute(-1),
            minute(MAX_PRICE_MICRO + 1),
            twice,
        ] {
            let message = refused(prices.clone());
            assert!(message.contains("unitPrices"), "{prices:?}: {message}");
        }
        for micro in [1, MAX_PRICE_MICRO] {
            let mut row = operator_row("team-ears", "team-ears");
            row.unit_prices = minute(micro);
            validate_row(&row, false).unwrap();
        }
    }

    #[test]
    fn a_left_out_long_cache_price_is_zero() {
        let request: vam_spec::v1::PutNodeModelRequest = crate::api::error::parse_json_body(
            "vam.v1.PutNodeModelRequest",
            r#"{"provider":"anthropic","modelName":"team-haiku","prices":{"inputMicro":1}}"#,
        )
        .unwrap();
        assert_eq!(request.prices.unwrap().cache_write_long_micro, 0);
        // A PUT replaces the record, so the stored long price goes back to 0.
        let store = store();
        let mut row = operator_row("team-haiku", "team-haiku");
        store
            .put_operator_model("operator", row.clone(), false)
            .unwrap();
        row.price_cache_write_long_micro = 0;
        store.put_operator_model("operator", row, false).unwrap();
        let saved = store.effective_model("team-haiku").unwrap().unwrap();
        assert_eq!(saved.price_cache_write_long_micro, 0);
    }

    #[test]
    fn a_long_cache_price_change_is_audited() {
        let store = store();
        let ledger = Arc::new(vam_telemetry::PartitionedAuditLedger::new());
        store.set_audit_ledger(ledger.clone());
        let mut row = operator_row("team-haiku", "team-haiku");
        store
            .put_operator_model("alice", row.clone(), false)
            .unwrap();
        row.price_cache_write_long_micro = 2_000_000;
        store.put_operator_model("alice", row, false).unwrap();
        let key = vam_telemetry::tenant::TenantContext::partition_key(
            vam_telemetry::current_tenant_id().as_str(),
            crate::workflow::IDENTITY_AUDIT_PARTITION,
        );
        let records = ledger.read_partition(&key);
        use sha2::{Digest, Sha256};
        let expected = serde_json::json!({
            "action": "put",
            "id": "team-haiku",
            "source": SOURCE_OPERATOR,
            "created": false,
            "overrides": false,
            "changedFields": ["prices.cacheWriteLongMicro"],
        });
        assert_eq!(
            records[1].payload_digest,
            format!("{:x}", Sha256::digest(expected.to_string().as_bytes()))
        );
    }

    #[test]
    fn builtin_ids_and_fields_follow_the_catalog() {
        let store = store();
        let catalog = ModelCatalog::new();
        for entry in catalog.entries() {
            let id = entry.model_name.replace('/', "--");
            let row = rows(&store)
                .into_iter()
                .find(|r| r.id == id && r.source == SOURCE_BUILTIN)
                .unwrap_or_else(|| panic!("no builtin row {id}"));
            assert_eq!(row.display_name, entry.model_name);
            // The built-in Claude entries read images (read-anything RA-R25).
            let input: Vec<&str> = if entry.input_image {
                vec!["text", "image"]
            } else {
                vec!["text"]
            };
            assert_eq!(row.input_modalities, input);
            assert_eq!(row.output_modalities, vec!["text"]);
            assert_eq!(row.embedding_dimensions, 0);
            assert!(row.enabled);
            assert_eq!(row.context_window, entry.context_window);
            assert_eq!(row.supports_tools, entry.supports_tools);
            assert_eq!(
                row.supports_structured_output,
                entry.supports_structured_output
            );
        }
        assert!(rows(&store).iter().any(|r| r.id == "openai--gpt-4o"));
    }

    #[test]
    fn an_operator_row_wins_and_an_invalid_one_is_skipped() {
        let store = store();
        let mut over = operator_row("claude-haiku-5-5", "claude-haiku-5-5");
        over.price_input_micro = 123_456;
        store.put_operator_model("operator", over, false).unwrap();
        let effective = store.effective_models().unwrap();
        let haiku = effective
            .iter()
            .find(|r| r.id == "claude-haiku-5-5")
            .unwrap();
        assert_eq!(haiku.source, SOURCE_OPERATOR);
        assert_eq!(haiku.price_input_micro, 123_456);
        // Break the operator row behind the API's back: the built-in row is used again.
        {
            let connection = store.connection.lock().unwrap();
            connection
                .execute(
                    "UPDATE models SET provider = 'acme' WHERE source = 'operator'",
                    [],
                )
                .unwrap();
        }
        let effective = store.effective_models().unwrap();
        let haiku = effective
            .iter()
            .find(|r| r.id == "claude-haiku-5-5")
            .unwrap();
        assert_eq!(haiku.source, SOURCE_BUILTIN);
        assert_eq!(haiku.price_input_micro, 0);
    }

    #[test]
    fn put_rebuilds_the_shared_list() {
        let store = store();
        assert!(store.model_catalog().get("team-haiku").is_none());
        store
            .put_operator_model("operator", operator_row("team-haiku", "team-haiku"), false)
            .unwrap();
        let added = store.model_catalog().get("team-haiku").cloned().unwrap();
        assert_eq!(added.price_prompt_micro, 800_000);
        assert_eq!(added.endpoint, "https://api.anthropic.com/v1/messages");
        assert_eq!(added.secret_ref, "anthropic/api-key");
        store
            .delete_operator_model("operator", "team-haiku")
            .unwrap();
        assert!(store.model_catalog().get("team-haiku").is_none());
    }

    #[test]
    fn a_running_session_keeps_its_snapshot() {
        let store = store();
        let snapshot = store.model_catalog();
        let mut over = operator_row("claude-haiku-5-5", "claude-haiku-5-5");
        over.price_input_micro = 123_456;
        store.put_operator_model("operator", over, false).unwrap();
        assert_eq!(
            snapshot.get("claude-haiku-5-5").unwrap().price_prompt_micro,
            0
        );
        assert_eq!(
            store
                .model_catalog()
                .get("claude-haiku-5-5")
                .unwrap()
                .price_prompt_micro,
            123_456
        );
    }

    #[test]
    fn model_changes_are_audited() {
        let store = store();
        let ledger = Arc::new(vam_telemetry::PartitionedAuditLedger::new());
        store.set_audit_ledger(ledger.clone());
        let mut over = operator_row("claude-haiku-5-5", "claude-haiku-5-5");
        over.price_input_micro = 123_456;
        store.put_operator_model("alice", over, false).unwrap();
        store
            .delete_operator_model("alice", "claude-haiku-5-5")
            .unwrap();
        let key = vam_telemetry::tenant::TenantContext::partition_key(
            vam_telemetry::current_tenant_id().as_str(),
            crate::workflow::IDENTITY_AUDIT_PARTITION,
        );
        let records = ledger.read_partition(&key);
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].event_type, "vam.v1.model.put");
        assert_eq!(records[0].user_id.as_deref(), Some("alice"));
        use sha2::{Digest, Sha256};
        let digest = |value: &serde_json::Value| {
            format!("{:x}", Sha256::digest(value.to_string().as_bytes()))
        };
        let builtin = rows(&store)
            .into_iter()
            .find(|r| r.id == "claude-haiku-5-5" && r.source == SOURCE_BUILTIN)
            .unwrap();
        let mut saved = operator_row("claude-haiku-5-5", "claude-haiku-5-5");
        saved.price_input_micro = 123_456;
        let expected_put = serde_json::json!({
            "action": "put",
            "id": "claude-haiku-5-5",
            "source": SOURCE_OPERATOR,
            "created": false,
            "overrides": true,
            "changedFields": saved.changed_fields(&builtin),
        });
        assert!(saved
            .changed_fields(&builtin)
            .contains(&"prices.inputMicro"));
        assert_eq!(records[0].payload_digest, digest(&expected_put));
        assert_eq!(records[1].event_type, "vam.v1.model.deleted");
        let expected_delete = serde_json::json!({
            "action": "delete",
            "id": "claude-haiku-5-5",
            "source": SOURCE_OPERATOR,
            "restoredBuiltin": true,
        });
        assert_eq!(records[1].payload_digest, digest(&expected_delete));
    }

    #[test]
    fn a_bad_record_is_refused_and_nothing_is_saved() {
        let store = store();
        let before = rows(&store).len();
        let mut bad_provider = operator_row("acme-model", "acme-model");
        bad_provider.provider = "acme".into();
        let mut negative = operator_row("neg", "neg");
        negative.price_input_micro = -1;
        let mut long_price = operator_row("long-price", "long-price");
        long_price.price_cache_write_long_micro = MAX_PRICE_MICRO + 1;
        let mut huge = operator_row("huge", "huge");
        huge.price_output_micro = MAX_PRICE_MICRO + 1;
        let mut embedding = operator_row("emb", "emb");
        embedding.output_modalities = vec!["embedding".into()];
        let mut embedding_input = operator_row("emb-in", "emb-in");
        embedding_input.input_modalities = vec!["embedding".into()];
        let mut dims_on_text = operator_row("dims", "dims");
        dims_on_text.embedding_dimensions = 3;
        let mut no_output = operator_row("no-out", "no-out");
        no_output.output_modalities.clear();
        let empty_name = operator_row("empty", "  ");
        let long_name = operator_row("long", &"x".repeat(MAX_TEXT_LEN + 1));
        let clash = operator_row("clash", "gpt-4o");
        let bad_id = operator_row("Bad Id", "bad-id");
        let mock = {
            let mut row = operator_row("mock-two", "mock-two");
            row.provider = "mock".into();
            row
        };
        for (row, needle) in [
            (bad_provider, "provider"),
            (negative, "price"),
            (huge, "price"),
            (long_price, "cacheWriteLongMicro"),
            (embedding, "embeddingDimensions"),
            (embedding_input, "inputModalities"),
            (dims_on_text, "embeddingDimensions"),
            (no_output, "outputModalities"),
            (empty_name, "modelName"),
            (long_name, "modelName"),
            (clash, "modelName"),
            (bad_id, "id"),
            (mock, "mock"),
        ] {
            let id = row.id.clone();
            let error = store
                .put_operator_model("operator", row, false)
                .unwrap_err();
            assert!(
                matches!(&error, OrchestratorError::InvalidContract(m) if m.contains(needle)),
                "{id}: {error}"
            );
        }
        assert_eq!(rows(&store).len(), before);
    }

    #[test]
    fn the_record_cap_is_enforced() {
        let store = store();
        let held = store.effective_models().unwrap().len();
        for n in 0..(MAX_RECORDS - held) {
            let id = format!("m{n}");
            store
                .put_operator_model("operator", operator_row(&id, &id), false)
                .unwrap();
        }
        let error = store
            .put_operator_model("operator", operator_row("one-more", "one-more"), false)
            .unwrap_err();
        assert!(matches!(error, OrchestratorError::InvalidContract(m) if m.contains("500")));
        // Changing a record already held is still fine at the cap.
        store
            .put_operator_model("operator", operator_row("m0", "m0"), false)
            .unwrap();
    }

    #[test]
    fn delete_answers_by_what_the_id_is() {
        let store = store();
        assert_eq!(
            store
                .delete_operator_model("operator", "team-haiku")
                .unwrap_err()
                .to_string(),
            "not found: model 'team-haiku' not found"
        );
        let error = store
            .delete_operator_model("operator", "gpt-4o")
            .unwrap_err();
        assert!(matches!(error, OrchestratorError::Conflict(m) if m.contains("disable")));
        store
            .put_operator_model("operator", operator_row("team-haiku", "team-haiku"), false)
            .unwrap();
        assert_eq!(
            store
                .delete_operator_model("operator", "team-haiku")
                .unwrap(),
            DeleteOutcome::Removed
        );
        let mut over = operator_row("gpt-4o", "gpt-4o");
        over.provider = "openai".into();
        over.price_input_micro = 424_242;
        store.put_operator_model("operator", over, false).unwrap();
        match store.delete_operator_model("operator", "gpt-4o").unwrap() {
            DeleteOutcome::Restored(row) => {
                assert_eq!(row.source, SOURCE_BUILTIN);
                assert_eq!(row.price_input_micro, 0);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn mock_rows_need_a_scripted_node() {
        let store = store();
        let mut row = operator_row("mock-model", "mock-model");
        row.provider = "mock".into();
        row.enabled = false;
        assert!(store
            .put_operator_model("operator", row.clone(), false)
            .is_err());
        let saved = store.put_operator_model("operator", row, true).unwrap();
        assert_eq!(saved.endpoint, "http://localhost/mock-infer");
        assert!(
            !store
                .effective_model("mock-model")
                .unwrap()
                .unwrap()
                .enabled
        );
    }

    /// MR-R5: nothing in vam-orchestrator builds its own copy of the model list. Test code and
    /// test files are left out (everything from the first `#[cfg(test)]` of a file on).
    #[test]
    fn no_non_test_code_builds_its_own_model_list() {
        fn visit(dir: &std::path::Path, hits: &mut Vec<String>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    visit(&path, hits);
                    continue;
                }
                let name = path.file_name().unwrap().to_string_lossy().to_string();
                if !name.ends_with(".rs") || name == "tests.rs" || name.ends_with("_tests.rs") {
                    continue;
                }
                let text = std::fs::read_to_string(&path).unwrap();
                let non_test = text.split("#[cfg(test)]").next().unwrap_or("");
                let needle = concat!("ModelCatalog", "::new()");
                for (n, line) in non_test.lines().enumerate() {
                    let code = line.split("//").next().unwrap_or("");
                    if code.contains(needle) {
                        hits.push(format!("{}:{}", path.display(), n + 1));
                    }
                }
            }
        }
        let mut hits = Vec::new();
        visit(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut hits,
        );
        // The models store itself reads the built-in list: it is the seed.
        hits.retain(|h| !h.contains("model_records.rs"));
        assert!(
            hits.is_empty(),
            "use store.model_catalog() instead of building a list: {hits:?}"
        );
    }
}
