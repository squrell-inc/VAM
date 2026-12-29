//! Memories with the message (spec/features/memory/12-memories-with-the-message.md).
//!
//! When a person's own message starts a run with `context.suggestMemories` on, vamd asks the
//! memory broker's host-only `suggest` which saved facts fit it.
//!
//! Nothing here logs the message, a fact's words or the key, and `ledger_note.rs` never imports
//! this module: the plan note holds no memory text.

use vam_spec::harness::Harness;
use vam_spec::v1::CallerContext;

use crate::hsp_store::HspBrokerApproval;
use crate::memory_tool::MEMORY_BROKER;
use crate::own_words::{own_words, Text};
use crate::workflow::SqliteWorkflowStore;

/// The memory broker's host-only export (ME-R403).
pub const SUGGEST_TOOL: &str = "suggest";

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

#[cfg(test)]
mod tests {
    use super::*;
    use prost_types::value::Kind;
    use prost_types::Struct;
    use rusqlite::params;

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
}
