//! Follows a run back to where its words come from: the run that handed it work, the runs it
//! reports, the run that started its background job, the grant of the owner's own schedule, and
//! the runs recorded in the chats behind those.
//!
//! A run that has a mark is read from it: the mark already stands for everything behind it. A run
//! without one (from before marks were kept) is judged by what it left behind. Anything missing,
//! unreadable or too far back is "could not check".

use std::collections::HashSet;

use rusqlite::{params, Connection, OptionalExtension};

use super::{
    chat_of_run, judge_chat, judge_flagged, judge_run_app, judge_source, stored_mark, Findings,
    Source, Unchecked, UnsavedMarks,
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

/// One screening's walk. Each run is judged once, so a cycle ends.
pub(super) struct Walk<'a> {
    conn: &'a Connection,
    unsaved: &'a UnsavedMarks,
    pub(super) found: Findings,
    followed: HashSet<String>,
    seen: HashSet<String>,
    chats_read: HashSet<(String, String)>,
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
            followed: HashSet::from([run_id.to_string()]),
            seen: HashSet::new(),
            chats_read: HashSet::new(),
        }
    }

    /// Judges what `run_id`'s source leads to.
    pub(super) fn follow(&mut self, run_id: &str, link: Link, depth: usize) {
        match link {
            Link::Parent(parent) => self.linked(&parent, depth + 1),
            Link::Report(child) => match self.joined_children(run_id) {
                Ok(joined) if !joined.is_empty() => {
                    self.linked(&child, depth + 1);
                    for child in joined {
                        self.linked(&child, depth + 1);
                    }
                }
                _ => self.found.doubt(Unchecked::Run),
            },
            Link::Job(job) => {
                let parent = self.conn.query_row(
                    "SELECT parent_run_id FROM background_jobs WHERE job_id = ?1",
                    [job],
                    |row| row.get::<_, String>(0),
                );
                match parent {
                    Ok(parent) => self.linked(&parent, depth + 1),
                    Err(_) => self.found.doubt(Unchecked::Run),
                }
            }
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

    /// The children a report run reports, as recorded when it was queued.
    fn joined_children(&self, report_run_id: &str) -> rusqlite::Result<Vec<String>> {
        let mut statement = self.conn.prepare(
            "SELECT child_run_id FROM delegations WHERE report_run_id = ?1 ORDER BY rowid",
        )?;
        let rows = statement.query_map([report_run_id], |row| row.get(0))?;
        rows.collect()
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
        if !self.followed.insert(run_id.to_string()) {
            return;
        }
        if depth > MAX_LINK_DEPTH {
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
                match judge_source(self.conn, run_id, &mut self.found) {
                    Source::Judged => judge_run_app(self.conn, run_id, &mut self.found),
                    Source::From(link) => {
                        judge_run_app(self.conn, run_id, &mut self.found);
                        self.follow(run_id, link, depth);
                    }
                    // Nothing says whose words led to work handed on by a run nobody typed.
                    Source::NotCounted(_) => self.found.doubt(Unchecked::Run),
                }
                for chat in &chats {
                    self.whole_chat(chat, depth);
                }
            }
            Err(_) => self.found.doubt(Unchecked::Run),
        }
    }

    /// Every run recorded in a chat. A chat with no run and no mark has no record at all.
    pub(super) fn whole_chat(&mut self, chat: &(String, String), depth: usize) {
        let (space, thread) = chat;
        let Ok(runs) = runs_of_chat(self.conn, space, thread) else {
            self.found.doubt(Unchecked::History);
            return;
        };
        if runs.is_empty() && !matches!(stored_mark(self.conn, "chat", space, thread), Ok(Some(_)))
        {
            self.found.doubt(Unchecked::Thread);
        }
        if self.chats_read.insert(chat.clone()) {
            for run_id in runs {
                self.seen(&run_id, depth);
            }
        }
    }

    /// An earlier run whose words are in a history: its mark, or for a run without one what its
    /// source, App and links say. Its flagged text counts either way.
    pub(super) fn seen(&mut self, run_id: &str, depth: usize) {
        if run_id.is_empty() {
            self.found.doubt(Unchecked::History);
            return;
        }
        if self.followed.contains(run_id) || !self.seen.insert(run_id.to_string()) {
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

/// The runs whose own spec names this chat.
fn runs_of_chat(conn: &Connection, space: &str, thread: &str) -> rusqlite::Result<Vec<String>> {
    // `instr` first: only rows that name the thread are parsed.
    let mut statement = conn.prepare(
        "SELECT run_id FROM runs WHERE instr(spec_json, ?2) > 0 \
         AND json_extract(spec_json, '$.spaceId') = ?1 \
         AND json_extract(spec_json, '$.threadId') = ?2 ORDER BY rowid",
    )?;
    let rows = statement.query_map(params![space, thread], |row| row.get(0))?;
    rows.collect()
}
