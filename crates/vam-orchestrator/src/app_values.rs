//! The values of the presses of a shared app, kept for its owner (team-apps TA-R182 to TA-R185).
//!
//! They are kept before the machine gets them. Before that, stored secrets and every text that
//! looks like a key are replaced in every text. On a press by the app's owner or their agent, the
//! owner's own secrets are found whole and by their parts, at any length. On anyone else's press
//! the presser's own secrets (for an agent those of its person), the company's and the
//! marketplaces' access keys are found whole only, from 16 characters on. Another person's own
//! secrets are not looked for. Only the table `app_values` holds the values: they are in no
//! receipt, log, event or copy, and nothing here puts one into an error text.

use std::sync::{Arc, Mutex};

use rusqlite::{params, Connection, OptionalExtension};
use secrecy::ExposeSecret;
use serde_json::{Map, Value};
use vam_security::secret_forms::SecretRedactor;
use vam_spec::app_press::PressedBy;

use crate::app_call::{off_the_runtime, storage_unavailable, CallContext};
use crate::error::OrchestratorError;
use crate::owner::resolved_owner;
use crate::page_calls::{Reply, KIND_APP_CALL};
use crate::page_share::{shared_with_anyone_in, Level};
use crate::secrets::MaskingRow;
use crate::workflow::SqliteWorkflowStore;

/// Values are deleted when they are this old (TA-R184).
const KEEP_SECS: i64 = 90 * 24 * 3600;
/// A longer text is cut after this many characters, once its secrets are hidden (TA-R183).
const CUT_AFTER: usize = 2000;
const HIDDEN: &str = "[secret]";
/// The fewest characters of a secret that is looked for, except the owner's own on their own
/// press.
const MIN_WHOLE_SECRET: usize = 16;

/// `state` of a row: the values are there, they couldn't be kept safely, or they were deleted.
const KEPT: &str = "kept";
const NOT_KEPT: &str = "not_kept";
const GONE: &str = "gone";

pub(crate) fn create_tables(connection: &Connection) -> Result<(), OrchestratorError> {
    connection.execute_batch(
        "CREATE TABLE IF NOT EXISTS app_values (
             call_id TEXT PRIMARY KEY,
             page_id TEXT NOT NULL,
             state TEXT NOT NULL,
             values_json TEXT,
             created_at INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS idx_app_values_page ON app_values(page_id);
         CREATE INDEX IF NOT EXISTS idx_app_values_age ON app_values(created_at)
             WHERE values_json IS NOT NULL;
         CREATE TABLE IF NOT EXISTS app_told (
             page_id TEXT NOT NULL,
             user_id TEXT NOT NULL,
             at INTEGER NOT NULL,
             PRIMARY KEY (page_id, user_id)
         );",
    )?;
    Ok(())
}

/// The search for the secrets that are nobody's own, held in memory and made again when a stored
/// row changes.
#[derive(Default)]
pub(crate) struct SecretSearch(Mutex<Option<([u8; 32], Arc<SecretRedactor>)>>);

/// The secrets couldn't all be read, so no value may be kept. It names none.
struct Unreadable;

impl SqliteWorkflowStore {
    /// The searches for what `presser` typed. Each call reads the stored rows. It is no use of a
    /// secret: no "last used" time, no access event.
    fn secret_searches(
        &self,
        presser: &str,
        owns_app: bool,
    ) -> Result<Vec<Arc<SecretRedactor>>, Unreadable> {
        let mut searches = Vec::new();
        let own = self
            .load_own_masking_rows(presser)
            .map_err(|_| Unreadable)?;
        if !own.is_empty() {
            let search = if owns_app {
                SecretRedactor::with_replacement(&self.secret_texts(&own, 0)?, HIDDEN)
            } else {
                let texts = self.secret_texts(&own, MIN_WHOLE_SECRET)?;
                SecretRedactor::whole_forms(&texts, HIDDEN)
            };
            searches.push(Arc::new(search));
        }
        if owns_app {
            return Ok(searches);
        }
        let rows = self.load_unowned_masking_rows().map_err(|_| Unreadable)?;
        let mut held = self
            .secret_search
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if rows.is_empty() {
            *held = None;
            return Ok(searches);
        }
        let hash = crate::live_reply::hash_rows(&rows);
        let search = match held.as_ref().filter(|(of, _)| *of == hash) {
            Some((_, search)) => search.clone(),
            None => {
                let texts = self.secret_texts(&rows, MIN_WHOLE_SECRET)?;
                let search = Arc::new(SecretRedactor::whole_forms(&texts, HIDDEN));
                *held = Some((hash, search.clone()));
                search
            }
        };
        searches.push(search);
        Ok(searches)
    }

    /// The texts of the secrets of `rows` that have `min_chars` characters or more, whitespace not
    /// counted: the search also compares a text with its whitespace taken out.
    fn secret_texts(
        &self,
        rows: &[MaskingRow],
        min_chars: usize,
    ) -> Result<Vec<Vec<u8>>, Unreadable> {
        let vault = self.host_vault().ok_or(Unreadable)?;
        let values = vault.masking_values(rows).map_err(|_| Unreadable)?;
        // A secret stored with a line break at its end is typed without it.
        Ok(values
            .iter()
            .map(|v| v.expose_secret())
            .filter(|text| text.chars().filter(|c| !c.is_whitespace()).count() >= min_chars)
            .flat_map(|text| [text.as_bytes(), text.trim().as_bytes()])
            .map(<[u8]>::to_vec)
            .collect())
    }

    /// Keeps the values of one press, if the app is shared with anyone now. `presser` is who
    /// pressed, or whose agent did; `by_person` when they did themselves: they have been told
    /// from their first kept press on.
    fn keep_values(
        &self,
        page_id: &str,
        call_id: &str,
        presser: &str,
        by_person: bool,
        values: &Map<String, Value>,
    ) -> Result<(), OrchestratorError> {
        // An app that only its owner has keeps none, and no secret is read for it.
        let owns_app = {
            let connection = self.pages_conn()?;
            if !shared_with_anyone_in(&connection, page_id)? {
                return Ok(());
            }
            let owner: String = connection.query_row(
                "SELECT owner_user_id FROM pages WHERE page_id = ?1",
                [page_id],
                |r| r.get(0),
            )?;
            resolved_owner(&owner) == resolved_owner(presser)
        };
        // Outside the database lock: the secrets are read and opened, and the texts searched.
        let kept = match self.secret_searches(presser, owns_app) {
            Ok(searches) => Some(hidden_map(&searches, values).to_string()),
            Err(Unreadable) => {
                tracing::warn!(
                    "the values of press {call_id} are not kept: the secrets can't be read"
                );
                None
            }
        };
        let mut connection = self.pages_conn()?;
        let tx = connection.transaction()?;
        if !shared_with_anyone_in(&tx, page_id)? {
            return Ok(());
        }
        // A delete of the data or a change of owner while the press waited emptied the hash of
        // what it sent, which every press is written with: its values are gone too (TA-R184).
        let forgotten = tx
            .query_row(
                "SELECT input_sha256 IS NULL FROM page_app_calls WHERE call_id = ?1",
                [call_id],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(false);
        let kept = kept.filter(|_| !forgotten);
        let state = match &kept {
            _ if forgotten => GONE,
            Some(_) => KEPT,
            None => NOT_KEPT,
        };
        let now = crate::page_share::now_secs();
        tx.execute(
            "INSERT OR IGNORE INTO app_values (call_id, page_id, state, values_json, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![call_id, page_id, state, kept, now],
        )?;
        if by_person && kept.is_some() {
            tx.execute(
                "INSERT OR IGNORE INTO app_told (page_id, user_id, at) VALUES (?1, ?2, ?3)",
                params![page_id, presser, now],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// `typedValuesNote` of an app for `user_id`, who is its owner (`level` is `None`) or has
    /// `level`: whether they are still to be told that what they type is kept (TA-R185). `None`
    /// for "look", which can't press.
    pub(crate) fn typed_values_note(
        &self,
        page_id: &str,
        user_id: &str,
        level: Option<Level>,
    ) -> Result<Option<bool>, OrchestratorError> {
        if level == Some(Level::Look) {
            return Ok(None);
        }
        let connection = self.pages_conn()?;
        if !shared_with_anyone_in(&connection, page_id)? {
            return Ok(Some(false));
        }
        let told = connection
            .query_row(
                "SELECT 1 FROM app_told WHERE page_id = ?1 AND user_id = ?2",
                params![page_id, user_id],
                |_| Ok(()),
            )
            .optional()?;
        Ok(Some(told.is_none()))
    }
}

/// Keeps what a press was sent with, before the machine gets it. `Err` is the answer of a press
/// that must not run, because its values can't be kept (TA-R182).
pub(crate) fn keep(store: &SqliteWorkflowStore, ctx: &CallContext) -> Result<(), Reply> {
    let by_person = matches!(ctx.by, PressedBy::Person { .. });
    let presser = resolved_owner(&ctx.caller);
    off_the_runtime(|| {
        store.keep_values(
            &ctx.page.page_id,
            &ctx.call_id,
            presser,
            by_person,
            &ctx.input,
        )
    })
    .map_err(|e| {
        tracing::warn!("the values of press {} were not written: {e}", ctx.call_id);
        storage_unavailable()
    })
}

/// Empties every value that is 90 days old at `now`, and the hash of what was sent.
pub(crate) fn sweep_in(connection: &Connection, now: i64) -> rusqlite::Result<usize> {
    let before = now.saturating_sub(KEEP_SECS);
    connection.execute(
        "UPDATE page_app_calls SET input_sha256 = NULL
         WHERE input_sha256 IS NOT NULL AND created_at <= ?1 AND kind = ?2",
        params![before, KIND_APP_CALL],
    )?;
    connection.execute(
        "UPDATE app_values SET values_json = NULL, state = ?2
         WHERE values_json IS NOT NULL AND created_at <= ?1",
        params![before, GONE],
    )
}

/// Empties the values of an app and the hashes of what was sent, in the transaction that deletes
/// its data.
pub(crate) fn forget_in(connection: &Connection, page_id: &str) -> rusqlite::Result<usize> {
    forget_hashes_in(connection, page_id)?;
    connection.execute(
        "UPDATE app_values SET values_json = NULL, state = ?2
         WHERE page_id = ?1 AND values_json IS NOT NULL",
        params![page_id, GONE],
    )
}

/// Empties what one person's own presses of an app left: their values and the hashes of what they
/// sent, in the transaction that passes the app on from them.
pub(crate) fn forget_of_in(
    connection: &Connection,
    page_id: &str,
    user_id: &str,
) -> rusqlite::Result<()> {
    connection.execute(
        "UPDATE app_values SET values_json = NULL, state = ?3
         WHERE page_id = ?1 AND values_json IS NOT NULL AND call_id IN
             (SELECT call_id FROM page_app_calls WHERE page_id = ?1 AND user_id = ?2)",
        params![page_id, user_id, GONE],
    )?;
    connection.execute(
        "UPDATE page_app_calls SET input_sha256 = NULL
         WHERE page_id = ?1 AND user_id = ?2 AND input_sha256 IS NOT NULL AND kind = ?3",
        params![page_id, user_id, KIND_APP_CALL],
    )?;
    Ok(())
}

/// A hash of what was sent tells a right guess, so it goes where the values go.
fn forget_hashes_in(connection: &Connection, page_id: &str) -> rusqlite::Result<usize> {
    connection.execute(
        "UPDATE page_app_calls SET input_sha256 = NULL
         WHERE page_id = ?1 AND input_sha256 IS NOT NULL AND kind = ?2",
        params![page_id, KIND_APP_CALL],
    )
}

/// Has everyone told again that what they type is kept, in the transaction that passes the app on:
/// the note names who sees it (TA-R205).
pub(crate) fn forget_told_in(connection: &Connection, page_id: &str) -> rusqlite::Result<usize> {
    connection.execute("DELETE FROM app_told WHERE page_id = ?1", [page_id])
}

/// Deletes what is kept about an app's presses, in the transaction that deletes the app.
pub(crate) fn delete_rows_in(connection: &Connection, page_id: &str) -> rusqlite::Result<()> {
    forget_hashes_in(connection, page_id)?;
    connection.execute("DELETE FROM app_values WHERE page_id = ?1", [page_id])?;
    forget_told_in(connection, page_id)?;
    Ok(())
}

fn hidden_map(searches: &[Arc<SecretRedactor>], fields: &Map<String, Value>) -> Value {
    let mut kept = Map::new();
    for (name, value) in fields {
        let name = hidden_text(searches, name);
        // Two names that are hidden alike both stay.
        let mut free = name.clone();
        let mut n = 1;
        while kept.contains_key(&free) {
            n += 1;
            free = format!("{name} {n}");
        }
        kept.insert(free, hidden_value(searches, value));
    }
    Value::Object(kept)
}

fn hidden_value(searches: &[Arc<SecretRedactor>], value: &Value) -> Value {
    match value {
        Value::String(text) => Value::String(hidden_text(searches, text)),
        Value::Array(items) => items.iter().map(|v| hidden_value(searches, v)).collect(),
        Value::Object(fields) => hidden_map(searches, fields),
        other => other.clone(),
    }
}

/// `text` with its secrets and keys replaced, then cut. Both are looked for in the text as it was
/// typed, so that hiding one never leaves a part of another.
fn hidden_text(searches: &[Arc<SecretRedactor>], text: &str) -> String {
    let mut places: Vec<(usize, usize)> =
        searches.iter().flat_map(|s| s.ranges_str(text)).collect();
    places.extend(crate::key_shapes::places(text));
    places.sort_unstable();
    let mut joined: Vec<(usize, usize)> = Vec::with_capacity(places.len());
    for (start, end) in places {
        match joined.last_mut() {
            Some(last) if start <= last.1 => last.1 = last.1.max(end),
            _ => joined.push((start, end)),
        }
    }
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for (start, end) in joined {
        out.push_str(&text[at..start]);
        out.push_str(HIDDEN);
        at = end;
    }
    out.push_str(&text[at..]);
    if let Some((cut, _)) = out.char_indices().nth(CUT_AFTER) {
        out.truncate(cut);
        out.push('…');
    }
    out
}

#[cfg(test)]
mod tests;
