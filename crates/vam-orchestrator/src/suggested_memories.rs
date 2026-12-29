//! Memories with the message (spec/features/memory/12-memories-with-the-message.md).
//!
//! When a person's own message starts a run with `context.suggestMemories` on, vamd asks the
//! memory broker's host-only `suggest` which saved facts fit it. The call starts beside the
//! machine and has [`LIMIT`] from then. A search that fails in any way changes nothing in the run.
//!
//! Nothing here logs the message, a fact's words or the key, and `ledger_note.rs` never imports
//! this module: the plan note holds no memory text.

use std::sync::Arc;
use std::time::Duration;

use prost_types::value::Kind;
use prost_types::Struct;
use vam_spec::harness::Harness;
use vam_spec::v1::CallerContext;

use crate::hsp_store::HspBrokerApproval;
use crate::memory_tool::MEMORY_BROKER;
use crate::own_words::{own_words, Text};
use crate::workflow::SqliteWorkflowStore;

/// The memory broker's host-only export (ME-R403).
pub const SUGGEST_TOOL: &str = "suggest";
/// The time a search has, from the moment it starts, dialing included (ME-R408).
pub(crate) const LIMIT: Duration = Duration::from_millis(1500);
/// What an answer may hold, and what the lines may take (ME-R409).
const MAX_FACTS: usize = 3;
const MAX_FACT_CHARS: usize = 300;
const MAX_LINES_BYTES: usize = 1024;

/// What a search would send, when every gate lets one be made.
pub(crate) struct Question {
    pub(crate) approval: HspBrokerApproval,
    pub(crate) caller: CallerContext,
    /// The person's own words of this run.
    pub(crate) text: String,
}

/// ME-R400 to ME-R403: every gate of a search, in order. `may_use_memory` is the answer of
/// ME-R313 (the run could call `memory` without a card). Every read is strict: an error or an odd
/// value means no search.
pub(crate) fn question(
    store: &SqliteWorkflowStore,
    run_id: &str,
    session_id: &str,
    may_use_memory: bool,
) -> Option<Question> {
    // The switch comes first: with it off nothing else is read.
    if !switch_is_on(store, run_id) || !may_use_memory {
        return None;
    }
    // A person's own run, in no shared App, with a person and an agent.
    let caller = crate::memory_ingest::gated_caller(store, run_id, session_id)?;
    // The lines are taken out of notes by the run's owner, so the stamp must name that person.
    if store.run_owner_user_id(run_id).ok()? != caller.user_id {
        return None;
    }
    // An approval from before `suggest` means no call.
    let approval = store.get_hsp_broker_approval(MEMORY_BROKER).ok()??;
    let tools = &approval.manifest.tools;
    if !approval.enabled || !tools.iter().any(|t| t.tool_name == SUGGEST_TOOL) {
        return None;
    }
    // The stored prompt, never `run_context`'s, which has a default text.
    let inputs = crate::api::run_spec_inputs_from_store(store, run_id);
    let stored = crate::api::extract_prompt_from_inputs(inputs.as_ref());
    let text = own_words(store, run_id, Text::Stored, &stored)?;
    if text.trim().is_empty() {
        return None;
    }
    Some(Question {
        text: text.to_string(),
        approval,
        caller,
    })
}

/// The run's stored harness has `context.suggestMemories` on.
fn switch_is_on(store: &SqliteWorkflowStore, run_id: &str) -> bool {
    let Ok((Some(json), _, _)) = store.get_run_spec_context(run_id) else {
        return false;
    };
    let Ok(spec) =
        vam_spec::encoding::json_to_proto::<vam_spec::v1::RunSpec>("vam.v1.RunSpec", &json)
    else {
        return false;
    };
    Harness::from_inputs(spec.inputs.as_ref()).is_ok_and(|h| h.context.suggest_memories)
}

/// One fact of an answer. No `Debug`: its text is the person's words.
struct Fact {
    id: String,
    scope: String,
    date: String,
    text: String,
}

/// What came back from the service.
enum Answer {
    Facts(Vec<Fact>),
    Refused,
    Unavailable,
    Late,
}

/// How a search ended (ME-R415).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// The ids of the lines, in their order.
    Shown(Vec<String>),
    None,
    Refused,
    Unavailable,
    Late,
}

/// A search that was started and not yet taken. Dropped untaken, its call is ended.
pub(crate) struct Pending {
    store: Arc<SqliteWorkflowStore>,
    run_id: String,
    task: Option<tokio::task::JoinHandle<Answer>>,
}

/// Starts the search of the run's message, beside whatever the caller does next; `None` when no
/// search is to be made (ME-R401). Returns at once.
pub(crate) fn start(
    store: &Arc<SqliteWorkflowStore>,
    run_id: &str,
    session_id: &str,
    may_use_memory: bool,
) -> Option<Pending> {
    start_within(store, run_id, session_id, may_use_memory, LIMIT)
}

fn start_within(
    store: &Arc<SqliteWorkflowStore>,
    run_id: &str,
    session_id: &str,
    may_use_memory: bool,
    limit: Duration,
) -> Option<Pending> {
    let question = question(store, run_id, session_id, may_use_memory)?;
    let deadline = tokio::time::Instant::now() + limit;
    let task = tokio::spawn(ask(
        store.clone(),
        run_id.to_string(),
        session_id.to_string(),
        question,
        deadline,
    ));
    Some(Pending {
        store: store.clone(),
        run_id: run_id.to_string(),
        task: Some(task),
    })
}

impl Pending {
    /// Takes the answer, waiting only for what is left of the search's time. Called before the
    /// task goes to the machine.
    pub(crate) async fn take(mut self) -> Outcome {
        let answer = match self.task.as_mut() {
            // The task itself ends at the deadline.
            Some(task) => task.await.unwrap_or(Answer::Unavailable),
            None => Answer::Unavailable,
        };
        match answer {
            Answer::Facts(facts) => self.keep(facts),
            Answer::Refused => Outcome::Refused,
            Answer::Unavailable => Outcome::Unavailable,
            Answer::Late => Outcome::Late,
        }
    }

    /// What becomes of the facts of a good answer.
    fn keep(&self, facts: Vec<Fact>) -> Outcome {
        let (_, ids) = lines(&facts);
        if ids.is_empty() {
            return Outcome::None;
        }
        Outcome::Shown(ids)
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        if let Some(task) = &self.task {
            task.abort();
        }
    }
}

/// The one call of `suggest`, under the embedding key and usage rules of every `vam.memory` call
/// (MEB-R4 to MEB-R6, MEB-R16, MEB-R17).
async fn ask(
    store: Arc<SqliteWorkflowStore>,
    run_id: String,
    session_id: String,
    question: Question,
    deadline: tokio::time::Instant,
) -> Answer {
    let Question {
        approval,
        caller,
        text,
    } = question;
    let Some(endpoint) = store.get_hsp_broker_endpoint(MEMORY_BROKER).ok().flatten() else {
        return Answer::Unavailable;
    };
    let bindings = crate::memory_embedding::embedding_bindings(&store, &approval, SUGGEST_TOOL);
    let Ok(secrets) = crate::memory_embedding::resolve_embedding_secrets(
        store.host_vault().as_deref(),
        &caller.user_id,
        &bindings,
        &approval.manifest.egress_domains,
    ) else {
        return Answer::Unavailable;
    };
    let request = vam_spec::v1::InvokeRequest {
        resolved_secrets: secrets.clone(),
        session_id,
        run_id: run_id.clone(),
        tool_name: SUGGEST_TOOL.to_string(),
        args: Some(suggest_args(text)),
        context: Some(vam_spec::v1::InvokeContext {
            iteration: 0,
            side_effect: vam_spec::v1::SideEffectClass::ReadOnly as i32,
            timeout_ms: LIMIT.as_millis() as i32,
        }),
        trace_context: Some(vam_telemetry::create_trace_context(Some(&run_id), None)),
        caller_context: Some(caller),
        ..Default::default()
    };
    // One clock rules: the client's own limit is set past it.
    let spare = deadline.saturating_duration_since(tokio::time::Instant::now()) + LIMIT;
    let call = async {
        let mut client = crate::hsp::HspClient::connect_with_timeout(endpoint, spare).await?;
        crate::hsp_registry::HspRegistry::new(&store)
            .invoke_admitted(MEMORY_BROKER, &mut client, request)
            .await
    };
    let mut response = match tokio::time::timeout_at(deadline, call).await {
        Ok(Ok(response)) => response,
        Ok(Err(_)) => return Answer::Unavailable,
        Err(_) => return Answer::Late,
    };
    let Some(result) = response.result.as_mut() else {
        return Answer::Unavailable;
    };
    // `usage` is stripped and recorded against the run before the answer is checked.
    crate::memory_embedding::absorb_usage(&store, &approval.manifest, &run_id, &mut result.output);
    if let Some(error) = &result.error {
        let refused = ["memory_refused:", "memory_scope_refused:"]
            .iter()
            .any(|code| error.message.starts_with(code));
        return if refused {
            Answer::Refused
        } else {
            Answer::Unavailable
        };
    }
    let Some(mut facts) = result.output.as_ref().and_then(checked) else {
        return Answer::Unavailable;
    };
    for fact in &mut facts {
        fact.text = crate::memory_embedding::redact_key(&secrets, std::mem::take(&mut fact.text));
    }
    Answer::Facts(facts)
}

/// `{text}` and nothing else: the ids come from the stamp.
fn suggest_args(text: String) -> Struct {
    let text = prost_types::Value {
        kind: Some(Kind::StringValue(text)),
    };
    Struct {
        fields: [("text".to_string(), text)].into(),
    }
}

/// ME-R409: `{facts: [{id, scope, date, text}]}` of at most three facts, each of the shape it
/// must have. Anything else drops the whole answer.
fn checked(output: &Struct) -> Option<Vec<Fact>> {
    let Some(Kind::ListValue(list)) = output.fields.get("facts")?.kind.as_ref() else {
        return None;
    };
    if output.fields.len() != 1 || list.values.len() > MAX_FACTS {
        return None;
    }
    list.values.iter().map(fact_of).collect()
}

fn fact_of(value: &prost_types::Value) -> Option<Fact> {
    let Some(Kind::StructValue(fields)) = value.kind.as_ref() else {
        return None;
    };
    if fields.fields.len() != 4 {
        return None;
    }
    let string = |key: &str| match fields.fields.get(key)?.kind.as_ref()? {
        Kind::StringValue(s) => Some(s.clone()),
        _ => None,
    };
    let fact = Fact {
        id: string("id")?,
        scope: string("scope")?,
        date: string("date")?,
        text: string("text")?,
    };
    let scope_known =
        ["personal", crate::security::about_you::SCOPE].contains(&fact.scope.as_str());
    let fits = !fact.text.is_empty() && fact.text.chars().count() <= MAX_FACT_CHARS;
    (crate::hook_context::is_fact_id(&fact.id) && scope_known && is_date(&fact.date) && fits)
        .then_some(fact)
}

/// `YYYY-MM-DD`, a day that exists.
fn is_date(date: &str) -> bool {
    let shaped = date.len() == 10
        && date.bytes().enumerate().all(|(at, c)| match at {
            4 | 7 => c == b'-',
            _ => c.is_ascii_digit(),
        });
    shaped && chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").is_ok()
}

/// The text with every line break as a space.
fn one_line(text: &str) -> String {
    text.replace(
        [
            '\n', '\r', '\u{b}', '\u{c}', '\u{85}', '\u{2028}', '\u{2029}',
        ],
        " ",
    )
}

/// One line for each fact, whole lines only, within 1,024 bytes (ME-R409), and the ids of the
/// lines. A line that does not fit is left out; a later, shorter one may still fit.
fn lines(facts: &[Fact]) -> (String, Vec<String>) {
    let mut text = String::new();
    let mut ids = Vec::new();
    for fact in facts {
        let line = format!(
            "- {} ({}, {}): {}",
            fact.id,
            fact.date,
            fact.scope,
            one_line(&fact.text)
        );
        let between = usize::from(!text.is_empty());
        if text.len() + between + line.len() > MAX_LINES_BYTES {
            continue;
        }
        if between == 1 {
            text.push('\n');
        }
        text.push_str(&line);
        ids.push(fact.id.clone());
    }
    (text, ids)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::params;
    use std::sync::Mutex;
    use tokio::time::Instant;
    use vam_spec::v1::{InvokeRequest, InvokeResponse, ToolResult};

    const ID_A: &str = "f_01HZZZZZZZZZZZZZZZZZZZZZZA";
    const ID_B: &str = "f_01HZZZZZZZZZZZZZZZZZZZZZZB";
    const ID_C: &str = "f_01HZZZZZZZZZZZZZZZZZZZZZZC";

    const ASSISTANT: &str = "urn:vam:agent:local.vam.dev/acme/assistant";
    const SESSION: &str = "sess-1";
    const RUN: &str = "run-1";
    const WORDS: &str = "Write the update for the client";

    fn approve(store: &SqliteWorkflowStore, tools: &[&str]) {
        let manifest = vam_spec::v1::CapabilityManifest {
            broker_id: MEMORY_BROKER.into(),
            trust_tier: 2,
            tools: tools
                .iter()
                .map(|name| vam_spec::v1::ToolExport {
                    tool_name: (*name).into(),
                    side_effect: 2,
                    ..Default::default()
                })
                .collect(),
            labels: std::collections::HashMap::from([(
                "vam.host_only".to_string(),
                "recall,ingest,erase,suggest".to_string(),
            )]),
            ..Default::default()
        };
        store.upsert_hsp_broker_approval(&manifest).unwrap();
    }

    const TOOLS: [&str; 5] = ["remember", "recall", "ingest", "erase", SUGGEST_TOOL];

    /// The stored spec of a run whose prompt is `prompt`, with the switch `on`.
    fn spec_json(prompt: &str, on: bool) -> String {
        let resolved = Harness::resolve(&serde_json::json!({"context": {"suggestMemories": on}}));
        let record = Harness::record(&resolved.unwrap()).unwrap();
        let mut inputs = Struct::default();
        inputs.fields.insert(
            "prompt".into(),
            prost_types::Value {
                kind: Some(Kind::StringValue(prompt.into())),
            },
        );
        inputs.fields.insert(
            vam_spec::harness::INPUT_KEY.into(),
            prost_types::Value {
                kind: Some(Kind::StructValue(
                    vam_spec::harness::json_to_struct(&record).unwrap(),
                )),
            },
        );
        let spec = vam_spec::v1::RunSpec {
            thread_id: "th_1".into(),
            inputs: Some(inputs),
            ..Default::default()
        };
        vam_spec::encoding::proto_to_json("vam.v1.RunSpec", &spec).unwrap()
    }

    /// A running run of `ASSISTANT` for `owner`, bound to `session`, with the switch on.
    fn add_run_of(
        store: &SqliteWorkflowStore,
        (run_id, session, owner): (&str, &str, &str),
        source: Option<&str>,
        prompt: &str,
    ) {
        store
            .connection
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO runs (run_id, session_id, state, revision, agent_urn, owner_user_id, \
                 source, spec_json, created_at) VALUES (?1, ?2, 'RUNNING', 1, ?3, ?4, ?5, ?6, 1)",
                params![
                    run_id,
                    session,
                    ASSISTANT,
                    owner,
                    source,
                    spec_json(prompt, true)
                ],
            )
            .unwrap();
    }

    fn add_run(store: &SqliteWorkflowStore, run_id: &str, source: Option<&str>, prompt: &str) {
        add_run_of(store, (run_id, SESSION, "u1"), source, prompt);
    }

    fn sql(store: &SqliteWorkflowStore, statement: &str) {
        store
            .connection
            .lock()
            .unwrap()
            .execute_batch(statement)
            .unwrap();
    }

    fn store() -> SqliteWorkflowStore {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        store.initialize_catalog_schema().unwrap();
        store.create_user("u1", "u1").unwrap();
        approve(&store, &TOOLS);
        store
    }

    /// The words a search for `run` would send, `None` with no search.
    fn searched(store: &SqliteWorkflowStore, run: &str) -> Option<String> {
        question(store, run, SESSION, true).map(|q| q.text)
    }

    #[test]
    fn only_a_persons_message_starts_a_search() {
        let store = store();
        for (n, source) in [None, Some("")].into_iter().enumerate() {
            let run = format!("run-person-{n}");
            add_run(&store, &run, source, WORDS);
            assert_eq!(searched(&store, &run).as_deref(), Some(WORDS), "{source:?}");
        }
        for (n, source) in [
            "broker:vam.schedule",
            "delegate:run-0",
            "report:run-0",
            "request:rq_1",
            "card_refresh:card-1",
            "background:job-1",
            " ",
        ]
        .into_iter()
        .enumerate()
        {
            let run = format!("run-other-{n}");
            add_run(&store, &run, Some(source), WORDS);
            assert_eq!(searched(&store, &run), None, "{source}");
        }
        // A shared App run.
        add_run(&store, "run-app", None, WORDS);
        sql(
            &store,
            "INSERT INTO apps (app_id, owner_user_id, name, kind, agent_urn, created_at) \
             VALUES ('app-1', 'u1', 'App', 'shared', 'urn:x', 1);
             UPDATE runs SET app_id = 'app-1' WHERE run_id = 'run-app';",
        );
        assert_eq!(searched(&store, "run-app"), None);
        // The switch off: no search, whatever else holds.
        add_run(&store, "run-off", None, WORDS);
        store
            .connection
            .lock()
            .unwrap()
            .execute(
                "UPDATE runs SET spec_json = ?1 WHERE run_id = 'run-off'",
                [spec_json(WORDS, false)],
            )
            .unwrap();
        assert_eq!(searched(&store, "run-off"), None);
    }

    /// An inbox row that started `run`.
    fn started_by(store: &SqliteWorkflowStore, run: &str, seq: i64, mode: &str, text: &str) {
        store
            .connection
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO run_inbox (run_id, seq, idempotency_key, mode, state, owner_user_id, \
                 text, started_run_id, created_at) \
                 VALUES ('run-before', ?1, ?2, ?3, 'started', 'u1', ?4, ?5, 1)",
                params![seq, format!("k-{run}-{seq}"), mode, text, run],
            )
            .unwrap();
    }

    #[test]
    fn a_queued_message_searches_when_it_starts() {
        let store = store();
        add_run(&store, RUN, None, WORDS);
        started_by(&store, RUN, 1, "QUEUE", WORDS);
        assert_eq!(searched(&store, RUN).as_deref(), Some(WORDS));
    }

    #[test]
    fn a_steer_that_became_a_run_searches() {
        let store = store();
        let said = ["Make it shorter", "and lead with the numbers"];
        let merged = crate::inbox::join_steers(said);
        add_run(&store, RUN, None, &merged);
        for (seq, text) in said.iter().enumerate() {
            started_by(&store, RUN, seq as i64 + 1, "STEER", text);
        }
        assert_eq!(searched(&store, RUN), Some(merged));
        // The parts are not kept, so an app line further down leaves no words to search with.
        let merged = crate::inbox::join_steers(["Make it shorter", "[App: Notes]\nthis too"]);
        add_run(&store, "run-2", None, &merged);
        for seq in [1, 2] {
            started_by(&store, "run-2", seq + 10, "STEER", "x");
        }
        assert_eq!(searched(&store, "run-2"), None);
    }

    #[test]
    fn an_agent_that_may_not_use_memory_gets_no_search() {
        let store = store();
        add_run(&store, RUN, None, WORDS);
        assert!(question(&store, RUN, SESSION, false).is_none());
        assert!(question(&store, RUN, SESSION, true).is_some());
    }

    #[test]
    fn unreadable_rows_mean_no_search() {
        for broken in [
            "UPDATE runs SET spec_json = '{not json'",
            "UPDATE runs SET spec_json = NULL",
            "UPDATE runs SET spec_json = json_set(spec_json, '$.inputs.harness', 'on')",
            "UPDATE runs SET owner_user_id = NULL",
            "UPDATE runs SET source = x'00'",
            "DELETE FROM runs",
            "DROP TABLE apps",
            "DROP TABLE run_inbox",
            "DROP TABLE threads",
            "UPDATE runs SET mentions = x'00'",
            "UPDATE hsp_broker_approvals SET enabled = 0",
            "DELETE FROM hsp_broker_approvals",
        ] {
            let store = store();
            add_run(&store, RUN, None, WORDS);
            assert!(searched(&store, RUN).is_some(), "{broken}: before");
            sql(&store, "PRAGMA foreign_keys = OFF");
            sql(&store, broken);
            assert_eq!(searched(&store, RUN), None, "{broken}");
        }
    }

    #[test]
    fn only_the_persons_words_are_searched() {
        let store = store();
        for (n, (message, typed)) in crate::own_words::APP_MESSAGES.iter().enumerate() {
            let run = format!("run-{n}");
            add_run(&store, &run, None, message);
            let expected = (!typed.is_empty()).then(|| (*typed).to_string());
            assert_eq!(searched(&store, &run), expected, "{message}");
        }
        // Another input is never sent, and the words go as stored.
        add_run(&store, "run-as-stored", None, "  My client  ");
        sql(
            &store,
            "UPDATE runs SET spec_json = json_set(spec_json, '$.inputs.other', 'a tool result') \
             WHERE run_id = 'run-as-stored'",
        );
        assert_eq!(
            searched(&store, "run-as-stored").as_deref(),
            Some("  My client  ")
        );
    }

    #[test]
    fn an_empty_text_is_not_searched() {
        let store = store();
        for (n, prompt) in ["", " \n\t ", "[App: Notes]\n"].into_iter().enumerate() {
            let run = format!("run-{n}");
            add_run(&store, &run, None, prompt);
            assert_eq!(searched(&store, &run), None, "{prompt:?}");
        }
        // No prompt at all: `run_context` would give a default text, which nobody said.
        add_run(&store, "run-none", None, WORDS);
        sql(
            &store,
            "UPDATE runs SET spec_json = json_remove(spec_json, '$.inputs.prompt')",
        );
        assert_eq!(searched(&store, "run-none"), None);
    }

    #[test]
    fn an_older_approval_means_no_call() {
        let store = store();
        add_run(&store, RUN, None, WORDS);
        assert!(searched(&store, RUN).is_some());
        approve(&store, &["remember", "recall", "ingest", "erase"]);
        assert_eq!(searched(&store, RUN), None);
    }

    // ---- a memory service ----

    type Seen = Arc<Mutex<Vec<InvokeRequest>>>;
    type Reply = Result<InvokeResponse, tonic::Status>;

    fn value(v: serde_json::Value) -> prost_types::Value {
        let kind = match v {
            serde_json::Value::Null => Kind::NullValue(0),
            serde_json::Value::Bool(b) => Kind::BoolValue(b),
            serde_json::Value::Number(n) => Kind::NumberValue(n.as_f64().unwrap()),
            serde_json::Value::String(s) => Kind::StringValue(s),
            serde_json::Value::Array(a) => Kind::ListValue(prost_types::ListValue {
                values: a.into_iter().map(value).collect(),
            }),
            serde_json::Value::Object(o) => Kind::StructValue(Struct {
                fields: o.into_iter().map(|(k, v)| (k, value(v))).collect(),
            }),
        };
        prost_types::Value { kind: Some(kind) }
    }

    fn output(v: serde_json::Value) -> Struct {
        match value(v).kind {
            Some(Kind::StructValue(s)) => s,
            other => panic!("{other:?}"),
        }
    }

    fn answer(v: serde_json::Value) -> Reply {
        Ok(InvokeResponse {
            result: Some(ToolResult {
                output: Some(output(v)),
                error: None,
            }),
            ..Default::default()
        })
    }

    fn error(message: &str) -> Reply {
        Ok(InvokeResponse {
            result: Some(ToolResult {
                output: None,
                error: Some(vam_spec::v1::ErrorStatus {
                    message: message.into(),
                    ..Default::default()
                }),
            }),
            ..Default::default()
        })
    }

    fn fact(id: &str, scope: &str, text: &str) -> serde_json::Value {
        serde_json::json!({"id": id, "scope": scope, "date": "2027-01-15", "text": text})
    }

    fn found(facts: &[serde_json::Value]) -> Reply {
        answer(serde_json::json!({ "facts": facts }))
    }

    /// The facts the service answers when a test does not say otherwise.
    fn two_facts() -> Reply {
        found(&[
            fact(ID_A, "personal", "Client updates: short, numbers first"),
            fact(ID_B, "about_you", "The client is Harbor Foods"),
        ])
    }

    struct Service {
        seen: Seen,
        _dir: tempfile::TempDir,
    }

    impl Service {
        fn calls(&self) -> Vec<InvokeRequest> {
            self.seen.lock().unwrap().clone()
        }
    }

    /// A listening memory broker on `store`; `script` answers every call.
    fn serve(
        store: &SqliteWorkflowStore,
        script: impl Fn(&InvokeRequest) -> Reply + Send + Sync + 'static,
    ) -> Service {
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
        Service { seen, _dir: dir }
    }

    /// A memory broker that never answers.
    fn serve_hanging(store: &SqliteWorkflowStore) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let (sock, _task) =
            crate::hsp_echo::spawn_hanging_echo_unix(dir.path().join("hang.sock")).unwrap();
        store
            .set_hsp_broker_endpoint(MEMORY_BROKER, &crate::hsp::HspEndpoint::Unix(sock))
            .unwrap();
        dir
    }

    /// Answers after `wait`, on a test runtime with several threads.
    fn after(wait: Duration, reply: Reply) -> Reply {
        tokio::task::block_in_place(|| std::thread::sleep(wait));
        reply
    }

    /// A store with one running run whose switch is on.
    fn one_run() -> Arc<SqliteWorkflowStore> {
        let store = store();
        add_run(&store, RUN, None, WORDS);
        Arc::new(store)
    }

    /// Searches for `run` and takes the answer.
    async fn search(store: &Arc<SqliteWorkflowStore>, run: &str) -> Option<Outcome> {
        match start(store, run, SESSION, true) {
            Some(pending) => Some(pending.take().await),
            None => None,
        }
    }

    fn sent_text(request: &InvokeRequest) -> String {
        match request.args.as_ref().unwrap().fields["text"].kind.as_ref() {
            Some(Kind::StringValue(text)) => text.clone(),
            other => panic!("{other:?}"),
        }
    }

    #[tokio::test]
    async fn the_call_holds_the_words_and_the_stamp_only() {
        let store = one_run();
        let service = serve(&store, |_| two_facts());
        let shown = Outcome::Shown(vec![ID_A.into(), ID_B.into()]);
        assert_eq!(search(&store, RUN).await, Some(shown));
        let calls = service.calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].tool_name, SUGGEST_TOOL);
        assert_eq!(calls[0].run_id, RUN);
        let fields = &calls[0].args.as_ref().unwrap().fields;
        assert_eq!(fields.keys().collect::<Vec<_>>(), ["text"]);
        assert_eq!(sent_text(&calls[0]), WORDS);
        let caller = calls[0].caller_context.as_ref().unwrap();
        assert_eq!(
            (caller.user_id.as_str(), caller.agent_urn.as_str()),
            ("u1", ASSISTANT)
        );
        assert!(caller.app_id.is_empty() && caller.run_source.is_empty());
        let context = calls[0].context.as_ref().unwrap();
        assert_eq!(
            context.side_effect,
            vam_spec::v1::SideEffectClass::ReadOnly as i32
        );
        assert_eq!(context.timeout_ms, 1500);
        assert!(calls[0].idempotency_key.is_empty() && calls[0].run_grant.is_none());
    }

    #[tokio::test]
    async fn the_embedding_is_recorded_for_the_run() {
        const KEY: &str = "sk-embedding-live-0123456789";
        let key = crate::memory_embedding::EMBEDDING_KEY;
        let store = one_run();
        let mut manifest = store
            .get_hsp_broker_approval(MEMORY_BROKER)
            .unwrap()
            .unwrap()
            .manifest;
        for tool in &mut manifest.tools {
            tool.required_secrets = vec![key.to_string()];
        }
        manifest.labels.insert(
            crate::memory_embedding::EMBEDDING_MODEL_LABEL.into(),
            "emb".into(),
        );
        manifest.secret_bindings = vec![vam_spec::v1::ManifestSecretBinding {
            logical_name: key.into(),
            vault_key: "openai/api-key".into(),
            required: false,
        }];
        manifest.egress_domains = vec!["api.openai.com".into()];
        store.upsert_hsp_broker_approval(&manifest).unwrap();
        store
            .put_operator_model(
                "op",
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
                    enabled: true,
                    input_modalities: vec!["text".into()],
                    output_modalities: vec!["embedding".into()],
                    unit_prices: Vec::new(),
                },
                false,
            )
            .unwrap();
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
        let service = serve(&store, |_| {
            // The answer repeats the key, as a broken service might.
            answer(serde_json::json!({
                "facts": [fact(ID_A, "personal", &format!("key {KEY}"))],
                "usage": [{"input_tokens": 1500}],
            }))
        });
        let pending = start(&store, RUN, SESSION, true).unwrap();
        assert_eq!(pending.take().await, Outcome::Shown(vec![ID_A.into()]));
        let calls = service.calls();
        assert_eq!(calls[0].resolved_secrets[key], KEY);
        let (model, calls, tokens, role): (String, i64, i64, String) = store
            .connection
            .lock()
            .unwrap()
            .query_row(
                "SELECT model, calls, prompt_tokens, role FROM run_models WHERE run_id = ?1",
                [RUN],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap();
        assert_eq!(
            (model.as_str(), calls, tokens),
            ("text-embedding-3-small", 1, 1500)
        );
        assert_eq!(role, crate::run_facts::ROLE_EMBEDDING);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_start_answers_before_the_search() {
        let store = one_run();
        let _dir = serve_hanging(&store);
        let limit = Duration::from_secs(30);
        let begun = Instant::now();
        let pending = start_within(&store, RUN, SESSION, true, limit);
        assert!(begun.elapsed() < Duration::from_secs(5));
        // The search is under way, and ends with the run when nobody takes it.
        let pending = pending.unwrap();
        assert!(!pending.task.as_ref().unwrap().is_finished());
        drop(pending);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    #[allow(clippy::await_holding_lock)] // one test at a time may point drive9 elsewhere
    async fn a_machine_that_is_ready_waits_no_longer_than_the_limit() {
        use crate::api::prepared_thread as runs;
        const URN: &str = "urn:vam:run:local.vam.dev/acme/limit";
        let root = tempfile::tempdir().unwrap();
        let _env = runs::drive9_env(root.path());
        let store = store();
        add_run(&store, URN, None, WORDS);
        let store = Arc::new(store);
        let _dir = serve_hanging(&store);
        let (manager, mut prompts) = runs::manager(&store);
        let limit = Duration::from_millis(1500);
        let spec = spec_json(WORDS, true);
        let begun = Instant::now();
        let pending = start_within(&store, URN, SESSION, true, limit);
        assert!(pending.is_some());
        let run = tokio::spawn(runs::lifecycle_with_search(
            store.clone(),
            manager,
            (URN, "sess-limit", "ws-limit"),
            spec,
            pending,
        ));
        // The machine is ready at once; the task goes to it when the time is up, not before.
        let prompt = runs::told(&mut prompts).await;
        let waited = begun.elapsed();
        assert_eq!(prompt, "400, by Friday.");
        assert!(waited >= limit, "{waited:?}");
        assert!(waited < limit + Duration::from_secs(2), "{waited:?}");
        run.abort();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_late_answer_is_dropped() {
        let store = one_run();
        let service = serve(&store, |_| after(Duration::from_millis(900), two_facts()));
        let limit = Duration::from_millis(200);
        let pending = start_within(&store, RUN, SESSION, true, limit).unwrap();
        let begun = Instant::now();
        assert_eq!(pending.take().await, Outcome::Late);
        assert!(begun.elapsed() < Duration::from_millis(800));
        // The answer arrives later and is used by nothing.
        tokio::time::sleep(Duration::from_millis(1200)).await;
        assert_eq!(service.calls().len(), 1);
        assert_eq!(crate::hook_context::load_suggested(&store, RUN), None);
    }

    /// An answer that arrived in time is used, however late the machine was ready.
    #[tokio::test]
    async fn an_answer_in_time_is_used_by_a_slow_machine() {
        let store = one_run();
        let _service = serve(&store, |_| two_facts());
        let limit = Duration::from_millis(500);
        let pending = start_within(&store, RUN, SESSION, true, limit).unwrap();
        tokio::time::sleep(limit + Duration::from_millis(300)).await;
        assert!(matches!(pending.take().await, Outcome::Shown(_)));
    }

    #[tokio::test]
    async fn every_failure_sends_the_message_alone() {
        type Script = fn() -> Reply;
        let cases: [(Script, Outcome); 7] = [
            (
                || Err(tonic::Status::internal("boom")),
                Outcome::Unavailable,
            ),
            (
                || error("memory_unavailable: the memory store failed"),
                Outcome::Unavailable,
            ),
            (|| error("something else"), Outcome::Unavailable),
            (|| Ok(InvokeResponse::default()), Outcome::Unavailable),
            (
                || answer(serde_json::json!({"result": "saved"})),
                Outcome::Unavailable,
            ),
            (
                || error("memory_refused: no secrets (locked rule)"),
                Outcome::Refused,
            ),
            (
                || error("memory_scope_refused: no person"),
                Outcome::Refused,
            ),
        ];
        let alone = |store: &SqliteWorkflowStore| {
            assert_eq!(crate::hook_context::load_suggested(store, RUN), None);
            assert_eq!(store.get_run_state(RUN).unwrap(), "RUNNING");
        };
        for (script, outcome) in cases {
            let store = one_run();
            let _service = serve(&store, move |_| script());
            assert_eq!(search(&store, RUN).await, Some(outcome));
            alone(&store);
        }
        // No service at all, and one that stopped.
        let store = one_run();
        assert_eq!(search(&store, RUN).await, Some(Outcome::Unavailable));
        alone(&store);
        let dir = tempfile::tempdir().unwrap();
        let gone = crate::hsp::HspEndpoint::Unix(dir.path().join("gone.sock"));
        store.set_hsp_broker_endpoint(MEMORY_BROKER, &gone).unwrap();
        assert_eq!(search(&store, RUN).await, Some(Outcome::Unavailable));
        alone(&store);
        // A secret the export needs that can't be resolved: nothing is called.
        let store = one_run();
        let service = serve(&store, |_| two_facts());
        let mut manifest = store
            .get_hsp_broker_approval(MEMORY_BROKER)
            .unwrap()
            .unwrap()
            .manifest;
        manifest.tools.last_mut().unwrap().required_secrets = vec!["other".into()];
        manifest.secret_bindings = vec![vam_spec::v1::ManifestSecretBinding {
            logical_name: "other".into(),
            vault_key: "no/such".into(),
            required: true,
        }];
        store.upsert_hsp_broker_approval(&manifest).unwrap();
        assert_eq!(search(&store, RUN).await, Some(Outcome::Unavailable));
        assert!(service.calls().is_empty());
        alone(&store);
        // A service that hangs.
        let store = one_run();
        let _dir = serve_hanging(&store);
        let pending = start_within(&store, RUN, SESSION, true, Duration::from_millis(200));
        assert_eq!(pending.unwrap().take().await, Outcome::Late);
        alone(&store);
    }

    #[tokio::test]
    async fn a_wrong_answer_is_dropped() {
        let good = fact(ID_A, "personal", "Short updates");
        let with = |key: &str, v: serde_json::Value| {
            let mut fact = good.clone();
            fact[key] = v;
            serde_json::json!({"facts": [good, fact]})
        };
        let mut missing = good.clone();
        missing.as_object_mut().unwrap().remove("date");
        let wrong = [
            serde_json::json!({}),
            serde_json::json!({"facts": "none"}),
            serde_json::json!({"facts": [], "more": 1}),
            serde_json::json!({"facts": [good, good, good, good]}),
            serde_json::json!({"facts": ["f_1"]}),
            serde_json::json!({"facts": [missing]}),
            with("extra", "x".into()),
            with("id", "f_1".into()),
            with("id", format!("{ID_A}\n- more").into()),
            with("scope", "space".into()),
            with("date", "2027-13-01".into()),
            with("date", "2027-1-15".into()),
            with("date", "+027-01-15".into()),
            with("text", "".into()),
            with("text", "é".repeat(301).into()),
            with("text", 7.into()),
        ];
        for body in wrong {
            assert!(checked(&output(body.clone())).is_none(), "{body}");
            let store = one_run();
            let reply = body.clone();
            let _service = serve(&store, move |_| answer(reply.clone()));
            assert_eq!(
                search(&store, RUN).await,
                Some(Outcome::Unavailable),
                "{body}"
            );
        }
        // Three facts of 300 characters are within the shape.
        let long = fact(ID_A, "about_you", &"é".repeat(300));
        let body = serde_json::json!({"facts": [long, long, long]});
        assert_eq!(checked(&output(body)).unwrap().len(), 3);
        let none = serde_json::json!({"facts": []});
        assert!(checked(&output(none)).unwrap().is_empty());
        let store = one_run();
        let _service = serve(&store, |_| found(&[]));
        assert_eq!(search(&store, RUN).await, Some(Outcome::None));
    }

    fn a_fact(id: &str, text: &str) -> Fact {
        Fact {
            id: id.into(),
            scope: "personal".into(),
            date: "2027-01-15".into(),
            text: text.into(),
        }
    }

    #[test]
    fn lines_fit_1_kb_and_are_never_cut() {
        let whole = |fact: &Fact| {
            format!(
                "- {} (2027-01-15, personal): {}",
                fact.id,
                one_line(&fact.text)
            )
        };
        // Two bytes a character: the second long fact does not fit, the short one after it does.
        let facts = [
            a_fact(ID_A, &"é".repeat(300)),
            a_fact(ID_B, &"é".repeat(300)),
            a_fact(ID_C, "short"),
        ];
        let (text, ids) = lines(&facts);
        assert_eq!(ids, [ID_A, ID_C]);
        assert_eq!(text, format!("{}\n{}", whole(&facts[0]), whole(&facts[2])));
        assert!(text.len() <= MAX_LINES_BYTES);
        // Exactly 1,024 bytes fit, the break between the lines counted; one more does not.
        let head = whole(&a_fact(ID_A, "")).len();
        let first = a_fact(ID_A, &"a".repeat(300));
        let second = a_fact(ID_B, &"b".repeat(300));
        let used = 2 * (head + 300) + 2;
        let room = MAX_LINES_BYTES - used - head;
        for (extra, kept) in [(0, 3), (1, 2)] {
            let third = a_fact(ID_C, &"c".repeat(room + extra));
            let (text, ids) =
                lines(&[a_fact(ID_A, &first.text), a_fact(ID_B, &second.text), third]);
            assert_eq!(ids.len(), kept);
            assert_eq!(text.len() == MAX_LINES_BYTES, extra == 0);
            assert!(text.len() <= MAX_LINES_BYTES);
        }
        assert_eq!(lines(&[]), (String::new(), Vec::new()));
    }

    #[test]
    fn a_fact_stays_on_one_line() {
        let text = "a\nb\rc\u{b}d\u{c}e\u{85}f\u{2028}g\u{2029}h\r\ni";
        let (line, ids) = lines(&[a_fact(ID_A, text), a_fact(ID_B, "- f_x (y): z")]);
        assert_eq!(ids.len(), 2);
        let rows: Vec<&str> = line.split('\n').collect();
        assert_eq!(
            rows,
            [
                format!("- {ID_A} (2027-01-15, personal): a b c d e f g h  i"),
                format!("- {ID_B} (2027-01-15, personal): - f_x (y): z"),
            ]
        );
        let breaks = ['\r', '\u{b}', '\u{c}', '\u{85}', '\u{2028}', '\u{2029}'];
        assert!(!line.contains(breaks));
    }
}
