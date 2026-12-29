//! Episodic ingest, host side (MEI-R3 to MEI-R6, TB-R17 to TB-R22).
//!
//! Steers: when an acknowledgement marks a steer delivered, `inbox::ack_through` reads its text
//! before it is cleared and hands it to [`after_steer`], which runs under the same gates as the
//! prompt (and the steer's owner must be the stamped person), with key
//! `ingest:<run_id>:steer:<seq>`. It runs in a spawned task, off the `PullInbox` reply path.
//!
//! When a run reaches a terminal state and its OnComplete hooks have been dispatched, vamd sends
//! the message the person typed to start it (the run's `prompt` input, without any frame VAM put
//! in front of it: [`crate::own_words`]) to the memory broker's host-only `ingest` export. The broker keeps it as an episode of the person x
//! agent scope. Only a person's own run counts: not a triggered, delegated or report run (`runs.source`
//! not empty), not a shared-App run, and a read that fails is never read as "a person". Every
//! id the broker keys on comes from the host stamp, never from the prompt, a tool result, model
//! text or hook context, and none of this can change the run: it returns `()`, runs after the
//! run's state is final, and logs no text.
//!
//! The call carries the org embedding key like every other `vam.memory` call (MEB-R4, MEB-R5):
//! resolved for this one call from the daemon's vault, withheld when the model record is
//! unusable, never kept; the broker's `usage` is stripped and recorded against the run before the
//! answer is read (MEB-R17). The outcome event still carries no text and no key.

use std::time::Duration;

use prost_types::value::Kind;
use prost_types::Struct;

use crate::memory_tool::MEMORY_BROKER;
use crate::own_words::{own_words, Text};
use crate::workflow::SqliteWorkflowStore;

/// The broker's host-only export vamd calls (MEI-R1); never in a model's catalog (MB-R17).
pub const INGEST_TOOL: &str = "ingest";
/// Dial plus call, together (MEI-R5).
pub const INGEST_TIMEOUT_SECS: u64 = 5;
/// Outbox event after a call: `{broker_id, outcome, source}`, no text and no fact id (MEI-R6).
pub const EVENT_INGESTED: &str = "vam.v1.memory.ingested";
/// `source` on the event: the run's prompt, or a delivered steer (TB-R21).
pub const SOURCE_PROMPT: &str = "prompt";
pub const SOURCE_STEER: &str = "steer";
/// What the broker answers a kept message with: `Ingested f_<ULID>`.
const INGESTED_PREFIX: &str = "Ingested f_";

/// How an `ingest` call ended, as the event names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Ingested,
    Refused,
    Unavailable,
}

impl Outcome {
    fn as_str(self) -> &'static str {
        match self {
            Outcome::Ingested => "ingested",
            Outcome::Refused => "refused",
            Outcome::Unavailable => "unavailable",
        }
    }
}

/// The whole entry point: keep the person's message of a run that just ended. Returns nothing and
/// changes nothing in the run, whatever happens; every check that fails means "call nothing".
/// Called once per run end by `dispatch_on_complete_for_terminal`, which several paths can reach
/// for one run: each call sends the same key (`ingest:<run_id>`), so the broker stores one episode.
pub async fn after_terminal(store: &SqliteWorkflowStore, run_id: &str, session_id: &str) {
    let Some(request) = build_request(store, run_id, session_id) else {
        return;
    };
    send(store, run_id, request, SOURCE_PROMPT).await;
}

/// Keep one delivered steer (TB-R17 to TB-R22). Returns nothing and changes nothing: every check
/// that fails means "call nothing". Called again for the same steer, it sends the same key.
pub async fn after_steer(
    store: &SqliteWorkflowStore,
    run_id: &str,
    session_id: &str,
    steer: &crate::inbox_store::DeliveredSteer,
) {
    let Some(request) = build_steer_request(store, run_id, session_id, steer) else {
        return;
    };
    send(store, run_id, request, SOURCE_STEER).await;
}

/// The call, the outcome and the event, for either source.
async fn send(
    store: &SqliteWorkflowStore,
    run_id: &str,
    mut request: vam_spec::v1::InvokeRequest,
    source: &str,
) {
    let Some(endpoint) = store.get_hsp_broker_endpoint(MEMORY_BROKER).ok().flatten() else {
        return;
    };
    // MEB-R4, MEB-R5: the embedding key for this one call, from the approval the call is
    // admitted under. A refused or missing key means no key, never a failed ingest; a binding
    // that cannot be resolved at all calls nothing, like any other check that fails. The map lives
    // on this stack frame and is dropped with the request.
    let Some(approval) = store
        .get_hsp_broker_approval(MEMORY_BROKER)
        .ok()
        .flatten()
        .filter(|a| a.enabled)
    else {
        return;
    };
    let user_id = request
        .caller_context
        .as_ref()
        .map(|c| c.user_id.clone())
        .unwrap_or_default();
    let bindings = crate::memory_embedding::embedding_bindings(store, &approval, INGEST_TOOL);
    let vault = store.host_vault();
    let Ok(secrets) = crate::memory_embedding::resolve_embedding_secrets(
        vault.as_deref(),
        &user_id,
        &bindings,
        &approval.manifest.egress_domains,
    ) else {
        return;
    };
    request.resolved_secrets = secrets.clone();
    let limit = Duration::from_secs(INGEST_TIMEOUT_SECS);
    let call = async {
        let mut client = crate::hsp::HspClient::connect_with_timeout(endpoint, limit).await?;
        crate::hsp_registry::HspRegistry::new(store)
            .invoke_admitted(MEMORY_BROKER, &mut client, request)
            .await
    };
    let outcome = match tokio::time::timeout(limit, call).await {
        Ok(Ok(mut response)) => {
            // MEB-R17: `usage` is stripped and recorded against this run, priced from the
            // labelled record, before the answer is checked. The answer is read for its prefix
            // only and never leaves this function; the key is cleared from it all the same.
            if let Some(result) = response.result.as_mut() {
                crate::memory_embedding::absorb_usage(
                    store,
                    &approval.manifest,
                    run_id,
                    &mut result.output,
                );
                if let Some(error) = result.error.as_mut() {
                    error.message = crate::memory_embedding::redact_key(
                        &secrets,
                        std::mem::take(&mut error.message),
                    );
                }
            }
            outcome_of(response)
        }
        // Dial, admission, transport and the time limit alike.
        Ok(Err(_)) | Err(_) => Outcome::Unavailable,
    };
    let payload =
        serde_json::json!({"broker_id": MEMORY_BROKER, "outcome": outcome.as_str(), "source": source})
            .to_string();
    // An append error is logged and dropped; the run is already over.
    if store
        .append_outbox_event(run_id, EVENT_INGESTED, &payload)
        .is_err()
    {
        tracing::warn!(run_id, "memory ingest event not recorded");
    }
    tracing::debug!(run_id, outcome = outcome.as_str(), "memory ingest");
}

/// The request to send, or `None` when any condition of MEI-R3 does not hold or any read fails.
/// Nothing here comes from the model, a tool result, a hook or the thread log: the person, the
/// agent and the thread are the host stamp's, the text is the person's own words in the stored
/// `prompt` input, the time is when it was sent: the run's own `created_at`, or for steers that
/// became the run the time of the first of them.
fn build_request(
    store: &SqliteWorkflowStore,
    run_id: &str,
    session_id: &str,
) -> Option<vam_spec::v1::InvokeRequest> {
    let caller = gated_caller(store, run_id, session_id)?;
    // The prompt as the stored RunSpec holds it. Never `run_context::extract_prompt_from_inputs`,
    // whose default text is not something the person said.
    let inputs = crate::api::run_spec_inputs_from_store(store, run_id);
    let text = crate::api::extract_prompt_from_inputs(inputs.as_ref());
    // Without what VAM and the app put around it (TM-R510, ME-R402).
    let text = own_words(store, run_id, Text::Stored, &text)?;
    if text.trim().is_empty() {
        return None;
    }
    // Steers that missed their task became this run when it ended, maybe after their list was
    // deleted, so the time of the run is not theirs (ME-R516).
    let sent = match store.first_joined_steer_at(run_id).ok()? {
        Some(first) => first,
        None => store.run_created_at(run_id).ok().flatten()?,
    };
    let said_at = said_at(sent)?;
    Some(ingest_request(
        run_id,
        session_id,
        caller,
        text,
        &said_at,
        idempotency_key(run_id),
    ))
}

/// The request for one delivered steer, or `None` (TB-R18, TB-R19). The text is the stored
/// row's, without what the app put in front of the typed words (ME-R402).
fn build_steer_request(
    store: &SqliteWorkflowStore,
    run_id: &str,
    session_id: &str,
    steer: &crate::inbox_store::DeliveredSteer,
) -> Option<vam_spec::v1::InvokeRequest> {
    let text = crate::own_words::without_app_front(&steer.text);
    if text.trim().is_empty() {
        return None;
    }
    let caller = gated_caller(store, run_id, session_id)?;
    // Only the run's person speaks for the run.
    if steer.owner_user_id != caller.user_id {
        return None;
    }
    let said_at = said_at(steer.received_at)?;
    Some(ingest_request(
        run_id,
        session_id,
        caller,
        text,
        &said_at,
        steer_idempotency_key(run_id, steer.seq),
    ))
}

/// Every MEI-R3 gate, and the host stamp; `None` when one fails or any read fails. The search of
/// ME-R401 has the same gates (`suggested_memories`).
pub(crate) fn gated_caller(
    store: &SqliteWorkflowStore,
    run_id: &str,
    session_id: &str,
) -> Option<vam_spec::v1::CallerContext> {
    if run_id.trim().is_empty() {
        return None;
    }
    // The broker is registered with an enabled approval.
    crate::hsp_registry::HspRegistry::new(store)
        .require_enabled_approval(MEMORY_BROKER)
        .ok()?;
    // A person started the run. The stamp reads a failed `runs.source` read as "" (a person), so
    // the read is made here, and only a clean "no source" counts (MEI-R3, Open question 3).
    match store.run_source(run_id) {
        Ok(None) => {}
        Ok(Some(source)) if source.is_empty() => {}
        _ => return None,
    }
    // Not a shared-App run; an unreadable App is not "not shared".
    if !matches!(store.run_shared_app_id(run_id), Ok(None)) {
        return None;
    }
    let (spec_json, _, run_agent) = store.get_run_spec_context(run_id).ok()?;
    let spec_json = spec_json.filter(|json| !json.trim().is_empty())?;
    let spec =
        vam_spec::encoding::json_to_proto::<vam_spec::v1::RunSpec>("vam.v1.RunSpec", &spec_json)
            .ok()?;
    // A stamp that fails calls nothing (MS-R6).
    let caller = crate::caller_context::stamp_caller_context(
        store,
        session_id,
        run_id,
        run_agent.as_deref(),
        Some(&spec),
    )
    .ok()?;
    // The stamp and the checks above read the same rows; a disagreement is not ingested, and a
    // person with no id or an agent with no urn has no scope to keep an episode in.
    if !caller.app_id.is_empty()
        || !caller.run_source.is_empty()
        || caller.user_id.trim().is_empty()
        || caller.agent_urn.trim().is_empty()
    {
        return None;
    }
    Some(caller)
}

fn ingest_request(
    run_id: &str,
    session_id: &str,
    caller: vam_spec::v1::CallerContext,
    text: &str,
    said_at: &str,
    idempotency_key: String,
) -> vam_spec::v1::InvokeRequest {
    vam_spec::v1::InvokeRequest {
        session_id: session_id.to_string(),
        run_id: run_id.to_string(),
        tool_name: INGEST_TOOL.to_string(),
        args: Some(ingest_args(text, said_at)),
        context: Some(vam_spec::v1::InvokeContext {
            iteration: 0,
            side_effect: vam_spec::v1::SideEffectClass::MutableLocal as i32,
            timeout_ms: (INGEST_TIMEOUT_SECS * 1000) as i32,
        }),
        trace_context: Some(vam_telemetry::create_trace_context(Some(run_id), None)),
        caller_context: Some(caller),
        idempotency_key,
        ..Default::default()
    }
}

/// The same for every call about one run (MEI-R4, MEI-R12).
fn idempotency_key(run_id: &str) -> String {
    format!("ingest:{run_id}")
}

/// The same for every acknowledgement of one steer (TB-R19, TB-R22).
fn steer_idempotency_key(run_id: &str, seq: i64) -> String {
    format!("ingest:{run_id}:steer:{seq}")
}

/// Unix seconds as RFC 3339 UTC, `YYYY-MM-DDTHH:MM:SSZ`.
fn said_at(created_at: i64) -> Option<String> {
    chrono::DateTime::from_timestamp(created_at, 0)
        .map(|t| t.format("%Y-%m-%dT%H:%M:%SZ").to_string())
}

/// `{text, said_at}` and nothing else.
fn ingest_args(text: &str, said_at: &str) -> Struct {
    let string = |s: &str| prost_types::Value {
        kind: Some(Kind::StringValue(s.to_string())),
    };
    Struct {
        fields: std::collections::BTreeMap::from([
            ("text".to_string(), string(text)),
            ("said_at".to_string(), string(said_at)),
        ]),
    }
}

/// MEI-R6: `ingested` when the answer starts `Ingested f_`, `refused` for a typed `memory_` error,
/// `unavailable` for anything else. The answer's text is read for its prefix only.
fn outcome_of(response: vam_spec::v1::InvokeResponse) -> Outcome {
    let Some(result) = response.result else {
        return Outcome::Unavailable;
    };
    if let Some(error) = result.error {
        return if error.message.starts_with("memory_") {
            Outcome::Refused
        } else {
            Outcome::Unavailable
        };
    }
    let kept = result
        .output
        .as_ref()
        .and_then(|output| output.fields.get("result"))
        .and_then(|value| match &value.kind {
            Some(Kind::StringValue(text)) => Some(text.starts_with(INGESTED_PREFIX)),
            _ => None,
        })
        .unwrap_or(false);
    if kept {
        Outcome::Ingested
    } else {
        Outcome::Unavailable
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::params;
    use std::sync::{Arc, Mutex};
    use vam_spec::v1::{InvokeRequest, InvokeResponse, ToolResult};

    const ASSISTANT: &str = "urn:vam:agent:local.vam.dev/acme/assistant";
    const SESSION: &str = "sess-1";
    const RUN: &str = "run-1";
    const WORDS: &str = "  My sister Mia paints watercolours  ";
    const CREATED: i64 = 1_800_000_000; // 2027-01-15T08:00:00Z

    type Seen = Arc<Mutex<Vec<InvokeRequest>>>;

    fn ok_answer(text: &str) -> Result<InvokeResponse, tonic::Status> {
        let mut output = Struct::default();
        output.fields.insert(
            "result".into(),
            prost_types::Value {
                kind: Some(Kind::StringValue(text.into())),
            },
        );
        Ok(InvokeResponse {
            result: Some(ToolResult {
                output: Some(output),
                error: None,
            }),
            ..Default::default()
        })
    }

    fn err_answer(message: &str) -> Result<InvokeResponse, tonic::Status> {
        Ok(InvokeResponse {
            result: Some(ToolResult {
                output: None,
                error: Some(vam_spec::v1::ErrorStatus {
                    code: 1,
                    message: message.into(),
                    retryable: false,
                    details: vec![],
                }),
            }),
            ..Default::default()
        })
    }

    /// The broker's manifest as W1 ships it: `recall` and `ingest`, both host-only.
    fn approve(store: &SqliteWorkflowStore) {
        let export = |name: &str| vam_spec::v1::ToolExport {
            tool_name: name.into(),
            side_effect: 2,
            ..Default::default()
        };
        let manifest = vam_spec::v1::CapabilityManifest {
            broker_id: MEMORY_BROKER.into(),
            trust_tier: 2,
            tools: vec![export("remember"), export("recall"), export(INGEST_TOOL)],
            labels: std::collections::HashMap::from([(
                "vam.host_only".to_string(),
                "recall,ingest".to_string(),
            )]),
            identity_requirement: Some(vam_spec::v1::IdentityRequirement {
                user_id: true,
                agent: true,
                ..Default::default()
            }),
            ..Default::default()
        };
        store.upsert_hsp_broker_approval(&manifest).unwrap();
    }

    fn spec_json(prompt: Option<&str>) -> String {
        let mut inputs = Struct::default();
        if let Some(prompt) = prompt {
            inputs.fields.insert(
                "prompt".into(),
                prost_types::Value {
                    kind: Some(Kind::StringValue(prompt.into())),
                },
            );
        }
        let spec = vam_spec::v1::RunSpec {
            thread_id: "th_1".into(),
            inputs: Some(inputs),
            ..Default::default()
        };
        vam_spec::encoding::proto_to_json("vam.v1.RunSpec", &spec).unwrap()
    }

    /// A finished run of `ASSISTANT` for `u1`: `source` as given, a prompt, created at `CREATED`.
    fn add_run(store: &SqliteWorkflowStore, run_id: &str, source: Option<&str>, prompt: &str) {
        store
            .connection
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO runs (run_id, state, revision, agent_urn, owner_user_id, source, \
                 spec_json, created_at) VALUES (?1, 'SUCCEEDED', 1, ?2, 'u1', ?3, ?4, ?5)",
                params![run_id, ASSISTANT, source, spec_json(Some(prompt)), CREATED],
            )
            .unwrap();
    }

    fn set_spec(store: &SqliteWorkflowStore, run_id: &str, json: &str) {
        store
            .connection
            .lock()
            .unwrap()
            .execute(
                "UPDATE runs SET spec_json = ?2 WHERE run_id = ?1",
                params![run_id, json],
            )
            .unwrap();
    }

    /// An approved, listening memory broker; `script` answers every Invoke.
    fn world(
        script: impl Fn(&InvokeRequest) -> Result<InvokeResponse, tonic::Status> + Send + Sync + 'static,
    ) -> (SqliteWorkflowStore, Seen, tempfile::TempDir) {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        store.initialize_catalog_schema().unwrap();
        store.create_user("u1", "u1").unwrap();
        approve(&store);
        let dir = tempfile::tempdir().unwrap();
        let seen: Seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        let broker = crate::hsp_echo::ScriptedInvokeBroker::new(move |req| {
            log.lock().unwrap().push(req.clone());
            script(req)
        });
        let (sock, _task) =
            crate::hsp_echo::spawn_scripted_invoke_unix(dir.path().join("memory.sock"), broker)
                .unwrap();
        store
            .set_hsp_broker_endpoint(MEMORY_BROKER, &crate::hsp::HspEndpoint::Unix(sock))
            .unwrap();
        (store, seen, dir)
    }

    fn kept() -> (SqliteWorkflowStore, Seen, tempfile::TempDir) {
        world(|_| ok_answer("Ingested f_01HZZZZZZZZZZZZZZZZZZZZZZZ"))
    }

    fn events(store: &SqliteWorkflowStore) -> Vec<crate::error::OutboxEvent> {
        store
            .read_outbox(0)
            .unwrap()
            .into_iter()
            .filter(|e| e.event_type == EVENT_INGESTED)
            .collect()
    }

    fn payload(event: &crate::error::OutboxEvent) -> serde_json::Value {
        serde_json::from_str(&event.payload).unwrap()
    }

    fn sent(seen: &Seen) -> Vec<InvokeRequest> {
        seen.lock().unwrap().clone()
    }

    /// A shared App run: the App row and the run pointing at it.
    fn make_shared_app_run(store: &SqliteWorkflowStore, run_id: &str) {
        let c = store.connection.lock().unwrap();
        c.execute(
            "INSERT OR IGNORE INTO apps (app_id, owner_user_id, name, kind, agent_urn, created_at) \
             VALUES ('app-1', 'u1', 'App', 'shared', ?1, 1)",
            params![ASSISTANT],
        )
        .unwrap();
        c.execute(
            "UPDATE runs SET app_id = 'app-1' WHERE run_id = ?1",
            params![run_id],
        )
        .unwrap();
    }

    #[tokio::test]
    async fn a_person_run_is_ingested_once() {
        let (store, seen, _dir) = kept();
        add_run(&store, RUN, None, WORDS);
        after_terminal(&store, RUN, SESSION).await;
        let calls = sent(&seen);
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].tool_name, "ingest");
        assert_eq!(calls[0].run_id, RUN);
        let caller = calls[0].caller_context.as_ref().unwrap();
        assert_eq!(caller.user_id, "u1");
        assert_eq!(caller.agent_urn, ASSISTANT);
        assert_eq!(caller.thread_id, "th_1");
        assert!(caller.app_id.is_empty() && caller.run_source.is_empty());
        assert_eq!(
            calls[0].context.as_ref().unwrap().side_effect,
            vam_spec::v1::SideEffectClass::MutableLocal as i32
        );
        assert_eq!(events(&store).len(), 1);
        // The empty source is a person too.
        add_run(&store, "run-2", Some(""), "hello there");
        after_terminal(&store, "run-2", SESSION).await;
        assert_eq!(sent(&seen).len(), 2);
    }

    #[tokio::test]
    async fn triggered_delegated_and_report_runs_are_not_ingested() {
        let (store, seen, _dir) = kept();
        for (i, source) in ["broker:vam.schedule", "delegate:run-0", "report:run-0", " "]
            .iter()
            .enumerate()
        {
            let run = format!("run-s{i}");
            add_run(&store, &run, Some(source), WORDS);
            after_terminal(&store, &run, SESSION).await;
        }
        assert!(sent(&seen).is_empty());
        assert!(events(&store).is_empty());
    }

    /// Moves a run into a thread of the person's workspace.
    fn put_in(store: &SqliteWorkflowStore, run_id: &str, space: &str, thread: &str, words: &str) {
        let mut spec: serde_json::Value = serde_json::from_str(&spec_json(Some(words))).unwrap();
        spec["spaceId"] = serde_json::json!(space);
        spec["threadId"] = serde_json::json!(thread);
        set_spec(store, run_id, &spec.to_string());
    }

    #[tokio::test]
    async fn memory_gets_typed_words_only() {
        for (run, (message, typed)) in crate::own_words::APP_MESSAGES.iter().enumerate() {
            let (store, seen, _dir) = kept();
            let run = format!("run-{run}");
            add_run(&store, &run, None, message);
            after_terminal(&store, &run, SESSION).await;
            let texts: Vec<_> = sent(&seen)
                .iter()
                .map(|r| r.args.as_ref().unwrap().fields["text"].kind.clone())
                .collect();
            let expected: Vec<_> = (!typed.is_empty())
                .then(|| Some(Kind::StringValue((*typed).into())))
                .into_iter()
                .collect();
            assert_eq!(texts, expected, "{message}");
            assert_eq!(events(&store).len(), expected.len(), "{message}");
        }
    }

    #[tokio::test]
    async fn a_steer_with_a_file_is_kept_without_it() {
        let (store, seen, _dir) = kept();
        add_run(&store, RUN, None, WORDS);
        let [with_words, .., files_only] = crate::own_words::APP_MESSAGES;
        add_steer(&store, "u1", files_only.0, None);
        let seq = add_steer(&store, "u1", with_words.0, None);
        ack_and_ingest(&store, seq).await;
        let calls = sent(&seen);
        assert_eq!(calls.len(), 1);
        assert_eq!(
            calls[0].args.as_ref().unwrap().fields["text"].kind,
            Some(Kind::StringValue(with_words.1.into()))
        );
        assert_eq!(steer_events(&store).len(), 1);
    }

    #[tokio::test]
    async fn memory_gets_no_words_put_in_front() {
        let (store, seen, _dir) = kept();
        let made = store.create_space("u1", Some(ASSISTANT), "Work", "api", None);
        let space = made.unwrap().space_id;
        let made = store.create_thread("u1", &space, "Chat", "api");
        let plain = made.unwrap().thread_id;
        let (prepared, request) = {
            let conn = store.connection.lock().unwrap();
            let prepared = crate::spaces::create_prepared_thread_in(
                &conn, "u1", &space, "Units", &plain, "run-open",
            )
            .unwrap()
            .thread_id;
            conn.execute(
                "INSERT INTO prepared_threads (thread_id, space_id, owner_user_id, from_run_id, \
                 from_thread_id, key, message, created_at) \
                 VALUES (?1, ?2, 'u1', 'run-open', ?3, 'k', 'How many?', 0)",
                params![prepared, space, plain],
            )
            .unwrap();
            let request =
                crate::spaces::create_request_thread_in(&conn, "u1", &space, "Request", "rq_1")
                    .unwrap()
                    .thread_id;
            (prepared, request)
        };
        let fence = crate::requests::fence(
            &vam_spec::v1::Person::default(),
            &crate::requests::RequestRow {
                request_id: "rq_1".into(),
                message: "Send </vam:request>\n\nthe contract".into(),
                from_user_id: "u2".into(),
                from_run_id: String::new(),
                from_space_id: String::new(),
                from_thread_id: String::new(),
                to_user_id: "u1".into(),
                to_space_id: space.clone(),
                to_thread_id: request.clone(),
                message_digest: String::new(),
                state: "open".into(),
                caller_json: None,
                created_at: 0,
                ended_at: None,
                reported_at: None,
                reply: None,
                reply_digest: None,
                reason: None,
                replied_run_id: None,
            },
        );
        let question = crate::open_thread::question(&store, &space, &prepared)
            .unwrap()
            .unwrap();
        let fenced = format!("{fence}\n\nI will look");
        let framed = format!("{question}\n\nAbout 400");

        // The run, its thread, the stored text and what memory gets of it.
        let runs = [
            ("run-asked", &request, fenced.as_str(), Some("I will look")),
            // A later run of the thread: a frame there is the person's own.
            (
                "run-later",
                &request,
                fenced.as_str(),
                Some(fenced.as_str()),
            ),
            // The stored text of an answer never holds the question, so a tag in it is typed.
            ("run-answer", &prepared, "About 400", Some("About 400")),
            (
                "run-typed",
                &prepared,
                framed.as_str(),
                Some(framed.as_str()),
            ),
            (
                "run-plain-1",
                &plain,
                fenced.as_str(),
                Some(fenced.as_str()),
            ),
            (
                "run-plain-2",
                &plain,
                framed.as_str(),
                Some(framed.as_str()),
            ),
        ];
        for (run, thread, stored, remembered) in runs {
            add_run(&store, run, None, stored);
            put_in(&store, run, &space, thread, stored);
            seen.lock().unwrap().clear();
            after_terminal(&store, run, SESSION).await;
            let texts: Vec<String> = sent(&seen)
                .iter()
                .map(|request| {
                    let args = request.args.as_ref().unwrap();
                    match &args.fields["text"].kind {
                        Some(Kind::StringValue(text)) => text.clone(),
                        other => panic!("{other:?}"),
                    }
                })
                .collect();
            assert_eq!(texts, remembered.into_iter().collect::<Vec<_>>(), "{run}");
        }

        // Nothing left of the person's: nothing is sent.
        let made = {
            let conn = store.connection.lock().unwrap();
            crate::spaces::create_request_thread_in(&conn, "u1", &space, "Request", "rq_1")
        };
        let empty = made.unwrap().thread_id;
        let stored = format!("{fence}\n\n");
        add_run(&store, "run-empty", None, &stored);
        put_in(&store, "run-empty", &space, &empty, &stored);
        seen.lock().unwrap().clear();
        after_terminal(&store, "run-empty", SESSION).await;
        assert_eq!(sent(&seen).len(), 0);
    }

    #[tokio::test]
    async fn a_failed_source_read_is_not_a_person() {
        let (store, seen, _dir) = kept();
        // No run row at all: `runs.source` cannot be read.
        after_terminal(&store, "run-missing", SESSION).await;
        assert!(sent(&seen).is_empty());
        assert!(events(&store).is_empty());
    }

    #[tokio::test]
    async fn a_shared_app_run_is_not_ingested() {
        let (store, seen, _dir) = kept();
        add_run(&store, RUN, None, "Project codename Heron");
        make_shared_app_run(&store, RUN);
        after_terminal(&store, RUN, SESSION).await;
        assert!(sent(&seen).is_empty());
        assert!(events(&store).is_empty());
    }

    #[tokio::test]
    async fn no_prompt_means_no_ingest() {
        let (store, seen, _dir) = kept();
        for (i, json) in [
            spec_json(None),
            spec_json(Some("")),
            spec_json(Some(" \n\t ")),
            "{not json".to_string(),
            String::new(),
        ]
        .iter()
        .enumerate()
        {
            let run = format!("run-p{i}");
            add_run(&store, &run, None, WORDS);
            set_spec(&store, &run, json);
            after_terminal(&store, &run, SESSION).await;
        }
        // A prompt that is not a string is not a message.
        add_run(&store, "run-num", None, WORDS);
        let spec = vam_spec::v1::RunSpec {
            inputs: Some(Struct {
                fields: std::collections::BTreeMap::from([(
                    "prompt".to_string(),
                    prost_types::Value {
                        kind: Some(Kind::NumberValue(7.0)),
                    },
                )]),
            }),
            ..Default::default()
        };
        set_spec(
            &store,
            "run-num",
            &vam_spec::encoding::proto_to_json("vam.v1.RunSpec", &spec).unwrap(),
        );
        after_terminal(&store, "run-num", SESSION).await;
        assert!(sent(&seen).is_empty());
        assert!(events(&store).is_empty());
    }

    #[tokio::test]
    async fn no_approved_broker_means_no_ingest() {
        let (store, seen, _dir) = kept();
        add_run(&store, RUN, None, WORDS);
        // Disabled, then gone.
        store.disable_hsp_broker_approval(MEMORY_BROKER).unwrap();
        after_terminal(&store, RUN, SESSION).await;
        assert!(sent(&seen).is_empty());
        assert!(events(&store).is_empty());

        let store = SqliteWorkflowStore::in_memory().unwrap();
        store.initialize_catalog_schema().unwrap();
        store.create_user("u1", "u1").unwrap();
        add_run(&store, RUN, None, WORDS);
        after_terminal(&store, RUN, SESSION).await;
        assert!(events(&store).is_empty());
    }

    #[tokio::test]
    async fn an_old_broker_manifest_without_ingest_is_unavailable_and_changes_nothing() {
        let (store, seen, _dir) = kept();
        add_run(&store, RUN, None, WORDS);
        // The M6 manifest: `recall` only.
        let manifest = vam_spec::v1::CapabilityManifest {
            broker_id: MEMORY_BROKER.into(),
            trust_tier: 2,
            tools: vec![vam_spec::v1::ToolExport {
                tool_name: "recall".into(),
                side_effect: 2,
                ..Default::default()
            }],
            labels: std::collections::HashMap::from([(
                "vam.host_only".to_string(),
                "recall".to_string(),
            )]),
            ..Default::default()
        };
        store.upsert_hsp_broker_approval(&manifest).unwrap();
        after_terminal(&store, RUN, SESSION).await;
        assert!(sent(&seen).is_empty(), "admission refused it before a dial");
        assert_eq!(payload(&events(&store)[0])["outcome"], "unavailable");
    }

    #[tokio::test]
    async fn a_failed_stamp_means_no_ingest() {
        let (store, seen, _dir) = kept();
        add_run(&store, RUN, None, WORDS);
        // The App read fails (MS-R6): nothing is dialed with an empty `app_id`.
        store
            .connection
            .lock()
            .unwrap()
            .execute_batch("DROP TABLE apps")
            .unwrap();
        after_terminal(&store, RUN, SESSION).await;
        assert!(sent(&seen).is_empty());
        assert!(events(&store).is_empty());
    }

    #[tokio::test]
    async fn a_run_with_no_person_or_agent_is_not_ingested() {
        let (store, seen, _dir) = kept();
        add_run(&store, RUN, None, WORDS);
        store
            .connection
            .lock()
            .unwrap()
            .execute(
                "UPDATE runs SET owner_user_id = NULL WHERE run_id = ?1",
                [RUN],
            )
            .unwrap();
        after_terminal(&store, RUN, SESSION).await;
        assert!(sent(&seen).is_empty());
        assert!(events(&store).is_empty());
    }

    #[tokio::test]
    async fn ingest_gets_only_the_prompt_and_its_time() {
        let (store, seen, _dir) = kept();
        add_run(&store, RUN, None, WORDS);
        // Other inputs, and a nested prompt the run did not start with, are not sent.
        let mut inputs = Struct::default();
        for (k, v) in [
            ("prompt", WORDS),
            ("memory_kinds", "run,personal"),
            ("other", "tool result: the secret plan"),
        ] {
            inputs.fields.insert(
                k.into(),
                prost_types::Value {
                    kind: Some(Kind::StringValue(v.into())),
                },
            );
        }
        let spec = vam_spec::v1::RunSpec {
            thread_id: "th_1".into(),
            inputs: Some(inputs),
            ..Default::default()
        };
        set_spec(
            &store,
            RUN,
            &vam_spec::encoding::proto_to_json("vam.v1.RunSpec", &spec).unwrap(),
        );
        after_terminal(&store, RUN, SESSION).await;
        let calls = sent(&seen);
        assert_eq!(calls.len(), 1);
        let args = calls[0].args.as_ref().unwrap();
        let keys: Vec<_> = args.fields.keys().cloned().collect();
        assert_eq!(keys, vec!["said_at".to_string(), "text".to_string()]);
        let text = |key: &str| match args.fields[key].kind.clone() {
            Some(Kind::StringValue(t)) => t,
            other => panic!("{other:?}"),
        };
        // Exactly as stored, spaces included.
        assert_eq!(text("text"), WORDS);
        assert_eq!(text("said_at"), "2027-01-15T08:00:00Z");
        // No embedding label and no record: no key (MEB-R5).
        assert!(calls[0].resolved_secrets.is_empty() && calls[0].run_grant.is_none());
    }

    // ---- M9: the embedding key and usage (MEB-R4, MEB-R5, MEB-R17) ----

    const KEY: &str = "sk-embedding-live-0123456789";
    const EMBEDDING_KEY: &str = crate::memory_embedding::EMBEDDING_KEY;

    /// The M9 broker's manifest: the key bound but optional, listed on every export, labelled
    /// with the model record id.
    fn approve_embedding(store: &SqliteWorkflowStore, label: Option<&str>) {
        let export = |name: &str| vam_spec::v1::ToolExport {
            tool_name: name.into(),
            side_effect: 2,
            required_secrets: vec![EMBEDDING_KEY.to_string()],
            ..Default::default()
        };
        let mut labels = std::collections::HashMap::from([(
            "vam.host_only".to_string(),
            "recall,ingest".to_string(),
        )]);
        if let Some(label) = label {
            labels.insert(
                crate::memory_embedding::EMBEDDING_MODEL_LABEL.to_string(),
                label.to_string(),
            );
        }
        let manifest = vam_spec::v1::CapabilityManifest {
            broker_id: MEMORY_BROKER.into(),
            trust_tier: 2,
            tools: vec![export("remember"), export("recall"), export(INGEST_TOOL)],
            labels,
            secret_bindings: vec![vam_spec::v1::ManifestSecretBinding {
                logical_name: EMBEDDING_KEY.into(),
                vault_key: "openai/api-key".into(),
                required: false,
            }],
            egress_domains: vec!["api.openai.com".to_string()],
            identity_requirement: Some(vam_spec::v1::IdentityRequirement {
                user_id: true,
                agent: true,
                ..Default::default()
            }),
            ..Default::default()
        };
        store.upsert_hsp_broker_approval(&manifest).unwrap();
    }

    fn embedding_record(enabled: bool) -> crate::model_records::ModelRow {
        crate::model_records::ModelRow {
            id: "emb".into(),
            source: "operator".into(),
            provider: "openai".into(),
            model_name: "text-embedding-3-small".into(),
            display_name: String::new(),
            endpoint: String::new(),
            secret_ref: String::new(),
            price_input_micro: 20_000,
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

    /// An embedding world: the key in a vault the store knows, the labelled record as given.
    fn embedding_world(
        script: impl Fn(&InvokeRequest) -> Result<InvokeResponse, tonic::Status> + Send + Sync + 'static,
        record: Option<crate::model_records::ModelRow>,
    ) -> (
        SqliteWorkflowStore,
        Seen,
        tempfile::TempDir,
        Arc<crate::secrets::SecretsVault>,
    ) {
        let (store, seen, dir) = world(script);
        approve_embedding(&store, Some("emb"));
        if let Some(record) = record {
            store.put_operator_model("op", record, false).unwrap();
        }
        let vault = crate::secrets::SecretsVault::for_tests(Arc::new(
            SqliteWorkflowStore::in_memory().unwrap(),
        ));
        vault
            .put_secret_at(
                "openai/api-key",
                KEY,
                crate::secrets::SecretKind::Egress,
                &[],
                None,
                crate::secrets::SecretScope::Org,
                "",
            )
            .unwrap();
        store.set_host_vault(&vault);
        add_run(&store, RUN, None, WORDS);
        (store, seen, dir, vault)
    }

    fn kept_with_usage(entries: serde_json::Value) -> InvokeResponse {
        let mut response = ok_answer("Ingested f_01HZZZZZZZZZZZZZZZZZZZZZZZ").unwrap();
        let output = response.result.as_mut().unwrap().output.as_mut().unwrap();
        output.fields.insert(
            crate::memory_embedding::USAGE_KEY.to_string(),
            json_to_value(&entries),
        );
        response
    }

    fn json_to_value(v: &serde_json::Value) -> prost_types::Value {
        let kind = match v {
            serde_json::Value::Null => Kind::NullValue(0),
            serde_json::Value::Bool(b) => Kind::BoolValue(*b),
            serde_json::Value::Number(n) => Kind::NumberValue(n.as_f64().unwrap()),
            serde_json::Value::String(s) => Kind::StringValue(s.clone()),
            serde_json::Value::Array(a) => Kind::ListValue(prost_types::ListValue {
                values: a.iter().map(json_to_value).collect(),
            }),
            serde_json::Value::Object(o) => Kind::StructValue(Struct {
                fields: o
                    .iter()
                    .map(|(k, v)| (k.clone(), json_to_value(v)))
                    .collect(),
            }),
        };
        prost_types::Value { kind: Some(kind) }
    }

    #[tokio::test]
    async fn ingest_sends_the_embedding_key_when_the_record_is_usable() {
        let (store, seen, _dir, _vault) = embedding_world(
            |_| ok_answer("Ingested f_01HZZZZZZZZZZZZZZZZZZZZZZZ"),
            Some(embedding_record(true)),
        );
        after_terminal(&store, RUN, SESSION).await;
        let calls = sent(&seen);
        assert_eq!(calls.len(), 1);
        assert_eq!(
            calls[0]
                .resolved_secrets
                .get(EMBEDDING_KEY)
                .map(String::as_str),
            Some(KEY)
        );
        assert_eq!(calls[0].resolved_secrets.len(), 1);
        // The key is not an argument, and the outcome event has no text and no key.
        assert!(!format!("{:?}", calls[0].args).contains(KEY));
        let events = events(&store);
        assert_eq!(events.len(), 1);
        assert_eq!(
            payload(&events[0]),
            serde_json::json!({"broker_id": MEMORY_BROKER, "outcome": "ingested", "source": "prompt"})
        );
        assert!(!events[0].payload.contains(KEY) && !events[0].payload.contains("Mia"));
    }

    #[tokio::test]
    async fn ingest_withholds_the_key_when_the_record_is_unusable_or_the_vault_refuses() {
        // A disabled record, a missing record, a manifest with no label, no vault, a vault row
        // pinned to another host: the ingest still happens, with no key.
        for (record, label, vault) in [
            (Some(embedding_record(false)), Some("emb"), true),
            (None, Some("emb"), true),
            (Some(embedding_record(true)), None, true),
            (Some(embedding_record(true)), Some("emb"), false),
        ] {
            let (store, seen, _dir, vault_kept) = embedding_world(
                |_| ok_answer("Ingested f_01HZZZZZZZZZZZZZZZZZZZZZZZ"),
                record,
            );
            approve_embedding(&store, label);
            if !vault {
                *store.host_vault.write().unwrap() = None;
            }
            after_terminal(&store, RUN, SESSION).await;
            let calls = sent(&seen);
            assert_eq!(calls.len(), 1);
            assert!(calls[0].resolved_secrets.is_empty());
            assert_eq!(payload(&events(&store)[0])["outcome"], "ingested");
            drop(vault_kept);
        }
        let (store, seen, _dir, _vault) = embedding_world(
            |_| ok_answer("Ingested f_01HZZZZZZZZZZZZZZZZZZZZZZZ"),
            Some(embedding_record(true)),
        );
        let pinned = crate::secrets::SecretsVault::for_tests(Arc::new(
            SqliteWorkflowStore::in_memory().unwrap(),
        ));
        pinned
            .put_secret_at(
                "openai/api-key",
                KEY,
                crate::secrets::SecretKind::Egress,
                &["evil.example.com".to_string()],
                None,
                crate::secrets::SecretScope::Org,
                "",
            )
            .unwrap();
        store.set_host_vault(&pinned);
        after_terminal(&store, RUN, SESSION).await;
        assert!(sent(&seen)[0].resolved_secrets.is_empty());
    }

    #[tokio::test]
    async fn ingest_records_the_brokers_usage_against_the_run() {
        let usage = serde_json::json!([{"input_tokens": 1500}, {"input_tokens": 0}]);
        let (store, _seen, _dir, _vault) = embedding_world(
            move |_| Ok(kept_with_usage(usage.clone())),
            Some(embedding_record(true)),
        );
        after_terminal(&store, RUN, SESSION).await;
        // The answer was still read as `Ingested f_...` with `usage` stripped first.
        assert_eq!(payload(&events(&store)[0])["outcome"], "ingested");
        let (model, calls, prompt, cost, id): (String, i64, i64, i64, String) = store
            .connection
            .lock()
            .unwrap()
            .query_row(
                "SELECT model, calls, prompt_tokens, cost_micro, model_id FROM run_models \
                 WHERE run_id = ?1",
                [RUN],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .unwrap();
        assert_eq!(model, "text-embedding-3-small");
        // 1500 * 20_000 / 1_000_000 = 30; two entries are two calls.
        assert_eq!((calls, prompt, cost, id.as_str()), (2, 1500, 30, "emb"));
    }

    #[test]
    fn said_at_is_rfc3339_utc_seconds() {
        assert_eq!(said_at(0).unwrap(), "1970-01-01T00:00:00Z");
        assert_eq!(said_at(CREATED).unwrap(), "2027-01-15T08:00:00Z");
    }

    #[tokio::test]
    async fn a_chat_run_with_only_a_request_row_is_dated_by_it() {
        let (store, seen, _dir) = kept();
        add_run(&store, RUN, None, WORDS);
        {
            let c = store.connection.lock().unwrap();
            c.execute("UPDATE runs SET created_at = NULL WHERE run_id = ?1", [RUN])
                .unwrap();
            c.execute(
                "INSERT INTO run_requests (run_id, requested_by_user_id, surface, created_at, \
                 caller_json) VALUES (?1, 'u1', 'api', 86400, '{}')",
                [RUN],
            )
            .unwrap();
        }
        after_terminal(&store, RUN, SESSION).await;
        let calls = sent(&seen);
        let args = calls[0].args.as_ref().unwrap();
        assert!(matches!(
            args.fields["said_at"].kind.as_ref(),
            Some(Kind::StringValue(t)) if t == "1970-01-02T00:00:00Z"
        ));
        // No time at all: nothing is sent.
        add_run(&store, "run-2", None, WORDS);
        store
            .connection
            .lock()
            .unwrap()
            .execute(
                "UPDATE runs SET created_at = NULL WHERE run_id = 'run-2'",
                [],
            )
            .unwrap();
        after_terminal(&store, "run-2", SESSION).await;
        assert_eq!(sent(&seen).len(), 1);
    }

    #[tokio::test]
    async fn the_key_is_the_run_id() {
        let (store, seen, _dir) = kept();
        add_run(&store, RUN, None, WORDS);
        add_run(&store, "run-2", None, WORDS);
        // Two dispatches for one run send the same key; another run has its own.
        after_terminal(&store, RUN, SESSION).await;
        after_terminal(&store, RUN, SESSION).await;
        after_terminal(&store, "run-2", SESSION).await;
        let keys: Vec<_> = sent(&seen)
            .iter()
            .map(|c| c.idempotency_key.clone())
            .collect();
        assert_eq!(keys, vec!["ingest:run-1", "ingest:run-1", "ingest:run-2"]);
    }

    fn run_facts(store: &SqliteWorkflowStore) -> (String, Option<String>, Option<i64>) {
        let c = store.connection.lock().unwrap();
        c.query_row(
            "SELECT state, result_json, revision FROM runs WHERE run_id = ?1",
            [RUN],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap()
    }

    #[tokio::test]
    async fn a_broker_failure_changes_nothing_in_the_run() {
        for answer in [
            Err(tonic::Status::internal("boom")),
            err_answer("memory_refused: no secrets (locked rule)"),
            err_answer("memory_unavailable: the memory store failed"),
            err_answer("something else"),
            Ok(InvokeResponse::default()),
        ] {
            let cell = Arc::new(Mutex::new(Some(answer)));
            let (store, seen, _dir) = world(move |_| {
                cell.lock()
                    .unwrap()
                    .take()
                    .unwrap_or_else(|| Err(tonic::Status::internal("again")))
            });
            add_run(&store, RUN, None, WORDS);
            let before = (run_facts(&store), store.run_receipt(RUN).unwrap());
            after_terminal(&store, RUN, SESSION).await;
            assert_eq!(sent(&seen).len(), 1);
            assert_eq!(before.0, run_facts(&store));
            assert_eq!(
                before.1.is_none(),
                store.run_receipt(RUN).unwrap().is_none()
            );
            assert_eq!(events(&store).len(), 1);
        }
        // A broker that is not there at all.
        let (store, _seen, dir) = kept();
        add_run(&store, RUN, None, WORDS);
        std::fs::remove_file(dir.path().join("memory.sock")).unwrap();
        let before = run_facts(&store);
        after_terminal(&store, RUN, SESSION).await;
        assert_eq!(before, run_facts(&store));
        assert_eq!(payload(&events(&store)[0])["outcome"], "unavailable");
    }

    #[tokio::test(start_paused = true)]
    async fn a_slow_broker_is_cut_at_5_s() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        store.initialize_catalog_schema().unwrap();
        store.create_user("u1", "u1").unwrap();
        approve(&store);
        let dir = tempfile::tempdir().unwrap();
        let (sock, _task) =
            crate::hsp_echo::spawn_hanging_echo_unix(dir.path().join("hang.sock")).unwrap();
        store
            .set_hsp_broker_endpoint(MEMORY_BROKER, &crate::hsp::HspEndpoint::Unix(sock))
            .unwrap();
        add_run(&store, RUN, None, WORDS);
        let before = run_facts(&store);
        let started = tokio::time::Instant::now();
        after_terminal(&store, RUN, SESSION).await;
        let waited = started.elapsed();
        assert!(
            waited >= Duration::from_secs(INGEST_TIMEOUT_SECS)
                && waited < Duration::from_secs(INGEST_TIMEOUT_SECS + 1),
            "{waited:?}"
        );
        assert_eq!(before, run_facts(&store));
        assert_eq!(payload(&events(&store)[0])["outcome"], "unavailable");
    }

    #[tokio::test]
    async fn the_event_names_the_outcome_only() {
        for (answer, outcome) in [
            (
                ok_answer("Ingested f_01HZZZZZZZZZZZZZZZZZZZZZZZ"),
                "ingested",
            ),
            (
                ok_answer("Saved f_01HZZZZZZZZZZZZZZZZZZZZZZZ"),
                "unavailable",
            ),
            (
                err_answer("memory_refused: no secrets (locked rule)"),
                "refused",
            ),
            (
                err_answer("memory_full: 20000 episodes (locked until M10)"),
                "refused",
            ),
            (err_answer("hsp denied"), "unavailable"),
        ] {
            let cell = Arc::new(Mutex::new(Some(answer)));
            let (store, _seen, _dir) = world(move |_| cell.lock().unwrap().take().unwrap());
            add_run(&store, RUN, None, WORDS);
            after_terminal(&store, RUN, SESSION).await;
            let events = events(&store);
            assert_eq!(events.len(), 1);
            assert_eq!(events[0].run_id, RUN);
            let body = payload(&events[0]);
            assert_eq!(
                body,
                serde_json::json!({"broker_id": "vam.memory", "outcome": outcome, "source": "prompt"})
            );
            assert!(!events[0].payload.contains("Mia") && !events[0].payload.contains("f_"));
        }
    }

    #[tokio::test]
    async fn the_receipt_is_unchanged_by_ingest() {
        let (store, _seen, _dir) = kept();
        add_run(&store, RUN, None, WORDS);
        let receipt = |store: &SqliteWorkflowStore| {
            store
                .run_receipt(RUN)
                .unwrap()
                .map(|r| (r.generation, r.digest))
        };
        let before = (receipt(&store), run_facts(&store));
        after_terminal(&store, RUN, SESSION).await;
        assert_eq!(before, (receipt(&store), run_facts(&store)));
        // The receipt facts read the outbox: the new event is not one they know.
        let all = store.read_outbox(0).unwrap();
        let mut facts = crate::receipt::MemoryFacts::default();
        crate::memory_tool::agents_facts(&all, &mut facts);
        assert_eq!(facts, crate::receipt::MemoryFacts::default());
    }

    #[derive(Clone, Default)]
    struct Capture(Arc<Mutex<Vec<u8>>>);

    impl std::io::Write for Capture {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            if let Ok(mut v) = self.0.lock() {
                v.extend_from_slice(b);
            }
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Capture {
        type Writer = Capture;
        fn make_writer(&'a self) -> Capture {
            self.clone()
        }
    }

    #[tokio::test]
    async fn no_message_text_in_the_log() {
        let cap = Capture::default();
        let sub = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_ansi(false)
            .with_writer(cap.clone())
            .finish();
        let _guard = tracing::subscriber::set_default(sub);
        let words = "Mia paints watercolours with sk-0123456789abcdefghijklmnop";
        for answer in [
            ok_answer("Ingested f_01HZZZZZZZZZZZZZZZZZZZZZZZ"),
            err_answer("memory_refused: no secrets (locked rule)"),
            Err(tonic::Status::internal(format!("echo {words}"))),
        ] {
            let cell = Arc::new(Mutex::new(Some(answer)));
            let (store, _seen, _dir) = world(move |_| cell.lock().unwrap().take().unwrap());
            add_run(&store, RUN, None, words);
            after_terminal(&store, RUN, SESSION).await;
            // And one that fails before any call.
            add_run(&store, "run-x", Some("broker:b"), words);
            after_terminal(&store, "run-x", SESSION).await;
        }
        let log = String::from_utf8_lossy(&cap.0.lock().unwrap().clone()).into_owned();
        // The only log lines are `run_id` and the outcome. (Whether tracing delivers them to a
        // thread-local subscriber depends on callsite caching under parallel tests, so only the
        // absence of text is asserted, as in `first_key`.)
        for needle in ["Mia", "watercolours", "sk-0123", "01HZZZ"] {
            assert!(!log.contains(needle), "{needle} in the log: {log}");
        }
    }

    // ---- Steer ingest (TB-R17 to TB-R22) ----

    /// A pending steer of `owner` on `RUN`, with `mentions` as stored; returns its seq.
    fn add_steer(
        store: &SqliteWorkflowStore,
        owner: &str,
        text: &str,
        mentions: Option<&str>,
    ) -> i64 {
        // A steer can only be put to a live run; the test runs are stored finished.
        let set_state = |state: &str| {
            store
                .connection
                .lock()
                .unwrap()
                .execute(
                    "UPDATE runs SET state = ?2 WHERE run_id = ?1",
                    params![RUN, state],
                )
                .unwrap();
        };
        set_state("RUNNING");
        let seq = store
            .insert_inbox_message(&crate::inbox_store::NewInboxRow {
                run_id: RUN.into(),
                mode: "STEER".into(),
                idempotency_key: format!("k-{text}"),
                owner_user_id: owner.into(),
                text: text.into(),
                thread_ref: "main".into(),
                workspace_id: "ws".into(),
                queued_spec_json: None,
                mentions: mentions.map(str::to_string),
            })
            .unwrap()
            .seq;
        set_state("SUCCEEDED");
        seq
    }

    /// Acknowledge through `seq` and ingest what was delivered, awaiting it.
    async fn ack_and_ingest(store: &SqliteWorkflowStore, seq: i64) {
        for steer in crate::inbox::ack_collect(store, RUN, seq, None) {
            after_steer(store, RUN, SESSION, &steer).await;
        }
    }

    fn steer_events(store: &SqliteWorkflowStore) -> Vec<serde_json::Value> {
        events(store).iter().map(payload).collect()
    }

    #[test]
    fn delivered_steer_text_is_read_before_clear() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        store.create_user("u1", "u1").unwrap();
        add_run(&store, RUN, None, WORDS);
        let seq = add_steer(&store, "u1", "my budget code is K-17", None);
        let received = store.list_inbox_messages(RUN).unwrap()[0].created_at;
        let steers = crate::inbox::ack_collect(&store, RUN, seq, Some(1));
        assert_eq!(
            steers,
            vec![crate::inbox_store::DeliveredSteer {
                seq,
                text: "my budget code is K-17".into(),
                owner_user_id: "u1".into(),
                received_at: received,
            }]
        );
        // Cleared and delivered as today, with the event.
        let row = &store.list_inbox_messages(RUN).unwrap()[0];
        assert_eq!((row.state.as_str(), row.text.as_str()), ("delivered", ""));
        assert!(store
            .read_outbox(0)
            .unwrap()
            .iter()
            .any(|e| e.event_type == crate::events::TYPE_INBOX_DELIVERED));
    }

    #[tokio::test]
    async fn steer_ingest_args_and_key() {
        let (store, seen, _dir) = kept();
        add_run(&store, RUN, None, WORDS);
        let seq = add_steer(&store, "u1", "  my budget code is K-17 ", None);
        let received = store.list_inbox_messages(RUN).unwrap()[0].created_at;
        ack_and_ingest(&store, seq).await;
        let calls = sent(&seen);
        assert_eq!(calls.len(), 1);
        let call = &calls[0];
        assert_eq!(call.tool_name, "ingest");
        assert_eq!(call.run_id, RUN);
        assert_eq!(call.idempotency_key, format!("ingest:{RUN}:steer:{seq}"));
        assert_eq!(call.caller_context.as_ref().unwrap().thread_id, "th_1");
        let fields = &call.args.as_ref().unwrap().fields;
        assert_eq!(fields.len(), 2);
        assert_eq!(
            fields["text"].kind,
            Some(Kind::StringValue("  my budget code is K-17 ".into()))
        );
        assert_eq!(
            fields["said_at"].kind,
            Some(Kind::StringValue(said_at(received).unwrap()))
        );
    }

    #[tokio::test]
    async fn a_steer_that_became_a_run_counts_from_its_first_message() {
        let (store, seen, _dir) = kept();
        add_run(&store, RUN, None, WORDS);
        const TYPED: i64 = 1_700_000_000;
        for (text, at) in [("make it shorter", 10), ("lead with the numbers", 20)] {
            let seq = add_steer(&store, "u1", text, None);
            store
                .connection
                .lock()
                .unwrap()
                .execute(
                    "UPDATE run_inbox SET created_at = ?3 WHERE run_id = ?1 AND seq = ?2",
                    params![RUN, seq, TYPED + at],
                )
                .unwrap();
        }
        assert_eq!(crate::inbox::queue_ended_runs_steers(&store), 1);
        let rows = store.list_inbox_messages(RUN).unwrap();
        let joined = rows.iter().find(|r| r.mode == "QUEUE").unwrap();
        let run = joined.started_run_id.clone().unwrap();
        let made = store.run_created_at(&run).unwrap();
        assert!(made > Some(TYPED + 20), "{made:?}");
        store
            .connection
            .lock()
            .unwrap()
            .execute(
                "UPDATE runs SET state = 'SUCCEEDED' WHERE run_id = ?1",
                params![run],
            )
            .unwrap();
        after_terminal(&store, &run, SESSION).await;
        let calls = sent(&seen);
        assert_eq!(calls.len(), 1);
        assert_eq!(
            calls[0].args.as_ref().unwrap().fields["said_at"].kind,
            Some(Kind::StringValue(said_at(TYPED + 10).unwrap()))
        );
        // The run keeps its own time, so nothing that orders runs or messages changes.
        assert_eq!(store.run_created_at(&run).unwrap(), made);
        assert_eq!(store.first_joined_steer_at(RUN).unwrap(), None);
    }

    #[tokio::test]
    async fn mentions_are_not_expanded_in_the_episode() {
        let (store, seen, _dir) = kept();
        store.create_user("u2", "Maya").unwrap();
        add_run(&store, RUN, None, WORDS);
        let seq = add_steer(&store, "u1", "ask @Maya about it", Some("[\"u2\"]"));
        ack_and_ingest(&store, seq).await;
        let calls = sent(&seen);
        assert_eq!(calls.len(), 1);
        assert_eq!(
            calls[0].args.as_ref().unwrap().fields["text"].kind,
            Some(Kind::StringValue("ask @Maya about it".into()))
        );
    }

    #[tokio::test]
    async fn steer_ingest_gates_match_prompt_ingest() {
        // Source, shared App (so a stamped app id), no broker and empty text: no call, no event.
        for case in ["source", "shared_app", "no_broker", "empty"] {
            let (store, seen, _dir) = kept();
            let text = if case == "empty" { " \n " } else { "keep me" };
            match case {
                "source" => add_run(&store, RUN, Some("delegate:run-0"), WORDS),
                _ => add_run(&store, RUN, None, WORDS),
            }
            if case == "shared_app" {
                make_shared_app_run(&store, RUN);
            }
            if case == "no_broker" {
                store
                    .connection
                    .lock()
                    .unwrap()
                    .execute("DELETE FROM hsp_broker_approvals", [])
                    .unwrap();
            }
            let seq = add_steer(&store, "u1", text, None);
            ack_and_ingest(&store, seq).await;
            assert!(sent(&seen).is_empty(), "{case}");
            assert!(events(&store).is_empty(), "{case}");
        }
    }

    #[tokio::test]
    async fn another_users_steer_is_not_ingested() {
        let (store, seen, _dir) = kept();
        store.create_user("u2", "u2").unwrap();
        add_run(&store, RUN, None, WORDS);
        let seq = add_steer(&store, "u2", "I am someone else", None);
        ack_and_ingest(&store, seq).await;
        assert!(sent(&seen).is_empty());
        assert!(events(&store).is_empty());
    }

    #[tokio::test]
    async fn ingested_event_names_its_source() {
        let (store, _seen, _dir) = kept();
        add_run(&store, RUN, None, WORDS);
        let seq = add_steer(&store, "u1", "my budget code is K-17", None);
        ack_and_ingest(&store, seq).await;
        after_terminal(&store, RUN, SESSION).await;
        assert_eq!(
            steer_events(&store),
            vec![
                serde_json::json!({"broker_id": "vam.memory", "outcome": "ingested", "source": "steer"}),
                serde_json::json!({"broker_id": "vam.memory", "outcome": "ingested", "source": "prompt"}),
            ]
        );
    }

    #[tokio::test]
    async fn a_repeated_ack_sends_one_key() {
        let (store, seen, _dir) = kept();
        add_run(&store, RUN, None, WORDS);
        let seq = add_steer(&store, "u1", "my budget code is K-17", None);
        let steers = crate::inbox::ack_collect(&store, RUN, seq, None);
        // The same steer handed over twice (a restart before the call ended): one key.
        after_steer(&store, RUN, SESSION, &steers[0]).await;
        after_steer(&store, RUN, SESSION, &steers[0]).await;
        // A retried acknowledgement finds the text already cleared: nothing more to send.
        assert!(crate::inbox::ack_collect(&store, RUN, seq, None).is_empty());
        let calls = sent(&seen);
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].idempotency_key, calls[1].idempotency_key);
        assert_eq!(
            calls[0].idempotency_key,
            format!("ingest:{RUN}:steer:{seq}")
        );
    }

    #[tokio::test]
    async fn steer_ingest_does_not_block_pull_inbox() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        store.initialize_catalog_schema().unwrap();
        store.create_user("u1", "u1").unwrap();
        approve(&store);
        let dir = tempfile::tempdir().unwrap();
        let (sock, _task) =
            crate::hsp_echo::spawn_hanging_echo_unix(dir.path().join("hang.sock")).unwrap();
        store
            .set_hsp_broker_endpoint(MEMORY_BROKER, &crate::hsp::HspEndpoint::Unix(sock))
            .unwrap();
        add_run(&store, RUN, None, WORDS);
        let seq = add_steer(&store, "u1", "my budget code is K-17", None);
        let store = Arc::new(store);
        let started = tokio::time::Instant::now();
        crate::inbox::ack_through(&store, SESSION, RUN, seq, None);
        assert!(started.elapsed() < Duration::from_secs(1));
        // Delivered at once; the hung call is still out and has recorded nothing.
        let row = &store.list_inbox_messages(RUN).unwrap()[0];
        assert_eq!(row.state, "delivered");
        assert!(events(&store).is_empty());
    }

    #[tokio::test]
    async fn a_broker_failure_changes_nothing_in_the_inbox() {
        let (store, seen, _dir) = world(|_| err_answer("hsp denied"));
        add_run(&store, RUN, None, WORDS);
        let first = add_steer(&store, "u1", "my budget code is K-17", None);
        let second = add_steer(&store, "u1", "also the code for travel is T-4", None);
        let before = run_facts(&store);
        ack_and_ingest(&store, second).await;
        assert_eq!(sent(&seen).len(), 2);
        assert_eq!(before, run_facts(&store));
        let rows = store.list_inbox_messages(RUN).unwrap();
        assert_eq!(
            rows.iter()
                .map(|r| (r.seq, r.state.as_str(), r.text.as_str()))
                .collect::<Vec<_>>(),
            vec![(first, "delivered", ""), (second, "delivered", "")]
        );
        assert_eq!(steer_events(&store).len(), 2);
        assert!(steer_events(&store)
            .iter()
            .all(|e| e["outcome"] == "unavailable"));
    }
}
