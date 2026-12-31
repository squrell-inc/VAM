//! The values of the presses of a shared app, kept for its owner (team-apps TA-R182 to TA-R185).
//!
//! They are kept before the machine gets them. Before that, every secret that VAM stores, whoever
//! it belongs to, and every text that looks like a key is replaced in every text. Only the table
//! `app_values` holds them: they are in no receipt, log, event or copy, and nothing here puts one
//! into an error text.

use std::sync::{Arc, Mutex};

use rusqlite::{params, Connection, OptionalExtension};
use secrecy::ExposeSecret;
use serde_json::{Map, Value};
use vam_security::secret_forms::SecretRedactor;
use vam_spec::app_press::PressedBy;

use crate::app_call::{off_the_runtime, storage_unavailable, CallContext};
use crate::error::OrchestratorError;
use crate::page_calls::Reply;
use crate::page_share::{shared_with_anyone_in, Level};
use crate::workflow::SqliteWorkflowStore;

/// Values are deleted when they are this old (TA-R184).
const KEEP_SECS: i64 = 90 * 24 * 3600;
/// A longer text is cut after this many characters, once its secrets are hidden (TA-R183).
const CUT_AFTER: usize = 2000;
const HIDDEN: &str = "[secret]";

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

/// The search for the stored secrets, held in memory and made again when a stored row changes.
#[derive(Default)]
pub(crate) struct SecretSearch(Mutex<Option<([u8; 32], Arc<SecretRedactor>)>>);

/// The secrets couldn't all be read, so no value may be kept. It names none.
struct Unreadable;

impl SqliteWorkflowStore {
    /// The search for every secret that VAM stores, or `None` without any. Each call reads the
    /// stored rows. It is no use of a secret: no "last used" time, no access event.
    fn secret_search(&self) -> Result<Option<Arc<SecretRedactor>>, Unreadable> {
        let rows = self.load_every_masking_row().map_err(|_| Unreadable)?;
        let mut held = self
            .secret_search
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if rows.is_empty() {
            *held = None;
            return Ok(None);
        }
        let hash = crate::live_reply::hash_rows(&rows);
        if let Some((_, search)) = held.as_ref().filter(|(of, _)| *of == hash) {
            return Ok(Some(search.clone()));
        }
        let vault = self.host_vault().ok_or(Unreadable)?;
        let values = vault.masking_values(&rows).map_err(|_| Unreadable)?;
        // A secret stored with a line break at its end is typed without it.
        let texts: Vec<&[u8]> = values
            .iter()
            .flat_map(|v| {
                let text = v.expose_secret();
                [text.as_bytes(), text.trim().as_bytes()]
            })
            .collect();
        let search = Arc::new(SecretRedactor::with_replacement(&texts, HIDDEN));
        *held = Some((hash, search.clone()));
        Ok(Some(search))
    }

    /// Keeps the values of one press, if the app is shared with anyone now. `person` is who
    /// pressed, when a person did: they have been told from their first kept press on.
    fn keep_values(
        &self,
        page_id: &str,
        call_id: &str,
        person: Option<&str>,
        values: &Map<String, Value>,
    ) -> Result<(), OrchestratorError> {
        // An app that only its owner has keeps none, and no secret is read for it.
        if !shared_with_anyone_in(&*self.pages_conn()?, page_id)? {
            return Ok(());
        }
        // Outside the database lock: the secrets are read and opened, and the texts searched.
        let kept = match self.secret_search() {
            Ok(search) => Some(hidden_map(search.as_deref(), values).to_string()),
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
        let state = if kept.is_some() { KEPT } else { NOT_KEPT };
        let now = crate::page_share::now_secs();
        tx.execute(
            "INSERT OR IGNORE INTO app_values (call_id, page_id, state, values_json, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![call_id, page_id, state, kept, now],
        )?;
        if let Some(person) = person.filter(|_| kept.is_some()) {
            tx.execute(
                "INSERT OR IGNORE INTO app_told (page_id, user_id, at) VALUES (?1, ?2, ?3)",
                params![page_id, person, now],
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
    let person = matches!(ctx.by, PressedBy::Person { .. })
        .then(|| crate::owner::resolved_owner(&ctx.caller));
    off_the_runtime(|| store.keep_values(&ctx.page.page_id, &ctx.call_id, person, &ctx.input))
        .map_err(|e| {
            tracing::warn!("the values of press {} were not written: {e}", ctx.call_id);
            storage_unavailable()
        })
}

/// Empties every value that is 90 days old at `now`.
pub(crate) fn sweep_in(connection: &Connection, now: i64) -> rusqlite::Result<usize> {
    connection.execute(
        "UPDATE app_values SET values_json = NULL, state = ?2
         WHERE values_json IS NOT NULL AND created_at <= ?1",
        params![now.saturating_sub(KEEP_SECS), GONE],
    )
}

/// Empties the values of an app, in the transaction that deletes its data.
pub(crate) fn forget_in(connection: &Connection, page_id: &str) -> rusqlite::Result<usize> {
    connection.execute(
        "UPDATE app_values SET values_json = NULL, state = ?2
         WHERE page_id = ?1 AND values_json IS NOT NULL",
        params![page_id, GONE],
    )
}

/// Deletes what is kept about an app's presses, in the transaction that deletes the app.
pub(crate) fn delete_rows_in(connection: &Connection, page_id: &str) -> rusqlite::Result<()> {
    connection.execute("DELETE FROM app_values WHERE page_id = ?1", [page_id])?;
    connection.execute("DELETE FROM app_told WHERE page_id = ?1", [page_id])?;
    Ok(())
}

fn hidden_map(search: Option<&SecretRedactor>, fields: &Map<String, Value>) -> Value {
    let mut kept = Map::new();
    for (name, value) in fields {
        let name = hidden_text(search, name);
        // Two names that are hidden alike both stay.
        let mut free = name.clone();
        let mut n = 1;
        while kept.contains_key(&free) {
            n += 1;
            free = format!("{name} {n}");
        }
        kept.insert(free, hidden_value(search, value));
    }
    Value::Object(kept)
}

fn hidden_value(search: Option<&SecretRedactor>, value: &Value) -> Value {
    match value {
        Value::String(text) => Value::String(hidden_text(search, text)),
        Value::Array(items) => items.iter().map(|v| hidden_value(search, v)).collect(),
        Value::Object(fields) => hidden_map(search, fields),
        other => other.clone(),
    }
}

/// `text` with its secrets and keys replaced, then cut. Both are looked for in the text as it was
/// typed, so that hiding one never leaves a part of another.
fn hidden_text(search: Option<&SecretRedactor>, text: &str) -> String {
    let mut places = search.map(|s| s.ranges_str(text)).unwrap_or_default();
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
