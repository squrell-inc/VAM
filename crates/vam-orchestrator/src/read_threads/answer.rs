//! What vamd answers a `read_threads` call with (read-threads ET-R11 to ET-R14, ET-R18, ET-R19,
//! ET-R21). The owner, Space, current thread and source come from the run's row, never from the
//! arguments, and are checked again on every call.

use std::cmp::Reverse;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::{DateTime, SecondsFormat};
use prost_types::value::Kind;
use prost_types::Struct;
use rusqlite::{params, OptionalExtension};
use serde::Serialize;
use vam_security::vendor_text::VendorTextKind;
use vam_storage::Drive9Layout;

use super::load::{Budget, Files, Limits, ReadError};
use super::view::on_one_line;
use super::{thread_transcript, ThreadInput, Transcript};
use crate::delegation::SCHEDULE_RUN_SOURCE;
use crate::error::OrchestratorError;
use crate::memory_tool::floor_boundary;
use crate::owner::resolved_owner;
use crate::session::ToolCatalogEntry;
use crate::spaces::{OriginKind, ThreadRow};
use crate::workflow::SqliteWorkflowStore;

/// The host tool's name, and its adapter id.
pub const TOOL: &str = "read_threads";

/// One text for every thread that may not be opened, so that it tells nothing (ET-R12).
pub const NOT_FOUND: &str = "threads_not_found: no thread with that id can be read here";
pub const UNAVAILABLE: &str = "threads_unavailable: the threads could not be read right now";
pub const UNAVAILABLE_HERE: &str = "threads_unavailable_here: this run can't read other threads";

const DEFAULT_LIMIT: usize = 5;
const MAX_LIMIT: usize = 10;
const SNIPPET_CHARS: usize = 200;
/// How long past the reading deadline a call waits for a read that is stuck.
const STUCK_READ_GRACE: Duration = Duration::from_secs(2);

/// Catalog entry: a read-only host tool of vamd's own.
pub fn catalog_entry() -> ToolCatalogEntry {
    ToolCatalogEntry {
        tool_name: TOOL.to_string(),
        command: "host".to_string(),
        entrypoint: TOOL.to_string(),
        digest: vam_spec::validation::host_tool_digest(TOOL),
        side_effect: vam_spec::v1::SideEffectClass::ReadOnly as i32,
        skill_name: String::new(),
        approval_required: false,
        brings_outside_words: false,
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Request {
    List {
        words: Vec<String>,
        limit: usize,
    },
    Open {
        thread: String,
        offset: Option<usize>,
    },
}

fn bad_request(what: impl std::fmt::Display) -> String {
    format!("threads_bad_request: {what}")
}

/// ET-R19: the checks the guest makes, made again.
fn parse(args: &Struct) -> Result<Request, String> {
    let (mut query, mut open, mut limit, mut offset) = (None, None, None, None);
    let mut names: Vec<&String> = args.fields.keys().collect();
    names.sort();
    for name in names {
        let value = match args.fields.get(name).and_then(|v| v.kind.as_ref()) {
            None | Some(Kind::NullValue(_)) => None,
            value => value,
        };
        let text = || match value {
            None => Ok(None),
            Some(Kind::StringValue(s)) if !s.trim().is_empty() => Ok(Some(s.clone())),
            Some(_) => Err(bad_request(format!("{name} must be a non-empty string"))),
        };
        let number = |min: f64, max: f64, rule: &str| match value {
            None => Ok(None),
            Some(Kind::NumberValue(n)) if n.fract() == 0.0 && *n >= min && *n <= max => {
                Ok(Some(*n as usize))
            }
            Some(_) => Err(bad_request(format!("{name} must be a whole number {rule}"))),
        };
        match name.as_str() {
            "query" => query = text()?,
            "open" => open = text()?,
            "limit" => limit = number(1.0, MAX_LIMIT as f64, "from 1 to 10")?,
            "offset" => offset = number(0.0, f64::MAX, "of 0 or more")?,
            _ => return Err(bad_request(format!("unknown field \"{name}\""))),
        }
    }
    match open {
        Some(_) if query.is_some() || limit.is_some() => {
            Err(bad_request("open can't be used with query or limit"))
        }
        Some(thread) => Ok(Request::Open { thread, offset }),
        None if offset.is_some() => Err(bad_request("offset needs open")),
        None => Ok(Request::List {
            words: query
                .map(|q| q.split_whitespace().map(fold).collect())
                .unwrap_or_default(),
            limit: limit.unwrap_or(DEFAULT_LIMIT),
        }),
    }
}

/// The run that asks: its owner, its Space and the thread it is in.
struct Asker {
    owner: String,
    space_id: String,
    thread: String,
    session: Option<String>,
}

fn spec_thread(spec_json: &str) -> Option<String> {
    let spec =
        vam_spec::encoding::json_to_proto::<vam_spec::v1::RunSpec>("vam.v1.RunSpec", spec_json)
            .ok()?;
    crate::run_context::extract_thread_ref(&spec).ok()
}

fn run_place(store: &SqliteWorkflowStore, run_id: &str) -> Option<(String, String)> {
    let row: (Option<String>, Option<String>) = store
        .connection
        .lock()
        .ok()?
        .query_row(
            "SELECT space_id, spec_json FROM runs WHERE run_id = ?1",
            params![run_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .ok()??;
    let space_id = row.0.filter(|s| !s.is_empty())?;
    Some((space_id, spec_thread(&row.1?)?))
}

/// A thread a person or a schedule may have started; the run that did so is checked apart.
fn plain(row: &ThreadRow) -> bool {
    matches!(row.origin_kind(), OriginKind::Person | OriginKind::Schedule)
}

/// ET-R7 from the run's rows, all but who started its thread. `Err` is the refusal to answer
/// with; anything that cannot be looked up is a refusal.
fn asker(store: &SqliteWorkflowStore, run_id: &str) -> Result<Asker, &'static str> {
    let by_the_person = store
        .run_source(run_id)
        .is_ok_and(|source| source.is_none_or(|s| s.is_empty()));
    let shared_app = !matches!(store.run_shared_app_id(run_id), Ok(None));
    if !by_the_person || shared_app {
        return Err(UNAVAILABLE_HERE);
    }
    let owner = store
        .run_owner_user_id(run_id)
        .map_err(|_| UNAVAILABLE_HERE)?;
    let owner = resolved_owner(&owner).to_string();
    let (space_id, thread) = run_place(store, run_id).ok_or(UNAVAILABLE_HERE)?;
    let space = store.get_space(&owner, &space_id).map_err(|e| match e {
        OrchestratorError::NotFound(_) => NOT_FOUND,
        _ => UNAVAILABLE,
    })?;
    let row = store
        .get_thread(&owner, &space_id, &thread)
        .map_err(|_| UNAVAILABLE_HERE)?;
    if store.is_shared_app_space(&space) || !plain(&row) {
        return Err(UNAVAILABLE_HERE);
    }
    let session = store.get_run_session_id(run_id).ok().flatten();
    Ok(Asker {
        owner,
        space_id,
        thread,
        session,
    })
}

impl Asker {
    fn files(&self, layout: Drive9Layout) -> Files {
        Files::new(layout, &self.space_id, self.session.as_deref())
    }
}

/// Whether `run`, the one that started a thread of `owner`'s, was the person's or a schedule's.
fn may_have_started(store: &SqliteWorkflowStore, owner: &str, run: &str) -> bool {
    store
        .run_owner_user_id(run)
        .is_ok_and(|o| resolved_owner(&o) == owner)
        && store
            .run_source(run)
            .is_ok_and(|source| source.is_none_or(|s| s.is_empty() || s == SCHEDULE_RUN_SOURCE))
}

/// Whether the run may read the person's earlier threads (ET-R7): what offers it the tool.
pub fn may_read(store: &SqliteWorkflowStore, run_id: &str) -> bool {
    may_read_in(store, crate::manager::drive9_layout(), run_id)
}

pub(super) fn may_read_in(store: &SqliteWorkflowStore, layout: Drive9Layout, run_id: &str) -> bool {
    let Ok(asker) = asker(store, run_id) else {
        return false;
    };
    let mut budget = Budget::new(Limits::default());
    match asker.files(layout).started_by(&asker.thread, &mut budget) {
        // A new thread holds nothing yet: this run is the one that starts it.
        Ok(None) => true,
        Ok(Some(run)) => may_have_started(store, &asker.owner, &run),
        Err(_) => false,
    }
}

/// Runs a file read off the executor; `None` when it did not come back.
async fn off_executor<T: Send + 'static>(
    deadline: Instant,
    read: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    let read = tokio::task::spawn_blocking(read);
    tokio::time::timeout_at((deadline + STUCK_READ_GRACE).into(), read)
        .await
        .ok()?
        .ok()
}

enum Thread {
    Shown(Transcript),
    /// Not one to show: excluded, or it holds no message.
    Hidden,
    Unreadable,
    /// The call's limits were reached before anything of it was read.
    Stopped,
}

struct Call<'a> {
    store: &'a SqliteWorkflowStore,
    asker: Asker,
    files: Arc<Files>,
    budget: Budget,
}

impl Call<'_> {
    async fn read(&mut self, thread_id: &str) -> Thread {
        let (files, id, mut budget) = (self.files.clone(), thread_id.to_string(), self.budget);
        let read = off_executor(budget.deadline, move || {
            let loaded = files.load(&id, &mut budget);
            (loaded, budget)
        });
        let Some((loaded, budget)) = read.await else {
            return Thread::Stopped;
        };
        self.budget = budget;
        let loaded = match loaded {
            Ok(loaded) => loaded,
            Err(ReadError::Stopped) => return Thread::Stopped,
            Err(ReadError::Unreadable) => return Thread::Unreadable,
        };
        let Some(opener) = &loaded.opener else {
            return Thread::Hidden;
        };
        if !may_have_started(self.store, &self.asker.owner, opener) {
            return Thread::Hidden;
        }
        let input = ThreadInput {
            records: &loaded.records,
            broken: loaded.broken,
            timeline: &loaded.timeline,
        };
        let mut shown = thread_transcript(self.store, &self.asker.owner, false, input);
        shown.older_unread = loaded.partial;
        if shown.messages().next().is_some() {
            Thread::Shown(shown)
        } else if loaded.broken || loaded.partial {
            Thread::Unreadable
        } else {
            Thread::Hidden
        }
    }

    /// The Space's other threads that may be shown, the one with the latest run first.
    fn candidates(&self) -> Result<Vec<ThreadRow>, OrchestratorError> {
        let Asker {
            owner,
            space_id,
            thread,
            ..
        } = &self.asker;
        let mut rows = self.store.list_thread_rows(owner, space_id)?;
        rows.retain(|row| plain(row) && &row.thread_id != thread);
        let specs: Vec<Option<String>> = {
            let connection = self
                .store
                .connection
                .lock()
                .map_err(|_| OrchestratorError::StorageUnavailable)?;
            let mut runs = connection
                .prepare("SELECT spec_json FROM runs WHERE space_id = ?1 ORDER BY rowid DESC")?;
            let specs = runs.query_map(params![space_id], |r| r.get(0))?;
            specs.collect::<Result<_, _>>()?
        };
        let mut latest = HashMap::new();
        for (rank, json) in specs.iter().enumerate() {
            if let Some(thread) = json.as_deref().and_then(spec_thread) {
                latest.entry(thread).or_insert(rank);
            }
        }
        rows.sort_by_key(|row| {
            let rank = latest.get(&row.thread_id).copied().unwrap_or(usize::MAX);
            (rank, Reverse(row.created_at))
        });
        Ok(rows)
    }

    async fn list(&mut self, words: &[String], limit: usize) -> Result<String, String> {
        let rows = self.candidates().map_err(|_| UNAVAILABLE.to_string())?;
        let mut found = Vec::new();
        let mut more = false;
        for row in rows {
            if self.budget.expired() {
                more = true;
                break;
            }
            match self.read(&row.thread_id).await {
                Thread::Shown(shown) => {
                    found.extend(listed(&row, &shown, words));
                    // Only the newest part fitted: nothing is left for older threads.
                    if shown.older_unread {
                        more = true;
                        break;
                    }
                }
                Thread::Hidden => {}
                Thread::Unreadable => more = true,
                Thread::Stopped => {
                    more = true;
                    break;
                }
            }
        }
        // Stable: threads of the same instant keep the latest run first.
        found
            .sort_by_key(|thread| Reverse(DateTime::parse_from_rfc3339(&thread.last_message).ok()));
        more |= found.len() > limit;
        found.truncate(limit);
        serde_json::to_string(&List {
            threads: found,
            more: more.then_some(true),
        })
        .map_err(|_| UNAVAILABLE.to_string())
    }

    async fn open(&mut self, thread_id: &str, offset: Option<usize>) -> Result<String, String> {
        if thread_id == self.asker.thread {
            return Err(NOT_FOUND.to_string());
        }
        let row = self
            .store
            .get_thread(&self.asker.owner, &self.asker.space_id, thread_id)
            .map_err(|e| match e {
                OrchestratorError::NotFound(_) => NOT_FOUND.to_string(),
                _ => UNAVAILABLE.to_string(),
            })?;
        if !plain(&row) {
            return Err(NOT_FOUND.to_string());
        }
        let shown = match self.read(&row.thread_id).await {
            Thread::Shown(shown) => shown,
            Thread::Hidden => return Err(NOT_FOUND.to_string()),
            Thread::Unreadable | Thread::Stopped => return Err(UNAVAILABLE.to_string()),
        };
        let Some(page) = shown.page(offset) else {
            return Err(bad_request(format!(
                "offset {} is past the end ({} bytes)",
                offset.unwrap_or_default(),
                shown.text().len()
            )));
        };
        let last = shown.messages().next_back().map_or("", |m| m.at.as_str());
        Ok(format!(
            "Thread: {}\nStarted: {}\nLast message: {last}\n\n{}",
            on_one_line(&row.label),
            started(&row),
            page.render()
        ))
    }
}

#[derive(Serialize)]
struct List {
    threads: Vec<Listed>,
    #[serde(skip_serializing_if = "Option::is_none")]
    more: Option<bool>,
}

#[derive(Serialize)]
struct Listed {
    thread: String,
    title: String,
    started: String,
    #[serde(rename = "lastMessage")]
    last_message: String,
    messages: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    snippet: Option<String>,
}

fn started(row: &ThreadRow) -> String {
    DateTime::from_timestamp(row.created_at, 0)
        .map(|t| t.to_rfc3339_opts(SecondsFormat::Secs, true))
        .unwrap_or_default()
}

/// The list's entry for a thread; `None` when it does not hold every word (ET-R13).
fn listed(row: &ThreadRow, shown: &Transcript, words: &[String]) -> Option<Listed> {
    let newest = shown.messages().next_back()?;
    let snippet = if words.is_empty() {
        None
    } else {
        let title = fold(&row.label);
        let texts: Vec<(&str, String)> = shown
            .messages()
            .map(|m| (m.text.as_str(), fold(&m.text)))
            .collect();
        let held = |word: &String| {
            title.contains(word) || texts.iter().any(|(_, folded)| folded.contains(word))
        };
        if !words.iter().all(held) {
            return None;
        }
        let (text, at) = texts
            .iter()
            .find_map(|(text, folded)| {
                let at = words.iter().filter_map(|w| folded.find(w.as_str())).min()?;
                Some((*text, unfolded_offset(text, at)))
            })
            // Only the title matches.
            .unwrap_or((&newest.text, 0));
        Some(snippet_around(text, at))
    };
    Some(Listed {
        thread: row.thread_id.clone(),
        title: row.label.clone(),
        started: started(row),
        last_message: newest.at.clone(),
        messages: shown.messages().count(),
        snippet,
    })
}

/// `text` in lower case, for matching in any letter case.
fn fold(text: &str) -> String {
    text.chars()
        .flat_map(char::to_lowercase)
        .map(|c| if c == 'ς' { 'σ' } else { c })
        .collect()
}

/// The byte offset in `text` of what [`fold`] puts at `folded_at`.
fn unfolded_offset(text: &str, folded_at: usize) -> usize {
    let mut folded = 0;
    for (at, c) in text.char_indices() {
        folded += c.to_lowercase().map(char::len_utf8).sum::<usize>();
        if folded > folded_at {
            return at;
        }
    }
    text.len()
}

/// At most [`SNIPPET_CHARS`] characters of `text`, a quarter of them before byte `at`.
fn snippet_around(text: &str, at: usize) -> String {
    let at = floor_boundary(text, at);
    let start = text[..at]
        .char_indices()
        .rev()
        .take(SNIPPET_CHARS / 4)
        .last()
        .map_or(at, |(i, _)| i);
    text[start..].chars().take(SNIPPET_CHARS).collect()
}

/// Answers one `read_threads` call of `run_id`. `Ok` is data the guest fences; `Err` is a typed
/// `threads_` refusal.
pub async fn answer(
    store: &SqliteWorkflowStore,
    run_id: &str,
    args: &Struct,
) -> Result<String, String> {
    let layout = crate::manager::drive9_layout();
    answer_in(store, layout, Limits::default(), run_id, args).await
}

pub(super) async fn answer_in(
    store: &SqliteWorkflowStore,
    layout: Drive9Layout,
    limits: Limits,
    run_id: &str,
    args: &Struct,
) -> Result<String, String> {
    let request = parse(args)?;
    let asker = asker(store, run_id)?;
    let files = Arc::new(asker.files(layout));
    // One deadline for the whole call (ET-R18), so that vamd answers while the guest waits.
    let budget = Budget::new(limits);
    // ET-R11: who started the run's own thread is read again. Its bytes are not the call's.
    let (own, thread) = (files.clone(), asker.thread.clone());
    let mut own_budget = Budget::new(Limits::default());
    own_budget.deadline = budget.deadline;
    let opener = off_executor(budget.deadline, move || {
        own.started_by(&thread, &mut own_budget)
    })
    .await
    .and_then(Result::ok)
    .ok_or(UNAVAILABLE)?;
    if opener.is_some_and(|run| !may_have_started(store, &asker.owner, &run)) {
        return Err(UNAVAILABLE_HERE.to_string());
    }
    let mut call = Call {
        store,
        asker,
        files,
        budget,
    };
    let text = match request {
        Request::List { words, limit } => call.list(&words, limit).await?,
        Request::Open { thread, offset } => call.open(&thread, offset).await?,
    };
    // ET-R21: old words are outside text to this run; a hit makes `remember` ask first.
    crate::host_tools::scan_and_flag(
        store,
        call.asker.session.as_deref().unwrap_or_default(),
        run_id,
        "vam:threads",
        TOOL,
        VendorTextKind::ToolResult,
        &text,
    );
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_list_past_its_deadline_reads_nothing_more_and_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let store = SqliteWorkflowStore::in_memory().unwrap();
        store.create_user("u1", "ada").unwrap();
        let space = store
            .create_space("u1", Some("urn:vam:agent:a"), "s", "run", None)
            .unwrap()
            .space_id;
        store.create_thread("u1", &space, "Old", "run").unwrap();
        let asker = Asker {
            owner: "u1".into(),
            space_id: space,
            thread: "here".into(),
            session: None,
        };
        let files = Arc::new(asker.files(Drive9Layout::new(dir.path())));
        let mut call = Call {
            store: &store,
            asker,
            files,
            budget: Budget::new(Limits {
                read_for: Duration::ZERO,
                ..Limits::default()
            }),
        };
        let list = call.list(&[], DEFAULT_LIMIT).await.unwrap();
        assert_eq!(list, r#"{"threads":[],"more":true}"#);
    }
}
