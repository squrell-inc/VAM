//! Follows a run back to where its words come from: the run that handed it work, the runs it
//! reports, the run that started its background job, the grant of the owner's own schedule, and
//! the runs recorded in the chats behind those.
//!
//! A run that has a mark is read from it: the mark already stands for everything behind it. A run
//! without one (from before marks were kept) is judged by what it left behind. Anything missing,
//! unreadable or too far back is "could not check".
//!
//! A report does not carry the pause for other people's words: what is reached only by way of a
//! report drops that cause and nothing else. A run or chat reached in another way too counts in
//! full, whichever way comes first.

use std::collections::{HashMap, HashSet};
use std::hash::Hash;

use rusqlite::{params, Connection, OptionalExtension};

use super::{
    chat_of_run, classify, judge_chat, judge_flagged, judge_run_app, judge_source, stored_mark,
    Cause, Findings, Origin, Source, Unchecked, UnsavedMarks, RUNS_OF_CHAT,
    UNREADABLE_SPEC_OF_THREAD,
};

/// The most links followed from a run to the run it came from.
pub(super) const MAX_LINK_DEPTH: usize = 8;

/// Where a run's source says its words come from.
pub(super) enum Link {
    /// A hand-off: the run that handed the work over.
    Parent(String),
    /// A report: the child it names, and every child whose report joined it.
    Report(String),
    /// A background job: the run that started it.
    Job(String),
    /// The owner's own schedule or delayed message: the grant it runs on.
    Schedule,
}

/// The run that started a background job.
fn job_parent(conn: &Connection, job_id: &str) -> rusqlite::Result<String> {
    conn.query_row(
        "SELECT parent_run_id FROM background_jobs WHERE job_id = ?1",
        [job_id],
        |row| row.get(0),
    )
}

/// The children a report run reports, as recorded when it was queued.
fn joined_children(conn: &Connection, report_run_id: &str) -> rusqlite::Result<Vec<String>> {
    let mut statement = conn
        .prepare("SELECT child_run_id FROM delegations WHERE report_run_id = ?1 ORDER BY rowid")?;
    let rows = statement.query_map([report_run_id], |row| row.get(0))?;
    rows.collect()
}

/// The most runs read by [`another_started`].
const MAX_STARTERS: usize = 64;

/// Whether a colleague or an outside trigger started `run_id`, or an earlier run whose hand-off
/// or background job led to it. Only what started each run counts, not what its chat holds. The
/// owner's own schedule ends the walk. A link that cannot be read is not followed.
pub(super) fn another_started(conn: &Connection, run_id: &str) -> bool {
    let mut waiting = vec![run_id.to_string()];
    let mut read = HashSet::new();
    while let Some(run_id) = waiting.pop() {
        if read.len() >= MAX_STARTERS || !read.insert(run_id.clone()) {
            continue;
        }
        let source = conn.query_row(
            "SELECT source FROM runs WHERE run_id = ?1",
            [&run_id],
            |row| row.get::<_, Option<String>>(0),
        );
        let Ok(source) = source else {
            continue;
        };
        match classify(&run_id, source.as_deref()) {
            Origin::Paused(Cause::Colleague | Cause::OutsideTrigger) => return true,
            Origin::From(Link::Parent(parent)) => waiting.push(parent),
            Origin::From(Link::Job(job)) => waiting.extend(job_parent(conn, &job).ok()),
            Origin::From(Link::Report(child)) => {
                waiting.extend(joined_children(conn, &run_id).unwrap_or_default());
                waiting.push(child);
            }
            Origin::Paused(
                Cause::SharedApp | Cause::SuspiciousText | Cause::Others | Cause::AppWords(_),
            )
            | Origin::From(Link::Schedule)
            | Origin::Owner
            | Origin::Unchecked(_)
            | Origin::NotCounted(_) => {}
        }
    }
    false
}

/// Which runs or chats a walk has read, and whether it read each in full (not only by way of a
/// report).
type Read<K> = HashMap<K, bool>;

/// Whether `key` was read in a way that covers reading it now.
fn covered<K: Eq + Hash>(read: &Read<K>, key: &K, in_full: bool) -> bool {
    read.get(key)
        .is_some_and(|was_in_full| *was_in_full || !in_full)
}

/// Notes that `key` is read now; false when an earlier read covers this one.
fn enter<K: Eq + Hash>(read: &mut Read<K>, key: K, in_full: bool) -> bool {
    if covered(read, &key, in_full) {
        return false;
    }
    read.insert(key, in_full);
    true
}

/// One screening's walk. No run's link is followed twice the same way, so a cycle ends.
pub(super) struct Walk<'a> {
    conn: &'a Connection,
    unsaved: &'a UnsavedMarks,
    pub(super) found: Findings,
    followed: Read<String>,
    seen: Read<String>,
    chats_read: Read<(String, String)>,
}

impl<'a> Walk<'a> {
    /// A walk from `run_id`, which `found` already covers.
    pub(super) fn new(
        conn: &'a Connection,
        unsaved: &'a UnsavedMarks,
        run_id: &str,
        found: Findings,
    ) -> Self {
        Self {
            conn,
            unsaved,
            found,
            followed: HashMap::from([(run_id.to_string(), true)]),
            seen: HashMap::new(),
            chats_read: HashMap::new(),
        }
    }

    fn in_full(&self) -> bool {
        !self.found.behind_report
    }

    /// Judges what `run_id`'s source leads to.
    pub(super) fn follow(&mut self, run_id: &str, link: Link, depth: usize) {
        match link {
            Link::Parent(parent) => self.linked(&parent, depth + 1),
            Link::Report(child) => match joined_children(self.conn, run_id) {
                Ok(joined) if !joined.is_empty() => {
                    let behind = std::mem::replace(&mut self.found.behind_report, true);
                    self.linked(&child, depth + 1);
                    for child in joined {
                        self.linked(&child, depth + 1);
                    }
                    self.found.behind_report = behind;
                }
                _ => self.found.doubt(Unchecked::Run),
            },
            Link::Job(job) => match job_parent(self.conn, &job) {
                Ok(parent) => self.linked(&parent, depth + 1),
                Err(_) => self.found.doubt(Unchecked::Run),
            },
            Link::Schedule => {
                let grant = self.conn.query_row(
                    "SELECT grant_id FROM run_requests WHERE run_id = ?1",
                    [run_id],
                    |row| row.get::<_, Option<String>>(0),
                );
                match grant {
                    Ok(Some(grant)) if !grant.is_empty() => self.grant(&grant, depth),
                    _ => self.found.doubt(Unchecked::Grant),
                }
            }
        }
    }

    /// The grant's own mark, or for a grant from before marks were kept the run that made it.
    fn grant(&mut self, grant_id: &str, depth: usize) {
        match stored_mark(self.conn, "grant", grant_id, "") {
            Ok(Some(cause)) => self.found.mark(&cause, Unchecked::Grant),
            Ok(None) => {
                let creator = self.conn.query_row(
                    "SELECT source_run_id FROM api_keys WHERE key_id = ?1",
                    [grant_id],
                    |row| row.get::<_, Option<String>>(0),
                );
                match creator {
                    Ok(Some(run_id)) if !run_id.is_empty() => self.linked(&run_id, depth + 1),
                    _ => self.found.doubt(Unchecked::Grant),
                }
            }
            Err(_) => self.found.doubt(Unchecked::Grant),
        }
    }

    /// A run that another comes from, with its own chat.
    fn linked(&mut self, run_id: &str, depth: usize) {
        let key = run_id.to_string();
        let in_full = self.in_full();
        // Judged already as an earlier run of a chat: its source was read and followed there.
        let judged = covered(&self.seen, &key, in_full);
        // A run read before is within the depth limit, also when it is read again in full.
        let read_before = self.seen.contains_key(&key) || self.followed.contains_key(&key);
        if !enter(&mut self.followed, key, in_full) {
            return;
        }
        if !read_before && depth > MAX_LINK_DEPTH {
            self.found.doubt(Unchecked::Run);
            return;
        }
        let session = self.conn.query_row(
            "SELECT session_id FROM runs WHERE run_id = ?1",
            [run_id],
            |row| row.get::<_, Option<String>>(0),
        );
        let Ok(session) = session else {
            self.found.doubt(Unchecked::Run);
            return;
        };
        let chats = match chat_of_run(self.conn, run_id) {
            Ok(Some((space, thread))) => {
                judge_chat(self.conn, run_id, &space, &thread, &mut self.found)
            }
            Ok(None) => {
                self.found.doubt(Unchecked::Thread);
                Vec::new()
            }
            Err(_) => {
                self.found.doubt(Unchecked::Run);
                Vec::new()
            }
        };
        let runs = [run_id].into_iter();
        if self.unsaved.holds(session.as_deref(), runs, &chats) {
            self.found.doubt(Unchecked::MarkNotSaved);
        }
        judge_flagged(self.conn, run_id, &mut self.found);
        match stored_mark(self.conn, "run", run_id, "") {
            Ok(Some(cause)) => self.found.mark(&cause, Unchecked::Run),
            Ok(None) => {
                // The chat's earlier runs before this run's own link, as in screening.
                for chat in chats.iter().rev() {
                    self.whole_chat(chat, depth);
                }
                match judge_source(self.conn, run_id, &mut self.found) {
                    Source::Judged => judge_run_app(self.conn, run_id, &mut self.found),
                    Source::From(link) => {
                        judge_run_app(self.conn, run_id, &mut self.found);
                        if !judged {
                            self.follow(run_id, link, depth);
                        }
                    }
                    // Nothing says whose words led to work handed on by a run nobody typed.
                    Source::NotCounted(_) => self.found.doubt(Unchecked::Run),
                }
            }
            Err(_) => self.found.doubt(Unchecked::Run),
        }
    }

    /// Every run recorded in a chat, oldest first. A chat that no run names has no words: run
    /// rows are deleted only for host sessions, which name no chat, and an erased Space loses
    /// its run specs in the transaction that deletes its threads.
    pub(super) fn whole_chat(&mut self, chat: &(String, String), depth: usize) {
        let in_full = self.in_full();
        if !enter(&mut self.chats_read, chat.clone(), in_full) {
            return;
        }
        let (space, thread) = chat;
        match runs_of_chat(self.conn, space, thread) {
            Ok(Some(runs)) => {
                for run_id in runs {
                    self.seen(&run_id, depth);
                }
            }
            _ => self.found.doubt(Unchecked::History),
        }
    }

    /// An earlier run whose words are in a history: its mark, or for a run without one what its
    /// source, App and links say. Its flagged text counts either way.
    pub(super) fn seen(&mut self, run_id: &str, depth: usize) {
        if run_id.is_empty() {
            self.found.doubt(Unchecked::History);
            return;
        }
        let key = run_id.to_string();
        let in_full = self.in_full();
        if covered(&self.followed, &key, in_full) || !enter(&mut self.seen, key, in_full) {
            return;
        }
        let session = self
            .conn
            .query_row(
                "SELECT session_id FROM runs WHERE run_id = ?1",
                [run_id],
                |row| row.get::<_, Option<String>>(0),
            )
            .optional();
        let Ok(session) = session else {
            self.found.doubt(Unchecked::History);
            return;
        };
        let session = session.flatten();
        if self
            .unsaved
            .holds(session.as_deref(), [run_id].into_iter(), &[])
        {
            self.found.doubt(Unchecked::MarkNotSaved);
        }
        match stored_mark(self.conn, "run", run_id, "") {
            Ok(Some(cause)) => self.found.mark(&cause, Unchecked::History),
            // A run nobody typed adds no one else's words.
            Ok(None) => match judge_source(self.conn, run_id, &mut self.found) {
                Source::Judged => judge_run_app(self.conn, run_id, &mut self.found),
                Source::From(link) => {
                    judge_run_app(self.conn, run_id, &mut self.found);
                    self.follow(run_id, link, depth);
                }
                Source::NotCounted(_) => {}
            },
            Err(_) => self.found.doubt(Unchecked::History),
        }
        judge_flagged(self.conn, run_id, &mut self.found);
    }
}

/// The runs whose own spec names this chat. `None` when a spec that cannot be read names the
/// thread.
fn runs_of_chat(
    conn: &Connection,
    space: &str,
    thread: &str,
) -> rusqlite::Result<Option<Vec<String>>> {
    let unreadable: bool = conn.query_row(UNREADABLE_SPEC_OF_THREAD, [thread], |row| row.get(0))?;
    if unreadable {
        return Ok(None);
    }
    let mut statement = conn.prepare(RUNS_OF_CHAT)?;
    let rows = statement.query_map(params![space, thread], |row| row.get(0))?;
    rows.collect::<rusqlite::Result<_>>().map(Some)
}
