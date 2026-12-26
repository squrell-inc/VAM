//! vamd's side of the memory broker's embeddings (M9, MEB-R4, MEB-R5, MEB-R17).
//!
//! Three host conventions live here, each in its own small function so that a "no" from the
//! owner changes one place:
//!
//! 1. the manifest label [`EMBEDDING_MODEL_LABEL`] (`vam.embedding_model: <model record id>`):
//!    [`embedding_model_id`] reads it, [`embedding_record`] checks the record it names;
//! 2. the broker's `usage` output key ([`USAGE_KEY`]): [`take_usage`] removes it from every
//!    `vam.memory` output before anything is checked or shown to the model, [`record_usage`]
//!    writes it through `record_model_usage`, priced only from the record the approved label
//!    names, never from anything the broker reports besides token counts (which are validated
//!    and capped);
//! 3. the provider key, handed to the broker per call in `resolved_secrets` under
//!    [`EMBEDDING_KEY`]: [`embedding_bindings`] withholds it when the record is not usable,
//!    [`resolve_embedding_secrets`] resolves it with the one exception to the least-privilege
//!    rule (a refused optional key skips the key, never fails the call).
//!
//! The key value lives only on the stack of the call that resolves it: it is not stored, not
//! logged and not put in an event, receipt or error here. Callers redact it from broker text
//! with [`redact_key`].

use std::borrow::Cow;
use std::collections::HashMap;

use prost_types::value::Kind;
use prost_types::Struct;
use vam_security::secret_forms::SecretRedactor;
use vam_spec::v1::{CapabilityManifest, ManifestSecretBinding};

use crate::hsp_store::HspBrokerApproval;
use crate::model_records::ModelRow;
use crate::run_facts::{endpoint_host, ModelUsage};
use crate::secrets::SecretsVault;
use crate::workflow::SqliteWorkflowStore;

/// Manifest label naming the model record the broker embeds with (the record id). Part of the
/// operator's approval, like `vam.host_only`. Roshan item 1 (spec OQ2).
pub const EMBEDDING_MODEL_LABEL: &str = "vam.embedding_model";
/// The logical name of the optional provider key binding the broker's manifest declares.
pub const EMBEDDING_KEY: &str = "embedding-api-key";
/// The top-level output key through which the broker reports its embedding requests. Roshan
/// item 2 (spec OQ3).
pub const USAGE_KEY: &str = "usage";
/// The field of one usage entry: `{"input_tokens": n}`.
const USAGE_TOKENS_FIELD: &str = "input_tokens";
/// At most this many entries are read from one call's `usage` (the call's own request plus up
/// to 32 backfill texts, one request each at the most, spec OQ5); the rest are dropped.
pub const MAX_USAGE_ENTRIES: usize = 33;
/// One entry's token count is clamped to this: a request carries at most 33 texts, so a larger
/// number is a broker bug or a lie, and it must not turn into a large bill.
pub const MAX_ENTRY_TOKENS: i64 = 1_000_000;

/// The record id the approved manifest's label names; `None` when the label is absent or
/// blank.
pub fn embedding_model_id(manifest: &CapabilityManifest) -> Option<&str> {
    manifest
        .labels
        .get(EMBEDDING_MODEL_LABEL)
        .map(|id| id.trim())
        .filter(|id| !id.is_empty())
}

/// The record the approved manifest's label names, only when it can serve an embedding call
/// now: it exists in the shared list, is enabled and makes `embedding` (MEB-R5). Any read
/// error is `None` (the key is withheld).
pub fn embedding_record(
    store: &SqliteWorkflowStore,
    manifest: &CapabilityManifest,
) -> Option<ModelRow> {
    let id = embedding_model_id(manifest)?;
    store
        .effective_model(id)
        .ok()
        .flatten()
        .filter(|record| record.enabled && record.makes("embedding"))
}

/// The bindings to resolve for one `vam.memory` export: the ones the export lists in
/// `required_secrets` (least privilege, as for every broker), without the embedding key when
/// [`embedding_record`] is `None` (MEB-R5), so the broker answers by keyword alone.
pub fn embedding_bindings(
    store: &SqliteWorkflowStore,
    approval: &HspBrokerApproval,
    export: &str,
) -> Vec<ManifestSecretBinding> {
    let manifest = &approval.manifest;
    let listed: Vec<&str> = manifest
        .tools
        .iter()
        .filter(|tool| tool.tool_name == export)
        .flat_map(|tool| tool.required_secrets.iter().map(String::as_str))
        .collect();
    let usable = embedding_record(store, manifest).is_some();
    manifest
        .secret_bindings
        .iter()
        .filter(|binding| listed.contains(&binding.logical_name.as_str()))
        .filter(|binding| usable || binding.logical_name != EMBEDDING_KEY)
        .cloned()
        .collect()
}

/// Resolve `bindings` for the memory broker against the caller's vault (MEB-R4): the same
/// rule as every broker, except that a refused optional [`EMBEDDING_KEY`] is left out and the
/// call goes on without it. The returned map is for `InvokeRequest.resolved_secrets` only.
pub fn resolve_embedding_secrets(
    vault: Option<&SecretsVault>,
    caller_user_id: &str,
    bindings: &[ManifestSecretBinding],
    egress_domains: &[String],
) -> Result<HashMap<String, String>, crate::tool_failure::ToolFailure> {
    crate::caller_context::resolve_secrets_skipping_refused(
        vault,
        caller_user_id,
        bindings,
        egress_domains,
        EMBEDDING_KEY,
    )
}

/// `text` with every resolved secret value of this call removed. Applied to anything the
/// broker said before it reaches the model.
pub fn redact_key(secrets: &HashMap<String, String>, text: String) -> String {
    if secrets.is_empty() {
        return text;
    }
    let values: Vec<&str> = secrets.values().map(String::as_str).collect();
    match SecretRedactor::new(&values).redact_str(&text) {
        Cow::Borrowed(_) => text,
        Cow::Owned(redacted) => redacted,
    }
}

/// Remove the top-level `usage` key from a `vam.memory` output and return the token counts it
/// reported (MEB-R17). The key is removed whatever it holds. Only entries that are an object
/// with a non-negative whole-number `input_tokens` are kept, each clamped to
/// [`MAX_ENTRY_TOKENS`]; at most [`MAX_USAGE_ENTRIES`] entries are read.
pub fn take_usage(output: &mut Struct) -> Vec<i64> {
    let Some(value) = output.fields.remove(USAGE_KEY) else {
        return Vec::new();
    };
    let Some(Kind::ListValue(list)) = value.kind else {
        return Vec::new();
    };
    list.values
        .iter()
        .take(MAX_USAGE_ENTRIES)
        .filter_map(entry_tokens)
        .collect()
}

fn entry_tokens(entry: &prost_types::Value) -> Option<i64> {
    let Some(Kind::StructValue(fields)) = &entry.kind else {
        return None;
    };
    let Some(Kind::NumberValue(n)) = fields
        .fields
        .get(USAGE_TOKENS_FIELD)
        .and_then(|v| v.kind.as_ref())
    else {
        return None;
    };
    (n.is_finite() && n.fract() == 0.0 && *n >= 0.0)
        .then(|| (*n).min(MAX_ENTRY_TOKENS as f64) as i64)
}

/// Record one model call for each entry of `tokens` on `run_id` (MEB-R17): prompt tokens n,
/// completion tokens 0, cost `n * price.inputMicro / 1_000_000` rounded down, all from
/// `record` (the record the approved label names, from [`priced_record`]). With no record, or a
/// record with no input and no output price, the
/// entry is recorded unpriced: model id empty, cost 0, the label's id as the model. Nothing is
/// recorded for a call with no run (MR §9 answer 3). A failed write is logged by name only.
pub fn record_usage(
    store: &SqliteWorkflowStore,
    run_id: &str,
    model_id: &str,
    record: Option<&ModelRow>,
    tokens: &[i64],
) {
    if run_id.trim().is_empty() {
        return;
    }
    let host = record
        .map(|r| endpoint_host(&r.endpoint))
        .unwrap_or_default();
    for &n in tokens {
        let n = n.clamp(0, MAX_ENTRY_TOKENS);
        let usage = match record {
            Some(record) => ModelUsage {
                run_id,
                model_id: if unpriced(record) { "" } else { &record.id },
                model: &record.model_name,
                provider: &record.provider,
                endpoint_host: &host,
                prompt_tokens: n,
                completion_tokens: 0,
                cost_micro: if unpriced(record) {
                    0
                } else {
                    cost_micro(n, record.price_input_micro)
                },
                cache_read_tokens: 0,
                cache_write_tokens: 0,
                role: crate::run_facts::ROLE_EMBEDDING,
                review: None,
                cache_reported: false,
            },
            None => ModelUsage {
                run_id,
                model_id: "",
                model: model_id,
                provider: "",
                endpoint_host: "",
                prompt_tokens: n,
                completion_tokens: 0,
                cost_micro: 0,
                cache_read_tokens: 0,
                cache_write_tokens: 0,
                role: crate::run_facts::ROLE_EMBEDDING,
                review: None,
                cache_reported: false,
            },
        };
        if let Err(error) = store.record_model_usage(&usage) {
            tracing::warn!(run_id, %error, "could not record embedding usage");
        }
    }
}

/// No input and no output price (the same rule as for a model call).
fn unpriced(record: &ModelRow) -> bool {
    record.price_input_micro == 0 && record.price_output_micro == 0
}

/// `n * price_input_micro / 1_000_000`, rounded down, never negative, never overflowing.
fn cost_micro(n: i64, price_input_micro: i64) -> i64 {
    let cost = i128::from(n.max(0)) * i128::from(price_input_micro.max(0)) / 1_000_000;
    i64::try_from(cost).unwrap_or(i64::MAX)
}

/// The record that prices embedding usage: the one the approved label names, whether or not it
/// is enabled now (a call that started before it was disabled still happened), but only while
/// it still makes `embedding`. `None` when the label is absent, the record is gone or changed.
pub fn priced_record(
    store: &SqliteWorkflowStore,
    manifest: &CapabilityManifest,
) -> Option<ModelRow> {
    store
        .effective_model(embedding_model_id(manifest)?)
        .ok()
        .flatten()
        .filter(|record| record.makes("embedding"))
}

/// The whole of MEB-R17 for one `vam.memory` output: strip `usage` (always), then record it
/// against the run when the approved manifest carries the label. A manifest with no label has
/// no embedding record to price or name, so a reported `usage` is dropped unrecorded.
pub fn absorb_usage(
    store: &SqliteWorkflowStore,
    manifest: &CapabilityManifest,
    run_id: &str,
    output: &mut Option<Struct>,
) {
    let Some(output) = output.as_mut() else {
        return;
    };
    let tokens = take_usage(output);
    if tokens.is_empty() {
        return;
    }
    let Some(label) = embedding_model_id(manifest) else {
        return;
    };
    let record = priced_record(store, manifest);
    record_usage(store, run_id, label, record.as_ref(), &tokens);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secrets::{SecretKind, SecretScope};
    use std::sync::Arc;
    use vam_spec::v1::ToolExport;

    fn text_value(s: &str) -> prost_types::Value {
        prost_types::Value {
            kind: Some(Kind::StringValue(s.into())),
        }
    }

    fn num(n: f64) -> prost_types::Value {
        prost_types::Value {
            kind: Some(Kind::NumberValue(n)),
        }
    }

    fn entry(tokens: prost_types::Value) -> prost_types::Value {
        prost_types::Value {
            kind: Some(Kind::StructValue(Struct {
                fields: [(USAGE_TOKENS_FIELD.to_string(), tokens)].into(),
            })),
        }
    }

    fn output_with(usage: Vec<prost_types::Value>) -> Struct {
        Struct {
            fields: [
                ("result".to_string(), text_value("saved")),
                (
                    USAGE_KEY.to_string(),
                    prost_types::Value {
                        kind: Some(Kind::ListValue(prost_types::ListValue { values: usage })),
                    },
                ),
            ]
            .into(),
        }
    }

    fn record(id: &str, provider: &str, enabled: bool, price: i64) -> ModelRow {
        ModelRow {
            id: id.into(),
            source: "operator".into(),
            provider: provider.into(),
            model_name: format!("{id}-model"),
            display_name: String::new(),
            endpoint: String::new(),
            secret_ref: String::new(),
            price_input_micro: price,
            price_output_micro: 0,
            price_cache_read_micro: 0,
            price_cache_write_micro: 0,
            price_cache_write_long_micro: 0,
            context_window: 0,
            embedding_dimensions: 1536,
            supports_tools: false,
            supports_structured_output: false,
            enabled,
            input_modalities: vec!["text".into()],
            output_modalities: vec!["embedding".into()],
            unit_prices: Vec::new(),
        }
    }

    fn put(store: &SqliteWorkflowStore, row: ModelRow) {
        store.put_operator_model("op", row, false).unwrap();
    }

    fn manifest(label: Option<&str>) -> CapabilityManifest {
        let export = |name: &str, secrets: &[&str]| ToolExport {
            tool_name: name.into(),
            required_secrets: secrets.iter().map(|s| s.to_string()).collect(),
            ..Default::default()
        };
        CapabilityManifest {
            broker_id: "vam.memory".into(),
            tools: vec![
                export("remember", &[EMBEDDING_KEY, "other"]),
                export("recall", &[EMBEDDING_KEY]),
                export("plain", &[]),
            ],
            secret_bindings: vec![
                ManifestSecretBinding {
                    logical_name: EMBEDDING_KEY.into(),
                    vault_key: "openai/api-key".into(),
                    required: false,
                },
                ManifestSecretBinding {
                    logical_name: "other".into(),
                    vault_key: "other/key".into(),
                    required: false,
                },
                ManifestSecretBinding {
                    logical_name: "unlisted".into(),
                    vault_key: "unlisted/key".into(),
                    required: false,
                },
            ],
            labels: label
                .map(|l| HashMap::from([(EMBEDDING_MODEL_LABEL.to_string(), l.to_string())]))
                .unwrap_or_default(),
            ..Default::default()
        }
    }

    fn approval(label: Option<&str>) -> HspBrokerApproval {
        HspBrokerApproval {
            manifest: manifest(label),
            enabled: true,
        }
    }

    fn names(bindings: &[ManifestSecretBinding]) -> Vec<&str> {
        bindings.iter().map(|b| b.logical_name.as_str()).collect()
    }

    #[test]
    fn the_label_names_the_record_and_only_a_usable_record_counts() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        put(&store, record("emb", "openai", true, 20_000));
        assert_eq!(embedding_model_id(&manifest(Some(" emb "))), Some("emb"));
        assert_eq!(embedding_model_id(&manifest(Some("  "))), None);
        assert_eq!(embedding_model_id(&manifest(None)), None);
        assert_eq!(
            embedding_record(&store, &manifest(Some("emb"))).unwrap().id,
            "emb"
        );
        assert!(embedding_record(&store, &manifest(Some("missing"))).is_none());
        assert!(embedding_record(&store, &manifest(None)).is_none());
        let mut text = record("chat", "openai", true, 0);
        text.output_modalities = vec!["text".into()];
        text.embedding_dimensions = 0;
        put(&store, text);
        assert!(embedding_record(&store, &manifest(Some("chat"))).is_none());
        put(&store, record("emb", "openai", false, 20_000));
        assert!(embedding_record(&store, &manifest(Some("emb"))).is_none());
    }

    #[test]
    fn bindings_are_the_exports_own_and_the_key_needs_a_usable_record() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        put(&store, record("emb", "openai", true, 20_000));
        let with = approval(Some("emb"));
        assert_eq!(
            names(&embedding_bindings(&store, &with, "remember")),
            [EMBEDDING_KEY, "other"]
        );
        assert_eq!(
            names(&embedding_bindings(&store, &with, "recall")),
            [EMBEDDING_KEY]
        );
        assert!(embedding_bindings(&store, &with, "plain").is_empty());
        assert!(embedding_bindings(&store, &with, "nope").is_empty());
        // No label, a missing record and a disabled record each withhold the key only.
        for label in [None, Some("missing")] {
            let a = approval(label);
            assert_eq!(
                names(&embedding_bindings(&store, &a, "remember")),
                ["other"]
            );
            assert!(embedding_bindings(&store, &a, "recall").is_empty());
        }
        put(&store, record("emb", "openai", false, 20_000));
        assert_eq!(
            names(&embedding_bindings(&store, &with, "remember")),
            ["other"]
        );
    }

    #[test]
    fn usage_is_removed_and_only_whole_non_negative_counts_survive() {
        let mut out = output_with(vec![
            entry(num(12.0)),
            entry(num(-1.0)),
            entry(num(1.5)),
            entry(num(f64::NAN)),
            entry(text_value("7")),
            text_value("junk"),
            entry(num(0.0)),
            entry(num(9.0e15)),
        ]);
        let tokens = take_usage(&mut out);
        assert_eq!(tokens, vec![12, 0, MAX_ENTRY_TOKENS]);
        assert!(!out.fields.contains_key(USAGE_KEY));
        assert!(out.fields.contains_key("result"));
        // A `usage` that is not a list is removed too and counts nothing.
        let mut odd = output_with(vec![]);
        odd.fields.insert(USAGE_KEY.into(), text_value("5"));
        assert!(take_usage(&mut odd).is_empty());
        assert!(!odd.fields.contains_key(USAGE_KEY));
        // No usage key: nothing happens.
        let mut none = Struct::default();
        assert!(take_usage(&mut none).is_empty());
    }

    #[test]
    fn usage_entries_are_capped_at_33() {
        let mut out = output_with((0..100).map(|_| entry(num(1.0))).collect());
        assert_eq!(take_usage(&mut out).len(), MAX_USAGE_ENTRIES);
        assert!(!out.fields.contains_key(USAGE_KEY));
    }

    fn rows(
        store: &SqliteWorkflowStore,
        run: &str,
    ) -> Vec<(String, i64, i64, i64, String, String)> {
        let connection = store.connection.lock().unwrap();
        let mut stmt = connection
            .prepare(
                "SELECT model, calls, prompt_tokens, cost_micro, model_id, endpoint_host
                 FROM run_models WHERE run_id = ?1 ORDER BY model",
            )
            .unwrap();
        stmt.query_map([run], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
            ))
        })
        .unwrap()
        .map(Result::unwrap)
        .collect()
    }

    #[test]
    fn each_usage_entry_is_one_priced_call_from_the_labelled_record() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        // 20_000 micro-USD per million tokens.
        put(&store, record("emb", "openai", true, 20_000));
        // Another record the broker might want to be priced by is never consulted.
        put(&store, record("pricey", "openai", true, 9_000_000_000));
        let mut out = Some(output_with(vec![
            entry(num(1500.0)),
            entry(num(0.0)),
            entry(num(49.0)),
        ]));
        absorb_usage(&store, &manifest(Some("emb")), "run-1", &mut out);
        assert!(!out.unwrap().fields.contains_key(USAGE_KEY));
        let got = rows(&store, "run-1");
        // 1500 * 20_000 / 1e6 = 30; 49 * 20_000 / 1e6 = 0.98 rounds down to 0.
        assert_eq!(
            got,
            vec![(
                "emb-model".to_string(),
                3,
                1549,
                30,
                "emb".to_string(),
                "api.openai.com".to_string()
            )]
        );
    }

    #[test]
    fn an_embedding_record_without_a_price_is_unpriced() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        let mut unpriced = record("emb", "openai", true, 0);
        unpriced.price_cache_write_micro = 9;
        put(&store, unpriced);
        let mut out = Some(output_with(vec![entry(num(1500.0))]));
        absorb_usage(&store, &manifest(Some("emb")), "run-1", &mut out);
        assert_eq!(
            rows(&store, "run-1"),
            vec![(
                "emb-model".to_string(),
                1,
                1500,
                0,
                String::new(),
                "api.openai.com".to_string()
            )]
        );
        let today = crate::model_usage::utc_today();
        let report = store
            .model_usage(today, today, crate::model_usage::UsageBy::Model)
            .unwrap();
        assert_eq!(report.unpriced_calls, 1);
    }

    #[test]
    fn a_gone_record_is_recorded_unpriced_and_a_missing_label_records_nothing() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        let mut out = Some(output_with(vec![entry(num(100.0))]));
        absorb_usage(&store, &manifest(Some("gone")), "run-2", &mut out);
        assert!(!out.unwrap().fields.contains_key(USAGE_KEY));
        assert_eq!(
            rows(&store, "run-2"),
            vec![("gone".to_string(), 1, 100, 0, String::new(), String::new())]
        );
        // No label: stripped, not recorded.
        let mut out = Some(output_with(vec![entry(num(100.0))]));
        absorb_usage(&store, &manifest(None), "run-3", &mut out);
        assert!(!out.unwrap().fields.contains_key(USAGE_KEY));
        assert!(rows(&store, "run-3").is_empty());
        // A record that stopped making embeddings is as good as gone.
        let mut text = record("emb", "openai", true, 20_000);
        text.output_modalities = vec!["text".into()];
        text.embedding_dimensions = 0;
        put(&store, text);
        let mut out = Some(output_with(vec![entry(num(100.0))]));
        absorb_usage(&store, &manifest(Some("emb")), "run-4", &mut out);
        assert_eq!(rows(&store, "run-4")[0].3, 0);
        assert_eq!(rows(&store, "run-4")[0].4, "");
    }

    #[test]
    fn embedding_rows_have_their_own_role_and_never_count_toward_the_ceiling() {
        // HH-R74: priced and unpriced embedding usage alike is role `embedding`; the run's
        // ceiling total counts only the other rows.
        let store = SqliteWorkflowStore::in_memory().unwrap();
        put(&store, record("emb", "openai", true, 20_000));
        let mut out = Some(output_with(vec![entry(num(1500.0))]));
        absorb_usage(&store, &manifest(Some("emb")), "run-5", &mut out);
        let mut out = Some(output_with(vec![entry(num(700.0))]));
        absorb_usage(&store, &manifest(Some("gone")), "run-5", &mut out);
        let roles: Vec<String> = {
            let connection = store.connection.lock().unwrap();
            let mut stmt = connection
                .prepare("SELECT role FROM run_models WHERE run_id = 'run-5'")
                .unwrap();
            stmt.query_map([], |r| r.get(0))
                .unwrap()
                .map(Result::unwrap)
                .collect()
        };
        assert_eq!(
            roles,
            vec!["embedding".to_string(), "embedding".to_string()]
        );
        assert_eq!(store.run_ceiling_tokens("run-5").unwrap(), 0);
        store
            .record_model_usage(&ModelUsage {
                run_id: "run-5",
                model_id: "",
                model: "main-model",
                provider: "mock",
                endpoint_host: "",
                prompt_tokens: 900,
                completion_tokens: 100,
                cost_micro: 0,
                cache_read_tokens: 0,
                cache_write_tokens: 0,
                role: "main",
                review: None,
                cache_reported: false,
            })
            .unwrap();
        assert_eq!(store.run_ceiling_tokens("run-5").unwrap(), 1000);
    }

    #[test]
    fn a_call_with_no_run_records_nothing_but_still_strips() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        put(&store, record("emb", "openai", true, 20_000));
        let mut out = Some(output_with(vec![entry(num(100.0))]));
        absorb_usage(&store, &manifest(Some("emb")), "", &mut out);
        assert!(!out.unwrap().fields.contains_key(USAGE_KEY));
        let connection = store.connection.lock().unwrap();
        let n: i64 = connection
            .query_row("SELECT COUNT(*) FROM run_models", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 0);
    }

    #[test]
    fn the_cost_never_overflows_or_goes_negative() {
        assert_eq!(cost_micro(MAX_ENTRY_TOKENS, 10_000_000_000), 10_000_000_000);
        assert_eq!(cost_micro(-5, 1_000_000), 0);
        assert_eq!(cost_micro(5, -1_000_000), 0);
        assert_eq!(cost_micro(1_000_000, 1), 1);
    }

    #[test]
    fn redact_key_removes_the_value_from_broker_text() {
        let secrets =
            HashMap::from([(EMBEDDING_KEY.to_string(), "sk-very-secret-key".to_string())]);
        let out = redact_key(&secrets, "echo sk-very-secret-key done".into());
        assert!(!out.contains("sk-very-secret-key"));
        assert_eq!(
            redact_key(&HashMap::new(), "plain text".into()),
            "plain text"
        );
    }

    fn vault_with(rows: &[(&str, &str, &[&str])]) -> Arc<SecretsVault> {
        let store = Arc::new(SqliteWorkflowStore::in_memory().unwrap());
        let vault = SecretsVault::for_tests(store);
        for (key, value, pinned) in rows {
            let pinned: Vec<String> = pinned.iter().map(|s| s.to_string()).collect();
            vault
                .put_secret_at(
                    key,
                    value,
                    SecretKind::Egress,
                    &pinned,
                    None,
                    SecretScope::Org,
                    "",
                )
                .unwrap();
        }
        vault
    }

    fn key_binding() -> Vec<ManifestSecretBinding> {
        vec![manifest(None).secret_bindings[0].clone()]
    }

    #[test]
    fn the_key_is_resolved_per_call_and_a_refused_one_is_skipped() {
        let hosts = vec!["api.openai.com".to_string()];
        let ok = vault_with(&[("openai/api-key", "sk-live", &[])]);
        let got = resolve_embedding_secrets(Some(ok.as_ref()), "u1", &key_binding(), &hosts);
        assert_eq!(
            got.unwrap().get(EMBEDDING_KEY).map(String::as_str),
            Some("sk-live")
        );
        // Pinned to a host outside the broker's egress: the vault refuses, the call goes on.
        let pinned = vault_with(&[("openai/api-key", "sk-live", &["evil.example.com"])]);
        let got = resolve_embedding_secrets(Some(pinned.as_ref()), "u1", &key_binding(), &hosts);
        assert!(got.unwrap().is_empty());
        // Missing and no vault: also no key, no failure.
        let empty = vault_with(&[]);
        assert!(
            resolve_embedding_secrets(Some(empty.as_ref()), "u1", &key_binding(), &hosts)
                .unwrap()
                .is_empty()
        );
        assert!(
            resolve_embedding_secrets(None, "u1", &key_binding(), &hosts)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn only_the_embedding_key_is_skipped_when_refused() {
        let pinned = vault_with(&[("other/key", "v", &["evil.example.com"])]);
        let other = vec![ManifestSecretBinding {
            logical_name: "other".into(),
            vault_key: "other/key".into(),
            required: false,
        }];
        let err = resolve_embedding_secrets(Some(pinned.as_ref()), "u1", &other, &[]).unwrap_err();
        assert!(err.contains("not permitted for this broker"), "{err}");
        // A required binding of that name is not skipped either.
        let pinned = vault_with(&[("openai/api-key", "v", &["evil.example.com"])]);
        let mut required = key_binding();
        required[0].required = true;
        assert!(resolve_embedding_secrets(Some(pinned.as_ref()), "u1", &required, &[]).is_err());
    }
}
