//! Episodes (MEI-R11 to MEI-R13, MEI-R16): the person's own message, kept verbatim as a fact of
//! lobe and category `episode`, source `said` (live) or `import` (bench). A child of `store` so it
//! reaches the private event and row writers; the live write and the bench importer share
//! [`Store::write_episode`], so the two shapes cannot drift.

use chrono::{DateTime, Utc};
use rusqlite::{params, OptionalExtension};

use super::{
    fmt_ts, insert_event, insert_fact_rows, record_idem, sha256_hex, EventRow, FactRows, Scope,
    Store, EPISODE, SOURCE_SAID,
};
use crate::error::MemoryError;

/// Live episodes one scope key may hold (MEI-R13). Locked until M10 brings rollover.
pub const EPISODE_CAP: u32 = 20000;
/// An episode in a recall answer is at most this many characters (MEI-R16).
pub const SNIPPET_CHARS: usize = 300;

/// Everything one episode write needs.
pub(super) struct EpisodeIn<'a> {
    pub tenant: &'a str,
    pub scope: &'a Scope,
    pub text: &'a str,
    pub source: &'a str,
    /// `said_at`, as the store writes times.
    pub valid_from: String,
    pub run_id: Option<&'a str>,
    pub thread_id: Option<&'a str>,
    pub idem_key: Option<&'a str>,
}

/// The FTS5 query of `search`: every word quoted, OR-joined.
fn fts_words(query: &str) -> Option<String> {
    let words: Vec<String> = query
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(|w| format!("\"{w}\""))
        .collect();
    (!words.is_empty()).then(|| words.join(" OR "))
}

/// At most [`SNIPPET_CHARS`] characters, with `…` where text was cut.
fn cut(text: &str) -> String {
    if text.chars().count() <= SNIPPET_CHARS {
        return text.to_string();
    }
    let mut out: String = text.chars().take(SNIPPET_CHARS - 1).collect();
    out.push('…');
    out
}

impl Store {
    /// Keep one live episode in a personal scope: in one transaction an `added` event (no text),
    /// the text row, the fact row (not pinned) and its FTS row, plus the idempotency row
    /// `Ingested f_<id>` when a key is given. `said_at` is the fact's valid-from; recorded is now.
    /// Caps, secrets and the gate are the caller's checks. Returns the fact id. Nothing here logs
    /// the text.
    #[allow(clippy::too_many_arguments)]
    pub fn insert_episode(
        &self,
        tenant: &str,
        scope: &Scope,
        text: &str,
        said_at: DateTime<Utc>,
        run_id: Option<&str>,
        thread_id: Option<&str>,
        idem_key: Option<&str>,
    ) -> Result<String, MemoryError> {
        self.write_episode(&EpisodeIn {
            tenant,
            scope,
            text,
            source: SOURCE_SAID,
            valid_from: fmt_ts(said_at),
            run_id,
            thread_id,
            idem_key,
        })
    }

    pub(super) fn write_episode(&self, ep: &EpisodeIn<'_>) -> Result<String, MemoryError> {
        let Scope::Personal { user_id, agent_urn } = ep.scope else {
            return Err(MemoryError::Internal(
                "an episode is always personal".into(),
            ));
        };
        let now = self.clock.now();
        let recorded = fmt_ts(now);
        let fact_id = format!("f_{}", self.next_ulid(now)?);
        let added_id = self.next_ulid(now)?;
        let scope_key = ep.scope.key();
        let detail = serde_json::json!({
            "scope": ep.scope.kind(),
            "user_id": user_id,
            "agent_urn": agent_urn,
            "space_id": serde_json::Value::Null,
            "category": EPISODE,
            "lobe": EPISODE,
            "source": ep.source,
            "run_id": ep.run_id,
            "thread_id": ep.thread_id,
        })
        .to_string();
        let sha = sha256_hex(ep.text);
        self.with_conn(ep.tenant, |conn| {
            let tx = conn.transaction()?;
            insert_event(
                &tx,
                &EventRow {
                    id: &added_id,
                    tenant: ep.tenant,
                    scope_key: &scope_key,
                    kind: "added",
                    fact_id: &fact_id,
                    text_sha256: Some(&sha),
                    why: None,
                    detail: Some(&detail),
                    valid_from: &ep.valid_from,
                    recorded: &recorded,
                },
            )?;
            #[cfg(test)]
            if self
                .fail_after_event
                .load(std::sync::atomic::Ordering::SeqCst)
            {
                return Err(MemoryError::Internal("injected failure".into()));
            }
            insert_fact_rows(
                &tx,
                &FactRows {
                    tenant: ep.tenant,
                    fact_id: &fact_id,
                    scope_key: &scope_key,
                    scope_kind: ep.scope.kind(),
                    user_id: Some(user_id),
                    agent_urn: Some(agent_urn),
                    space_id: None,
                    text: ep.text,
                    category: EPISODE,
                    lobe: EPISODE,
                    pinned: false,
                    source: ep.source,
                    run_id: ep.run_id,
                    thread_id: ep.thread_id,
                    valid_from: &ep.valid_from,
                    recorded: &recorded,
                },
            )?;
            if let Some(key) = ep.idem_key {
                record_idem(
                    &tx,
                    &scope_key,
                    key,
                    &format!("Ingested {fact_id}"),
                    &added_id,
                    &recorded,
                )?;
            }
            tx.commit()?;
            Ok(())
        })?;
        // Ids only: never the text, never the time with it.
        tracing::info!(tenant = ep.tenant, fact_id = %fact_id, "memory event appended: added");
        Ok(fact_id)
    }

    /// Live episodes in the scope key (MEI-R13).
    pub fn count_live_episodes(&self, tenant: &str, scope: &Scope) -> Result<u32, MemoryError> {
        self.with_conn(tenant, |conn| {
            Ok(conn.query_row(
                "SELECT COUNT(*) FROM facts WHERE scope_key = ?1 AND lobe = 'episode' \
                 AND retired_at IS NULL",
                [scope.key()],
                |r| r.get(0),
            )?)
        })
    }

    /// The part of an episode that matched `query`: the FTS5 `snippet` of its words, cut to
    /// [`SNIPPET_CHARS`] characters (MEI-R16). Falls back to the start of the text when the
    /// query matches nothing in it. The query is never logged.
    pub fn episode_snippet(
        &self,
        tenant: &str,
        fact_id: &str,
        query: &str,
    ) -> Result<String, MemoryError> {
        self.with_conn(tenant, |conn| {
            if let Some(fts) = fts_words(query) {
                let snip: Option<String> = conn
                    .query_row(
                        "SELECT snippet(facts_fts, 0, '', '', '…', 40) FROM facts_fts \
                         WHERE facts_fts MATCH ?1 AND fact_id = ?2",
                        params![fts, fact_id],
                        |r| r.get(0),
                    )
                    .optional()?;
                if let Some(s) = snip {
                    return Ok(cut(&s));
                }
            }
            let text: Option<String> = conn
                .query_row("SELECT text FROM facts WHERE id = ?1", [fact_id], |r| {
                    r.get(0)
                })
                .optional()?;
            Ok(cut(&text.unwrap_or_default()))
        })
    }
}
