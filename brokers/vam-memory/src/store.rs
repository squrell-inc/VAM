//! The event log and the tables derived from it (MB-R4, MB-R20, MB-R28), one SQLite file per
//! tenant under `<state-dir>/tenants/<tenant_id>.db`.
//!
//! Events are append-only and never hold fact text, only the fact id and a SHA-256 of the text. The
//! text lives in `fact_texts`, one row per fact. When a fact is gone [`removal`] deletes every copy
//! of its words and clears the hash; that is the one change an event allows. `facts` and `facts_fts` are derived and rebuilt from
//! the log by [`crate::rebuild`]. Every write is one transaction.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use chrono::{DateTime, Duration, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use sha2::{Digest, Sha256};

use crate::clock::Clock;
use crate::error::MemoryError;
use removal::{remove_in_tx, Going};

mod episode;
pub use episode::{EPISODE_CAP, SNIPPET_CHARS};
mod removal;
pub(crate) use removal::{finish, owes_work, rewrite_all};
pub use removal::{Asker, ByPerson, Correction, Delete, Named};
mod vectors;
pub use vectors::{PendingText, Suggestable, VectorIndex, VectorRow};

/// Schema versions, applied in order and tracked by `PRAGMA user_version`. Add, never edit.
pub const MIGRATIONS: &[&str] = &[
    r#"
CREATE TABLE events (
    id          TEXT PRIMARY KEY,
    tenant      TEXT NOT NULL,
    scope_key   TEXT NOT NULL,
    kind        TEXT NOT NULL CHECK (kind IN ('added','retired','pinned','unpinned')),
    fact_id     TEXT NOT NULL,
    text_sha256 TEXT,
    why         TEXT,
    detail      TEXT,
    valid_from  TEXT NOT NULL,
    recorded    TEXT NOT NULL
);
CREATE INDEX events_fact ON events (fact_id);
CREATE TRIGGER events_no_update BEFORE UPDATE ON events
BEGIN SELECT RAISE(ABORT, 'events are append-only'); END;
CREATE TRIGGER events_no_delete BEFORE DELETE ON events
BEGIN SELECT RAISE(ABORT, 'events are append-only'); END;
CREATE TABLE fact_texts (
    fact_id TEXT PRIMARY KEY,
    text    TEXT NOT NULL
);
CREATE TABLE facts (
    id          TEXT PRIMARY KEY,
    tenant      TEXT NOT NULL,
    scope_key   TEXT NOT NULL,
    scope       TEXT NOT NULL CHECK (scope IN ('personal','space')),
    user_id     TEXT,
    agent_urn   TEXT,
    space_id    TEXT,
    text        TEXT NOT NULL,
    category    TEXT NOT NULL,
    lobe        TEXT NOT NULL,
    pinned      INTEGER NOT NULL DEFAULT 0,
    source      TEXT NOT NULL,
    run_id      TEXT,
    thread_id   TEXT,
    valid_from  TEXT NOT NULL,
    recorded    TEXT NOT NULL,
    last_used   TEXT,
    strength    REAL,
    retired_at  TEXT,
    retired_why TEXT
);
CREATE INDEX facts_scope ON facts (scope_key, retired_at);
CREATE VIRTUAL TABLE facts_fts USING fts5(text, fact_id UNINDEXED);
"#,
    // 2: the result string of each remember call that carried an idempotency key (MB-R13), written in
    // the same transaction as the call's event. Not derived: a rebuild leaves it alone. It holds no
    // fact text, only the answer (`Remembered f_...`).
    r#"
CREATE TABLE idempotency (
    scope_key TEXT NOT NULL,
    key       TEXT NOT NULL,
    result    TEXT NOT NULL,
    event_id  TEXT NOT NULL,
    recorded  TEXT NOT NULL,
    PRIMARY KEY (scope_key, key)
);
"#,
    // 3 (M8): episodes are counted and skipped by lobe (MEI-R13, MEI-R14), per scope key.
    "CREATE INDEX facts_lobe ON facts (scope_key, lobe, retired_at);",
    // 4 (M9): one embedding per (fact, model record), little-endian f32 (MEB-R10). Not derived from
    // the log: a replay keeps it and drops the rows of facts that are no longer live or whose text
    // changed (MEB-R11). Searched by scope key, record id and dimensions only.
    r#"
CREATE TABLE fact_vectors (
    fact_id     TEXT NOT NULL,
    scope_key   TEXT NOT NULL,
    record_id   TEXT NOT NULL,
    dims        INTEGER NOT NULL,
    text_sha256 TEXT NOT NULL,
    at          TEXT NOT NULL,
    vector      BLOB NOT NULL,
    PRIMARY KEY (fact_id, record_id)
);
CREATE INDEX fact_vectors_scope ON fact_vectors (scope_key, record_id, dims);
"#,
    // 5 (ME1): what removing a fact for good needs. Not derived: a rebuild leaves it alone.
    removal::MIGRATION,
    // 6 (ME3): `facts` can hold the scope `about_you` (ME-R315). Its CHECK cannot be altered, so
    // the table is built anew, in `rowid` order (it breaks ties in a search), with its indexes.
    r#"
CREATE TABLE facts_new (
    id          TEXT PRIMARY KEY,
    tenant      TEXT NOT NULL,
    scope_key   TEXT NOT NULL,
    scope       TEXT NOT NULL CHECK (scope IN ('personal','space','about_you')),
    user_id     TEXT,
    agent_urn   TEXT,
    space_id    TEXT,
    text        TEXT NOT NULL,
    category    TEXT NOT NULL,
    lobe        TEXT NOT NULL,
    pinned      INTEGER NOT NULL DEFAULT 0,
    source      TEXT NOT NULL,
    run_id      TEXT,
    thread_id   TEXT,
    valid_from  TEXT NOT NULL,
    recorded    TEXT NOT NULL,
    last_used   TEXT,
    strength    REAL,
    retired_at  TEXT,
    retired_why TEXT
);
INSERT INTO facts_new (rowid, id, tenant, scope_key, scope, user_id, agent_urn, space_id, text,
    category, lobe, pinned, source, run_id, thread_id, valid_from, recorded, last_used, strength,
    retired_at, retired_why)
SELECT rowid, id, tenant, scope_key, scope, user_id, agent_urn, space_id, text,
    category, lobe, pinned, source, run_id, thread_id, valid_from, recorded, last_used, strength,
    retired_at, retired_why
FROM facts ORDER BY rowid;
DROP TABLE facts;
ALTER TABLE facts_new RENAME TO facts;
CREATE INDEX facts_scope ON facts (scope_key, retired_at);
CREATE INDEX facts_lobe ON facts (scope_key, lobe, retired_at);
CREATE INDEX facts_run ON facts (run_id);
"#,
    // 7 (ME5): what a person's own changes and deletes need. Not derived: a rebuild leaves it alone.
    // `batch` is one value for the ids that went in one transaction (ME-R518). `gone` stands beside
    // the key of such a call: the ids of the facts a `change` made gone, or the ids a delete
    // counted (ME-R517). `deleted_lists` holds when each agent's list was last deleted (ME-R516).
    // A message row of `unconfirmed` from before has no batch and is owed to nobody: it goes, so
    // that no delete counts it. Ids and times only, no words.
    r#"
ALTER TABLE idempotency ADD COLUMN gone TEXT;
ALTER TABLE unconfirmed ADD COLUMN batch TEXT;
DELETE FROM unconfirmed WHERE message = 1;
CREATE TABLE deleted_lists (
    scope_key TEXT PRIMARY KEY,
    at        TEXT NOT NULL
);
"#,
];

/// The caller's memory scope: (user, agent) for personal, the user for About you, the Space for
/// space. The tenant is separate: it picks the database file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Scope {
    Personal {
        user_id: String,
        agent_urn: String,
    },
    Space {
        space_id: String,
    },
    /// The person's one list for all their agents (ME-R300). `agent_urn` is the agent that was
    /// told: it is stored with a fact and is not part of the key.
    AboutYou {
        user_id: String,
        agent_urn: String,
    },
}

impl Scope {
    /// The scope key stored on events and facts. Length-prefixed so two different (user, agent)
    /// pairs can never share a key.
    pub fn key(&self) -> String {
        match self {
            Scope::Personal { user_id, agent_urn } => {
                format!("personal:{}:{user_id}:{agent_urn}", user_id.len())
            }
            Scope::Space { space_id } => format!("space:{space_id}"),
            Scope::AboutYou { user_id, .. } => {
                format!("about_you:{}:{user_id}", user_id.len())
            }
        }
    }

    pub fn kind(&self) -> &'static str {
        match self {
            Scope::Personal { .. } => "personal",
            Scope::Space { .. } => "space",
            Scope::AboutYou { .. } => "about_you",
        }
    }
}

/// A fact to save.
#[derive(Debug, Clone)]
pub struct NewFact {
    pub scope: Scope,
    pub text: String,
    pub category: String,
    pub lobe: String,
    pub run_id: Option<String>,
    pub thread_id: Option<String>,
    pub pin: bool,
}

/// A row of the derived `facts` table. Times are `YYYY-MM-DDTHH:MM:SS.mmmZ`.
#[derive(Debug, Clone, PartialEq)]
pub struct Fact {
    pub id: String,
    pub tenant: String,
    pub scope_key: String,
    pub scope: String,
    pub user_id: Option<String>,
    pub agent_urn: Option<String>,
    pub space_id: Option<String>,
    pub text: String,
    pub category: String,
    pub lobe: String,
    pub pinned: bool,
    pub source: String,
    pub run_id: Option<String>,
    pub thread_id: Option<String>,
    pub valid_from: String,
    pub recorded: String,
    pub last_used: Option<String>,
    pub strength: Option<f64>,
    pub retired_at: Option<String>,
    pub retired_why: Option<String>,
}

/// What a pin or unpin did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PinOutcome {
    Changed,
    /// The fact was already in that state; nothing appended.
    Unchanged,
    /// No live fact has that id.
    NotFound,
}

/// An idempotency key and the answer to store with the call's event (MB-R13).
#[derive(Debug, Clone, Copy)]
pub struct Idem<'a> {
    pub key: &'a str,
    pub result: &'a str,
}

/// A row of the event log (no fact text).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    pub id: String,
    pub tenant: String,
    pub scope_key: String,
    pub kind: String,
    pub fact_id: String,
    pub text_sha256: Option<String>,
    pub why: Option<String>,
    pub detail: Option<String>,
    pub valid_from: String,
    pub recorded: String,
}

pub(crate) const FACT_COLS: &str = "id, tenant, scope_key, scope, user_id, agent_urn, space_id, \
    text, category, lobe, pinned, source, run_id, thread_id, valid_from, recorded, last_used, \
    strength, retired_at, retired_why";

fn fact_from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Fact> {
    Ok(Fact {
        id: r.get(0)?,
        tenant: r.get(1)?,
        scope_key: r.get(2)?,
        scope: r.get(3)?,
        user_id: r.get(4)?,
        agent_urn: r.get(5)?,
        space_id: r.get(6)?,
        text: r.get(7)?,
        category: r.get(8)?,
        lobe: r.get(9)?,
        pinned: r.get::<_, i64>(10)? != 0,
        source: r.get(11)?,
        run_id: r.get(12)?,
        thread_id: r.get(13)?,
        valid_from: r.get(14)?,
        recorded: r.get(15)?,
        last_used: r.get(16)?,
        strength: r.get(17)?,
        retired_at: r.get(18)?,
        retired_why: r.get(19)?,
    })
}

/// The tenant id rule (a local copy of `vam_telemetry::TenantId`): 1 to 64 ASCII alphanumerics,
/// `-` or `_`, so the id is safe as a file name.
pub fn valid_tenant(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

pub(crate) fn fmt_ts(at: DateTime<Utc>) -> String {
    at.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

pub(crate) fn sha256_hex(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Path of a tenant's database under a state dir.
pub fn tenant_db_path(state_dir: &Path, tenant: &str) -> PathBuf {
    state_dir.join("tenants").join(format!("{tenant}.db"))
}

pub struct Store {
    state_dir: PathBuf,
    clock: Arc<dyn Clock>,
    retention_days: i64,
    conns: Mutex<HashMap<String, Connection>>,
    ids: Mutex<ulid::Generator>,
    #[cfg(test)]
    fail_after_event: std::sync::atomic::AtomicBool,
    /// The rewrite after a removal fails, as on a full disk.
    #[cfg(test)]
    pub(crate) fail_rewrite: std::sync::atomic::AtomicBool,
}

impl Store {
    /// Open the store under `state_dir` (create `tenants/` 0700). The caller holds the state lock.
    pub fn open(
        state_dir: &Path,
        clock: Arc<dyn Clock>,
        retention_days_unused: u32,
    ) -> Result<Self, MemoryError> {
        let dir = state_dir.join("tenants");
        std::fs::create_dir_all(&dir).map_err(|e| MemoryError::io(&dir, e))?;
        set_mode(&dir, 0o700)?;
        Ok(Self {
            state_dir: state_dir.to_path_buf(),
            clock,
            retention_days: i64::from(retention_days_unused),
            conns: Mutex::new(HashMap::new()),
            ids: Mutex::new(ulid::Generator::new()),
            #[cfg(test)]
            fail_after_event: std::sync::atomic::AtomicBool::new(false),
            #[cfg(test)]
            fail_rewrite: std::sync::atomic::AtomicBool::new(false),
        })
    }

    pub fn clock(&self) -> &Arc<dyn Clock> {
        &self.clock
    }

    pub fn state_dir(&self) -> &Path {
        &self.state_dir
    }

    /// A fact whose last use, or recorded time when never used, is before this has expired. The
    /// mirror of `<` in `remove_unused`.
    pub(crate) fn expiry_cutoff(&self) -> String {
        fmt_ts(self.clock.now() - Duration::days(self.retention_days))
    }

    fn next_ulid(&self, now: DateTime<Utc>) -> Result<String, MemoryError> {
        new_ulid(&self.ids, now)
    }

    /// Run `f` on the tenant's connection, opening and migrating the database on first use.
    pub(crate) fn with_conn<T>(
        &self,
        tenant: &str,
        f: impl FnOnce(&mut Connection) -> Result<T, MemoryError>,
    ) -> Result<T, MemoryError> {
        if !valid_tenant(tenant) {
            return Err(MemoryError::BadTenant);
        }
        let mut conns = self.conns.lock().unwrap_or_else(|p| p.into_inner());
        if !conns.contains_key(tenant) {
            let conn = open_tenant_db(&tenant_db_path(&self.state_dir, tenant))?;
            conns.insert(tenant.to_string(), conn);
        }
        let conn = conns.get_mut(tenant).expect("just inserted");
        f(conn)
    }

    /// Save an event `added` and the fact, its text row and its FTS entry in one transaction. A
    /// `pin` also appends `pinned`. Caps and duplicates are the caller's checks (MB-4.3).
    pub fn save_fact(&self, tenant: &str, new: &NewFact) -> Result<Fact, MemoryError> {
        self.save_fact_keyed(tenant, new, None)
    }

    /// [`Store::save_fact`] that also records the idempotency key (MB-R13) with the answer
    /// `Remembered f_<id>`, in the same transaction as the `added` event.
    pub fn save_fact_keyed(
        &self,
        tenant: &str,
        new: &NewFact,
        idem_key: Option<&str>,
    ) -> Result<Fact, MemoryError> {
        let now = self.clock.now();
        let fact_id = self.with_conn(tenant, |conn| {
            let tx = conn.transaction()?;
            let (fact_id, event_id) = self.add_in_tx(&tx, tenant, new, now)?;
            if let Some(key) = idem_key {
                record_idem(
                    &tx,
                    &new.scope.key(),
                    key,
                    &format!("Remembered {fact_id} ({})", new.scope.kind()),
                    &event_id,
                    &fmt_ts(now),
                )?;
            }
            tx.commit()?;
            Ok(fact_id)
        })?;
        tracing::info!(tenant, fact_id = %fact_id, "memory event appended: added");
        self.get(tenant, &fact_id)?
            .ok_or_else(|| MemoryError::Internal("saved fact is missing".into()))
    }

    /// The rows and events of a new fact. Returns its id and the id of its `added` event.
    fn add_in_tx(
        &self,
        tx: &rusqlite::Transaction<'_>,
        tenant: &str,
        new: &NewFact,
        now: DateTime<Utc>,
    ) -> Result<(String, String), MemoryError> {
        let ts = fmt_ts(now);
        let fact_id = format!("f_{}", self.next_ulid(now)?);
        let added_id = self.next_ulid(now)?;
        let scope_key = new.scope.key();
        let (user_id, agent_urn, space_id) = match &new.scope {
            Scope::Personal { user_id, agent_urn } | Scope::AboutYou { user_id, agent_urn } => {
                (Some(user_id.as_str()), Some(agent_urn.as_str()), None)
            }
            Scope::Space { space_id } => (None, None, Some(space_id.as_str())),
        };
        let detail = serde_json::json!({
            "scope": new.scope.kind(),
            "user_id": user_id,
            "agent_urn": agent_urn,
            "space_id": space_id,
            "category": new.category,
            "lobe": new.lobe,
            "source": SOURCE_SAID,
            "run_id": new.run_id,
            "thread_id": new.thread_id,
        })
        .to_string();
        let event = EventRow {
            id: &added_id,
            tenant,
            scope_key: &scope_key,
            kind: "added",
            fact_id: &fact_id,
            text_sha256: Some(&sha256_hex(&new.text)),
            why: None,
            detail: Some(&detail),
            valid_from: &ts,
            recorded: &ts,
        };
        insert_event(tx, &event)?;
        #[cfg(test)]
        if self
            .fail_after_event
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            return Err(MemoryError::Internal("injected failure".into()));
        }
        insert_fact_rows(
            tx,
            &FactRows {
                tenant,
                fact_id: &fact_id,
                scope_key: &scope_key,
                scope_kind: new.scope.kind(),
                user_id,
                agent_urn,
                space_id,
                text: &new.text,
                category: &new.category,
                lobe: &new.lobe,
                pinned: new.pin,
                source: SOURCE_SAID,
                run_id: new.run_id.as_deref(),
                thread_id: new.thread_id.as_deref(),
                valid_from: &ts,
                recorded: &ts,
            },
        )?;
        if new.pin {
            insert_event(
                tx,
                &EventRow {
                    id: &self.next_ulid(now)?,
                    kind: "pinned",
                    text_sha256: None,
                    detail: None,
                    ..event
                },
            )?;
        }
        Ok((fact_id, added_id))
    }

    /// Bench builds only (MBM-R2): append one imported turn as an episode (the same rows as
    /// [`Store::insert_episode`]) with source `import`. Unlike a save, the fact's valid-from is the
    /// turn's own date; recorded is now. No cap or rule is checked here:
    /// [`crate::import::import_turns`] checks the whole file first.
    #[cfg(feature = "bench")]
    pub fn import_turn(
        &self,
        tenant: &str,
        user_id: &str,
        agent_urn: &str,
        text: &str,
        valid_from: &str,
    ) -> Result<String, MemoryError> {
        let scope = Scope::Personal {
            user_id: user_id.to_string(),
            agent_urn: agent_urn.to_string(),
        };
        self.write_episode(&episode::EpisodeIn {
            tenant,
            scope: &scope,
            text,
            source: SOURCE_IMPORT,
            valid_from: valid_from.to_string(),
            run_id: None,
            thread_id: None,
            idem_key: None,
        })
    }

    /// Make one live fact gone, for no person. `false` when no live fact has the id.
    #[cfg(test)]
    pub(crate) fn retire(&self, tenant: &str, fact_id: &str) -> Result<bool, MemoryError> {
        self.forget(tenant, fact_id, Asker::default(), None)
    }

    /// Pin or unpin a live fact (events `pinned`, `unpinned`). Caps are the caller's check.
    pub fn set_pinned(
        &self,
        tenant: &str,
        fact_id: &str,
        pinned: bool,
    ) -> Result<PinOutcome, MemoryError> {
        self.set_pinned_keyed(tenant, fact_id, pinned, None)
    }

    /// [`Store::set_pinned`] that also records an idempotency key with its answer (MB-R13) when an
    /// event is appended.
    pub fn set_pinned_keyed(
        &self,
        tenant: &str,
        fact_id: &str,
        pinned: bool,
        idem: Option<Idem<'_>>,
    ) -> Result<PinOutcome, MemoryError> {
        self.set_pinned_under(tenant, fact_id, pinned, None, idem)
    }

    /// [`Store::set_pinned_keyed`] with the key stored under `under` instead of the fact's scope:
    /// the scope a call names, when the fact it pins is in the person's other list (ME-R304).
    pub fn set_pinned_under(
        &self,
        tenant: &str,
        fact_id: &str,
        pinned: bool,
        under: Option<&str>,
        idem: Option<Idem<'_>>,
    ) -> Result<PinOutcome, MemoryError> {
        let now = self.clock.now();
        let ts = fmt_ts(now);
        let event_id = self.next_ulid(now)?;
        let outcome = self.with_conn(tenant, |conn| {
            let tx = conn.transaction()?;
            let (outcome, key) = pin_in_tx(&tx, tenant, fact_id, pinned, &event_id, &ts)?;
            if outcome != PinOutcome::Changed {
                return Ok(outcome);
            }
            if let Some(i) = &idem {
                record_idem(&tx, under.unwrap_or(&key), i.key, i.result, &event_id, &ts)?;
            }
            tx.commit()?;
            Ok(PinOutcome::Changed)
        })?;
        if outcome == PinOutcome::Changed {
            tracing::info!(tenant, fact_id, pinned, "memory event appended: pin change");
        }
        Ok(outcome)
    }

    /// A person's change of the pin alone (ME-R510): the event, `last_used` and the call's key in
    /// one transaction. A value that is the same writes the key only, with no event (ME-R517).
    /// `key` is the scope key it is kept under and the key itself.
    pub fn change_pin(
        &self,
        tenant: &str,
        fact_id: &str,
        pinned: bool,
        key: Option<(&str, &str)>,
    ) -> Result<PinOutcome, MemoryError> {
        let now = self.clock.now();
        let ts = fmt_ts(now);
        let event_id = self.next_ulid(now)?;
        let outcome = self.with_conn(tenant, |conn| {
            let tx = conn.transaction()?;
            let (outcome, _) = pin_in_tx(&tx, tenant, fact_id, pinned, &event_id, &ts)?;
            let event = match outcome {
                PinOutcome::NotFound => return Ok(outcome),
                PinOutcome::Unchanged => "",
                PinOutcome::Changed => {
                    use_in_tx(&tx, fact_id, &ts)?;
                    event_id.as_str()
                }
            };
            if let Some((under, key)) = key {
                record_idem(&tx, under, key, fact_id, event, &ts)?;
            }
            tx.commit()?;
            Ok(outcome)
        })?;
        if outcome == PinOutcome::Changed {
            tracing::info!(tenant, fact_id, pinned, "memory event appended: pin change");
        }
        Ok(outcome)
    }

    /// MB-R16: remove (why `unused`) the scope's unpinned live facts whose `last_used`, or recorded
    /// time when never used, is older than the retention days. Pinned facts never go this way, nor
    /// do messages. MB-4.3 calls this first on every remember and recall. Returns the ids.
    pub fn retire_unused(&self, tenant: &str, scope: &Scope) -> Result<Vec<String>, MemoryError> {
        self.remove_unused(tenant, Some(&scope.key()))
    }

    /// [`Store::retire_unused`] for every scope of the tenant (ME-R107): the pass at start and once
    /// a day, so a list nobody opens loses its expired facts too.
    pub fn retire_unused_everywhere(&self, tenant: &str) -> Result<Vec<String>, MemoryError> {
        self.remove_unused(tenant, None)
    }

    fn remove_unused(
        &self,
        tenant: &str,
        scope_key: Option<&str>,
    ) -> Result<Vec<String>, MemoryError> {
        let now = self.clock.now();
        let cutoff = fmt_ts(now - Duration::days(self.retention_days));
        let going = self.with_conn(tenant, |conn| {
            let tx = conn.transaction()?;
            let going: Vec<Going> = {
                let mut st = tx.prepare(&format!(
                    "SELECT id, scope_key FROM facts WHERE {} retired_at IS NULL \
                     AND pinned = 0 AND lobe != 'episode' AND COALESCE(last_used, recorded) < ?1 \
                     ORDER BY rowid",
                    if scope_key.is_some() {
                        "scope_key = ?2 AND"
                    } else {
                        "?2 IS NULL AND"
                    }
                ))?;
                let rows = st.query_map(params![cutoff, scope_key], |r| {
                    Ok(Going {
                        fact_id: r.get(0)?,
                        scope_key: r.get(1)?,
                    })
                })?;
                rows.collect::<Result<_, _>>()?
            };
            remove_in_tx(&tx, &self.writer(tenant, now), &going, "unused")?;
            tx.commit()?;
            Ok(going)
        })?;
        for g in &going {
            tracing::info!(tenant, fact_id = %g.fact_id, why = "unused", "memory event appended: retired");
        }
        self.confirm(tenant, &going)?;
        Ok(going.into_iter().map(|g| g.fact_id).collect())
    }

    /// The answer stored for an idempotency key in a scope key, if the call succeeded before.
    pub fn idempotent_result(
        &self,
        tenant: &str,
        scope_key: &str,
        key: &str,
    ) -> Result<Option<String>, MemoryError> {
        self.with_conn(tenant, |conn| {
            Ok(conn
                .query_row(
                    "SELECT result FROM idempotency WHERE scope_key = ?1 AND key = ?2",
                    params![scope_key, key],
                    |r| r.get(0),
                )
                .optional()?)
        })
    }

    /// What a person's `change` or delete kept under its key (ME-R517): its result, the id of
    /// the fact that stood then or the count, and the ids kept beside it.
    pub(crate) fn kept_result(
        &self,
        tenant: &str,
        scope_key: &str,
        key: &str,
    ) -> Result<Option<(String, Vec<String>)>, MemoryError> {
        self.with_conn(tenant, |conn| {
            let sql = "SELECT result, COALESCE(gone, '') FROM idempotency \
                       WHERE scope_key = ?1 AND key = ?2";
            Ok(conn
                .query_row(sql, params![scope_key, key], |r| {
                    let gone: String = r.get(1)?;
                    let gone = gone.split_whitespace().map(str::to_string).collect();
                    Ok((r.get(0)?, gone))
                })
                .optional()?)
        })
    }

    /// ME-R516: whether the list was deleted at `sent` or later, to the second.
    pub(crate) fn deleted_since(
        &self,
        tenant: &str,
        scope: &Scope,
        sent: DateTime<Utc>,
    ) -> Result<bool, MemoryError> {
        let at: Option<String> = self.with_conn(tenant, |conn| {
            let sql = "SELECT at FROM deleted_lists WHERE scope_key = ?1";
            Ok(conn
                .query_row(sql, [scope.key()], |r| r.get(0))
                .optional()?)
        })?;
        let Some(at) = at else {
            return Ok(false);
        };
        let at = DateTime::parse_from_rfc3339(&at)
            .map_err(|_| MemoryError::Internal("a deleted list's time cannot be read".into()))?;
        Ok(sent.timestamp() <= at.timestamp())
    }

    /// Whether a fact is past its unused days: what [`Store::retire_unused`] removes.
    pub(crate) fn is_expired(&self, fact: &Fact) -> bool {
        let used = fact.last_used.as_ref().unwrap_or(&fact.recorded);
        !fact.pinned && fact.lobe != EPISODE && *used < self.expiry_cutoff()
    }

    /// The scope key of a fact that is gone; `None` when it is not.
    pub(crate) fn removed_from(
        &self,
        tenant: &str,
        fact_id: &str,
    ) -> Result<Option<String>, MemoryError> {
        self.with_conn(tenant, |conn| {
            let sql = "SELECT scope_key FROM events WHERE fact_id = ?1 AND kind = 'retired'";
            Ok(conn.query_row(sql, [fact_id], |r| r.get(0)).optional()?)
        })
    }

    /// Any fact by id, live or retired.
    pub fn get(&self, tenant: &str, fact_id: &str) -> Result<Option<Fact>, MemoryError> {
        self.with_conn(tenant, |conn| {
            Ok(conn
                .query_row(
                    &format!("SELECT {FACT_COLS} FROM facts WHERE id = ?1"),
                    [fact_id],
                    fact_from_row,
                )
                .optional()?)
        })
    }

    /// A live fact by id inside one scope (a fact of another scope answers `None`).
    pub fn live_in_scope(
        &self,
        tenant: &str,
        scope: &Scope,
        fact_id: &str,
    ) -> Result<Option<Fact>, MemoryError> {
        self.with_conn(tenant, |conn| {
            Ok(conn
                .query_row(
                    &format!(
                        "SELECT {FACT_COLS} FROM facts WHERE id = ?1 AND scope_key = ?2 \
                         AND retired_at IS NULL"
                    ),
                    params![fact_id, scope.key()],
                    fact_from_row,
                )
                .optional()?)
        })
    }

    /// The scope's live pinned facts, newest `valid_from` first, ties by id (MPB-R3). Read only: no
    /// `last_used` change, no event and no retire pass (MPB-R4). Pins are capped by the rules, so the
    /// list is short.
    pub fn live_pinned(&self, tenant: &str, scope: &Scope) -> Result<Vec<Fact>, MemoryError> {
        self.with_conn(tenant, |conn| {
            let mut st = conn.prepare(&format!(
                "SELECT {FACT_COLS} FROM facts WHERE scope_key = ?1 AND retired_at IS NULL \
                 AND pinned = 1 ORDER BY valid_from DESC, id ASC"
            ))?;
            let rows = st.query_map([scope.key()], fact_from_row)?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
    }

    /// The scope's live fact with exactly this text, if any (MB-R9 duplicates). An episode with the
    /// same words is not a duplicate (MEI-R14).
    pub fn find_live_by_text(
        &self,
        tenant: &str,
        scope: &Scope,
        text: &str,
    ) -> Result<Option<Fact>, MemoryError> {
        self.with_conn(tenant, |conn| {
            Ok(conn
                .query_row(
                    &format!(
                        "SELECT {FACT_COLS} FROM facts WHERE scope_key = ?1 AND text = ?2 \
                         AND lobe != 'episode' AND retired_at IS NULL ORDER BY rowid LIMIT 1"
                    ),
                    params![scope.key(), text],
                    fact_from_row,
                )
                .optional()?)
        })
    }

    /// Live facts in the scope (episodes are not facts: MEI-R13), and how many of them are pinned
    /// (MB-R10 caps).
    pub fn count_live(&self, tenant: &str, scope: &Scope) -> Result<(u32, u32), MemoryError> {
        self.with_conn(tenant, |conn| {
            Ok(conn.query_row(
                "SELECT COUNT(*), COALESCE(SUM(pinned), 0) FROM facts \
                 WHERE scope_key = ?1 AND lobe != 'episode' AND retired_at IS NULL",
                [scope.key()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?)
        })
    }

    /// Keyword search: live facts of the scope matching any word of `query` (FTS5, best match
    /// first). Words are quoted, so no query text can act as FTS syntax. The query text is never
    /// logged (MB-R21).
    pub fn search(
        &self,
        tenant: &str,
        scope: &Scope,
        query: &str,
        limit: usize,
    ) -> Result<Vec<Fact>, MemoryError> {
        self.search_lists(tenant, scope, None, query, limit)
    }

    /// [`Store::search`] over `scope` and `also` (the person's other list, ME-R310) as one ranked
    /// list. No other scope key is read.
    pub fn search_lists(
        &self,
        tenant: &str,
        scope: &Scope,
        also: Option<&Scope>,
        query: &str,
        limit: usize,
    ) -> Result<Vec<Fact>, MemoryError> {
        let words: Vec<String> = query
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .map(|w| format!("\"{w}\""))
            .collect();
        if words.is_empty() {
            return Ok(vec![]);
        }
        let fts = words.join(" OR ");
        let key = scope.key();
        let other = also.map_or_else(|| key.clone(), Scope::key);
        self.with_conn(tenant, |conn| {
            let cols = FACT_COLS
                .split(", ")
                .map(|c| format!("f.{}", c.trim()))
                .collect::<Vec<_>>()
                .join(", ");
            let mut st = conn.prepare(&format!(
                "SELECT {cols} FROM facts_fts JOIN facts f ON f.id = facts_fts.fact_id \
                 WHERE facts_fts MATCH ?1 AND f.scope_key IN (?2, ?4) AND f.retired_at IS NULL \
                 ORDER BY facts_fts.rank, f.valid_from DESC, f.rowid DESC LIMIT ?3"
            ))?;
            let rows = st.query_map(params![fts, key, limit as i64, other], fact_from_row)?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
    }

    /// Set `last_used` to now on live facts (MB-R24; bookkeeping only, no event).
    pub fn mark_used(&self, tenant: &str, ids: &[String]) -> Result<(), MemoryError> {
        let ts = fmt_ts(self.clock.now());
        self.with_conn(tenant, |conn| {
            let tx = conn.transaction()?;
            for id in ids {
                tx.execute(
                    "UPDATE facts SET last_used = ?1 WHERE id = ?2 AND retired_at IS NULL",
                    params![ts, id],
                )?;
            }
            tx.commit()?;
            Ok(())
        })
    }

    /// The tenant's whole event log, oldest first.
    pub fn events(&self, tenant: &str) -> Result<Vec<Event>, MemoryError> {
        self.with_conn(tenant, |conn| {
            let mut st = conn.prepare(
                "SELECT id, tenant, scope_key, kind, fact_id, text_sha256, why, detail, \
                 valid_from, recorded FROM events ORDER BY rowid",
            )?;
            let rows = st.query_map([], |r| {
                Ok(Event {
                    id: r.get(0)?,
                    tenant: r.get(1)?,
                    scope_key: r.get(2)?,
                    kind: r.get(3)?,
                    fact_id: r.get(4)?,
                    text_sha256: r.get(5)?,
                    why: r.get(6)?,
                    detail: r.get(7)?,
                    valid_from: r.get(8)?,
                    recorded: r.get(9)?,
                })
            })?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
    }
}

struct EventRow<'a> {
    id: &'a str,
    tenant: &'a str,
    scope_key: &'a str,
    kind: &'a str,
    fact_id: &'a str,
    text_sha256: Option<&'a str>,
    why: Option<&'a str>,
    detail: Option<&'a str>,
    /// When the fact became true (an import carries its own date).
    valid_from: &'a str,
    /// When the broker wrote the event.
    recorded: &'a str,
}

fn insert_event(tx: &rusqlite::Transaction<'_>, e: &EventRow<'_>) -> Result<(), MemoryError> {
    tx.execute(
        "INSERT INTO events (id, tenant, scope_key, kind, fact_id, text_sha256, why, detail, \
         valid_from, recorded) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
        params![
            e.id,
            e.tenant,
            e.scope_key,
            e.kind,
            e.fact_id,
            e.text_sha256,
            e.why,
            e.detail,
            e.valid_from,
            e.recorded
        ],
    )?;
    Ok(())
}

/// The category and lobe of an episode: the person's own message, verbatim (MEI-R11). An imported
/// turn (bench) has the same shape.
pub(crate) const EPISODE: &str = "episode";
/// The source of a live episode and of every `remember` fact.
pub(crate) const SOURCE_SAID: &str = "said";
/// The source of an imported turn: not `said`, so a bench tenant can be told apart.
#[cfg(feature = "bench")]
pub(crate) const SOURCE_IMPORT: &str = "import";

/// Everything one fact's three rows need: its text row, the derived fact and its FTS entry.
struct FactRows<'a> {
    tenant: &'a str,
    fact_id: &'a str,
    scope_key: &'a str,
    scope_kind: &'a str,
    user_id: Option<&'a str>,
    agent_urn: Option<&'a str>,
    space_id: Option<&'a str>,
    text: &'a str,
    category: &'a str,
    lobe: &'a str,
    pinned: bool,
    source: &'a str,
    run_id: Option<&'a str>,
    thread_id: Option<&'a str>,
    valid_from: &'a str,
    recorded: &'a str,
}

fn insert_fact_rows(tx: &rusqlite::Transaction<'_>, f: &FactRows<'_>) -> Result<(), MemoryError> {
    tx.execute(
        "INSERT INTO fact_texts (fact_id, text) VALUES (?1, ?2)",
        params![f.fact_id, f.text],
    )?;
    tx.execute(
        "INSERT INTO facts (id, tenant, scope_key, scope, user_id, agent_urn, space_id, \
         text, category, lobe, pinned, source, run_id, thread_id, valid_from, recorded) \
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16)",
        params![
            f.fact_id,
            f.tenant,
            f.scope_key,
            f.scope_kind,
            f.user_id,
            f.agent_urn,
            f.space_id,
            f.text,
            f.category,
            f.lobe,
            i64::from(f.pinned),
            f.source,
            f.run_id,
            f.thread_id,
            f.valid_from,
            f.recorded
        ],
    )?;
    tx.execute(
        "INSERT INTO facts_fts (text, fact_id) VALUES (?1, ?2)",
        params![f.text, f.fact_id],
    )?;
    Ok(())
}

fn record_idem(
    tx: &rusqlite::Transaction<'_>,
    scope_key: &str,
    key: &str,
    result: &str,
    event_id: &str,
    ts: &str,
) -> Result<(), MemoryError> {
    tx.execute(
        "INSERT OR IGNORE INTO idempotency (scope_key, key, result, event_id, recorded) \
         VALUES (?1,?2,?3,?4,?5)",
        params![scope_key, key, result, event_id, ts],
    )?;
    Ok(())
}

fn new_ulid(ids: &Mutex<ulid::Generator>, now: DateTime<Utc>) -> Result<String, MemoryError> {
    let at = SystemTime::UNIX_EPOCH
        + std::time::Duration::from_millis(now.timestamp_millis().max(0) as u64);
    let mut g = ids.lock().unwrap_or_else(|p| p.into_inner());
    g.generate_from_datetime(at)
        .map(|u| u.to_string())
        .map_err(|e| MemoryError::Internal(e.to_string()))
}

/// The tenants that have a file under the state dir, in name order.
pub(crate) fn tenants(state_dir: &Path) -> Result<Vec<String>, MemoryError> {
    let dir = state_dir.join("tenants");
    if !dir.exists() {
        return Ok(vec![]);
    }
    let entries = std::fs::read_dir(&dir).map_err(|e| MemoryError::io(&dir, e))?;
    let mut names: Vec<String> = entries
        .filter_map(Result::ok)
        .filter_map(|e| Some(e.file_name().to_str()?.strip_suffix(".db")?.to_string()))
        .filter(|name| valid_tenant(name))
        .collect();
    names.sort();
    Ok(names)
}

/// Open (creating 0600) and migrate a tenant database file.
pub(crate) fn open_tenant_db(path: &Path) -> Result<Connection, MemoryError> {
    if !path.exists() {
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        opts.open(path).map_err(|e| MemoryError::io(path, e))?;
    }
    set_mode(path, 0o600)?;
    let conn = Connection::open(path)?;
    // ME-R107: deleted rows are overwritten, and nothing with words goes to a file elsewhere.
    conn.execute_batch("PRAGMA secure_delete = ON; PRAGMA temp_store = MEMORY;")?;
    migrate(&conn)?;
    Ok(conn)
}

fn migrate(conn: &Connection) -> Result<(), MemoryError> {
    let supported = MIGRATIONS.len() as u32;
    let found: u32 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if found > supported {
        return Err(MemoryError::StoreTooNew { found, supported });
    }
    for (i, sql) in MIGRATIONS.iter().enumerate().skip(found as usize) {
        let version = i as u32 + 1;
        let script = format!("BEGIN;\n{sql}\nPRAGMA user_version = {version};\nCOMMIT;");
        if let Err(e) = conn.execute_batch(&script) {
            let _ = conn.execute_batch("ROLLBACK;");
            return Err(MemoryError::Migration {
                version,
                message: e.to_string(),
            });
        }
    }
    Ok(())
}

/// Drop and replay the derived tables from the log (MB-R5, MB-R28). A fact whose `fact_texts` row
/// is gone is treated as purged and skipped. `last_used` becomes the later of `now` and the fact's
/// newest event time.
pub(crate) fn replay(conn: &mut Connection, now: DateTime<Utc>) -> Result<(), MemoryError> {
    let now_ts = fmt_ts(now);
    let tx = conn.transaction()?;
    tx.execute("DELETE FROM facts", [])?;
    tx.execute("DELETE FROM facts_fts", [])?;
    let events: Vec<Event> = {
        let mut st = tx.prepare(
            "SELECT id, tenant, scope_key, kind, fact_id, text_sha256, why, detail, valid_from, \
             recorded FROM events ORDER BY rowid",
        )?;
        let rows = st.query_map([], |r| {
            Ok(Event {
                id: r.get(0)?,
                tenant: r.get(1)?,
                scope_key: r.get(2)?,
                kind: r.get(3)?,
                fact_id: r.get(4)?,
                text_sha256: r.get(5)?,
                why: r.get(6)?,
                detail: r.get(7)?,
                valid_from: r.get(8)?,
                recorded: r.get(9)?,
            })
        })?;
        rows.collect::<Result<_, _>>()?
    };
    let mut newest: HashMap<String, String> = HashMap::new();
    for e in &events {
        let slot = newest.entry(e.fact_id.clone()).or_default();
        if e.recorded > *slot {
            *slot = e.recorded.clone();
        }
    }
    let mut live: HashMap<String, ()> = HashMap::new();
    for e in &events {
        match e.kind.as_str() {
            "added" => {
                let text: Option<String> = tx
                    .query_row(
                        "SELECT text FROM fact_texts WHERE fact_id = ?1",
                        [&e.fact_id],
                        |r| r.get(0),
                    )
                    .optional()?;
                let Some(text) = text else { continue };
                let d: serde_json::Value =
                    serde_json::from_str(e.detail.as_deref().unwrap_or("{}"))
                        .map_err(|err| MemoryError::Internal(err.to_string()))?;
                let s = |k: &str| d.get(k).and_then(|v| v.as_str()).map(str::to_string);
                tx.execute(
                    "INSERT INTO facts (id, tenant, scope_key, scope, user_id, agent_urn, \
                     space_id, text, category, lobe, pinned, source, run_id, thread_id, \
                     valid_from, recorded) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,0,?11,?12,\
                     ?13,?14,?15)",
                    params![
                        e.fact_id,
                        e.tenant,
                        e.scope_key,
                        s("scope").unwrap_or_default(),
                        s("user_id"),
                        s("agent_urn"),
                        s("space_id"),
                        text,
                        s("category").unwrap_or_default(),
                        s("lobe").unwrap_or_default(),
                        // M4 to M6 events carry no source: they were all said.
                        s("source").unwrap_or_else(|| "said".to_string()),
                        s("run_id"),
                        s("thread_id"),
                        e.valid_from,
                        e.recorded
                    ],
                )?;
                live.insert(e.fact_id.clone(), ());
            }
            "pinned" | "unpinned" if live.contains_key(&e.fact_id) => {
                tx.execute(
                    "UPDATE facts SET pinned = ?1 WHERE id = ?2",
                    params![i64::from(e.kind == "pinned"), e.fact_id],
                )?;
            }
            "retired" if live.remove(&e.fact_id).is_some() => {
                tx.execute("DELETE FROM facts WHERE id = ?1", [&e.fact_id])?;
                tx.execute("DELETE FROM fact_texts WHERE fact_id = ?1", [&e.fact_id])?;
            }
            _ => {}
        }
    }
    for id in live.keys() {
        let newest_ts = newest.get(id).map(String::as_str).unwrap_or("");
        let last_used = if newest_ts > now_ts.as_str() {
            newest_ts
        } else {
            now_ts.as_str()
        };
        tx.execute(
            "UPDATE facts SET last_used = ?1 WHERE id = ?2",
            params![last_used, id],
        )?;
    }
    tx.execute(
        "INSERT INTO facts_fts (text, fact_id) \
         SELECT text, id FROM facts WHERE retired_at IS NULL ORDER BY rowid",
        [],
    )?;
    drop_stale_vectors(&tx)?;
    tx.commit()?;
    Ok(())
}

/// MEB-R11: vectors are not derived, so a replay keeps them, then drops the rows whose fact is not
/// live (retired, or purged: its text row is gone) or whose embedded text no longer matches the
/// fact's text. No embedder is called.
fn drop_stale_vectors(tx: &rusqlite::Transaction<'_>) -> Result<(), MemoryError> {
    tx.execute(
        "DELETE FROM fact_vectors WHERE fact_id NOT IN \
         (SELECT id FROM facts WHERE retired_at IS NULL)",
        [],
    )?;
    let stale: Vec<(String, String)> = {
        let mut st = tx.prepare(
            "SELECT v.fact_id, v.record_id, v.text_sha256, f.text FROM fact_vectors v \
             JOIN facts f ON f.id = v.fact_id",
        )?;
        let rows = st.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (fact_id, record_id, sha, text) = row?;
            if sha != sha256_hex(&text) {
                out.push((fact_id, record_id));
            }
        }
        out
    };
    for (fact_id, record_id) in stale {
        tx.execute(
            "DELETE FROM fact_vectors WHERE fact_id = ?1 AND record_id = ?2",
            params![fact_id, record_id],
        )?;
    }
    Ok(())
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) -> Result<(), MemoryError> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
        .map_err(|e| MemoryError::io(path, e))
}

#[cfg(not(unix))]
fn set_mode(_path: &Path, _mode: u32) -> Result<(), MemoryError> {
    Ok(())
}

#[cfg(test)]
pub(crate) mod removal_tests;

/// Set `last_used` of a live fact: a person who changes it uses it.
fn use_in_tx(tx: &rusqlite::Transaction<'_>, fact_id: &str, ts: &str) -> Result<(), MemoryError> {
    tx.execute(
        "UPDATE facts SET last_used = ?1 WHERE id = ?2 AND retired_at IS NULL",
        params![ts, fact_id],
    )?;
    Ok(())
}

/// Pin or unpin a live fact, with its event. Returns what happened and the fact's scope key.
fn pin_in_tx(
    tx: &rusqlite::Transaction<'_>,
    tenant: &str,
    fact_id: &str,
    pinned: bool,
    event_id: &str,
    ts: &str,
) -> Result<(PinOutcome, String), MemoryError> {
    let row: Option<(String, i64)> = tx
        .query_row(
            "SELECT scope_key, pinned FROM facts WHERE id = ?1 AND retired_at IS NULL",
            [fact_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((key, was)) = row else {
        return Ok((PinOutcome::NotFound, String::new()));
    };
    if (was != 0) == pinned {
        return Ok((PinOutcome::Unchanged, key));
    }
    insert_event(
        tx,
        &EventRow {
            id: event_id,
            tenant,
            scope_key: &key,
            kind: if pinned { "pinned" } else { "unpinned" },
            fact_id,
            text_sha256: None,
            why: None,
            detail: None,
            valid_from: ts,
            recorded: ts,
        },
    )?;
    tx.execute(
        "UPDATE facts SET pinned = ?1 WHERE id = ?2",
        params![i64::from(pinned), fact_id],
    )?;
    Ok((PinOutcome::Changed, key))
}

#[cfg(test)]
pub(crate) mod tests_support {
    use super::*;
    use crate::clock::TestClock;

    /// Why a fact is gone, as its last event says; `None` while it is live.
    pub(crate) fn gone_why(s: &Store, tenant: &str, fact_id: &str) -> Option<String> {
        assert_eq!(
            s.get(tenant, fact_id).unwrap().is_none(),
            s.events(tenant)
                .unwrap()
                .iter()
                .any(|e| e.fact_id == fact_id && e.kind == "retired"),
            "a fact has a row or a `retired` event, never both"
        );
        s.events(tenant)
            .unwrap()
            .into_iter()
            .find(|e| e.fact_id == fact_id && e.kind == "retired")
            .and_then(|e| e.why)
    }

    pub(crate) fn t0() -> DateTime<Utc> {
        "2026-01-01T00:00:00Z".parse().unwrap()
    }

    pub(crate) fn store(dir: &Path) -> (Store, TestClock) {
        let clock = TestClock::new(t0());
        let s = Store::open(dir, Arc::new(clock.clone()), 90).unwrap();
        (s, clock)
    }

    pub(crate) fn personal() -> Scope {
        Scope::Personal {
            user_id: "u1".into(),
            agent_urn: "vam:agent:a1".into(),
        }
    }

    pub(crate) fn new_fact(text: &str, pin: bool) -> NewFact {
        NewFact {
            scope: personal(),
            text: text.into(),
            category: "preference".into(),
            lobe: "personal".into(),
            run_id: Some("run1".into()),
            thread_id: Some("th1".into()),
            pin,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::tests_support::*;
    use super::*;
    use std::sync::atomic::Ordering;

    fn count(s: &Store, tenant: &str, table: &str) -> i64 {
        s.with_conn(tenant, |c| {
            Ok(c.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))?)
        })
        .unwrap()
    }

    #[test]
    fn save_writes_event_fact_text_and_index_together() {
        let d = tempfile::tempdir().unwrap();
        let (s, _) = store(d.path());
        let f = s
            .save_fact("acme", &new_fact("Reply in German", false))
            .unwrap();
        assert!(f.id.starts_with("f_"));
        assert_eq!(f.source, "said");
        assert_eq!(f.valid_from, f.recorded);
        assert_eq!(f.last_used, None);
        assert_eq!(
            s.search("acme", &personal(), "german", 5).unwrap()[0].id,
            f.id
        );
        let ev = s.events("acme").unwrap();
        assert_eq!(ev.len(), 1);
        assert_eq!(ev[0].kind, "added");
        assert_eq!(ev[0].valid_from, ev[0].recorded);
    }

    #[test]
    fn one_transaction_per_write() {
        let d = tempfile::tempdir().unwrap();
        let (s, _) = store(d.path());
        let f = s.save_fact("acme", &new_fact("likes tea", true)).unwrap();
        // A pinned save: two events, one fact, one text, one FTS row, all together.
        assert_eq!(count(&s, "acme", "events"), 2);
        assert_eq!(count(&s, "acme", "facts"), 1);
        assert_eq!(count(&s, "acme", "fact_texts"), 1);
        assert_eq!(count(&s, "acme", "facts_fts"), 1);
        assert!(f.pinned);
        // Gone: the event goes in, and the fact, its text and its FTS row go out, together.
        assert!(s.retire("acme", &f.id).unwrap());
        assert_eq!(count(&s, "acme", "events"), 3);
        for table in ["facts", "fact_texts", "facts_fts"] {
            assert_eq!(count(&s, "acme", table), 0, "{table}");
        }
        assert_eq!(gone_why(&s, "acme", &f.id).as_deref(), Some("forgotten"));
        // A retired fact is not found again.
        assert!(!s.retire("acme", &f.id).unwrap());
    }

    #[test]
    fn a_failure_mid_save_leaves_no_event_and_no_fact() {
        let d = tempfile::tempdir().unwrap();
        let (s, _) = store(d.path());
        s.fail_after_event.store(true, Ordering::SeqCst);
        assert!(s
            .save_fact("acme", &new_fact("secret-ish words", false))
            .is_err());
        for table in ["events", "facts", "fact_texts", "facts_fts"] {
            assert_eq!(count(&s, "acme", table), 0, "{table}");
        }
        s.fail_after_event.store(false, Ordering::SeqCst);
        s.save_fact("acme", &new_fact("second try", false)).unwrap();
        assert_eq!(count(&s, "acme", "events"), 1);
    }

    #[test]
    fn events_are_never_updated_or_deleted() {
        let d = tempfile::tempdir().unwrap();
        let (s, _) = store(d.path());
        let f = s.save_fact("acme", &new_fact("a fact", false)).unwrap();
        s.set_pinned("acme", &f.id, true).unwrap();
        s.retire("acme", &f.id).unwrap();
        s.with_conn("acme", |c| {
            let u = c.execute("UPDATE events SET why = 'x'", []).unwrap_err();
            assert!(u.to_string().contains("append-only"), "{u}");
            let del = c.execute("DELETE FROM events", []).unwrap_err();
            assert!(del.to_string().contains("append-only"), "{del}");
            Ok(())
        })
        .unwrap();
        let kinds: Vec<String> = s
            .events("acme")
            .unwrap()
            .into_iter()
            .map(|e| e.kind)
            .collect();
        assert_eq!(kinds, ["added", "pinned", "retired"]);
    }

    #[cfg(unix)]
    #[test]
    fn tenants_get_separate_files() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let (s, _) = store(d.path());
        s.save_fact("acme", &new_fact("acme fact", false)).unwrap();
        s.save_fact("beta_2", &new_fact("beta fact", false))
            .unwrap();
        let a = tenant_db_path(d.path(), "acme");
        let b = tenant_db_path(d.path(), "beta_2");
        assert!(a.exists() && b.exists() && a != b);
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&d.path().join("tenants")), 0o700);
        assert_eq!(mode(&a), 0o600);
        assert_eq!(mode(&b), 0o600);
        assert_eq!(s.events("acme").unwrap().len(), 1);
        assert_eq!(s.search("beta_2", &personal(), "acme", 5).unwrap().len(), 0);
        // The tenant id is a file name, so traversal is refused.
        for bad in ["", "../x", "a/b", "a.b", &"x".repeat(65)] {
            assert!(
                matches!(
                    s.save_fact(bad, &new_fact("t", false)),
                    Err(MemoryError::BadTenant)
                ),
                "{bad}"
            );
        }
    }

    #[test]
    fn events_never_hold_fact_text() {
        let d = tempfile::tempdir().unwrap();
        let (s, _) = store(d.path());
        let text = "zebra-unique-phrase about tea";
        let f = s.save_fact("acme", &new_fact(text, true)).unwrap();
        let dump = format!("{:?}", s.events("acme").unwrap());
        assert!(!dump.contains("zebra"), "{dump}");
        let added = &s.events("acme").unwrap()[0];
        assert_eq!(added.fact_id, f.id);
        assert_eq!(
            added.text_sha256.as_deref(),
            Some(sha256_hex(text).as_str())
        );
        // The words live in fact_texts, one row per fact.
        let stored: String = s
            .with_conn("acme", |c| {
                Ok(c.query_row(
                    "SELECT text FROM fact_texts WHERE fact_id = ?1",
                    [&f.id],
                    |r| r.get(0),
                )?)
            })
            .unwrap();
        assert_eq!(stored, text);
        assert_eq!(count(&s, "acme", "fact_texts"), 1);
    }

    #[test]
    fn rebuild_skips_a_fact_whose_text_row_is_gone() {
        let d = tempfile::tempdir().unwrap();
        let (s, _) = store(d.path());
        let keep = s
            .save_fact("acme", &new_fact("keep this one", false))
            .unwrap();
        let gone = s
            .save_fact("acme", &new_fact("purge this one", true))
            .unwrap();
        s.with_conn("acme", |c| {
            c.execute("DELETE FROM fact_texts WHERE fact_id = ?1", [&gone.id])?;
            Ok(())
        })
        .unwrap();
        drop(s);
        crate::rebuild::rebuild(d.path(), t0()).unwrap();
        let (s, _) = store(d.path());
        assert!(s.get("acme", &gone.id).unwrap().is_none());
        assert!(s
            .search("acme", &personal(), "purge", 5)
            .unwrap()
            .is_empty());
        assert!(s.get("acme", &keep.id).unwrap().is_some());
        // The log still has every event for the purged fact.
        assert_eq!(s.events("acme").unwrap().len(), 3);
    }

    #[test]
    fn unused_facts_retire_after_the_retention_days() {
        let d = tempfile::tempdir().unwrap();
        let (s, clock) = store(d.path());
        let never = s.save_fact("acme", &new_fact("never used", false)).unwrap();
        let used = s.save_fact("acme", &new_fact("used later", false)).unwrap();
        let other = s
            .save_fact(
                "acme",
                &NewFact {
                    scope: Scope::Space {
                        space_id: "sp1".into(),
                    },
                    ..new_fact("other scope", false)
                },
            )
            .unwrap();
        clock.advance(Duration::days(80));
        s.mark_used("acme", std::slice::from_ref(&used.id)).unwrap();
        clock.advance(Duration::days(10));
        // Day 90 exactly is not older than 90 days.
        assert!(s.retire_unused("acme", &personal()).unwrap().is_empty());
        clock.advance(Duration::days(1));
        assert_eq!(
            s.retire_unused("acme", &personal()).unwrap(),
            vec![never.id.clone()]
        );
        assert_eq!(gone_why(&s, "acme", &never.id).as_deref(), Some("unused"));
        assert!(s
            .get("acme", &used.id)
            .unwrap()
            .unwrap()
            .retired_at
            .is_none());
        // Only the touched scope key retires.
        assert!(s
            .get("acme", &other.id)
            .unwrap()
            .unwrap()
            .retired_at
            .is_none());
        let last = s.events("acme").unwrap().pop().unwrap();
        assert_eq!(
            (last.kind.as_str(), last.why.as_deref()),
            ("retired", Some("unused"))
        );
    }

    #[test]
    fn pinned_facts_never_retire_as_unused() {
        let d = tempfile::tempdir().unwrap();
        let (s, clock) = store(d.path());
        let pinned = s.save_fact("acme", &new_fact("pinned one", true)).unwrap();
        let later = s
            .save_fact("acme", &new_fact("pinned later", false))
            .unwrap();
        assert_eq!(
            s.set_pinned("acme", &later.id, true).unwrap(),
            PinOutcome::Changed
        );
        assert_eq!(
            s.set_pinned("acme", &later.id, true).unwrap(),
            PinOutcome::Unchanged
        );
        clock.advance(Duration::days(1000));
        assert!(s.retire_unused("acme", &personal()).unwrap().is_empty());
        // Once unpinned it is subject to the rule again.
        assert_eq!(
            s.set_pinned("acme", &later.id, false).unwrap(),
            PinOutcome::Changed
        );
        assert_eq!(
            s.retire_unused("acme", &personal()).unwrap(),
            vec![later.id.clone()]
        );
        assert!(s
            .get("acme", &pinned.id)
            .unwrap()
            .unwrap()
            .retired_at
            .is_none());
        assert_eq!(
            s.set_pinned("acme", &later.id, true).unwrap(),
            PinOutcome::NotFound
        );
    }

    #[test]
    fn lookups_stay_inside_the_scope() {
        let d = tempfile::tempdir().unwrap();
        let (s, _) = store(d.path());
        let f = s
            .save_fact("acme", &new_fact("shared word", false))
            .unwrap();
        let other_agent = Scope::Personal {
            user_id: "u1".into(),
            agent_urn: "vam:agent:a2".into(),
        };
        assert!(s
            .live_in_scope("acme", &personal(), &f.id)
            .unwrap()
            .is_some());
        assert!(s
            .live_in_scope("acme", &other_agent, &f.id)
            .unwrap()
            .is_none());
        assert!(s
            .search("acme", &other_agent, "shared", 5)
            .unwrap()
            .is_empty());
        assert!(s
            .find_live_by_text("acme", &personal(), "shared word")
            .unwrap()
            .is_some());
        assert_eq!(s.count_live("acme", &personal()).unwrap(), (1, 0));
        // Query text cannot act as FTS syntax.
        assert!(
            s.search("acme", &personal(), "\"shared\" AND NOT (", 5)
                .unwrap()
                .len()
                <= 1
        );
    }

    #[derive(Clone, Default)]
    struct Buf(Arc<Mutex<Vec<u8>>>);
    impl std::io::Write for Buf {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Buf {
        type Writer = Buf;
        fn make_writer(&'a self) -> Buf {
            self.clone()
        }
    }

    #[test]
    fn fact_text_is_never_logged() {
        let d = tempfile::tempdir().unwrap();
        let (s, clock) = store(d.path());
        let buf = Buf::default();
        let sub = tracing_subscriber::fmt()
            .with_writer(buf.clone())
            .with_max_level(tracing::Level::TRACE)
            .finish();
        tracing::subscriber::with_default(sub, || {
            let f = s
                .save_fact("acme", &new_fact("quokka marmalade", false))
                .unwrap();
            s.search("acme", &personal(), "quokka query", 5).unwrap();
            s.set_pinned("acme", &f.id, true).unwrap();
            s.set_pinned("acme", &f.id, false).unwrap();
            clock.advance(Duration::days(100));
            s.retire_unused("acme", &personal()).unwrap();
            let g = s.save_fact("acme", &new_fact("wombat jam", false)).unwrap();
            s.retire("acme", &g.id).unwrap();
            // ME-R117: a save that is stopped, a replace, and a forget that names its message.
            let me = crate::testkit::person("u1", "a1", "sp1");
            let say = |args: serde_json::Value| {
                let call = crate::testkit::call(&me, &args, "run1", "");
                let rules = crate::rules::Rules::default();
                crate::remember::remember(&s, &rules, &call).unwrap()
            };
            let fact = |text: &str| serde_json::json!({"text": text, "category": "preference", "scope": "personal"});
            let old = say(fact("quokka jam"));
            assert!(say(fact("wombat jam")).starts_with("memory_similar:"));
            let mut args = fact("wombat jam");
            args["replaces"] = old.split_whitespace().nth(1).unwrap().into();
            let new = say(args);
            say(serde_json::json!({"forget": new.split_whitespace().nth(1)}));
        });
        let log = String::from_utf8(buf.0.lock().unwrap().clone()).unwrap();
        assert!(log.contains("memory event appended"), "nothing was logged");
        for word in ["quokka", "marmalade", "wombat", "jam"] {
            assert!(!log.contains(word), "{word} leaked into the log: {log}");
        }
    }

    fn episode(s: &Store, text: &str, said_at: &str) -> String {
        s.insert_episode(
            "acme",
            &personal(),
            text,
            said_at.parse().unwrap(),
            Some("run1"),
            Some("th1"),
            None,
        )
        .unwrap()
    }

    #[test]
    fn episodes_never_retire_as_unused() {
        let d = tempfile::tempdir().unwrap();
        let (s, clock) = store(d.path());
        let e = episode(&s, "My sister Mia paints", "2025-12-31T00:00:00Z");
        let f = s.save_fact("acme", &new_fact("likes tea", false)).unwrap();
        clock.advance(Duration::days(400));
        // The fact retires as unused; the episode, never read, stays.
        assert_eq!(s.retire_unused("acme", &personal()).unwrap(), vec![f.id]);
        assert!(s.live_in_scope("acme", &personal(), &e).unwrap().is_some());
        assert_eq!(s.count_live_episodes("acme", &personal()).unwrap(), 1);
    }

    #[test]
    fn episodes_stay_out_of_fact_lookups() {
        let d = tempfile::tempdir().unwrap();
        let (s, _) = store(d.path());
        episode(&s, "Reply in German", "2025-12-31T00:00:00Z");
        // Not a duplicate of a fact, not counted as one.
        assert!(s
            .find_live_by_text("acme", &personal(), "Reply in German")
            .unwrap()
            .is_none());
        assert_eq!(s.count_live("acme", &personal()).unwrap(), (0, 0));
        assert_eq!(s.count_live_episodes("acme", &personal()).unwrap(), 1);
        // Another scope key has its own count.
        let other = Scope::Personal {
            user_id: "u2".into(),
            agent_urn: "vam:agent:a1".into(),
        };
        assert_eq!(s.count_live_episodes("acme", &other).unwrap(), 0);
    }

    #[test]
    fn an_episode_snippet_is_cut_to_300_chars_around_the_match() {
        let d = tempfile::tempdir().unwrap();
        let (s, _) = store(d.path());
        let long = format!("{} zanzibar {}", "alpha ".repeat(300), "omega ".repeat(300));
        let id = episode(&s, &long, "2025-12-31T00:00:00Z");
        let snip = s.episode_snippet("acme", &id, "Zanzibar").unwrap();
        assert!(snip.contains("zanzibar"), "{snip}");
        assert!(
            snip.chars().count() <= SNIPPET_CHARS,
            "{}",
            snip.chars().count()
        );
        assert!(snip.contains('…'));
        // A word of no match, or no word at all, falls back to the start of the text.
        for q in ["nothing", "!!"] {
            let snip = s.episode_snippet("acme", &id, q).unwrap();
            assert!(snip.starts_with("alpha alpha"), "{snip}");
            assert_eq!(snip.chars().count(), SNIPPET_CHARS);
        }
    }

    #[test]
    fn migration_3_adds_the_lobe_index() {
        let d = tempfile::tempdir().unwrap();
        let (s, _) = store(d.path());
        let v: u32 = s
            .with_conn("acme", |c| {
                Ok(c.query_row("PRAGMA user_version", [], |r| r.get(0))?)
            })
            .unwrap();
        assert_eq!(v as usize, MIGRATIONS.len());
        assert_eq!(MIGRATIONS.len(), 7);
        let n: i64 = s
            .with_conn("acme", |c| {
                Ok(c.query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE name = 'facts_lobe'",
                    [],
                    |r| r.get(0),
                )?)
            })
            .unwrap();
        assert_eq!(n, 1);
    }

    #[test]
    fn a_failure_mid_episode_leaves_nothing() {
        let d = tempfile::tempdir().unwrap();
        let (s, _) = store(d.path());
        s.fail_after_event.store(true, Ordering::SeqCst);
        let err = s.insert_episode(
            "acme",
            &personal(),
            "hello",
            t0(),
            None,
            None,
            Some("ingest:r"),
        );
        assert!(err.is_err());
        s.fail_after_event.store(false, Ordering::SeqCst);
        for table in ["events", "facts", "fact_texts", "facts_fts", "idempotency"] {
            assert_eq!(count(&s, "acme", table), 0, "{table}");
        }
    }

    /// Bench builds: an imported turn has the episode shape and follows the episode rules.
    #[cfg(feature = "bench")]
    #[test]
    fn imported_episodes_follow_the_episode_rules() {
        let d = tempfile::tempdir().unwrap();
        let (s, clock) = store(d.path());
        let id = s
            .import_turn(
                "acme",
                "u1",
                "vam:agent:a1",
                "Caroline: I adopted a dog",
                "2023-05-08T13:56:00.000Z",
            )
            .unwrap();
        let live = episode(&s, "Caroline: I adopted a dog", "2025-12-31T00:00:00Z");
        let f = s.get("acme", &id).unwrap().unwrap();
        let g = s.get("acme", &live).unwrap().unwrap();
        assert_eq!(
            (f.category.as_str(), f.lobe.as_str(), f.source.as_str()),
            ("episode", "episode", "import")
        );
        assert_eq!(f.valid_from, "2023-05-08T13:56:00.000Z");
        // Same shape as a live episode except the source and the run.
        assert_eq!(
            (g.category, g.lobe, g.pinned),
            (f.category, f.lobe, f.pinned)
        );
        assert_eq!(g.source, "said");
        // Counted as episodes, never as facts, never retired as unused, never a duplicate.
        assert_eq!(s.count_live_episodes("acme", &personal()).unwrap(), 2);
        assert_eq!(s.count_live("acme", &personal()).unwrap(), (0, 0));
        clock.advance(Duration::days(400));
        assert!(s.retire_unused("acme", &personal()).unwrap().is_empty());
        assert!(s
            .find_live_by_text("acme", &personal(), "Caroline: I adopted a dog")
            .unwrap()
            .is_none());
    }
    // ---- vectors (M9) ----

    fn vrow(f: &Fact, record: &str, vector: Vec<f32>) -> VectorRow {
        VectorRow {
            fact_id: f.id.clone(),
            scope_key: f.scope_key.clone(),
            record_id: record.into(),
            dims: vector.len(),
            text_sha256: sha256_hex(&f.text),
            at: fmt_ts(t0()),
            vector,
        }
    }

    #[test]
    fn vectors_live_in_the_tenant_file() {
        let d = tempfile::tempdir().unwrap();
        let (s, _) = store(d.path());
        let a = s.save_fact("acme", &new_fact("alpha tea", false)).unwrap();
        let b = s
            .save_fact("acme", &new_fact("beta coffee", false))
            .unwrap();
        s.upsert(
            "acme",
            &[
                vrow(&a, "m1", vec![1.0, 0.0, 0.0]),
                vrow(&b, "m1", vec![0.0, 1.0, 0.0]),
            ],
        )
        .unwrap();
        assert_eq!(s.vector_count("acme", &a.id), 1);
        // The rows are in the tenant's own file, in the columns the spec names.
        let path = tenant_db_path(d.path(), "acme");
        drop(s);
        let conn = Connection::open(&path).unwrap();
        let row: (String, String, String, i64, String, String, i64) = conn
            .query_row(
                "SELECT fact_id, scope_key, record_id, dims, text_sha256, at, length(vector) \
                 FROM fact_vectors WHERE fact_id = ?1",
                [&a.id],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(
            row,
            (
                a.id.clone(),
                personal().key(),
                "m1".into(),
                3,
                sha256_hex("alpha tea"),
                fmt_ts(t0()),
                12
            )
        );
        drop(conn);
        // They survive a reopen and are found by cosine, best first, cut at the minimum.
        let (s, _) = store(d.path());
        let near = s
            .nearest(
                "acme",
                &personal().key(),
                "m1",
                3,
                &[1.0, 0.2, 0.0],
                10,
                0.30,
            )
            .unwrap();
        assert_eq!(near.len(), 1);
        assert_eq!(near[0].0, a.id);
        let near = s
            .nearest(
                "acme",
                &personal().key(),
                "m1",
                3,
                &[1.0, 1.0, 0.0],
                10,
                0.30,
            )
            .unwrap();
        assert_eq!(near.len(), 2);
        // An upsert replaces the row of the same fact and record.
        s.upsert("acme", &[vrow(&a, "m1", vec![0.0, 0.0, 1.0])])
            .unwrap();
        assert_eq!(s.vector_count("acme", &a.id), 1);
    }

    #[test]
    fn another_models_vectors_are_never_searched() {
        let d = tempfile::tempdir().unwrap();
        let (s, _) = store(d.path());
        let a = s.save_fact("acme", &new_fact("alpha tea", false)).unwrap();
        let key = personal().key();
        s.upsert("acme", &[vrow(&a, "old-model", vec![1.0, 0.0, 0.0])])
            .unwrap();
        // Another record id: not a candidate, and the fact is pending for the configured one.
        let none = |rec: &str, dims: usize, q: &[f32]| {
            s.nearest("acme", &key, rec, dims, q, 10, 0.0)
                .unwrap()
                .is_empty()
        };
        assert!(none("new-model", 3, &[1.0, 0.0, 0.0]));
        assert!(!s.has_vectors("acme", &key, "new-model", 3).unwrap());
        assert!(s.has_vectors("acme", &key, "old-model", 3).unwrap());
        let pending = s.pending("acme", &key, "new-model", 3, 32).unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].fact_id, a.id);
        // The same record id with other dimensions is another model too.
        assert!(none("old-model", 4, &[1.0, 0.0, 0.0, 0.0]));
        assert_eq!(
            s.pending("acme", &key, "old-model", 4, 32).unwrap().len(),
            1
        );
        // With its own record and dimensions it is found, and no longer pending.
        assert!(s
            .pending("acme", &key, "old-model", 3, 32)
            .unwrap()
            .is_empty());
        assert!(!none("old-model", 3, &[1.0, 0.0, 0.0]));
        // A row whose hash does not match the text counts as pending (the text changed).
        s.with_conn("acme", |c| {
            c.execute("UPDATE fact_vectors SET text_sha256 = 'other'", [])?;
            Ok(())
        })
        .unwrap();
        assert_eq!(
            s.pending("acme", &key, "old-model", 3, 32).unwrap().len(),
            1
        );
    }

    #[test]
    fn retiring_a_fact_deletes_its_vectors() {
        let d = tempfile::tempdir().unwrap();
        let (s, clock) = store(d.path());
        let a = s.save_fact("acme", &new_fact("alpha tea", false)).unwrap();
        let b = s
            .save_fact("acme", &new_fact("beta coffee", false))
            .unwrap();
        let c = s.save_fact("acme", &new_fact("gamma milk", true)).unwrap();
        for f in [&a, &b, &c] {
            s.upsert(
                "acme",
                &[vrow(f, "m1", vec![1.0, 0.0]), vrow(f, "m2", vec![0.0, 1.0])],
            )
            .unwrap();
        }
        // Forget: both records' vectors go with the retire.
        assert!(s.retire("acme", &a.id).unwrap());
        assert_eq!(s.vector_count("acme", &a.id), 0);
        assert_eq!(s.vector_count("acme", &b.id), 2);
        // Unused: the same transaction.
        clock.advance(Duration::days(100));
        assert_eq!(
            s.retire_unused("acme", &personal()).unwrap(),
            vec![b.id.clone()]
        );
        assert_eq!(s.vector_count("acme", &b.id), 0);
        // The pinned fact keeps its vectors.
        assert_eq!(s.vector_count("acme", &c.id), 2);
        // A failure of the retire leaves the vectors too: the event and the delete are one unit.
        s.delete_fact("acme", &c.id).unwrap();
        assert_eq!(s.vector_count("acme", &c.id), 0);
    }

    #[test]
    fn migration_4_adds_the_vector_table_to_an_m8_tenant() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("tenants")).unwrap();
        let path = tenant_db_path(d.path(), "acme");
        {
            // A tenant file exactly as M8 left it: three migrations applied.
            let conn = Connection::open(&path).unwrap();
            for (i, sql) in MIGRATIONS.iter().take(3).enumerate() {
                conn.execute_batch(&format!(
                    "BEGIN;\n{sql}\nPRAGMA user_version = {};\nCOMMIT;",
                    i + 1
                ))
                .unwrap();
            }
        }
        let (s, _) = store(d.path());
        s.save_fact("acme", &new_fact("alpha tea", false)).unwrap();
        let v: u32 = s
            .with_conn("acme", |c| {
                Ok(c.query_row("PRAGMA user_version", [], |r| r.get(0))?)
            })
            .unwrap();
        assert_eq!(v as usize, MIGRATIONS.len());
        assert!(
            s.pending("acme", &personal().key(), "m1", 3, 32)
                .unwrap()
                .len()
                == 1
        );
    }

    /// A tenant file as version 5 left it: two personal facts (one pinned, with a vector) and a
    /// Space fact, with a gap in the rowids.
    fn version_5_file(dir: &Path) {
        std::fs::create_dir_all(dir.join("tenants")).unwrap();
        let conn = Connection::open(tenant_db_path(dir, "acme")).unwrap();
        for sql in &MIGRATIONS[..5] {
            conn.execute_batch(sql).unwrap();
        }
        conn.execute_batch("PRAGMA user_version = 5").unwrap();
        let key = personal().key();
        for (rowid, id, key, scope, text, pinned) in [
            (3, "f_c", key.as_str(), "personal", "tea at dawn", 1),
            (7, "f_a", key.as_str(), "personal", "tea at dusk", 0),
            (9, "f_b", "space:sp1", "space", "tea for the team", 0),
        ] {
            conn.execute(
                "INSERT INTO facts (rowid, id, tenant, scope_key, scope, text, category, lobe, \
                 pinned, source, valid_from, recorded) VALUES (?1, ?2, 'acme', ?3, ?4, ?5, \
                 'preference', 'profile', ?6, 'said', '2025-12-31T00:00:00.000Z', \
                 '2025-12-31T00:00:00.000Z')",
                params![rowid, id, key, scope, text, pinned],
            )
            .unwrap();
            conn.execute("INSERT INTO fact_texts VALUES (?1, ?2)", [id, text])
                .unwrap();
            conn.execute(
                "INSERT INTO facts_fts (text, fact_id) VALUES (?1, ?2)",
                [text, id],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO fact_vectors VALUES ('f_c', ?1, 'm1', 2, 'h', 'at', x'0000803f00000000')",
            [&key],
        )
        .unwrap();
    }

    /// Every row of `facts` with its rowid, and every vector row.
    fn dump(conn: &Connection) -> Vec<String> {
        let mut out = Vec::new();
        for sql in [
            "SELECT rowid, * FROM facts ORDER BY rowid",
            "SELECT * FROM fact_vectors ORDER BY fact_id",
        ] {
            let mut st = conn.prepare(sql).unwrap();
            let n = st.column_count();
            let mut rows = st.query([]).unwrap();
            while let Some(r) = rows.next().unwrap() {
                let row: Vec<String> = (0..n)
                    .map(|i| format!("{:?}", r.get::<_, rusqlite::types::Value>(i).unwrap()))
                    .collect();
                out.push(row.join("|"));
            }
        }
        out
    }

    fn about_you(text: &str, pin: bool) -> NewFact {
        NewFact {
            scope: Scope::AboutYou {
                user_id: "u1".into(),
                agent_urn: "vam:agent:a1".into(),
            },
            ..new_fact(text, pin)
        }
    }

    #[test]
    fn an_earlier_file_takes_the_new_scope() {
        let d = tempfile::tempdir().unwrap();
        version_5_file(d.path());
        let (s, _) = store(d.path());
        let f = s
            .save_fact("acme", &about_you("reply in German", false))
            .unwrap();
        assert_eq!(f.scope, "about_you");
        for index in ["facts_scope", "facts_lobe", "facts_run"] {
            let n: i64 = s
                .with_conn("acme", |c| {
                    Ok(c.query_row(
                        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' \
                         AND name = ?1 AND tbl_name = 'facts'",
                        [index],
                        |r| r.get(0),
                    )?)
                })
                .unwrap();
            assert_eq!(n, 1, "{index}");
        }
    }

    #[test]
    fn the_change_keeps_facts_pins_vectors_and_order() {
        let d = tempfile::tempdir().unwrap();
        version_5_file(d.path());
        let before = dump(&Connection::open(tenant_db_path(d.path(), "acme")).unwrap());
        assert_eq!(before.len(), 4);
        let (s, _) = store(d.path());
        assert_eq!(s.with_conn("acme", |c| Ok(dump(c))).unwrap(), before);
        // The two texts tie in a search; the tie is still broken by the order of the rows.
        let found = s.search("acme", &personal(), "tea", 5).unwrap();
        let ids: Vec<&str> = found.iter().map(|f| f.id.as_str()).collect();
        assert_eq!(ids, ["f_a", "f_c"]);
        let pins = s.live_pinned("acme", &personal()).unwrap();
        assert_eq!(pins.len(), 1);
        assert_eq!(pins[0].id, "f_c");
    }

    #[test]
    fn a_crash_during_the_change_leaves_the_old_file() {
        let d = tempfile::tempdir().unwrap();
        version_5_file(d.path());
        let path = tenant_db_path(d.path(), "acme");
        let before = dump(&Connection::open(&path).unwrap());
        // The change, up to but not including its commit. A cache of one page makes SQLite write
        // to the file before then, so the copy is what a killed process leaves: file and journal.
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch("PRAGMA cache_size = 1; PRAGMA secure_delete = ON; BEGIN;")
            .unwrap();
        conn.execute_batch(MIGRATIONS[5]).unwrap();
        conn.execute_batch("PRAGMA user_version = 6").unwrap();
        let crashed = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(crashed.path().join("tenants")).unwrap();
        let copy = tenant_db_path(crashed.path(), "acme");
        std::fs::copy(&path, &copy).unwrap();
        let journal = |p: &Path| PathBuf::from(format!("{}-journal", p.display()));
        std::fs::copy(journal(&path), journal(&copy)).unwrap();
        drop(conn);
        let old = Connection::open(&copy).unwrap();
        let version: u32 = old
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(version, 5);
        assert_eq!(dump(&old), before);
        drop(old);
        // The next start makes the change.
        let (s, _) = store(crashed.path());
        assert_eq!(s.with_conn("acme", |c| Ok(dump(c))).unwrap(), before);
        s.save_fact("acme", &about_you("reply in German", false))
            .unwrap();
    }

    #[test]
    fn no_file_holds_the_words_after_a_shared_fact_is_forgotten() {
        use super::removal_tests::files_with;
        let d = tempfile::tempdir().unwrap();
        let (s, _) = store(d.path());
        let f = s
            .save_fact("acme", &about_you("Berth at Otterriver", true))
            .unwrap();
        s.save_fact("acme", &about_you("Lunch at Egretcorner", false))
            .unwrap();
        assert!(!files_with(d.path(), "Otterriver").is_empty());
        assert!(s.forget("acme", &f.id, Asker::default(), None).unwrap());
        for word in [
            "Otterriver",
            "otterriver",
            &sha256_hex("Berth at Otterriver"),
        ] {
            assert!(files_with(d.path(), word).is_empty(), "{word}");
        }
    }

    fn run_as(
        s: &Store,
        agent: &str,
        args: serde_json::Value,
        run: &str,
    ) -> Result<String, crate::error::ToolError> {
        let who = crate::testkit::person("u1", agent, "sp1");
        let call = crate::testkit::call(&who, &args, run, "");
        crate::remember::remember(s, &crate::rules::Rules::default(), &call)
    }

    fn say_as(s: &Store, agent: &str, text: &str, run: &str) -> String {
        let who = crate::testkit::person("u1", agent, "sp1");
        let args = serde_json::json!({"text": text, "said_at": "2025-12-31T23:00:00Z"});
        let call = crate::ingest::IngestCall {
            caller: &who,
            args: &args,
            run_id: run,
            idempotency_key: "",
        };
        let answer = crate::ingest::ingest(s, &crate::rules::Rules::default(), &call).unwrap();
        answer.replace("Ingested ", "")
    }

    fn save_as(s: &Store, agent: &str, text: &str, scope: &str, run: &str) -> String {
        let args = serde_json::json!({"text": text, "category": "preference", "scope": scope});
        let answer = run_as(s, agent, args, run).unwrap();
        answer.split_whitespace().nth(1).unwrap().to_string()
    }

    fn live(s: &Store, id: &str) -> bool {
        s.get("acme", id).unwrap().is_some()
    }

    fn move_args(text: &str, old: &str) -> serde_json::Value {
        serde_json::json!({"text": text, "category": "preference", "scope": "about_you",
            "replaces": old})
    }

    #[test]
    fn a_replace_across_lists_is_one_transaction() {
        let d = tempfile::tempdir().unwrap();
        let (s, _) = store(d.path());
        let old = save_as(&s, "a1", "Reports go to Arun", "personal", "run1");
        let n = s.events("acme").unwrap().len();
        s.fail_after_event.store(true, Ordering::SeqCst);
        assert!(run_as(&s, "a1", move_args("Reports go to Meera", &old), "run2").is_err());
        s.fail_after_event.store(false, Ordering::SeqCst);
        assert!(live(&s, &old));
        assert_eq!(s.events("acme").unwrap().len(), n);
        let a = run_as(&s, "a1", move_args("Reports go to Meera", &old), "run2").unwrap();
        assert!(a.ends_with(&format!("replaced {old} (personal)")), "{a}");
        assert!(!live(&s, &old));
    }

    #[test]
    fn a_shared_fact_takes_its_source_messages_along() {
        let d = tempfile::tempdir().unwrap();
        let (s, _) = store(d.path());
        let said = say_as(&s, "a1", "Please send reports to Arun", "run1");
        let old = save_as(&s, "a1", "Reports go to Arun", "personal", "run1");
        let other = say_as(&s, "a1", "I had soup", "run9");
        run_as(&s, "a1", move_args("Send reports to Arun", &old), "run2").unwrap();
        assert!(!live(&s, &old) && !live(&s, &said));
        assert!(live(&s, &other));
    }

    #[test]
    fn an_unfinished_removal_across_lists_is_finished() {
        let d = tempfile::tempdir().unwrap();
        let (s, _) = store(d.path());
        let old = save_as(&s, "a1", "Berth at Otterriver", "personal", "run1");
        s.fail_rewrite.store(true, Ordering::SeqCst);
        let e = run_as(&s, "a1", move_args("Berth at Egretcorner", &old), "run2").unwrap_err();
        assert!(e.message.starts_with("memory_unavailable:"), "{e:?}");
        s.fail_rewrite.store(false, Ordering::SeqCst);
        let a = run_as(&s, "a1", move_args("Berth at Egretcorner", &old), "run2").unwrap();
        assert!(a.contains("(about_you, already saved)"), "{a}");
        assert!(a.ends_with(&format!("replaced {old} (personal)")), "{a}");
        assert!(removal_tests::files_with(d.path(), "Otterriver").is_empty());
    }

    #[test]
    fn an_unfinished_share_is_not_answered_from_its_key() {
        let d = tempfile::tempdir().unwrap();
        let (s, _) = store(d.path());
        let old = save_as(&s, "a1", "Berth at Otterriver", "personal", "run1");
        let who = crate::testkit::person("u1", "a1", "sp1");
        let args = serde_json::json!({"text": "Berth at Otterriver",
            "category": "preference", "scope": "about_you"});
        let share = || {
            let call = crate::testkit::call(&who, &args, "run2", "k1");
            crate::remember::remember(&s, &crate::rules::Rules::default(), &call)
        };
        s.fail_rewrite.store(true, Ordering::SeqCst);
        for _ in 0..2 {
            let e = share().unwrap_err();
            assert!(e.message.starts_with("memory_unavailable:"), "{e:?}");
        }
        s.fail_rewrite.store(false, Ordering::SeqCst);
        let a = share().unwrap();
        assert!(a.ends_with(&format!("replaced {old} (personal)")), "{a}");
        assert!(!live(&s, &old));
        // It was said, so the id is gone like any other.
        let e = run_as(&s, "a1", move_args("Berth at Ibisfloor", &old), "run3").unwrap_err();
        assert!(e.message.starts_with("memory_not_found:"), "{e:?}");
    }

    #[test]
    fn an_unfinished_share_that_removed_two_names_both() {
        let d = tempfile::tempdir().unwrap();
        let (s, clock) = store(d.path());
        // An earlier unsaid removal of the same list is not taken for a copy.
        let apart = save_as(&s, "a1", "Lunch at noon", "personal", "run1");
        let named = save_as(&s, "a1", "Berth at Otterriver", "personal", "run1");
        let copy = save_as(&s, "a1", "Desk at Egretcorner", "personal", "run1");
        s.fail_rewrite.store(true, Ordering::SeqCst);
        run_as(&s, "a1", serde_json::json!({ "forget": apart }), "run2").unwrap_err();
        clock.advance(Duration::seconds(1));
        let args = move_args("Desk at Egretcorner", &named);
        run_as(&s, "a1", args.clone(), "run2").unwrap_err();
        s.fail_rewrite.store(false, Ordering::SeqCst);
        let a = run_as(&s, "a1", args, "run2").unwrap();
        let end = format!(
            "(about_you, already saved), replaced {named} (personal), replaced {copy} (personal)"
        );
        assert!(a.ends_with(&end), "{a}");
    }

    #[test]
    fn a_forget_removes_the_messages_of_another_agents_run() {
        let d = tempfile::tempdir().unwrap();
        let (s, _) = store(d.path());
        let said = say_as(&s, "a1", "Always answer me in German", "run1");
        let fact = save_as(&s, "a1", "Reply in German", "about_you", "run1");
        run_as(&s, "a2", serde_json::json!({ "forget": fact }), "run2").unwrap();
        assert!(!live(&s, &fact) && !live(&s, &said));
    }

    #[test]
    fn shared_facts_expire_like_personal_ones() {
        let d = tempfile::tempdir().unwrap();
        let (s, clock) = store(d.path());
        let used = save_as(&s, "a1", "Reply in German", "about_you", "run1");
        let idle = save_as(&s, "a1", "Lunch at noon", "about_you", "run1");
        clock.advance(Duration::days(89));
        s.mark_used("acme", std::slice::from_ref(&used)).unwrap();
        clock.advance(Duration::days(2));
        let gone = s.retire_unused_everywhere("acme").unwrap();
        assert_eq!(gone, std::slice::from_ref(&idle));
        assert!(live(&s, &used) && !live(&s, &idle));
    }

    #[test]
    fn shared_words_are_never_logged() {
        let d = tempfile::tempdir().unwrap();
        let (s, clock) = store(d.path());
        let ((), log) = crate::testkit::capture_logs(|| {
            let own = save_as(&s, "a1", "quokka likes marmalade", "personal", "run1");
            let a = run_as(&s, "a1", move_args("wombat likes marmalade", &own), "run1").unwrap();
            let shared = a.split_whitespace().nth(1).unwrap().to_string();
            let like = serde_json::json!({"text": "wombat wants marmalade",
                "category": "preference", "scope": "personal"});
            let a = run_as(&s, "a2", like, "run2").unwrap();
            assert!(a.starts_with("memory_similar:"), "{a}");
            run_as(&s, "a2", serde_json::json!({ "pin": shared }), "run2").unwrap();
            let who = crate::testkit::person("u1", "a2", "sp1");
            let brief = crate::brief::build(&s, &crate::rules::Rules::default(), &who);
            assert!(matches!(brief, crate::brief::Brief::Block(_)));
            let args = serde_json::json!({"scope": "personal", "query": "wombat"});
            let call = crate::recall::RecallCall {
                caller: &who,
                args: &args,
            };
            crate::recall::recall(&s, &crate::rules::Rules::default(), &call).unwrap();
            run_as(&s, "a2", serde_json::json!({ "forget": shared }), "run2").unwrap();
            save_as(&s, "a1", "numbat naps", "about_you", "run3");
            clock.advance(Duration::days(91));
            s.retire_unused_everywhere("acme").unwrap();
        });
        assert!(log.contains("memory event appended"), "nothing was logged");
        for word in ["quokka", "marmalade", "wombat", "numbat", "naps"] {
            assert!(!log.contains(word), "{word} leaked into the log: {log}");
        }
    }
}
