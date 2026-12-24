//! Earlier threads as text (read-threads ET2): what vamd answers `read_threads` from.
//!
//! [`view`] turns one thread's records into the shown messages and their pages. This module
//! tells it, from the store, who started each run and which messages the person sent into it.

pub mod view;

use crate::delegation::{
    agent_authors, DELEGATE_SOURCE_PREFIX, REPORT_SOURCE_PREFIX, SCHEDULE_RUN_SOURCE,
};
use crate::workflow::SqliteWorkflowStore;
pub use view::{transcript, Entry, Page, RunFacts, ThreadInput, Transcript, Who, PAGE_BYTES};

/// What the store says about `run_id`, for a reader `owner` of the thread. A run that is not
/// the reader's, or cannot be read, gets nothing attributed to it.
pub fn run_facts(
    store: &SqliteWorkflowStore,
    owner: &str,
    org_admin: bool,
    run_id: &str,
) -> RunFacts {
    let owner = crate::owner::resolved_owner(owner);
    if !store.run_owner_user_id(run_id).is_ok_and(|o| o == owner) {
        return RunFacts::default();
    }
    let steers = store
        .list_inbox_messages(run_id)
        .unwrap_or_default()
        .iter()
        .filter(|r| {
            r.mode == "STEER"
                && r.state == crate::inbox_store::STATE_DELIVERED
                && crate::owner::resolved_owner(&r.owner_user_id) == owner
        })
        .filter_map(|r| view::Fingerprint::parse(r.log_record_id.as_deref()?))
        .collect();
    RunFacts {
        starter: starter(store, owner, org_admin, run_id),
        mention_ids: store.run_mentions(run_id).unwrap_or_default(),
        steers,
    }
}

/// Who a run's first message is from, by its `source`. Only the sources named here are known to
/// carry someone's words.
fn starter(store: &SqliteWorkflowStore, owner: &str, org_admin: bool, run_id: &str) -> Option<Who> {
    let Some(source) = store.run_source(run_id).ok()? else {
        return Some(Who::You);
    };
    if source == SCHEDULE_RUN_SOURCE {
        return Some(Who::Schedule);
    }
    let author = if let Some(id) = source.strip_prefix(crate::requests::REQUEST_SOURCE_PREFIX) {
        // A request that expired or was not delivered is told in vamd's words, not theirs.
        colleague_wrote(store, id)
            .then(|| crate::requests::reply_author(store, &source))
            .flatten()
    } else if source.starts_with(DELEGATE_SOURCE_PREFIX) || source.starts_with(REPORT_SOURCE_PREFIX)
    {
        agent_authors(store, owner, org_admin, [(0, run_id)], |_| true).remove(&0)
    } else {
        None
    };
    author?["label"]
        .as_str()
        .map(|label| Who::Named(label.to_string()))
}

/// Whether the report of request `id` carries the colleague's own words.
fn colleague_wrote(store: &SqliteWorkflowStore, id: &str) -> bool {
    let Ok(connection) = store.connection.lock() else {
        return false;
    };
    let Ok(Some(row)) = crate::requests::get_request_on(&connection, id) else {
        return false;
    };
    row.state == crate::requests::STATE_REPLIED
        || (row.state == crate::requests::STATE_DECLINED
            && row.reason.is_some_and(|r| !r.trim().is_empty()))
}

/// The shown text of one of `owner`'s threads.
pub fn thread_transcript(
    store: &SqliteWorkflowStore,
    owner: &str,
    org_admin: bool,
    input: ThreadInput<'_>,
) -> Transcript {
    transcript(input, |run_id| run_facts(store, owner, org_admin, run_id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inbox_store::NewInboxRow;
    use crate::thread_recorder::{RecorderScope, ThreadRecorder};
    use rusqlite::params;
    use std::sync::Arc;
    use vam_inference::{ExchangeObserver, ExchangeRequest, ExchangeResponse};
    use vam_spec::compaction as cmp;
    use vam_spec::v1::{ChatMessage, TokenUsage, ToolCall};
    use vam_storage::prompt_store::PromptStore;
    use vam_storage::thread_log::{
        kind, message_body, read_all_records, Integrity, LogMessage, NewRecord, Record,
        ThreadStore, TreeThreadStore, MAIN_LANE,
    };
    use vam_storage::Drive9Layout;

    const THREAD: &str = "th_1";
    const OWNER: &str = "u1";

    /// A thread's tree and the store that knows its runs.
    struct World {
        dir: tempfile::TempDir,
        store: SqliteWorkflowStore,
    }

    impl World {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            std::fs::create_dir_all(dir.path().join("materialized")).unwrap();
            let store = SqliteWorkflowStore::in_memory().unwrap();
            store.create_user(OWNER, "ada").unwrap();
            store.create_user("u2", "bo").unwrap();
            Self { dir, store }
        }

        fn sql(&self, sql: &str, args: impl rusqlite::Params) {
            let connection = self.store.connection.lock().unwrap();
            connection.execute(sql, args).unwrap();
        }

        fn run(&self, run: &str, owner: &str, source: Option<&str>) {
            self.store
                .persist_run_spec_with_owner(
                    run,
                    "{}",
                    Some("sess"),
                    "urn:vam:agent:a",
                    Some(run),
                    "p",
                    owner,
                )
                .unwrap();
            self.sql(
                "UPDATE runs SET source = ?2 WHERE run_id = ?1",
                params![run, source],
            );
        }

        fn tree(&self) -> TreeThreadStore {
            TreeThreadStore::new(self.dir.path().join("materialized"))
        }

        /// The recorder of a new session running `run`.
        fn recorder(&self, run: &str) -> ThreadRecorder {
            let layout = Drive9Layout::new(self.dir.path().join("drive9"));
            let scope = RecorderScope {
                workspace_id: "ws-1".into(),
                thread_ref: THREAD.into(),
                run_id: run.into(),
                agent_urn: "urn:vam:agent:a".into(),
                prompts: PromptStore::new(&layout, "ws-1").unwrap(),
            };
            ThreadRecorder::with_resolver(
                "sess".into(),
                self.dir.path().join("materialized"),
                Arc::new(move || Ok(scope.clone())),
            )
            .with_resample_policy(Arc::new(|| true))
        }

        fn records(&self) -> (Vec<Record>, Integrity) {
            read_all_records(&self.tree(), THREAD).unwrap()
        }

        fn read(&self) -> Transcript {
            let (records, integrity) = self.records();
            thread_transcript(
                &self.store,
                OWNER,
                false,
                ThreadInput {
                    records: &records,
                    broken: integrity != Integrity::Ok,
                    timeline: &[],
                },
            )
        }

        /// A message sent into `run`, marked delivered. Returns what the guest is given.
        fn steer(&self, run: &str, owner: &str, text: &str, tags: &[&str]) -> String {
            let tags: Vec<String> = tags.iter().map(|t| t.to_string()).collect();
            let row = self
                .store
                .insert_inbox_message(&NewInboxRow {
                    run_id: run.into(),
                    mode: "STEER".into(),
                    idempotency_key: format!("{run}-{text}-{}", self.records().0.len()),
                    owner_user_id: owner.into(),
                    text: text.into(),
                    thread_ref: THREAD.into(),
                    workspace_id: "ws-1".into(),
                    queued_spec_json: None,
                    mentions: crate::mentions::ids_to_json(&tags),
                })
                .unwrap();
            let given = crate::mentions::delivered_text(&self.store, text, &tags);
            self.store.mark_steers_delivered(run, row.seq).unwrap();
            given
        }
    }

    fn msg(role: &str, content: &str) -> ChatMessage {
        ChatMessage {
            role: role.into(),
            content: content.into(),
            tool_calls: vec![],
            tool_call_id: String::new(),
            images: Vec::new(),
            tool_references: Vec::new(),
        }
    }

    fn call(id: &str, name: &str, arguments: &str) -> ToolCall {
        ToolCall {
            id: id.into(),
            name: name.into(),
            arguments: arguments.into(),
        }
    }

    fn result(id: &str, content: &str) -> ChatMessage {
        ChatMessage {
            tool_call_id: id.into(),
            ..msg("tool", content)
        }
    }

    fn request(rest: &[ChatMessage]) -> ExchangeRequest {
        let mut messages = vec![msg("system", "SECRET-SYSTEM")];
        messages.extend_from_slice(rest);
        ExchangeRequest {
            exchange_id: 1,
            messages,
            tools: vec![],
            model: vam_inference::ModelCatalogEntry {
                provider: "mock".into(),
                model_name: "mock-model".into(),
                supports_tools: true,
                ..Default::default()
            },
            context_hint: None,
        }
    }

    fn response(text: &str, calls: Vec<ToolCall>) -> ExchangeResponse {
        ExchangeResponse {
            exchange_id: 1,
            text: text.into(),
            tool_calls: calls,
            usage: Some(TokenUsage {
                prompt_tokens: 10,
                completion_tokens: 2,
                total_tokens: 12,
                ..Default::default()
            }),
            reasoning: None,
            reasoning_bytes: 0,
        }
    }

    /// A guest talking to its model through the recorder.
    struct Task {
        recorder: ThreadRecorder,
        messages: Vec<ChatMessage>,
    }

    impl Task {
        /// Starts a run: `history` is what the thread held, `instruction` what the guest sends
        /// for the prompt.
        async fn start(
            world: &World,
            run: &str,
            history: &[ChatMessage],
            prompt: &str,
            instruction: &str,
        ) -> Self {
            let recorder = world.recorder(run);
            recorder
                .record_task_start(prompt, "mock", "d", false, None)
                .await;
            let mut messages = history.to_vec();
            messages.push(msg("user", instruction));
            Self { recorder, messages }
        }

        fn user(&mut self, content: &str) {
            self.messages.push(msg("user", content));
        }

        fn result(&mut self, id: &str, content: &str) {
            self.messages.push(result(id, content));
        }

        async fn send(&self) {
            self.recorder
                .on_request(request(&self.messages))
                .await
                .unwrap();
        }

        async fn reply(&mut self, text: &str, calls: Vec<ToolCall>) {
            self.send().await;
            self.recorder
                .on_response(response(text, calls.clone()))
                .await;
            self.messages.push(ChatMessage {
                tool_calls: calls,
                ..msg("assistant", text)
            });
        }

        /// The summary exchange that compacts everything before `keep`.
        async fn compact(&mut self, keep: usize, summary: &str) {
            let mut rest = self.messages.clone();
            rest.push(cmp::instruction_message(None));
            let mut req = request(&rest);
            req.context_hint = Some(vam_spec::v1::ContextHint {
                lane: vam_spec::v1::context_hint::Lane::Summary as i32,
                keep_from_index: keep as u32,
                keep_from_msg_sha256: cmp::message_digest(&self.messages[keep]),
                reason: "tokens".into(),
            });
            self.recorder.on_request(req).await.unwrap();
            self.recorder.on_response(response(summary, vec![])).await;
            let mut next = vec![cmp::summary_message(summary, &self.messages[..keep])];
            next.extend_from_slice(&self.messages[keep..]);
            self.messages = next;
        }
    }

    fn kinds_of(world: &World, wanted: &str) -> Vec<Record> {
        let records = world.records().0;
        records.into_iter().filter(|r| r.kind == wanted).collect()
    }

    fn rollback_reasons(world: &World) -> Vec<String> {
        let reason = |r: &Record| r.body.as_ref()?["reason"].as_str().map(str::to_string);
        kinds_of(world, kind::ROLLBACK)
            .iter()
            .filter_map(reason)
            .collect()
    }

    #[tokio::test]
    async fn a_thread_shows_only_what_people_and_agents_wrote() {
        let w = World::new();
        let bo: Vec<String> = vec!["u2".into()];
        w.store.set_display_name("u2", Some("Bo")).unwrap();

        // Removed text, and a side lane. First, so its prompt is a message record of its own.
        w.run("r9", OWNER, None);
        Task::start(&w, "r9", &[], "SECRET-REMOVED", "SECRET-REMOVED")
            .await
            .send()
            .await;
        let target = w.records().0.last().unwrap().id.clone();
        let mut side = NewRecord::new(
            kind::MESSAGE,
            "broker",
            message_body(
                &LogMessage::from_wire(&wire("assistant", "SECRET-LANE")),
                None,
            ),
        );
        side.lane = "advisor".into();
        side.run = "r9".into();
        let redact = NewRecord::new(kind::REDACT, "host", serde_json::json!({"target": target}));
        w.tree().append(THREAD, vec![redact, side]).unwrap();

        // A person's run that tags a colleague, with a playbook text the guest adds.
        w.run("r1", OWNER, None);
        w.store.set_run_mentions("r1", &bo).unwrap();
        let prompt = crate::mentions::delivered_text(&w.store, "Plan the trip", &bo);
        assert!(prompt.contains("[vam: mentioned Bo"));
        let instruction = format!("Task: {prompt}\n\nGuidance for this task:\nSECRET-PLAYBOOK");
        let mut t = Task::start(&w, "r1", &[], &prompt, &instruction).await;
        t.reply(
            "I'll write it.",
            vec![call("c1", "write_file", "{\"content\":\"SECRET-ARGS\"}")],
        )
        .await;
        t.result("c1", "SECRET-RESULT");
        t.user("SECRET-NUDGE continue the task");
        t.reply("", vec![call("c2", "read_file", "{}")]).await;
        t.result("c2", "SECRET-RESULT");
        // One message sent while it worked, then two joined by the guest, one with a tag.
        let hotel = w.steer("r1", OWNER, "Also book a hotel", &[]);
        t.user(&hotel);
        t.user("SECRET-LOOP-WARNING");
        t.reply("Sure.", vec![call("c3", "list_files", "{}")]).await;
        t.result("c3", "SECRET-RESULT");
        let car = w.steer("r1", OWNER, "and a car\n\nfor two", &[]);
        let tagged = w.steer("r1", OWNER, "ask Bo too", &["u2"]);
        t.user(&crate::inbox::join_steers([car.as_str(), tagged.as_str()]));
        // Delivered before vamd kept fingerprints, and sent by someone else.
        let old = w.steer("r1", OWNER, "SECRET-UNMARKED", &[]);
        w.sql(
            "UPDATE run_inbox SET log_record_id = NULL WHERE run_id = 'r1' AND seq = ?1",
            params![4],
        );
        t.user(&old);
        t.reply("", vec![]).await;
        let theirs = w.steer("r1", "u2", "SECRET-NOT-MINE", &[]);
        t.user(&theirs);
        // An automatic summary, reasoning, and the closing summary of `task_complete`.
        t.compact(t.messages.len() - 1, "SECRET-SUMMARY").await;
        t.send().await;
        let mut last = response(
            "",
            vec![call("c4", "task_complete", "{\"summary\":\"Booked.\"}")],
        );
        last.reasoning = Some("SECRET-REASONING".into());
        t.recorder.on_response(last).await;

        // A schedule's run.
        w.run("r2", OWNER, Some(SCHEDULE_RUN_SOURCE));
        let mut t = Task::start(&w, "r2", &[], "Send the report", "Send the report").await;
        t.reply("Sent.", vec![]).await;

        // A sub-agent's report and a colleague's reply.
        w.run("r3", OWNER, Some("report:child-1"));
        w.sql(
            "INSERT INTO delegations (child_run_id, parent_run_id, parent_space_id,
                 parent_thread_id, owner_user_id, agent_urn, title, request_digest, state,
                 created_at, report_run_id)
             VALUES ('child-1', 'r1', 's', 't', 'u1', 'urn:vam:agent:helper', 'x', 'd', 'done',
                 1, 'r3')",
            [],
        );
        Task::start(&w, "r3", &[], "The hotel is booked.", "x")
            .await
            .send()
            .await;
        w.run("r4", OWNER, Some("request:rq-1"));
        w.sql(
            "INSERT INTO requests (request_id, from_user_id, from_run_id, from_space_id,
                 from_thread_id, to_user_id, to_space_id, to_thread_id, message,
                 message_digest, state, created_at)
             VALUES ('rq-1', 'u1', 'r1', 's', 't', 'u2', 's2', 't2', 'm', 'd', 'replied', 1)",
            [],
        );
        Task::start(&w, "r4", &[], "Yes, I can drive.", "x")
            .await
            .send()
            .await;

        // A request nobody answered: its report is vamd's words.
        w.run("r10", OWNER, Some("request:rq-2"));
        w.sql(
            "INSERT INTO requests (request_id, from_user_id, from_run_id, from_space_id,
                 from_thread_id, to_user_id, to_space_id, to_thread_id, message,
                 message_digest, state, created_at)
             VALUES ('rq-2', 'u1', 'r1', 's', 't', 'u2', 's2', 't2', 'm', 'd', 'expired', 1)",
            [],
        );
        Task::start(&w, "r10", &[], "SECRET-EXPIRED", "x")
            .await
            .send()
            .await;

        // Nobody's words: another trigger, another owner's run, a run given no prompt, a run
        // vamd does not know.
        w.run("r5", OWNER, Some("broker:vam.webhook"));
        w.run("r6", "u2", None);
        w.run("r7", OWNER, None);
        for (run, prompt) in [
            ("r5", "SECRET-WEBHOOK"),
            ("r6", "SECRET-FOREIGN"),
            ("r7", crate::run_context::DEFAULT_RUN_PROMPT),
            ("r8", "SECRET-UNKNOWN"),
        ] {
            Task::start(&w, run, &[], prompt, prompt).await.send().await;
        }

        let shown = w.read();
        let expected = [
            "You: Plan the trip",
            "Agent: I'll write it.",
            "tools used: write_file, read_file",
            "You: Also book a hotel",
            "Agent: Sure.",
            "tools used: list_files",
            "You: and a car\n\nfor two",
            "You: ask Bo too",
            "Agent: Booked.",
            "Schedule: Send the report",
            "Agent: Sent.",
            "urn:vam:agent:helper: The hotel is booked.",
            "Bo: Yes, I can drive.",
        ]
        .join("\n\n");
        assert_eq!(shown.text(), expected);
        assert!(!shown.text().contains("SECRET"));
        assert_eq!(shown.messages().count(), 11);
        let first = shown.messages().next().unwrap();
        assert_eq!(first.who, Who::You);
        assert!(first.at.ends_with('Z'), "{}", first.at);
    }

    fn wire(role: &str, content: &str) -> vam_storage::thread_log::WireMessage {
        vam_storage::thread_log::WireMessage {
            role: role.into(),
            content: content.into(),
            tool_calls: Vec::new(),
            tool_call_id: String::new(),
            images: Vec::new(),
            tool_references: Vec::new(),
        }
    }

    #[tokio::test]
    async fn a_turn_saved_again_is_shown_once_at_its_first_place() {
        let w = World::new();
        for run in ["r1", "r2", "r3", "r4", "r5", "r6"] {
            w.run(run, OWNER, None);
        }
        let mut t = Task::start(&w, "r1", &[], "A", "A").await;
        t.reply("one", vec![call("c1", "write_file", "{}")]).await;
        t.result("c1", "a long result");
        let steer = w.steer("r1", OWNER, "carry on", &[]);
        t.user(&steer);
        t.reply("two", vec![]).await;

        // Rollback: an earlier result was cleared, so the turns after it are saved again.
        let mut history = t.messages.clone();
        history[2] = result("c1", "[cleared]");
        let mut t = Task::start(&w, "r2", &history, "A", "A").await;
        // The same words sent twice by the person are not a copy.
        t.reply("three", vec![]).await;
        assert_eq!(rollback_reasons(&w), ["prefix_mismatch"]);
        let once = [
            "You: A",
            "Agent: one",
            "tools used: write_file",
            "You: carry on",
            "Agent: two",
            "You: A",
            "Agent: three",
        ]
        .join("\n\n");
        assert_eq!(w.read().text(), once);

        // Rebase: the thread is compacted, then a kept result is rewritten. The first message
        // saved again is the one in the compaction record's `summary`.
        let mut t = Task::start(&w, "r3", &t.messages, "B", "B").await;
        t.reply("", vec![call("c5", "read_file", "{}")]).await;
        t.result("c5", "a long result");
        t.reply("four", vec![]).await;
        let keep = t.messages.len() - 3;
        t.user("SECRET-NUDGE");
        t.compact(keep, "SECRET-SUMMARY").await;
        t.send().await;
        let mut history = t.messages.clone();
        history[2] = result("c5", "[cleared]");
        let mut t = Task::start(&w, "r4", &history, "C", "C").await;
        t.send().await;
        let rebased = kinds_of(&w, kind::COMPACTION)
            .iter()
            .any(|r| r.body.as_ref().unwrap()["reason"] == cmp::REASON_REBASE);
        assert!(rebased);
        let after_rebase = [
            once.as_str(),
            "You: B",
            "tools used: read_file",
            "Agent: four",
            "You: C",
        ]
        .join("\n\n");
        assert_eq!(w.read().text(), after_rebase);

        // A resample: the discarded reply is never shown.
        t.send().await;
        let bad = call("c6", "read_file", "{\"path\": ");
        t.recorder
            .on_response(response("DISCARDED", vec![bad]))
            .await;
        let mut again = request(&t.messages);
        again.context_hint = Some(vam_spec::v1::ContextHint {
            lane: vam_spec::v1::context_hint::Lane::Main as i32,
            reason: "resample".into(),
            ..Default::default()
        });
        t.recorder.on_request(again).await.unwrap();
        t.recorder.on_response(response("good", vec![])).await;
        t.messages.push(msg("assistant", "good"));
        assert_eq!(
            rollback_reasons(&w).last().map(String::as_str),
            Some(cmp::REASON_RESAMPLE)
        );
        let resampled = format!("{after_rebase}\n\nAgent: good");
        assert_eq!(w.read().text(), resampled);

        // A turn that was set aside and never saved again is still shown; matching stops at
        // the first difference.
        let mut t2 = Task::start(&w, "r5", &t.messages, "D", "D").await;
        t2.reply("five", vec![]).await;
        t2.reply("six", vec![]).await;
        let cut = t2.messages.len() - 2;
        t2.messages.truncate(cut);
        t2.messages.push(msg("assistant", "seven"));
        t2.messages.push(msg("assistant", "six"));
        t2.send().await;
        let set_aside = format!(
            "{resampled}\n\nYou: D\n\nAgent: five\n\nAgent: six\n\nAgent: seven\n\nAgent: six"
        );
        assert_eq!(w.read().text(), set_aside);

        // A record that names where it came from is always a copy.
        let mut body = message_body(&LogMessage::from_wire(&wire("assistant", "COPIED")), None);
        body["origin"] = serde_json::json!({"seq": 1});
        let mut copied = NewRecord::new(kind::MESSAGE, "broker", body);
        copied.run = "r6".into();
        w.tree().append(THREAD, vec![copied]).unwrap();
        assert_eq!(w.read().text(), set_aside);
    }

    #[tokio::test]
    async fn an_old_timeline_and_a_broken_log_show_what_can_be_read() {
        let w = World::new();
        for run in ["old-1", "old-2", "r1", "r2"] {
            w.run(run, OWNER, None);
        }
        let root = w.dir.path().join("materialized");
        let turn = |run: &str, prompt: &str, answer: &str| {
            vam_storage::append_turn(&root, THREAD, run, prompt, answer, "mock", "h", None, None)
                .unwrap();
        };
        turn("old-1", "First", "Done.");
        turn("old-2", "Second", crate::api::TURN_STOPPED_ANSWER);
        let timeline = vam_storage::read_timeline(&root, THREAD).unwrap();
        let read = |records: &[Record], broken: bool, timeline: &[vam_storage::TurnRecord]| {
            let input = ThreadInput {
                records,
                broken,
                timeline,
            };
            thread_transcript(&w.store, OWNER, false, input)
        };
        let old = "You: First\n\nAgent: Done.\n\nYou: Second";
        let shown = read(&[], false, &timeline);
        assert_eq!(shown.text(), old);
        assert!(shown.messages().all(|m| m.at.ends_with('Z')));

        // The thread goes on with a log: the turns from before it stay, its own are not
        // shown twice. The replayed history the guest sends is not the person's message.
        let replay = "Previous conversation:\nUser: First\n\nThird";
        let mut t = Task::start(&w, "r1", &[], "Third", replay).await;
        t.reply("Three.", vec![]).await;
        turn("r1", "Third", "Three.");
        let mut t = Task::start(&w, "r2", &t.messages, "Fourth", "Fourth").await;
        t.reply("Four.", vec![]).await;
        let timeline = vam_storage::read_timeline(&root, THREAD).unwrap();
        let whole = format!("{old}\n\nYou: Third\n\nAgent: Three.\n\nYou: Fourth\n\nAgent: Four.");
        let (records, integrity) = w.records();
        assert_eq!(integrity, Integrity::Ok);
        assert_eq!(read(&records, false, &timeline).text(), whole);

        // Broken partway: the part that checks out, then the line.
        let log = root.join(".vam/threads").join(THREAD).join("log");
        let segment = std::fs::read_dir(log)
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|p| p.extension().is_some_and(|x| x == "jsonl"))
            .unwrap();
        let text = std::fs::read_to_string(&segment).unwrap();
        std::fs::write(&segment, text.replace("Four.", "Five.")).unwrap();
        let (records, integrity) = w.records();
        assert_ne!(integrity, Integrity::Ok);
        let shown = read(&records, true, &[]);
        let part = "You: Third\n\nAgent: Three.\n\nYou: Fourth";
        assert_eq!(shown.text(), format!("{part}\n\n{}", view::BROKEN_LINE));
        assert_eq!(shown.messages().count(), 3);

        // Nothing checks out: nothing is shown, and no older copy stands in.
        assert_eq!(read(&[], true, &timeline).text(), "");
    }

    /// A transcript of agent messages of these sizes, in multi-byte characters.
    fn transcript_of(sizes: &[usize]) -> Transcript {
        let records: Vec<NewRecord> = sizes
            .iter()
            .enumerate()
            .map(|(n, size)| {
                let unit = ["a", "é", "€", "😀"][n % 4];
                let mut text = unit.repeat(size / unit.len());
                text.push_str(&"z".repeat(size % unit.len()));
                NewRecord::new(
                    kind::MESSAGE,
                    "broker",
                    message_body(&LogMessage::from_wire(&wire("assistant", &text)), None),
                )
            })
            .collect();
        let dir = tempfile::tempdir().unwrap();
        let tree = TreeThreadStore::new(dir.path());
        tree.append(THREAD, records).unwrap();
        let (records, _) = read_all_records(&tree, THREAD).unwrap();
        assert!(records.iter().all(|r| r.lane == MAIN_LANE));
        transcript(
            ThreadInput {
                records: &records,
                broken: false,
                timeline: &[],
            },
            |_| RunFacts::default(),
        )
    }

    #[test]
    fn the_pages_join_to_the_whole_thread() {
        let label = "Agent: ".len();
        let full = PAGE_BYTES - label;
        let cases: [&[usize]; 8] = [
            &[1],
            &[full],
            &[full + 1],
            &[10, full - 8, 3],
            &[10, 40_000],
            &[40_000, 10],
            &[5_000, 7_001, 6_003, 9_999, 1, 16_383, 17, 33_000, 2],
            &[300; 200],
        ];
        for sizes in cases {
            let t = transcript_of(sizes);
            let whole = t.text();
            let at = |page: &Page<'_>| page.text.as_ptr() as usize - whole.as_ptr() as usize;

            // The newest page ends at the end and starts at a message when one fits.
            let newest = t.page(None).unwrap();
            assert!(newest.text.len() <= PAGE_BYTES && newest.more.is_none());
            assert!(whole.ends_with(newest.text), "{sizes:?}");
            if sizes.last().is_some_and(|last| last + label <= PAGE_BYTES) {
                assert!(newest.text.starts_with("Agent: "), "{sizes:?}");
            } else {
                assert!(newest.text.len() > PAGE_BYTES - 4, "{sizes:?}");
            }

            // Back through `earlier`: each page reaches the one after it.
            let (mut start, mut earlier) = (at(&newest), newest.earlier);
            assert_eq!(earlier.is_some(), start > 0);
            while let Some(offset) = earlier {
                let page = t.page(Some(offset)).unwrap();
                assert!(page.text.len() <= PAGE_BYTES);
                assert!(at(&page) < start, "{sizes:?}");
                assert!(at(&page) + page.text.len() >= start, "{sizes:?}");
                (start, earlier) = (at(&page), page.earlier);
            }
            assert_eq!(start, 0, "{sizes:?}");

            // Forward through `more`: the pages are the text.
            let (mut joined, mut offset) = (String::new(), 0);
            loop {
                let page = t.page(Some(offset)).unwrap();
                assert!(page.text.len() <= PAGE_BYTES);
                joined.push_str(page.text);
                match page.more {
                    Some(next) => offset = next,
                    None => break,
                }
            }
            assert_eq!(joined, whole, "{sizes:?}");
            assert!(t.page(Some(whole.len())).is_none());
        }

        // An offset inside a character starts at that character; markers frame the page.
        let mut t = transcript_of(&[40_000, 40_000]);
        let inside = t.text().find('é').unwrap() + 1;
        assert!(t.page(Some(inside)).unwrap().text.starts_with('é'));
        t.older_unread = true;
        let page = t.page(Some(20_000)).unwrap();
        let (earlier, more) = (page.earlier.unwrap(), page.more.unwrap());
        let rendered = page.render();
        assert!(rendered.starts_with(&format!(
            "{}\n[earlier: offset {earlier}]\n",
            view::OLDER_UNREAD_LINE
        )));
        assert!(rendered.ends_with(&format!("\n[more: offset {more}]")));
    }
}
