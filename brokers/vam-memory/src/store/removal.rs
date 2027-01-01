//! Removing a fact for good (ME-R107 to ME-R112).
//!
//! A removal has two steps. The first is one transaction with the call it belongs to: the `retired`
//! event goes in, every row with the fact's words goes out, and a task in `upkeep` says that the
//! file still has to be rewritten. The second is [`rewrite`]: SQLite leaves copies of moved rows in
//! free and unused space, and the word index keeps deleted words until it is rebuilt, so the index
//! is rebuilt and the file is written anew. Only then does the call answer.
//!
//! A second step that fails leaves its task, and [`Store::finish_removals`] does it at the next
//! call for the tenant or at the next start. `unconfirmed` holds the ids whose removal nobody was
//! told of, so that asking again gets the answer the first call should have had.

use std::sync::Mutex;

use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, OptionalExtension, Transaction};

use super::{fmt_ts, insert_event, new_ulid, record_idem, EventRow, Scope, Store, EPISODE};
use crate::error::MemoryError;

/// `upkeep`: the file was written by a version that kept the words of facts that are gone.
const EARLIER_FILE: &str = "earlier-file";
/// `upkeep`: rows with words were deleted and the file is not rewritten yet.
const REWRITE: &str = "rewrite";
/// A rewrite holds its copy of the file in memory up to this size, and in a temporary file that
/// has no name beyond it.
const REWRITE_IN_MEMORY_BYTES: i64 = 256 * 1024 * 1024;

/// Migration 5. The trigger lets one change through: the hash and the category of a fact that is
/// gone are cleared, because a hash of a short text can be guessed.
pub(super) const MIGRATION: &str = r#"
CREATE TABLE forgetting_runs (
    run_id  TEXT NOT NULL,
    user_id TEXT NOT NULL,
    at      TEXT NOT NULL,
    PRIMARY KEY (run_id, user_id)
);
CREATE TABLE unconfirmed (
    fact_id   TEXT PRIMARY KEY,
    scope_key TEXT NOT NULL,
    message   INTEGER NOT NULL
);
CREATE TABLE upkeep (task TEXT PRIMARY KEY);
INSERT INTO upkeep (task) SELECT 'earlier-file' WHERE EXISTS (SELECT 1 FROM events);
CREATE INDEX facts_run ON facts (run_id);
DROP TRIGGER events_no_update;
CREATE TRIGGER events_no_update BEFORE UPDATE ON events
WHEN NOT (
    NEW.text_sha256 IS NULL
    AND NEW.detail IS json_remove(OLD.detail, '$.category', '$.lobe')
    AND NEW.rowid = OLD.rowid AND NEW.id IS OLD.id AND NEW.tenant IS OLD.tenant
    AND NEW.scope_key IS OLD.scope_key AND NEW.kind IS OLD.kind AND NEW.fact_id IS OLD.fact_id
    AND NEW.why IS OLD.why AND NEW.valid_from IS OLD.valid_from AND NEW.recorded IS OLD.recorded
    AND EXISTS (SELECT 1 FROM events r WHERE r.fact_id = OLD.fact_id AND r.kind = 'retired')
)
BEGIN SELECT RAISE(ABORT, 'events are append-only'); END;
"#;

/// A live fact that is about to go.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Going {
    pub fact_id: String,
    pub scope_key: String,
}

/// The person who asks for a removal and the run they ask in. Empty strings when there is none.
#[derive(Debug, Clone, Copy, Default)]
pub struct Asker<'a> {
    pub user: &'a str,
    pub run: &'a str,
}

/// What one transaction writes with: the tenant, the time and the source of event ids.
pub(super) struct Writer<'a> {
    pub tenant: &'a str,
    pub now: DateTime<Utc>,
    pub ids: &'a Mutex<ulid::Generator>,
}

/// Append `retired` for every fact in `going` and delete all rows that hold their words. Returns
/// the id of the first event. The caller commits, then calls [`Store::confirm`].
pub(super) fn remove_in_tx(
    tx: &Transaction<'_>,
    w: &Writer<'_>,
    going: &[Going],
    why: &str,
) -> Result<Option<String>, MemoryError> {
    let ts = fmt_ts(w.now);
    let mut first: Option<String> = None;
    for g in going {
        let event_id = new_ulid(w.ids, w.now)?;
        insert_event(
            tx,
            &EventRow {
                id: &event_id,
                tenant: w.tenant,
                scope_key: &g.scope_key,
                kind: "retired",
                fact_id: &g.fact_id,
                text_sha256: None,
                why: Some(why),
                detail: None,
                valid_from: &ts,
                recorded: &ts,
            },
        )?;
        let batch = first.get_or_insert(event_id);
        tx.execute(
            "INSERT OR REPLACE INTO unconfirmed (fact_id, scope_key, message, batch) \
             SELECT ?1, ?2, EXISTS (SELECT 1 FROM facts WHERE id = ?1 AND lobe = 'episode'), ?3",
            params![g.fact_id, g.scope_key, &*batch],
        )?;
    }
    if let Some(batch) = &first {
        // One statement for each table: most have no index on the id, and a list can be long.
        delete_words(
            tx,
            "IN (SELECT fact_id FROM unconfirmed WHERE batch = ?1)",
            params![batch],
        )?;
        add_task(tx, REWRITE)?;
    }
    Ok(first)
}

/// Delete the rows of the facts that `which` picks and clear what their events say of the words.
/// The events must hold their `retired` already.
fn delete_words(
    tx: &Transaction<'_>,
    which: &str,
    params: &[&dyn rusqlite::ToSql],
) -> Result<(), MemoryError> {
    // ME-R517: a `change` keeps the bare id of the fact it made under a digest of its words, and a
    // digest of a short text can be guessed. Other calls keep an answer in words, which stays.
    for (table, id) in [
        ("idempotency", "result"),
        ("facts", "id"),
        ("fact_texts", "fact_id"),
        ("facts_fts", "fact_id"),
        ("fact_vectors", "fact_id"),
    ] {
        tx.execute(&format!("DELETE FROM {table} WHERE {id} {which}"), params)?;
    }
    tx.execute(
        &format!(
            "UPDATE events SET text_sha256 = NULL, \
             detail = json_remove(detail, '$.category', '$.lobe') \
             WHERE kind = 'added' AND fact_id {which}"
        ),
        params,
    )?;
    Ok(())
}

fn add_task(tx: &Transaction<'_>, task: &str) -> Result<(), MemoryError> {
    tx.execute("INSERT OR IGNORE INTO upkeep (task) VALUES (?1)", [task])?;
    Ok(())
}

fn has_task(conn: &Connection, task: &str) -> Result<bool, MemoryError> {
    let sql = "SELECT EXISTS (SELECT 1 FROM upkeep WHERE task = ?1)";
    Ok(conn.query_row(sql, [task], |r| r.get(0))?)
}

/// Keep none of this person's messages of the run: mark it for those that arrive later, and return
/// those already kept.
fn messages_of_run(
    tx: &Transaction<'_>,
    run: &str,
    user: &str,
    ts: &str,
) -> Result<Vec<Going>, MemoryError> {
    if run.is_empty() || user.is_empty() {
        return Ok(vec![]);
    }
    tx.execute(
        "INSERT OR IGNORE INTO forgetting_runs (run_id, user_id, at) VALUES (?1, ?2, ?3)",
        params![run, user, ts],
    )?;
    let mut st = tx.prepare(
        "SELECT id, scope_key FROM facts WHERE run_id = ?1 AND user_id = ?2 AND lobe = ?3 \
         ORDER BY rowid",
    )?;
    let rows = st.query_map(params![run, user, EPISODE], |r| {
        Ok(Going {
            fact_id: r.get(0)?,
            scope_key: r.get(1)?,
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// What goes when `asker` removes a live fact: the fact, their messages of the run that saved it
/// (ME-R109) and, for a forget, their messages of the run they ask in (ME-R110). `None` when no
/// live fact has the id. A message takes no other message with it.
pub(super) fn going_with(
    tx: &Transaction<'_>,
    fact_id: &str,
    asker: Asker<'_>,
    ts: &str,
) -> Result<Option<Vec<Going>>, MemoryError> {
    let row: Option<(String, String, Option<String>)> = tx
        .query_row(
            "SELECT scope_key, lobe, run_id FROM facts WHERE id = ?1 AND retired_at IS NULL",
            [fact_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((scope_key, lobe, saved_in)) = row else {
        return Ok(None);
    };
    let mut going = vec![Going {
        fact_id: fact_id.to_string(),
        scope_key,
    }];
    let saved_in = saved_in.filter(|_| lobe != EPISODE).unwrap_or_default();
    for run in [saved_in.as_str(), asker.run] {
        for message in messages_of_run(tx, run, asker.user, ts)? {
            if !going.contains(&message) {
                going.push(message);
            }
        }
    }
    Ok(Some(going))
}

/// The first transaction of a file from an earlier version (ME-R112): everything already gone
/// loses its words, and a personal fact that was forgotten takes the messages of its run along.
fn apply_to_earlier_file(conn: &mut Connection, w: &Writer<'_>) -> Result<(), MemoryError> {
    if !has_task(conn, EARLIER_FILE)? {
        return Ok(());
    }
    let ts = fmt_ts(w.now);
    let tx = conn.transaction()?;
    let runs: Vec<(String, String)> = {
        let mut st = tx.prepare(
            "SELECT DISTINCT a.detail ->> '$.run_id', a.detail ->> '$.user_id' \
             FROM events r JOIN events a ON a.fact_id = r.fact_id AND a.kind = 'added' \
             WHERE r.kind = 'retired' AND r.why = 'forgotten' \
             AND a.detail ->> '$.scope' = 'personal' AND a.detail ->> '$.lobe' <> ?1 \
             AND a.detail ->> '$.run_id' IS NOT NULL AND a.detail ->> '$.user_id' IS NOT NULL",
        )?;
        let rows = st.query_map([EPISODE], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect::<Result<_, _>>()?
    };
    delete_words(
        &tx,
        "IN (SELECT fact_id FROM events WHERE kind = 'retired')",
        params![],
    )?;
    let mut messages = 0;
    for (run, user) in &runs {
        let going = messages_of_run(&tx, run, user, &ts)?;
        messages += going.len();
        // Nobody asked, so no later delete may count these.
        if let Some(batch) = remove_in_tx(&tx, w, &going, "forgotten")? {
            tx.execute("DELETE FROM unconfirmed WHERE batch = ?1", [batch])?;
        }
    }
    add_task(&tx, REWRITE)?;
    tx.execute("DELETE FROM upkeep WHERE task = ?1", [EARLIER_FILE])?;
    tx.commit()?;
    tracing::info!(messages, "memory file of an earlier version cleaned");
    Ok(())
}

/// The second step: rebuild the word index and write the file anew, so that no page holds a word of
/// a row that is gone.
fn rewrite(conn: &mut Connection) -> Result<(), MemoryError> {
    if !has_task(conn, REWRITE)? {
        return Ok(());
    }
    conn.execute("INSERT INTO facts_fts (facts_fts) VALUES ('rebuild')", [])?;
    let bytes: i64 = conn.query_row(
        "SELECT page_count * page_size FROM pragma_page_count, pragma_page_size",
        [],
        |r| r.get(0),
    )?;
    let large = bytes > REWRITE_IN_MEMORY_BYTES;
    if large {
        conn.execute_batch("PRAGMA temp_store = FILE")?;
    }
    let done = conn.execute_batch("VACUUM");
    if large {
        conn.execute_batch("PRAGMA temp_store = MEMORY")?;
    }
    done?;
    conn.execute("DELETE FROM upkeep WHERE task = ?1", [REWRITE])?;
    Ok(())
}

/// Both steps for everything the file still owes, on a connection the caller owns.
pub(crate) fn finish(
    conn: &mut Connection,
    tenant: &str,
    now: DateTime<Utc>,
    ids: &Mutex<ulid::Generator>,
) -> Result<(), MemoryError> {
    apply_to_earlier_file(conn, &Writer { tenant, now, ids })?;
    rewrite(conn)
}

/// Ask for a rewrite, whatever is in the file (after a rebuild dropped rows).
pub(crate) fn rewrite_all(conn: &mut Connection) -> Result<(), MemoryError> {
    let tx = conn.transaction()?;
    add_task(&tx, REWRITE)?;
    tx.commit()?;
    rewrite(conn)
}

/// Whether the file at `path` owes a removal or a migration, read without changing it.
pub(crate) fn owes_work(path: &std::path::Path) -> Result<bool, MemoryError> {
    let conn = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    let version: u32 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version < super::MIGRATIONS.len() as u32 {
        return Ok(true);
    }
    Ok(conn.query_row("SELECT EXISTS (SELECT 1 FROM upkeep)", [], |r| r.get(0))?)
}

/// A fact that a replace makes gone, with the scope the caller found it in.
#[derive(Debug, Clone, Copy)]
pub struct Named<'a> {
    pub id: &'a str,
    pub scope: &'a Scope,
}

/// What a person's own delete takes (ME-R514, ME-R515).
#[derive(Debug, Clone, Copy)]
pub enum Delete<'a> {
    /// One live memory of theirs.
    One(&'a str),
    /// An id that is on none of their lists: only what an earlier forget or delete took with it
    /// and could not say counts (ME-R518).
    Gone(&'a str),
    /// A whole list of theirs. An About you fact takes the messages of its run along; a message of
    /// an agent's list is in the list itself.
    List(&'a Scope),
}

/// What takes the place of a fact (ME-R104, ME-R106).
#[derive(Debug, Clone, Copy)]
pub enum Correction<'a> {
    /// A new fact.
    New(&'a super::NewFact),
    /// The live fact that holds the new text already. `pin` pins it, as a save of its text would.
    Kept {
        id: &'a str,
        scope: &'a Scope,
        pin: bool,
    },
}

/// What a person's own `change` of a fact adds to a replace, in the same transaction.
#[derive(Debug, Clone, Copy)]
pub struct ByPerson<'a> {
    /// Unpin the live fact that stays.
    pub unpin: bool,
    /// The scope key the call's key is kept under, and the key itself. Its result is the id of the
    /// fact that stands, and the ids of the facts that went are kept beside it (ME-R517).
    pub key: Option<(&'a str, &'a str)>,
}

impl Store {
    pub(super) fn writer<'a>(&'a self, tenant: &'a str, now: DateTime<Utc>) -> Writer<'a> {
        Writer {
            tenant,
            now,
            ids: &self.ids,
        }
    }

    /// Finish what earlier calls left (ME-R108). `Ok(false)` when words of a gone fact are still on
    /// the disk: other calls may go on, one that removes may not. An error when the file cannot be
    /// used at all.
    pub fn finish_removals(&self, tenant: &str) -> Result<bool, MemoryError> {
        let now = self.clock.now();
        self.with_conn(tenant, |conn| {
            apply_to_earlier_file(conn, &self.writer(tenant, now))?;
            Ok(match self.rewrite_file(conn) {
                Ok(()) => true,
                Err(e) => {
                    tracing::error!(tenant, error = %e, "a memory removal is not finished");
                    false
                }
            })
        })
    }

    fn rewrite_file(&self, conn: &mut Connection) -> Result<(), MemoryError> {
        #[cfg(test)]
        if has_task(conn, REWRITE)? && self.fail_rewrite.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(MemoryError::Internal("injected failure".into()));
        }
        rewrite(conn)
    }

    /// The second step of a removal this call made. Its answer is the confirmation, so the ids need
    /// not be remembered.
    pub(super) fn confirm(&self, tenant: &str, gone: &[Going]) -> Result<(), MemoryError> {
        if gone.is_empty() {
            return Ok(());
        }
        self.with_conn(tenant, |conn| {
            self.rewrite_file(conn)?;
            let tx = conn.transaction()?;
            for g in gone {
                tx.execute("DELETE FROM unconfirmed WHERE fact_id = ?1", [&g.fact_id])?;
            }
            tx.commit()?;
            Ok(())
        })
    }

    /// Make a live fact gone because `asker` said so, with their messages of the runs it touches
    /// (ME-R107, ME-R109, ME-R110). `false` when no live fact has the id.
    pub fn forget(
        &self,
        tenant: &str,
        fact_id: &str,
        asker: Asker<'_>,
        idem: Option<super::Idem<'_>>,
    ) -> Result<bool, MemoryError> {
        let now = self.clock.now();
        let ts = fmt_ts(now);
        let going = self.with_conn(tenant, |conn| {
            let tx = conn.transaction()?;
            let Some(going) = going_with(&tx, fact_id, asker, &ts)? else {
                return Ok(vec![]);
            };
            let event = remove_in_tx(&tx, &self.writer(tenant, now), &going, "forgotten")?;
            if let (Some(i), Some(event)) = (&idem, &event) {
                record_idem(&tx, &going[0].scope_key, i.key, i.result, event, &ts)?;
            }
            tx.commit()?;
            Ok(going)
        })?;
        for g in &going {
            tracing::info!(tenant, fact_id = %g.fact_id, why = "forgotten", "memory event appended: retired");
        }
        self.confirm(tenant, &going)?;
        Ok(!going.is_empty())
    }

    /// Make every fact of the scope saved up to `before` gone (ME-R115). Returns how many.
    pub fn erase(
        &self,
        tenant: &str,
        scope: &Scope,
        before: DateTime<Utc>,
    ) -> Result<usize, MemoryError> {
        let now = self.clock.now();
        let going = self.with_conn(tenant, |conn| {
            let tx = conn.transaction()?;
            let going: Vec<Going> = {
                let mut st = tx.prepare(
                    "SELECT id FROM facts WHERE scope_key = ?1 AND recorded <= ?2 \
                     AND retired_at IS NULL ORDER BY rowid",
                )?;
                let rows = st.query_map(params![scope.key(), fmt_ts(before)], |r| {
                    Ok(Going {
                        fact_id: r.get(0)?,
                        scope_key: scope.key(),
                    })
                })?;
                rows.collect::<Result<_, _>>()?
            };
            remove_in_tx(&tx, &self.writer(tenant, now), &going, "erased")?;
            tx.commit()?;
            Ok(going)
        })?;
        tracing::info!(tenant, scope = %scope.key(), count = going.len(), "memory of a Space erased");
        self.confirm(tenant, &going)?;
        Ok(going.len())
    }

    /// Make gone what `user` deletes of their own, in one transaction with the call's key and the
    /// count (ME-R517). `key` is the scope key it is kept under and the key itself. Returns every
    /// id that counts with its scope key: what goes now, and what went in an earlier forget or
    /// delete that could not say so. `None`, and nothing is written, when an id gives nothing.
    pub fn delete_own(
        &self,
        tenant: &str,
        user: &str,
        what: Delete<'_>,
        key: Option<(&str, &str)>,
    ) -> Result<Option<Vec<(String, String)>>, MemoryError> {
        let now = self.clock.now();
        let ts = fmt_ts(now);
        let done = self.with_conn(tenant, |conn| {
            let tx = conn.transaction()?;
            let asker = Asker { user, run: "" };
            let (mut going, earlier) = match what {
                Delete::One(id) => {
                    let going = going_with(&tx, id, asker, &ts)?.unwrap_or_default();
                    (going, Vec::new())
                }
                Delete::Gone(id) => (Vec::new(), untold_with(&tx, user, id)?),
                Delete::List(list) => (live_in(&tx, list, asker, &ts)?, untold_of(&tx, list)?),
            };
            if going.is_empty() && earlier.is_empty() && !matches!(what, Delete::List(_)) {
                return Ok(None);
            }
            remove_in_tx(&tx, &self.writer(tenant, now), &going, "forgotten")?;
            going.extend(earlier);
            // ME-R516: a message for an agent's list that was sent up to now does not come back.
            if let Delete::List(list @ Scope::Personal { .. }) = what {
                // A clock that stepped back does not move the mark earlier.
                let sql = "INSERT INTO deleted_lists (scope_key, at) VALUES (?1, ?2) \
                           ON CONFLICT (scope_key) DO UPDATE SET at = max(at, excluded.at)";
                tx.execute(sql, params![list.key(), ts])?;
            }
            if let Some((under, key)) = key {
                record_idem(&tx, under, key, &going.len().to_string(), "", &ts)?;
                // The ids that the count covers, for the key to tell later.
                let counted: Vec<&str> = going.iter().map(|g| g.fact_id.as_str()).collect();
                keep_beside(&tx, under, key, &counted.join(" "))?;
            }
            tx.commit()?;
            Ok(Some(going))
        })?;
        let Some(going) = done else {
            return Ok(None);
        };
        tracing::info!(
            tenant,
            count = going.len(),
            "memories deleted by their person"
        );
        self.confirm(tenant, &going)?;
        Ok(Some(
            going
                .into_iter()
                .map(|g| (g.fact_id, g.scope_key))
                .collect(),
        ))
    }

    /// A count that covers these ids has been said: forget that nobody was told of them.
    pub(crate) fn told(&self, tenant: &str, counted: &[String]) -> Result<(), MemoryError> {
        self.with_conn(tenant, |conn| {
            let tx = conn.transaction()?;
            for id in counted {
                tx.execute("DELETE FROM unconfirmed WHERE fact_id = ?1", [id])?;
            }
            tx.commit()?;
            Ok(())
        })
    }

    /// Make the `old` facts gone because `asker` said that `correction` is right, in one
    /// transaction with the new fact and the key (ME-R104, ME-R106, ME-R305). The first is the one
    /// the call named: a live fact of its scope, or one that an earlier call removed without an
    /// answer (ME-R108). Any further one is a live copy that goes with it. `call_scope` is the
    /// scope the call named; the key is stored under it. A further one may be a copy that an
    /// earlier call removed with the first and could not say so. Returns the id that stands and the
    /// answer; `None`, and nothing changes, when a fact is not as it is named.
    #[allow(clippy::too_many_arguments)]
    pub fn replace(
        &self,
        tenant: &str,
        call_scope: &Scope,
        old: &[Named<'_>],
        correction: Correction<'_>,
        asker: Asker<'_>,
        idem_key: Option<&str>,
        by_person: Option<ByPerson<'_>>,
    ) -> Result<Option<(String, String)>, MemoryError> {
        let now = self.clock.now();
        let ts = fmt_ts(now);
        let Some(named) = old.first() else {
            return Ok(None);
        };
        let done = self.with_conn(tenant, |conn| {
            let tx = conn.transaction()?;
            let mut going: Vec<Going> = Vec::new();
            for o in old {
                match going_with(&tx, o.id, asker, &ts)? {
                    // The fact leads the list. It goes only out of the scope it was found in.
                    Some(with) if with.first().is_some_and(|g| g.scope_key == o.scope.key()) => {
                        for g in with {
                            if !going.contains(&g) {
                                going.push(g);
                            }
                        }
                    }
                    None if is_unconfirmed(&tx, o.scope, o.id)? => {}
                    _ => return Ok(None),
                }
            }
            remove_in_tx(&tx, &self.writer(tenant, now), &going, "replaced")?;
            let (id, kind, note) = match correction {
                Correction::New(new) => (
                    self.add_in_tx(&tx, tenant, new, now)?.0,
                    new.scope.kind(),
                    "",
                ),
                Correction::Kept { id, scope, pin } => {
                    if pin {
                        super::pin_in_tx(&tx, tenant, id, true, &self.next_ulid(now)?, &ts)?;
                    }
                    (id.to_string(), scope.kind(), ", already saved")
                }
            };
            if let Some(person) = by_person {
                if person.unpin {
                    super::pin_in_tx(&tx, tenant, &id, false, &self.next_ulid(now)?, &ts)?;
                }
                super::use_in_tx(&tx, &id, &ts)?;
            }
            let mut answer = format!("Remembered {id} ({kind}{note})");
            for o in old {
                answer.push_str(&format!(", replaced {} ({})", o.id, o.scope.kind()));
            }
            if let Some((under, key)) = by_person.and_then(|p| p.key) {
                let event = removal_event(&tx, named.id)?;
                record_idem(&tx, under, key, &id, &event, &ts)?;
                let gone: Vec<&str> = old.iter().map(|o| o.id).collect();
                keep_beside(&tx, under, key, &gone.join(" "))?;
            }
            if let Some(key) = idem_key {
                let event = removal_event(&tx, named.id)?;
                record_idem(&tx, &call_scope.key(), key, &answer, &event, &ts)?;
            }
            tx.commit()?;
            Ok(Some((going, id, answer)))
        })?;
        let Some((mut going, id, answer)) = done else {
            return Ok(None);
        };
        tracing::info!(tenant, fact_id = %id, replaced = named.id, "memory event appended: replaced");
        for o in old {
            if !going.iter().any(|g| g.fact_id == o.id) {
                going.push(Going {
                    fact_id: o.id.to_string(),
                    scope_key: o.scope.key(),
                });
            }
        }
        self.confirm(tenant, &going)?;
        Ok(Some((id, answer)))
    }

    /// Whether an earlier call removed the fact and could not say so. Not for a message.
    pub fn is_unconfirmed(
        &self,
        tenant: &str,
        scope: &Scope,
        fact_id: &str,
    ) -> Result<bool, MemoryError> {
        self.with_conn(tenant, |conn| is_unconfirmed(conn, scope, fact_id))
    }

    /// The facts of `scope` that went in the same replace as `fact_id` and that nobody was told
    /// of: the events of one replace carry one time.
    pub fn unconfirmed_copies(
        &self,
        tenant: &str,
        scope: &Scope,
        fact_id: &str,
    ) -> Result<Vec<String>, MemoryError> {
        self.with_conn(tenant, |conn| {
            let mut st = conn.prepare(
                "SELECT u.fact_id FROM unconfirmed u \
                 JOIN events e ON e.fact_id = u.fact_id AND e.kind = 'retired' \
                 WHERE u.scope_key = ?1 AND u.message = 0 AND u.fact_id <> ?2 \
                 AND e.why = 'replaced' AND e.recorded = (SELECT recorded FROM events \
                 WHERE fact_id = ?2 AND kind = 'retired' AND why = 'replaced') \
                 ORDER BY e.rowid",
            )?;
            let rows = st.query_map(params![scope.key(), fact_id], |r| r.get(0))?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
    }

    /// A person asked to forget something in this run (ME-R110): none of their messages of it stay.
    pub fn keep_no_message_of(&self, tenant: &str, asker: Asker<'_>) -> Result<(), MemoryError> {
        let now = self.clock.now();
        let going = self.with_conn(tenant, |conn| {
            let tx = conn.transaction()?;
            let going = messages_of_run(&tx, asker.run, asker.user, &fmt_ts(now))?;
            remove_in_tx(&tx, &self.writer(tenant, now), &going, "forgotten")?;
            tx.commit()?;
            Ok(going)
        })?;
        self.confirm(tenant, &going)
    }

    /// Whether this person asked to forget something in this run, or had what it saved forgotten.
    pub fn keeps_no_message(&self, tenant: &str, asker: Asker<'_>) -> Result<bool, MemoryError> {
        self.with_conn(tenant, |conn| {
            let sql = "SELECT EXISTS (SELECT 1 FROM forgetting_runs \
                       WHERE run_id = ?1 AND user_id = ?2)";
            Ok(conn.query_row(sql, params![asker.run, asker.user], |r| r.get(0))?)
        })
    }

    /// The id was removed by a call that could not say so (ME-R108): forget that, record this
    /// call's answer, and return whether it was the case. The messages that went with it are not
    /// asked for by themselves, so they are told with it, unless other facts went in the same
    /// transaction: a delete of their list still counts those messages.
    pub fn confirm_earlier(
        &self,
        tenant: &str,
        scope: &Scope,
        fact_id: &str,
        idem: Option<super::Idem<'_>>,
    ) -> Result<bool, MemoryError> {
        let ts = fmt_ts(self.clock.now());
        self.with_conn(tenant, |conn| {
            let tx = conn.transaction()?;
            tx.execute(
                "DELETE FROM unconfirmed WHERE message = 1 AND fact_id <> ?1 AND batch = \
                 (SELECT batch FROM unconfirmed WHERE fact_id = ?1 AND scope_key = ?2 \
                 AND message = 0) \
                 AND NOT EXISTS (SELECT 1 FROM unconfirmed WHERE message = 0 AND fact_id <> ?1 \
                 AND batch = (SELECT batch FROM unconfirmed WHERE fact_id = ?1))",
                params![fact_id, scope.key()],
            )?;
            let found = tx.execute(
                "DELETE FROM unconfirmed WHERE fact_id = ?1 AND scope_key = ?2",
                params![fact_id, scope.key()],
            )?;
            if let (1, Some(i)) = (found, &idem) {
                let event = removal_event(&tx, fact_id)?;
                record_idem(&tx, &scope.key(), i.key, i.result, &event, &ts)?;
            }
            tx.commit()?;
            Ok(found == 1)
        })
    }
}

/// The person's own rows that went in one transaction with `fact_id` in a forget or delete, and
/// that nobody was told of. None when the id's own row is not one of them.
fn untold_with(conn: &Connection, user: &str, fact_id: &str) -> Result<Vec<Going>, MemoryError> {
    let mut st = conn.prepare(
        "SELECT fact_id, scope_key FROM unconfirmed WHERE COALESCE(batch, fact_id) IN \
         (SELECT COALESCE(u.batch, u.fact_id) FROM unconfirmed u \
          JOIN events e ON e.fact_id = u.fact_id AND e.kind = 'retired' \
          WHERE u.fact_id = ?1 AND e.why = 'forgotten') ORDER BY rowid",
    )?;
    let rows = st.query_map([fact_id], |r| {
        Ok(Going {
            fact_id: r.get(0)?,
            scope_key: r.get(1)?,
        })
    })?;
    let mut rows: Vec<Going> = rows.collect::<Result<_, _>>()?;
    let about_you = Scope::AboutYou {
        user_id: user.to_string(),
        agent_urn: String::new(),
    }
    .key();
    let any_agent = Scope::Personal {
        user_id: user.to_string(),
        agent_urn: String::new(),
    }
    .key();
    rows.retain(|g| g.scope_key == about_you || g.scope_key.starts_with(&any_agent));
    if !rows.iter().any(|g| g.fact_id == fact_id) {
        rows.clear();
    }
    Ok(rows)
}

/// Keep ids beside the key that was just recorded (ME-R517).
fn keep_beside(tx: &Transaction<'_>, under: &str, key: &str, ids: &str) -> Result<(), MemoryError> {
    let sql = "UPDATE idempotency SET gone = ?1 WHERE scope_key = ?2 AND key = ?3";
    tx.execute(sql, params![ids, under, key])?;
    Ok(())
}

/// What a delete of the list takes now: every live row of it, and for About you the messages of
/// the runs that saved its facts.
fn live_in(
    tx: &Transaction<'_>,
    list: &Scope,
    asker: Asker<'_>,
    ts: &str,
) -> Result<Vec<Going>, MemoryError> {
    let mut st = tx.prepare(
        "SELECT id, scope_key FROM facts WHERE scope_key = ?1 AND retired_at IS NULL \
         ORDER BY rowid",
    )?;
    let rows = st.query_map([list.key()], |r| {
        Ok(Going {
            fact_id: r.get(0)?,
            scope_key: r.get(1)?,
        })
    })?;
    let rows: Vec<Going> = rows.collect::<Result<_, _>>()?;
    if !matches!(list, Scope::AboutYou { .. }) {
        return Ok(rows);
    }
    let mut going = Vec::new();
    for fact in &rows {
        for g in going_with(tx, &fact.fact_id, asker, ts)?.unwrap_or_default() {
            if !going.contains(&g) {
                going.push(g);
            }
        }
    }
    Ok(going)
}

/// What an earlier forget or delete took of the list and could not say: its rows, and for About
/// you the messages that went with them.
fn untold_of(conn: &Connection, list: &Scope) -> Result<Vec<Going>, MemoryError> {
    let mut st = conn.prepare(
        "SELECT fact_id, scope_key FROM unconfirmed WHERE COALESCE(batch, fact_id) IN \
         (SELECT COALESCE(u.batch, u.fact_id) FROM unconfirmed u \
          JOIN events e ON e.fact_id = u.fact_id AND e.kind = 'retired' \
          WHERE u.scope_key = ?1 AND e.why = 'forgotten') \
         AND (scope_key = ?1 OR (?2 AND message = 1)) ORDER BY rowid",
    )?;
    let about_you = matches!(list, Scope::AboutYou { .. });
    let rows = st.query_map(params![list.key(), about_you], |r| {
        Ok(Going {
            fact_id: r.get(0)?,
            scope_key: r.get(1)?,
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

fn is_unconfirmed(conn: &Connection, scope: &Scope, fact_id: &str) -> Result<bool, MemoryError> {
    let sql = "SELECT EXISTS (SELECT 1 FROM unconfirmed \
               WHERE fact_id = ?1 AND scope_key = ?2 AND message = 0)";
    Ok(conn.query_row(sql, params![fact_id, scope.key()], |r| r.get(0))?)
}

/// The id of the event that says the fact is gone.
fn removal_event(tx: &Transaction<'_>, fact_id: &str) -> Result<String, MemoryError> {
    let sql = "SELECT id FROM events WHERE fact_id = ?1 AND kind = 'retired'";
    Ok(tx.query_row(sql, [fact_id], |r| r.get(0))?)
}
