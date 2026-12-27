//! Thread read API: a workspace's conversations, read from the thread log
//! (`/v1/workspaces/:id/threads`). Workspace access is conversation access
//! (locked decision 23), so auth and id resolution match the workspace files API.
//!
//! Source: while a session holds the workspace the live session tree is read
//! (records appear per round), else Drive9 HEAD. A thread the live tree does not
//! hold falls back to HEAD. Tool and user content is returned as data; system
//! prompt and tool definitions are only ever digests in the log.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::get;
use axum::Router;
use serde_json::{json, Map, Value};
use vam_spec::v1::VamErrorCode;
use vam_storage::thread_log::{
    assemble_context, kind, records_without_rollbacks, HeadThreadReader, Integrity, LogMessage,
    Origin, Part, Record, ThreadLogError, ThreadLogReader, ThreadSummary, TreeThreadStore,
    MAIN_LANE,
};
use vam_storage::vam_dir::{THREADS_DIR, VAM_DIR};
use vam_storage::{sanitize_thread_id, ChunkStore, Drive9Layout, ManifestManager, TurnRecord};

use crate::api::auth::AuthContext;
use crate::api::error::ApiError;
use crate::api::{drive9_root, ensure_ready, json_http_response, AppState};
use crate::error::OrchestratorError;

const SCOPE: &str = "sessions:write";

/// Messages per page: default and cap.
pub const DEFAULT_LIMIT: usize = 100;
pub const MAX_LIMIT: usize = 500;
/// A page stops once its serialized records pass this many bytes.
pub const PAGE_BYTE_BUDGET: usize = 8 * 1024 * 1024;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/workspaces/{id}/threads", get(list_threads))
        .route("/v1/workspaces/{id}/threads/{thread}", get(get_thread))
        .route(
            "/v1/workspaces/{id}/threads/{thread}/messages",
            get(list_messages),
        )
}

// ---------------------------------------------------------------------------
// Sources

/// Where a request reads from.
#[derive(Clone)]
pub(crate) enum Plan {
    /// Live session tree (`.../materialized`), HEAD behind it per thread.
    Live(PathBuf),
    Head,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Source {
    Live,
    Head,
}

impl Source {
    fn as_str(self) -> &'static str {
        match self {
            Source::Live => "live",
            Source::Head => "head",
        }
    }
}

/// What the endpoints need from either backend.
trait Access: ThreadLogReader {
    fn timeline(&self, thread: &str) -> Result<Vec<TurnRecord>, ThreadLogError>;
}

impl Access for TreeThreadStore {
    fn timeline(&self, thread: &str) -> Result<Vec<TurnRecord>, ThreadLogError> {
        TreeThreadStore::timeline(self, thread)
    }
}

impl Access for HeadThreadReader<'_> {
    fn timeline(&self, thread: &str) -> Result<Vec<TurnRecord>, ThreadLogError> {
        HeadThreadReader::timeline(self, thread)
    }
}

fn with_head<T>(
    workspace_id: &str,
    f: impl FnOnce(&dyn Access, Option<String>) -> Result<T, ThreadLogError>,
) -> Result<T, ThreadLogError> {
    let layout = Drive9Layout::new(drive9_root());
    let chunks = ChunkStore::new(layout.clone());
    let manifests = ManifestManager::new(layout, chunks.clone());
    let head = manifests
        .read_head(workspace_id)
        .map_err(|e| ThreadLogError::Corrupt(e.to_string()))?;
    let reader = HeadThreadReader::new(&manifests, &chunks, workspace_id);
    f(&reader, head)
}

pub(crate) fn live_plan(state: &AppState, workspace_id: &str) -> Result<Plan, OrchestratorError> {
    live_plan_in(&state.store, workspace_id)
}

/// [`live_plan`] from the store alone, for the run-end hook of a tool card refresh.
pub(crate) fn live_plan_in(
    store: &crate::workflow::SqliteWorkflowStore,
    workspace_id: &str,
) -> Result<Plan, OrchestratorError> {
    if let Some(active) = super::find_active_session_on_workspace(store, workspace_id)? {
        let tree = Drive9Layout::new(drive9_root())
            .session_dir(&active.session_id)
            .join("materialized");
        if tree.join(VAM_DIR).join(THREADS_DIR).is_dir() {
            return Ok(Plan::Live(tree));
        }
    }
    Ok(Plan::Head)
}

fn map_log_error(err: ThreadLogError) -> ApiError {
    match err {
        ThreadLogError::InvalidThread(msg) => OrchestratorError::InvalidContract(msg).into(),
        ThreadLogError::NotFound(msg) => OrchestratorError::NotFound(msg).into(),
        ThreadLogError::UnsupportedVersion { seq, version } => ApiError {
            denials: Vec::new(),
            status: StatusCode::UNPROCESSABLE_ENTITY,
            code: VamErrorCode::InvalidArgument,
            message: format!("thread log record {seq} has unsupported version {version}"),
            retryable: false,
        },
        other => OrchestratorError::Core(other.to_string()).into(),
    }
}

fn join_error(err: tokio::task::JoinError) -> ApiError {
    OrchestratorError::Core(format!("thread read task: {err}")).into()
}

fn thread_id(raw: &str) -> Result<String, ApiError> {
    sanitize_thread_id(raw).map_err(|e| OrchestratorError::InvalidContract(e.to_string()).into())
}

fn respond(value: Value) -> Result<Response, ApiError> {
    let body = serde_json::to_string(&value)
        .map_err(|e| OrchestratorError::Core(format!("thread json: {e}")))?;
    Ok(json_http_response(StatusCode::OK, body))
}

// ---------------------------------------------------------------------------
// Views

fn head_json(head: &Option<vam_storage::thread_log::LogHead>) -> Value {
    match head {
        Some(h) => json!({"seq": h.seq, "digest": h.digest}),
        None => Value::Null,
    }
}

fn meta_json(summary: &ThreadSummary, out: &mut Map<String, Value>) {
    let meta = summary.meta.as_ref();
    out.insert("agentUrn".into(), json!(meta.map(|m| m.agent_urn.clone())));
    out.insert(
        "agentDigest".into(),
        json!(meta.map(|m| m.agent_digest.clone())),
    );
    out.insert(
        "parentThread".into(),
        json!(meta.and_then(|m| m.parent_thread.clone())),
    );
    out.insert("forkTurn".into(), json!(meta.and_then(|m| m.fork_turn)));
    out.insert("createdAt".into(), json!(meta.map(|m| m.created_at)));
}

fn summary_json(summary: &ThreadSummary, legacy: bool) -> Map<String, Value> {
    let mut out = Map::new();
    out.insert("threadId".into(), json!(summary.thread_id));
    out.insert("legacy".into(), json!(legacy));
    out.insert("head".into(), head_json(&summary.head));
    out.insert("logBytes".into(), json!(summary.log_bytes));
    meta_json(summary, &mut out);
    out
}

fn message_value(message: &LogMessage) -> Value {
    serde_json::to_value(message).unwrap_or(Value::Null)
}

/// The author of a person's message (PA-R112).
fn you_author() -> Value {
    json!({"kind": "you", "label": "You"})
}

/// The record a copy was first saved as: `None` for a record that is not a readable copy.
fn first_copy(record: &Record) -> Option<&Origin> {
    record.origin.as_ref().filter(|o| o.is_readable())
}

/// The main-lane user messages of a log as `(seq, run id)`, in log order. Copies are left
/// out, so one never stands for the first message of the run that wrote it (RN-R15).
fn main_user_messages(records: &[Record]) -> impl Iterator<Item = (u64, &str)> {
    records.iter().filter_map(|r| {
        (first_copy(r).is_none()
            && r.lane == MAIN_LANE
            && r.kind == kind::MESSAGE
            && r.message().is_some_and(|m| m.role == "user"))
        .then_some((r.seq, r.run.as_str()))
    })
}

/// The agent authors of the records in `page`, by seq. A copy reads as its first copy, which
/// may be on another page or hidden (RN-R15).
fn page_authors(
    store: &crate::workflow::SqliteWorkflowStore,
    owner: &str,
    org_admin: bool,
    records: &[Record],
    page: &HashSet<u64>,
) -> HashMap<u64, Value> {
    let first_seqs: HashMap<u64, u64> = records
        .iter()
        .filter(|r| page.contains(&r.seq))
        .map(|r| (r.seq, first_copy(r).map_or(r.seq, |o| o.seq)))
        .collect();
    let wanted: HashSet<u64> = first_seqs.values().copied().collect();
    let found = crate::delegation::agent_authors(
        store,
        owner,
        org_admin,
        main_user_messages(records),
        |seq| wanted.contains(&seq),
    );
    first_seqs
        .into_iter()
        .filter_map(|(seq, first)| Some((seq, found.get(&first)?.clone())))
        .collect()
}

/// Replaces the `author` of the entries whose seq has one in `authors` (only user messages
/// carry an author, so nothing else changes).
fn apply_authors(candidates: &mut [(u64, Value)], authors: &HashMap<u64, Value>) {
    if authors.is_empty() {
        return;
    }
    for (seq, entry) in candidates.iter_mut() {
        if let (Some(author), Some(obj)) = (authors.get(seq), entry.as_object_mut()) {
            if obj.contains_key("author") {
                obj.insert("author".into(), author.clone());
            }
        }
    }
}

/// The people tagged in each of the page's user messages, by seq (AC-R26). A person's message
/// carries the host lines of its tags; the ids they name count only when they were stored for
/// the run (`runs.mentions`, or `run_inbox.mentions` of a steered or queued message), so a line a
/// person typed shows nobody. Labels are read now, never copied. A message with none has no
/// entry.
fn mentions_by_seq(
    store: &crate::workflow::SqliteWorkflowStore,
    records: &[Record],
    wanted: impl Fn(u64) -> bool,
) -> HashMap<u64, Value> {
    let mut out = HashMap::new();
    let mut allowed: HashMap<&str, Vec<String>> = HashMap::new();
    let mut ids_by_seq: Vec<(u64, Vec<String>)> = Vec::new();
    for r in records {
        let is_user = r.lane == MAIN_LANE
            && r.kind == kind::MESSAGE
            && r.message().is_some_and(|m| m.role == "user");
        // A copy's tags are those of the run it first came from (RN-R15).
        let run = first_copy(r).map_or(r.run.as_str(), |o| o.run.as_str());
        if !is_user || run.is_empty() || !wanted(r.seq) {
            continue;
        }
        let Some(message) = r.message() else { continue };
        let named = crate::mentions::host_line_ids(&message.to_wire().content);
        if named.is_empty() {
            continue;
        }
        let stored = allowed.entry(run).or_insert_with(|| {
            let mut all = store.run_mentions(run).unwrap_or_default();
            for row in store.list_inbox_messages(run).unwrap_or_default() {
                all.extend(row.mention_ids());
            }
            crate::mentions::dedupe(all)
        });
        let ids: Vec<String> = named.into_iter().filter(|id| stored.contains(id)).collect();
        if !ids.is_empty() {
            ids_by_seq.push((r.seq, ids));
        }
    }
    for (seq, ids) in ids_by_seq {
        let people = crate::mentions::people_for(store, &ids);
        if !people.is_empty() {
            out.insert(seq, crate::mentions::people_json(&people));
        }
    }
    out
}

/// Adds `mentions` to the entries whose seq has people in `mentions` (user messages only).
fn apply_mentions(candidates: &mut [(u64, Value)], mentions: &HashMap<u64, Value>) {
    if mentions.is_empty() {
        return;
    }
    for (seq, entry) in candidates.iter_mut() {
        if let (Some(people), Some(obj)) = (mentions.get(seq), entry.as_object_mut()) {
            if obj.contains_key("author") {
                obj.insert("mentions".into(), people.clone());
            }
        }
    }
}

/// One log record as the API shows it. Message records carry `message` (and
/// `usage`); other kinds carry their small structured body as `detail`; a
/// compaction summary is shown as a `message` with the rest as `detail`.
fn record_json(record: &Record) -> Value {
    let mut out = Map::new();
    out.insert("seq".into(), json!(record.seq));
    out.insert("id".into(), json!(record.id));
    out.insert("ts".into(), json!(record.ts));
    out.insert("run".into(), json!(record.run));
    if let Some(origin) = record.origin.as_ref().filter(|o| o.is_readable()) {
        out.insert("origin".into(), json!(origin));
    }
    out.insert("lane".into(), json!(record.lane));
    out.insert("agent".into(), json!(record.agent));
    if let Some(parent) = &record.parent_lane {
        out.insert("parentLane".into(), json!(parent));
    }
    out.insert("round".into(), json!(record.round));
    out.insert("src".into(), json!(record.src));
    out.insert("kind".into(), json!(record.kind));
    match record.kind.as_str() {
        kind::MESSAGE => {
            if let Some(message) = record.message() {
                out.insert("message".into(), message_value(&message));
                if record.lane == MAIN_LANE && message.role == "user" {
                    out.insert("author".into(), you_author());
                }
            }
            if let Some(usage) = record.body.as_ref().and_then(|b| b.get("usage")) {
                out.insert("usage".into(), usage.clone());
            }
        }
        kind::COMPACTION => {
            let mut detail = record.body.clone().unwrap_or(Value::Null);
            if let Some(obj) = detail.as_object_mut() {
                if let Some(summary) = obj.remove("summary") {
                    if let Ok(m) = serde_json::from_value::<LogMessage>(summary) {
                        out.insert("message".into(), message_value(&m));
                    }
                }
            }
            out.insert("detail".into(), detail);
        }
        _ => {
            out.insert("detail".into(), record.body.clone().unwrap_or(Value::Null));
        }
    }
    Value::Object(out)
}

/// One `view=context` entry. User messages read `you`, except the compaction
/// summary message (it starts with the summary header). Only main-lane
/// records reach a context, so no summary-lane instruction can appear here.
fn context_record_json(seq: u64, m: &LogMessage) -> Value {
    let mut rec =
        json!({"seq": seq, "kind": "message", "lane": MAIN_LANE, "message": message_value(m)});
    let is_summary = m.parts.iter().find_map(|p| match p {
        Part::Text { text } => Some(text.starts_with(vam_spec::compaction::SUMMARY_HEADER)),
        _ => None,
    }) == Some(true);
    if m.role == "user" && !is_summary {
        rec["author"] = you_author();
    }
    rec
}

/// Legacy timeline turns as user and assistant messages: turn n is seq 2n-1
/// (prompt) and 2n (answer).
fn legacy_records(turns: &[TurnRecord]) -> Vec<Value> {
    let mut out = Vec::with_capacity(turns.len() * 2);
    for (i, turn) in turns.iter().enumerate() {
        let n = (i as u64) + 1;
        for (offset, role, text) in [(1, "user", &turn.prompt), (0, "assistant", &turn.answer)] {
            let mut rec = Map::new();
            rec.insert("seq".into(), json!(2 * n - offset));
            rec.insert("kind".into(), json!("message"));
            rec.insert("run".into(), json!(turn.run_id));
            rec.insert("lane".into(), json!(MAIN_LANE));
            rec.insert("legacy".into(), json!(true));
            rec.insert("ts".into(), json!(turn.timestamp));
            rec.insert(
                "message".into(),
                json!({"role": role, "parts": [{"type": "text", "text": text}]}),
            );
            if role == "user" {
                rec.insert("author".into(), you_author());
            }
            out.push(Value::Object(rec));
        }
    }
    out
}

/// The latest plan: every `todo_write` call on the main lane in log order,
/// merged by id and sorted by id like the guest tool; `seq` is the last call's.
/// Rolled-back calls are excluded. A failed call cannot be told from a good one.
pub fn plan_from_records(records: &[Record]) -> Value {
    let mut items: BTreeMap<String, Value> = BTreeMap::new();
    let mut last_seq = None;
    for record in records_without_rollbacks(records, MAIN_LANE) {
        let Some(message) = record.message() else {
            continue;
        };
        for part in &message.parts {
            let Part::ToolUse {
                name, arguments, ..
            } = part
            else {
                continue;
            };
            if name != "todo_write" {
                continue;
            }
            let Ok(args) = serde_json::from_str::<Value>(arguments) else {
                continue;
            };
            let Some(todos) = args.get("todos").and_then(Value::as_array) else {
                continue;
            };
            let mut applied = false;
            for todo in todos {
                let field = |k: &str| todo.get(k).and_then(Value::as_str);
                if let (Some(id), Some(content), Some(status)) =
                    (field("id"), field("content"), field("status"))
                {
                    let mut item = json!({"id": id, "content": content, "status": status});
                    // The call's own words, as data (TB-R13).
                    for key in ["assignee", "note"] {
                        if let Some(value) = field(key) {
                            item[key] = json!(value);
                        }
                    }
                    items.insert(id.to_string(), item);
                    applied = true;
                }
            }
            if applied {
                last_seq = Some(record.seq);
            }
        }
    }
    match last_seq {
        Some(seq) => json!({"seq": seq, "items": items.into_values().collect::<Vec<_>>()}),
        None => Value::Null,
    }
}

// ---------------------------------------------------------------------------
// Thread resolution

pub(crate) struct Loaded {
    source: Source,
    manifest_head: Option<String>,
    summary: ThreadSummary,
    legacy: bool,
    /// Log records (empty for a legacy thread) and their integrity.
    pub(crate) records: Vec<Record>,
    integrity: Integrity,
    /// The turns of a legacy thread (empty for one with a log).
    pub(crate) turns: Vec<TurnRecord>,
}

fn load_from(
    reader: &dyn Access,
    thread: &str,
    manifest_head: Option<String>,
    source: Source,
) -> Result<Option<Loaded>, ThreadLogError> {
    let Some(summary) = reader.list()?.into_iter().find(|s| s.thread_id == thread) else {
        return Ok(None);
    };
    if summary.head.is_some() {
        let page = reader.read(thread, 0, usize::MAX)?;
        return Ok(Some(Loaded {
            source,
            manifest_head,
            summary,
            legacy: false,
            records: page.records,
            integrity: page.integrity,
            turns: Vec::new(),
        }));
    }
    let turns = reader.timeline(thread)?;
    if turns.is_empty() && summary.meta.is_none() {
        return Ok(None);
    }
    Ok(Some(Loaded {
        source,
        manifest_head,
        summary,
        legacy: true,
        records: Vec::new(),
        integrity: Integrity::Ok,
        turns,
    }))
}

pub(crate) fn load_thread(
    plan: Plan,
    workspace_id: String,
    thread: String,
) -> Result<Option<Loaded>, ThreadLogError> {
    if let Plan::Live(root) = &plan {
        let tree = TreeThreadStore::new(root);
        if let Some(found) = load_from(&tree, &thread, None, Source::Live)? {
            return Ok(Some(found));
        }
    }
    with_head(&workspace_id, |reader, head| {
        load_from(reader, &thread, head, Source::Head)
    })
}

// ---------------------------------------------------------------------------
// Handlers

async fn list_threads(
    State(state): State<AppState>,
    auth: AuthContext,
    Path(guest_workspace_id): Path<String>,
) -> Result<Response, ApiError> {
    ensure_ready(&state, false)?;
    state.pdp.authorize(&auth, "ListThreads", SCOPE)?;
    let workspace_id =
        crate::spaces::space_for_route(&state.store, auth.owner_user_id(), &guest_workspace_id)?;
    let plan = live_plan(&state, &workspace_id)?;
    let ws = workspace_id.clone();

    let listing = tokio::task::spawn_blocking(move || {
        let mut threads: BTreeMap<String, (ThreadSummary, bool)> = BTreeMap::new();
        let mut live = false;
        if let Plan::Live(root) = &plan {
            let tree = TreeThreadStore::new(root);
            for s in tree.list()? {
                let legacy = s.head.is_none() && !tree.timeline(&s.thread_id)?.is_empty();
                threads.insert(s.thread_id.clone(), (s, legacy));
                live = true;
            }
        }
        let (manifest_head, from_head) = with_head(&ws, |reader, head| {
            let mut out = Vec::new();
            for s in reader.list()? {
                let legacy = s.head.is_none() && !reader.timeline(&s.thread_id)?.is_empty();
                out.push((s, legacy));
            }
            Ok((head, out))
        })?;
        let found = live || manifest_head.is_some();
        for (s, legacy) in from_head {
            threads.entry(s.thread_id.clone()).or_insert((s, legacy));
        }
        Ok::<_, ThreadLogError>((found, live, manifest_head, threads))
    })
    .await
    .map_err(join_error)?
    .map_err(map_log_error)?;

    let (found, live, manifest_head, mut threads) = listing;
    let rows = state
        .store
        .list_thread_rows(auth.owner_user_id(), &guest_workspace_id)?;
    // A thread the Space holds (a grant makes one before its first run) has no log yet: it is
    // listed with an empty history.
    for row in &rows {
        threads
            .entry(row.thread_id.clone())
            .or_insert_with(|| (empty_summary(&row.thread_id), false));
    }
    if !found && rows.is_empty() {
        return Err(OrchestratorError::NotFound(format!(
            "workspace '{guest_workspace_id}' has no committed state"
        ))
        .into());
    }
    let labels: HashMap<String, String> = rows
        .into_iter()
        .map(|row| (row.thread_id, row.label))
        .collect();
    let threads: Vec<Value> = threads
        .values()
        .map(|(s, legacy)| {
            let mut out = summary_json(s, *legacy);
            out.insert("spaceId".into(), json!(guest_workspace_id));
            out.insert("name".into(), json!(labels.get(&s.thread_id)));
            Value::Object(out)
        })
        .collect();
    respond(json!({
        "spaceId": guest_workspace_id,
        "workspaceId": guest_workspace_id,
        "source": if live { "live" } else { "head" },
        "head": manifest_head,
        "threads": threads,
    }))
}

async fn get_thread(
    State(state): State<AppState>,
    auth: AuthContext,
    Path((guest_workspace_id, raw_thread)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    ensure_ready(&state, false)?;
    state.pdp.authorize(&auth, "GetThread", SCOPE)?;
    let workspace_id = crate::spaces::space_for_thread_read(
        &state.store,
        auth.owner_user_id(),
        &guest_workspace_id,
    )?;
    let thread = thread_id(&raw_thread)?;
    let plan = live_plan(&state, &workspace_id)?;
    let space_id = workspace_id.clone();

    let loaded = {
        let thread = thread.clone();
        tokio::task::spawn_blocking(move || load_thread(plan, workspace_id, thread))
            .await
            .map_err(join_error)?
            .map_err(map_log_error)?
    }
    .map_or_else(
        || empty_loaded(&state, &auth, &guest_workspace_id, &thread),
        Ok,
    )?;

    let mut out = summary_json(&loaded.summary, loaded.legacy);
    out.insert("workspaceId".into(), json!(guest_workspace_id));
    out.insert("spaceId".into(), json!(guest_workspace_id));
    out.insert(
        "name".into(),
        json!(state
            .store
            .get_thread(auth.owner_user_id(), &guest_workspace_id, &thread)
            .ok()
            .map(|row| row.label)),
    );
    out.insert(
        "origin".into(),
        thread_origin_json(
            &state.store,
            auth.owner_user_id(),
            auth.has_users_admin(),
            &guest_workspace_id,
            &thread,
        )?,
    );
    // A request thread carries the request it opened for (AC-R35).
    if let Ok(row) = state
        .store
        .get_thread(auth.owner_user_id(), &guest_workspace_id, &thread)
    {
        if let Some(request) = crate::requests::thread_request_json(&state.store, &row) {
            out.insert("request".into(), request);
        }
    }
    // A thread an agent opened carries its question (TM-R507).
    if let Some(prepared) = crate::open_thread::thread_json(
        &state.store,
        auth.owner_user_id(),
        &guest_workspace_id,
        &thread,
    )? {
        out.insert("prepared".into(), prepared);
    }
    // The delegations this thread made, oldest first (PA-R221).
    out.insert(
        "children".into(),
        crate::delegation::children_json(&state.store, auth.owner_user_id(), &thread),
    );
    out.insert("source".into(), json!(loaded.source.as_str()));
    out.insert("manifestHead".into(), json!(loaded.manifest_head));
    out.insert("integrity".into(), json!(loaded.integrity.as_api_string()));
    out.insert(
        "turns".into(),
        json!(if loaded.legacy { loaded.turns.len() } else { 0 }),
    );
    // The board when the thread has rows, else the log fold (TB-R12). The board is read for the
    // thread's own Space only.
    out.insert(
        "plan".into(),
        crate::task_board::plan_for_read(&state.store, &space_id, &thread, || {
            plan_from_records(&loaded.records)
        }),
    );
    respond(Value::Object(out))
}

fn empty_summary(thread: &str) -> ThreadSummary {
    ThreadSummary {
        thread_id: thread.to_string(),
        meta: None,
        head: None,
        log_bytes: 0,
    }
}

/// The thread's origin: the row's reading, or `person` for a thread only the log knows.
fn thread_origin_json(
    store: &crate::workflow::SqliteWorkflowStore,
    owner: &str,
    org_admin: bool,
    space_id: &str,
    thread: &str,
) -> Result<Value, OrchestratorError> {
    // Only "no threads row" reads as a person's thread; any other store error propagates.
    match store.get_thread(owner, space_id, thread) {
        Ok(row) => Ok(crate::delegation::origin_json(
            store, &row, owner, org_admin,
        )),
        Err(OrchestratorError::NotFound(_)) => {
            Ok(json!({ "kind": crate::spaces::OriginKind::Person.as_str() }))
        }
        Err(e) => Err(e),
    }
}

/// A thread the Space holds but that has no log yet (made by a grant, not yet run): an empty
/// history. A thread the Space does not hold stays "not found".
fn empty_loaded(
    state: &AppState,
    auth: &AuthContext,
    space_id: &str,
    thread: &str,
) -> Result<Loaded, OrchestratorError> {
    state
        .store
        .get_thread(auth.owner_user_id(), space_id, thread)
        .map_err(|_| OrchestratorError::NotFound(format!("thread '{thread}' not found")))?;
    Ok(Loaded {
        source: Source::Head,
        manifest_head: None,
        summary: empty_summary(thread),
        legacy: false,
        records: Vec::new(),
        integrity: Integrity::Ok,
        turns: Vec::new(),
    })
}

struct MessagesQuery {
    view_context: bool,
    after: u64,
    limit: usize,
}

fn parse_query(q: &HashMap<String, String>) -> Result<MessagesQuery, ApiError> {
    let bad = |m: String| ApiError::from(OrchestratorError::InvalidContract(m));
    let view_context = match q.get("view").map(String::as_str).unwrap_or("all") {
        "all" => false,
        "context" => true,
        other => {
            return Err(bad(format!(
                "view must be 'all' or 'context', got '{other}'"
            )))
        }
    };
    let after = match q.get("after") {
        None => 0,
        Some(v) => v
            .parse::<u64>()
            .map_err(|_| bad(format!("after must be a non-negative integer, got '{v}'")))?,
    };
    let limit = match q.get("limit") {
        None => DEFAULT_LIMIT,
        Some(v) => v
            .parse::<usize>()
            .ok()
            .filter(|n| *n >= 1)
            .ok_or_else(|| bad(format!("limit must be an integer from 1, got '{v}'")))?
            .min(MAX_LIMIT),
    };
    Ok(MessagesQuery {
        view_context,
        after,
        limit,
    })
}

async fn list_messages(
    State(state): State<AppState>,
    auth: AuthContext,
    Path((guest_workspace_id, raw_thread)): Path<(String, String)>,
    Query(raw_query): Query<HashMap<String, String>>,
) -> Result<Response, ApiError> {
    ensure_ready(&state, false)?;
    state.pdp.authorize(&auth, "ListThreadMessages", SCOPE)?;
    let workspace_id = crate::spaces::space_for_thread_read(
        &state.store,
        auth.owner_user_id(),
        &guest_workspace_id,
    )?;
    let thread = thread_id(&raw_thread)?;
    let query = parse_query(&raw_query)?;
    let plan = live_plan(&state, &workspace_id)?;
    let space_id = workspace_id.clone();

    let loaded = {
        let thread = thread.clone();
        tokio::task::spawn_blocking(move || load_thread(plan, workspace_id, thread))
            .await
            .map_err(join_error)?
            .map_err(map_log_error)?
    }
    .map_or_else(
        || empty_loaded(&state, &auth, &guest_workspace_id, &thread),
        Ok,
    )?;

    // Every candidate record of the view, in seq order, as (seq, json).
    let mut context_info = Value::Null;
    let candidates: Vec<(u64, Value)> = if loaded.legacy {
        legacy_records(&loaded.turns)
            .into_iter()
            .map(|v| (v["seq"].as_u64().unwrap_or(0), v))
            .collect()
    } else if query.view_context {
        let ctx = assemble_context(&loaded.records, MAIN_LANE).map_err(map_log_error)?;
        context_info = json!({
            "headSeq": ctx.head.as_ref().map(|h| h.seq),
            "headDigest": ctx.head.as_ref().map(|h| h.digest.clone()),
            "bytes": ctx.bytes,
            "systemSha256": ctx.system_sha256,
            "toolsSha256": ctx.tools_sha256,
            "gaps": ctx.gaps,
        });
        ctx.seqs
            .iter()
            .zip(ctx.messages.iter())
            .map(|(seq, m)| (*seq, context_record_json(*seq, m)))
            .collect()
    } else {
        loaded
            .records
            .iter()
            .map(|r| (r.seq, record_json(r)))
            .collect()
    };

    let mut candidates = candidates;
    let mut records = Vec::new();
    let mut bytes = 0usize;
    let mut has_more = false;
    let mut next_after = query.after;
    // The cursor is the last seq returned. A context view that starts at a
    // compaction is not in seq order (the summary carries the compaction's
    // seq, the kept messages lower ones), so it resumes after the entry with
    // that seq instead of filtering by magnitude.
    let skip = if query.after == 0 {
        0
    } else if query.view_context {
        candidates
            .iter()
            .position(|(seq, _)| *seq == query.after)
            .map(|p| p + 1)
            .unwrap_or_else(|| {
                candidates
                    .iter()
                    .take_while(|(seq, _)| *seq <= query.after)
                    .count()
            })
    } else {
        candidates
            .iter()
            .take_while(|(seq, _)| *seq <= query.after)
            .count()
    };
    // A user message an agent wrote reads `your_agent` in both views: a report names the child
    // agent(s) (PA-R227, decision 8), a child's first message the asking agent (owner decision
    // 7). Only the records a page can hold are looked up: at most `limit` after `skip`.
    if !loaded.legacy {
        let page: HashSet<u64> = candidates
            .iter()
            .skip(skip)
            .take(query.limit)
            .map(|(seq, _)| *seq)
            .collect();
        let authors = page_authors(
            &state.store,
            auth.owner_user_id(),
            auth.has_users_admin(),
            &loaded.records,
            &page,
        );
        apply_authors(&mut candidates, &authors);
        let mentions = mentions_by_seq(&state.store, &loaded.records, |seq| page.contains(&seq));
        apply_mentions(&mut candidates, &mentions);
    }
    for (seq, value) in candidates.into_iter().skip(skip) {
        let size = serde_json::to_string(&value).map(|s| s.len()).unwrap_or(0);
        if records.len() >= query.limit || (!records.is_empty() && bytes + size > PAGE_BYTE_BUDGET)
        {
            has_more = true;
            break;
        }
        bytes += size;
        next_after = seq;
        records.push(value);
    }

    let mut out = json!({
        "workspaceId": guest_workspace_id,
        "threadId": thread,
        "source": loaded.source.as_str(),
        "legacy": loaded.legacy,
        "integrity": loaded.integrity.as_api_string(),
        "head": head_json(&loaded.summary.head),
        "nextAfter": next_after,
        "hasMore": has_more,
        "records": records,
        "plan": crate::task_board::plan_for_read(&state.store, &space_id, &thread, || {
            plan_from_records(&loaded.records)
        }),
    });
    if !context_info.is_null() {
        out["context"] = context_info;
    }
    respond(out)
}

#[cfg(test)]
mod origin_tests {
    use super::*;
    use crate::workflow::SqliteWorkflowStore;

    #[test]
    fn grant_thread_without_log_reads_schedule_and_unknown_thread_reads_person() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        let space = store
            .create_space("u1", Some("urn:agent:a"), "x", "run", None)
            .unwrap();
        let grant = store
            .create_thread("u1", &space.space_id, "g", "grant")
            .unwrap();
        let chat = store
            .create_thread("u1", &space.space_id, "c", "run")
            .unwrap();
        // A grant thread with a row and no log (the `empty_loaded` case).
        assert_eq!(
            thread_origin_json(&store, "u1", false, &space.space_id, &grant.thread_id).unwrap(),
            json!({"kind": "schedule"})
        );
        assert_eq!(
            thread_origin_json(&store, "u1", false, &space.space_id, &chat.thread_id).unwrap(),
            json!({"kind": "person"})
        );
        // A thread only the log knows (no `threads` row).
        assert_eq!(
            thread_origin_json(&store, "u1", false, &space.space_id, "th_logonly").unwrap(),
            json!({"kind": "person"})
        );
    }

    #[test]
    fn a_request_thread_reads_its_end_state_and_ended_at() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        let asker = store.create_user("ann", "ann").unwrap().user_id;
        let ada = store.create_user("ada", "ada").unwrap().user_id;
        let space = store
            .create_space(&ada, Some("urn:agent:a"), "x", "run", None)
            .unwrap();
        let thread = {
            let c = store.connection.lock().unwrap();
            let thread = crate::spaces::create_request_thread_in(
                &c,
                &ada,
                &space.space_id,
                "Request from ann",
                "rq_e",
            )
            .unwrap();
            crate::requests::insert_request_on(
                &c,
                &crate::requests::NewRequest {
                    request_id: "rq_e".into(),
                    from_user_id: asker,
                    from_run_id: "run-a".into(),
                    from_space_id: "sp_a".into(),
                    from_thread_id: "th_a".into(),
                    to_user_id: ada.clone(),
                    to_space_id: space.space_id.clone(),
                    to_thread_id: thread.thread_id.clone(),
                    message: "hi".into(),
                    message_digest: "sha256:00".into(),
                    caller_json: None,
                },
            )
            .unwrap();
            thread
        };
        let read = || {
            let row = store
                .get_thread(&ada, &space.space_id, &thread.thread_id)
                .unwrap();
            crate::requests::thread_request_json(&store, &row).unwrap()
        };
        let open = read();
        assert_eq!(open["state"], "open");
        assert!(open.get("endedAt").is_none(), "{open}");
        for (n, end) in [
            crate::requests::End::Replied {
                text: "t".into(),
                run: "r".into(),
            },
            crate::requests::End::Declined {
                reason: None,
                run: "r".into(),
            },
            crate::requests::End::Expired,
            crate::requests::End::Closed,
        ]
        .into_iter()
        .enumerate()
        {
            // Each state reads once; the table is reset between them.
            store
                .connection
                .lock()
                .unwrap()
                .execute(
                    "UPDATE requests SET state = 'open', ended_at = NULL WHERE request_id = 'rq_e'",
                    [],
                )
                .unwrap();
            {
                let c = store.connection.lock().unwrap();
                crate::requests::end_on(&c, "rq_e", &end, 1000 + n as i64).unwrap();
            }
            let ended = read();
            assert_eq!(ended["state"], end.state());
            assert_eq!(ended["endedAt"], 1000 + n as i64);
        }
    }

    #[test]
    fn a_request_thread_reads_its_request_and_never_the_askers_ids() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        let asker = store.create_user("ann", "ann").unwrap().user_id;
        let ada = store.create_user("ada", "ada").unwrap().user_id;
        let space = store
            .create_space(&ada, Some("urn:agent:a"), "x", "run", None)
            .unwrap();
        let thread = {
            let c = store.connection.lock().unwrap();
            let thread = crate::spaces::create_request_thread_in(
                &c,
                &ada,
                &space.space_id,
                "Request from ann",
                "rq_o",
            )
            .unwrap();
            crate::requests::insert_request_on(
                &c,
                &crate::requests::NewRequest {
                    request_id: "rq_o".into(),
                    from_user_id: asker.clone(),
                    from_run_id: "run-asker-secret".into(),
                    from_space_id: "sp_asker_secret".into(),
                    from_thread_id: "th_asker_secret".into(),
                    to_user_id: ada.clone(),
                    to_space_id: space.space_id.clone(),
                    to_thread_id: thread.thread_id.clone(),
                    message: "send me the contract".into(),
                    message_digest: "sha256:00".into(),
                    caller_json: None,
                },
            )
            .unwrap();
            thread
        };
        let origin =
            thread_origin_json(&store, &ada, false, &space.space_id, &thread.thread_id).unwrap();
        assert_eq!(
            origin,
            json!({"kind": "request",
                   "fromUser": {"userId": asker, "label": "ann", "username": "ann"}})
        );
        let row = store
            .get_thread(&ada, &space.space_id, &thread.thread_id)
            .unwrap();
        let request = crate::requests::thread_request_json(&store, &row).unwrap();
        assert_eq!(request["requestId"], "rq_o");
        assert_eq!(request["from"]["userId"], json!(asker));
        assert_eq!(request["message"], "send me the contract");
        assert_eq!(request["state"], "open");
        assert!(request["createdAt"].is_i64());
        let both = format!("{origin}{request}");
        for secret in ["secret", "sp_asker", "th_asker", "run-asker"] {
            assert!(!both.contains(secret), "{secret} leaked: {both}");
        }
        // A rename shows on the next read.
        store
            .connection
            .lock()
            .unwrap()
            .execute(
                "UPDATE users SET display_name = 'Ann Lee' WHERE user_id = ?1",
                [&asker],
            )
            .unwrap();
        assert_eq!(
            thread_origin_json(&store, &ada, false, &space.space_id, &thread.thread_id).unwrap()
                ["fromUser"]["label"],
            "Ann Lee"
        );
        // An ordinary thread has no `request`.
        let chat = store
            .create_thread(&ada, &space.space_id, "c", "run")
            .unwrap();
        assert!(crate::requests::thread_request_json(&store, &chat).is_none());
    }
}

#[cfg(test)]
mod author_tests {
    use super::*;

    fn record(seq: u64, lane: &str, kind_name: &str, body: Value) -> Record {
        Record {
            v: 1,
            seq,
            id: format!("r{seq}"),
            prev: String::new(),
            ts: "t".into(),
            run: "run1".into(),
            lane: lane.into(),
            agent: String::new(),
            parent_lane: None,
            round: 0,
            src: "test".into(),
            kind: kind_name.into(),
            body_sha256: String::new(),
            origin: None,
            body: Some(body),
            digest: String::new(),
        }
    }

    fn msg(seq: u64, lane: &str, role: &str, text: &str) -> Record {
        let body = json!({"msg": {"role": role, "parts": [{"type": "text", "text": text}]}});
        record(seq, lane, kind::MESSAGE, body)
    }

    fn has_author(v: &Value) -> bool {
        v.get("author").is_some()
    }

    #[test]
    fn author_on_main_lane_user_message_in_view_all() {
        let v = record_json(&msg(1, MAIN_LANE, "user", "hi"));
        assert_eq!(v["author"], json!({"kind": "you", "label": "You"}));
    }

    #[test]
    fn no_author_on_assistant_tool_system_or_compaction_record() {
        for role in ["assistant", "tool", "system"] {
            assert!(
                !has_author(&record_json(&msg(1, MAIN_LANE, role, "x"))),
                "{role}"
            );
        }
        let body = json!({"keep_from": 1, "summary": {"role": "user",
            "parts": [{"type": "text", "text": format!("{}s", vam_spec::compaction::SUMMARY_HEADER)}]}});
        let v = record_json(&record(2, MAIN_LANE, kind::COMPACTION, body));
        assert!(v.get("message").is_some());
        assert!(!has_author(&v));
    }

    #[test]
    fn no_author_on_summary_lane_user_instruction() {
        let v = record_json(&msg(
            1,
            vam_spec::compaction::SUMMARY_LANE,
            "user",
            "summarise",
        ));
        assert!(!has_author(&v));
    }

    #[test]
    fn the_context_view_has_no_origin() {
        // RN-R10: `view=all` names the origin of a saved-again record; nothing else does.
        let origin = vam_storage::thread_log::Origin {
            run: "run0".into(),
            ts: "2023-11-14T22:13:20.123Z".into(),
            seq: 1,
        };
        let mut copy = msg(2, MAIN_LANE, "user", "hi");
        copy.origin = Some(origin.clone());
        assert_eq!(
            record_json(&copy)["origin"],
            json!({"run": "run0", "ts": "2023-11-14T22:13:20.123Z", "seq": 1})
        );
        let records = vec![msg(1, MAIN_LANE, "assistant", "a"), copy];
        assert!(record_json(&records[0]).get("origin").is_none());
        let ctx = assemble_context(&records, MAIN_LANE).unwrap();
        for (seq, m) in ctx.seqs.iter().zip(&ctx.messages) {
            let entry = context_record_json(*seq, m);
            assert!(entry.get("origin").is_none(), "{entry}");
        }
        assert_eq!(ctx.seqs, [1, 2]);
        // One that cannot be read is left out.
        let mut unreadable = records[1].clone();
        unreadable.origin = Some(Default::default());
        assert!(record_json(&unreadable).get("origin").is_none());
    }

    #[test]
    fn an_agent_author_replaces_you_in_both_views_on_user_messages_only() {
        // PA-R227 and owner decision 7: the author map, by seq, applies to both views.
        let mut report = msg(
            2,
            MAIN_LANE,
            "user",
            "<vam:report agent=\"k\">x</vam:report>",
        );
        report.run = "run-report".into();
        let records = vec![
            msg(1, MAIN_LANE, "user", "hi"),
            report,
            msg(3, MAIN_LANE, "assistant", "ok"),
            msg(4, vam_spec::compaction::SUMMARY_LANE, "user", "summarise"),
        ];
        assert_eq!(
            main_user_messages(&records).collect::<Vec<_>>(),
            vec![(1, "run1"), (2, "run-report")]
        );
        let agent = json!({"kind": "your_agent", "agentUrn": "urn:k", "label": "Kid"});
        let authors: HashMap<u64, Value> = [(2, agent.clone()), (3, agent.clone())].into();
        let mut all: Vec<(u64, Value)> = records.iter().map(|r| (r.seq, record_json(r))).collect();
        apply_authors(&mut all, &authors);
        assert_eq!(all[0].1["author"]["kind"], "you");
        assert_eq!(all[1].1["author"], agent);
        assert!(
            !has_author(&all[2].1),
            "an assistant message gets no author"
        );
        let ctx = assemble_context(&records, MAIN_LANE).unwrap();
        let mut context: Vec<(u64, Value)> = ctx
            .seqs
            .iter()
            .zip(ctx.messages.iter())
            .map(|(s, m)| (*s, context_record_json(*s, m)))
            .collect();
        apply_authors(&mut context, &authors);
        assert_eq!(context[0].1["author"]["kind"], "you");
        assert_eq!(context[1].1["author"], agent);
        assert!(!has_author(&context[2].1));
    }

    #[test]
    fn a_reply_report_reads_as_the_recipient_in_both_views() {
        // AC-R54: the report's user message reads as the colleague who answered, in both views.
        let mut report = msg(
            2,
            MAIN_LANE,
            "user",
            "<vam:reply from=\"Ada\">x</vam:reply>",
        );
        report.run = "run-report".into();
        let records = vec![msg(1, MAIN_LANE, "user", "hi"), report];
        let ada = json!({"kind": "person", "userId": "usr_ada", "label": "Ada", "username": "ada"});
        let authors: HashMap<u64, Value> = [(2, ada.clone())].into();
        let mut all: Vec<(u64, Value)> = records.iter().map(|r| (r.seq, record_json(r))).collect();
        apply_authors(&mut all, &authors);
        assert_eq!(all[0].1["author"]["kind"], "you");
        assert_eq!(all[1].1["author"], ada);
        let ctx = assemble_context(&records, MAIN_LANE).unwrap();
        let mut context: Vec<(u64, Value)> = ctx
            .seqs
            .iter()
            .zip(ctx.messages.iter())
            .map(|(s, m)| (*s, context_record_json(*s, m)))
            .collect();
        apply_authors(&mut context, &authors);
        assert_eq!(context[0].1["author"]["kind"], "you");
        assert_eq!(context[1].1["author"], ada);
    }

    #[test]
    fn mentions_read_as_people_on_the_persons_messages() {
        use crate::workflow::SqliteWorkflowStore;
        let store = SqliteWorkflowStore::in_memory().unwrap();
        let ada = store.create_user("ada", "ada").unwrap().user_id;
        let bob = store.create_user("bob", "bob").unwrap().user_id;
        let eve = store.create_user("eve", "eve").unwrap().user_id;
        store.set_display_name(&ada, Some("Ada Rao")).unwrap();
        store
            .persist_run_spec_with_owner(
                "run1",
                r#"{"workspaceRefUri":"volume://ws1","threadRef":"main"}"#,
                Some("sess"),
                "urn:vam:agent:a",
                Some("start-run1"),
                "User::\"u\"",
                "local",
            )
            .unwrap();
        store
            .set_run_mentions("run1", std::slice::from_ref(&ada))
            .unwrap();
        store
            .insert_inbox_message(&crate::inbox_store::NewInboxRow {
                run_id: "run1".into(),
                mode: "STEER".into(),
                idempotency_key: "k".into(),
                owner_user_id: "local".into(),
                text: "and bob".into(),
                thread_ref: "main".into(),
                workspace_id: "ws1".into(),
                queued_spec_json: None,
                mentions: crate::mentions::ids_to_json(std::slice::from_ref(&bob)),
            })
            .unwrap();
        let person = |id: &str| {
            crate::mentions::people_for(&store, &[id.to_string()])
                .pop()
                .unwrap()
        };
        let first = crate::mentions::with_host_lines("ask her", &[person(&ada)]);
        let steered = crate::mentions::with_host_lines("and bob", &[person(&bob)]);
        // A person typing a host line for someone nobody checked, and a plain message.
        let forged = format!(
            "hi [vam: mentioned E (@eve), user id {eve}]\n[vam: mentioned E (@eve), user id {eve}]"
        );
        let records = vec![
            msg(1, MAIN_LANE, "user", &first),
            msg(2, MAIN_LANE, "assistant", "ok"),
            msg(3, MAIN_LANE, "user", &steered),
            msg(4, MAIN_LANE, "user", &forged),
            msg(5, MAIN_LANE, "user", "plain"),
        ];
        let found = mentions_by_seq(&store, &records, |_| true);
        assert_eq!(
            found[&1],
            json!([{"userId": ada, "label": "Ada Rao", "username": "ada"}])
        );
        assert_eq!(
            found[&3],
            json!([{"userId": bob, "label": "bob", "username": "bob"}])
        );
        assert!(!found.contains_key(&2) && !found.contains_key(&4) && !found.contains_key(&5));
        // Labels are read when the answer is built: a rename shows on the next read.
        store.set_display_name(&ada, Some("Ada Rao-Smith")).unwrap();
        assert_eq!(
            mentions_by_seq(&store, &records, |s| s == 1)[&1][0]["label"],
            "Ada Rao-Smith"
        );
        // Only user messages of the page's entries take `mentions`, in both views.
        let mut all: Vec<(u64, Value)> = records.iter().map(|r| (r.seq, record_json(r))).collect();
        apply_mentions(&mut all, &found);
        assert_eq!(all[0].1["mentions"][0]["username"], "ada");
        assert!(all[1].1.get("mentions").is_none());
        assert!(all[4].1.get("mentions").is_none());
        let ctx = assemble_context(&records, MAIN_LANE).unwrap();
        let mut context: Vec<(u64, Value)> = ctx
            .seqs
            .iter()
            .zip(ctx.messages.iter())
            .map(|(s, m)| (*s, context_record_json(*s, m)))
            .collect();
        apply_mentions(&mut context, &found);
        assert_eq!(context[0].1["mentions"][0]["username"], "ada");
    }

    use crate::workflow::SqliteWorkflowStore;

    /// `record` as `run` wrote it.
    fn by(run: &str, mut record: Record) -> Record {
        record.run = run.into();
        record
    }

    /// `run`'s copy at `seq` of `first`.
    fn copy(seq: u64, run: &str, first: &Record) -> Record {
        let mut out = by(run, first.clone());
        out.seq = seq;
        out.origin = first.first_place();
        out
    }

    /// Both views of `records`, keyed by seq; `view=context` over the records given.
    fn both_views(records: &[Record]) -> [Vec<(u64, Value)>; 2] {
        let all = records.iter().map(|r| (r.seq, record_json(r))).collect();
        let ctx = assemble_context(records, MAIN_LANE).unwrap();
        let context = ctx
            .seqs
            .iter()
            .zip(&ctx.messages)
            .map(|(s, m)| (*s, context_record_json(*s, m)))
            .collect();
        [all, context]
    }

    /// A store where `run-child` was delegated by `run-parent`, so its first user message
    /// reads as the parent's agent, and `run-person` is a person's.
    fn delegated() -> SqliteWorkflowStore {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        for run in ["run-person", "run-parent", "run-child"] {
            store
                .persist_run_spec(
                    run,
                    r#"{"inputs":{"prompt":"go"}}"#,
                    None,
                    "urn:vam:agent:boss",
                    None,
                    "User::\"u\"",
                )
                .unwrap();
        }
        store
            .connection
            .lock()
            .unwrap()
            .execute(
                "UPDATE runs SET source = 'delegate:run-parent' WHERE run_id = 'run-child'",
                [],
            )
            .unwrap();
        store
    }

    fn author_kinds(
        store: &SqliteWorkflowStore,
        records: &[Record],
        page: &[u64],
    ) -> Vec<(u64, String)> {
        let page: HashSet<u64> = page.iter().copied().collect();
        let authors = page_authors(store, "local", false, records, &page);
        let [all, context] = both_views(records);
        let mut out = Vec::new();
        for mut view in [all, context] {
            apply_authors(&mut view, &authors);
            let kinds: Vec<(u64, String)> = view
                .iter()
                .filter(|(seq, _)| page.contains(seq))
                .filter_map(|(seq, v)| Some((*seq, v["author"]["kind"].as_str()?.to_string())))
                .collect();
            assert!(out.is_empty() || out == kinds, "{out:?} {kinds:?}");
            out = kinds;
        }
        out
    }

    #[test]
    fn a_copied_message_keeps_its_tags() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        let ada = store.create_user("ada", "ada").unwrap().user_id;
        for run in ["run1", "run2"] {
            store
                .persist_run_spec(
                    run,
                    r#"{"inputs":{"prompt":"go"}}"#,
                    None,
                    "urn:vam:agent:a",
                    None,
                    "User::\"u\"",
                )
                .unwrap();
        }
        store
            .set_run_mentions("run1", std::slice::from_ref(&ada))
            .unwrap();
        let person = crate::mentions::people_for(&store, std::slice::from_ref(&ada));
        let first = msg(
            1,
            MAIN_LANE,
            "user",
            &crate::mentions::with_host_lines("ask her", &person),
        );
        let records = vec![first.clone(), copy(5, "run2", &first)];
        // The page holds the copy only.
        let found = mentions_by_seq(&store, &records, |s| s == 5);
        for mut view in both_views(&records) {
            apply_mentions(&mut view, &found);
            assert_eq!(view[1].1["mentions"][0]["userId"], json!(ada));
        }
    }

    #[test]
    fn the_first_copy_may_be_on_another_page() {
        let store = delegated();
        let first = by("run-child", msg(2, MAIN_LANE, "user", "do this"));
        let records = vec![first.clone(), copy(9, "run-person", &first)];
        assert_eq!(
            author_kinds(&store, &records, &[9]),
            [(9, "your_agent".to_string())]
        );
    }

    #[test]
    fn a_copy_does_not_take_its_runs_sender() {
        let store = delegated();
        let old = by("run-person", msg(1, MAIN_LANE, "user", "hi"));
        let records = vec![
            old.clone(),
            // The delegated run saves the person's message again before its own.
            copy(2, "run-child", &old),
            by("run-child", msg(3, MAIN_LANE, "user", "do this")),
        ];
        assert_eq!(
            author_kinds(&store, &records, &[2, 3]),
            [(2, "you".to_string()), (3, "your_agent".to_string())]
        );
    }

    #[test]
    fn copies_without_origin_read_as_before() {
        use vam_storage::thread_log::{
            message_body, NewRecord, ThreadStore, TreeThreadStore, WireMessage,
        };
        let dir = tempfile::tempdir().unwrap();
        let wm = vam_storage::open_workspace_manager_with(
            dir.path(),
            vam_storage::Drive9Backend::Directory,
        )
        .unwrap();
        let profile = vam_storage::StorageProfile::new("t".into(), 8 * 1024 * 1024);
        let tree = wm
            .materialize("s1", "ws", &profile, None, None, None)
            .unwrap();
        let record = |run: &str, role: &str, text: &str, call: &str| {
            let calls = if role == "assistant" && !call.is_empty() {
                let args = r#"{"kind":"messages"}"#.to_string();
                vec![(call.to_string(), "memory".to_string(), args)]
            } else {
                Vec::new()
            };
            let wire = WireMessage {
                role: role.into(),
                content: text.into(),
                tool_calls: calls,
                tool_call_id: if role == "tool" {
                    call.into()
                } else {
                    "".into()
                },
                images: Vec::new(),
                tool_references: Vec::new(),
            };
            let body = message_body(&LogMessage::from_wire(&wire), None);
            let mut rec = NewRecord::new(kind::MESSAGE, "broker", body);
            rec.run = run.into();
            rec
        };
        let warn = "Loop warning: the same call again";
        // Run 1's turns, then run-child's copies of them from before there was an origin.
        let turns = |run: &str| {
            vec![
                record(run, "user", "the task", ""),
                record(run, "user", warn, ""),
                record(run, "assistant", "", "c1"),
                record(run, "tool", "one match", "c1"),
            ]
        };
        let mut batch = turns("run-person");
        batch.extend(turns("run-child"));
        TreeThreadStore::new(&tree).append("main", batch).unwrap();
        let records = TreeThreadStore::new(&tree)
            .read("main", 0, usize::MAX)
            .unwrap()
            .records;

        // Every reader credits the copies to the run that wrote them.
        for run in ["run-person", "run-child"] {
            let reads = crate::memory_tool::memory_facts(&records, run).reads;
            assert_eq!(reads.values().sum::<u64>(), 1, "{run}");
            let facts = crate::resume::log_facts(&tree, "main", run).unwrap();
            assert_eq!(facts.model_requests, 1, "{run}");
        }
        let ctx = assemble_context(&records, MAIN_LANE).unwrap();
        assert_eq!(ctx.runs, ["run-person", "run-child"]);
        assert_eq!(
            main_user_messages(&records).collect::<Vec<_>>(),
            [
                (1, "run-person"),
                (2, "run-person"),
                (5, "run-child"),
                (6, "run-child")
            ]
        );
        assert_eq!(
            author_kinds(&delegated(), &records, &[1, 5]),
            [(1, "you".to_string()), (5, "your_agent".to_string())]
        );
        wm.commit_and_release("s1", "ws").unwrap();
        assert_eq!(
            crate::inbox::logged_user_messages_in(wm.layout(), "ws", "main", "run-child"),
            [warn]
        );
    }

    #[test]
    fn view_context_authors_user_messages_but_not_the_summary_message() {
        let header = vam_spec::compaction::SUMMARY_HEADER;
        let records = vec![
            msg(1, MAIN_LANE, "user", "old"),
            msg(2, MAIN_LANE, "user", "kept"),
            msg(3, MAIN_LANE, "assistant", "ok"),
            record(
                4,
                MAIN_LANE,
                kind::COMPACTION,
                json!({"keep_from": 2, "summary": {"role": "user",
                    "parts": [{"type": "text", "text": format!("{header}summary")}]}}),
            ),
            // A summary-lane instruction never reaches the main-lane context.
            msg(5, vam_spec::compaction::SUMMARY_LANE, "user", "summarise"),
        ];
        let ctx = assemble_context(&records, MAIN_LANE).unwrap();
        let out: Vec<Value> = ctx
            .seqs
            .iter()
            .zip(ctx.messages.iter())
            .map(|(s, m)| context_record_json(*s, m))
            .collect();
        assert_eq!(out.len(), 3, "summary, kept user, assistant");
        assert!(!has_author(&out[0]), "summary message");
        assert!(has_author(&out[1]), "kept user message");
        assert!(!has_author(&out[2]), "assistant");
        assert!(out
            .iter()
            .all(|v| v["message"]["parts"][0]["text"] != "summarise"));
    }

    #[test]
    fn legacy_user_turn_has_author_and_assistant_turn_has_none() {
        let turn: TurnRecord = serde_json::from_value(json!({
            "seq": 1, "prev_hash": "", "run_id": "r", "prompt": "q", "answer": "a",
            "model": "m", "manifest_hash": "", "timestamp": 0
        }))
        .unwrap();
        let out = legacy_records(&[turn]);
        let user = out.iter().find(|v| v["message"]["role"] == "user").unwrap();
        let asst = out
            .iter()
            .find(|v| v["message"]["role"] == "assistant")
            .unwrap();
        assert!(has_author(user));
        assert!(!has_author(asst));
    }
}
