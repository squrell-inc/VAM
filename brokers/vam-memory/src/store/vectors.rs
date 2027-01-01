//! Vectors in the tenant's own file (MEB-R10, MEB-R11, MEB-R13): one little-endian `f32` BLOB per
//! (fact, model record) in `fact_vectors`, searched by the [`VectorIndex`] trait. The first
//! implementation is brute-force cosine in Rust over the scope key's rows only; `sqlite-vec` is a
//! later implementation of the same trait (spec change row on MEB-R10).
//!
//! Every read filters by the scope key, the record id and the dimensions in the WHERE clause,
//! before any scoring, so a vector of another person, agent, Space or model is never a candidate.
//! Removing a fact deletes its vectors in the same transaction ([`super::removal`]).

use std::collections::HashMap;

use chrono::Duration;
use rusqlite::params;

use super::{fmt_ts, Fact, Store, FACT_COLS};
use crate::error::MemoryError;
use crate::similar::Candidate;

/// One stored vector with what it was made from.
#[derive(Debug, Clone, PartialEq)]
pub struct VectorRow {
    pub fact_id: String,
    pub scope_key: String,
    pub record_id: String,
    pub dims: usize,
    /// SHA-256 (hex) of the text that was embedded.
    pub text_sha256: String,
    /// When it was stored, as the store writes times.
    pub at: String,
    pub vector: Vec<f32>,
}

/// A live text with no vector for the configured record (MEB-R9).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingText {
    pub fact_id: String,
    pub text: String,
}

/// A fact that `suggest` may show, with its vector of the asked record if it has one.
pub struct Suggestable {
    pub id: String,
    /// `personal` or `about_you`.
    pub scope: String,
    pub text: String,
    /// The day it holds from, as `recall` answers it.
    pub date: String,
    pub vector: Option<Vec<f32>>,
}

/// The stored vector, if it has the right length and was made from `text`.
fn vector_of(
    text: &str,
    blob: Option<Vec<u8>>,
    text_sha256: Option<String>,
    dims: usize,
) -> Option<Vec<f32>> {
    let of_text = text_sha256 == Some(super::sha256_hex(text));
    blob.filter(|b| of_text && b.len() == dims * 4).map(|b| {
        let float = |c: &[u8]| f32::from_le_bytes([c[0], c[1], c[2], c[3]]);
        b.chunks(4).map(float).collect()
    })
}

/// Where vectors are kept and searched.
pub trait VectorIndex {
    /// Store the rows, replacing a fact's row for the same record id.
    fn upsert(&self, tenant: &str, rows: &[VectorRow]) -> Result<(), MemoryError>;
    /// Delete every vector of a fact (of every record).
    fn delete_fact(&self, tenant: &str, fact_id: &str) -> Result<(), MemoryError>;
    /// The `k` live facts of `scope_key` nearest to `query` by cosine, among rows of `record_id`
    /// and `dims` only, kept at `min` or more, best first (ties: newest fact first).
    #[allow(clippy::too_many_arguments)]
    fn nearest(
        &self,
        tenant: &str,
        scope_key: &str,
        record_id: &str,
        dims: usize,
        query: &[f32],
        k: usize,
        min: f32,
    ) -> Result<Vec<(String, f32)>, MemoryError>;
}

pub(super) fn encode(v: &[f32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_le_bytes()).collect()
}

/// The cosine of two vectors read from a BLOB and a slice; `None` when the BLOB is not `dims`
/// floats or a vector has no length.
fn cosine(blob: &[u8], query: &[f32], query_norm: f32) -> Option<f32> {
    if blob.len() != query.len() * 4 {
        return None;
    }
    let (mut dot, mut sq) = (0f32, 0f32);
    for (chunk, q) in blob.chunks_exact(4).zip(query) {
        let x = f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        dot += x * q;
        sq += x * x;
    }
    let denom = sq.sqrt() * query_norm;
    (denom > 0.0 && denom.is_finite()).then(|| dot / denom)
}

impl VectorIndex for Store {
    fn upsert(&self, tenant: &str, rows: &[VectorRow]) -> Result<(), MemoryError> {
        if rows.is_empty() {
            return Ok(());
        }
        self.with_conn(tenant, |conn| {
            let tx = conn.transaction()?;
            for r in rows {
                tx.execute(
                    "INSERT OR REPLACE INTO fact_vectors \
                     (fact_id, scope_key, record_id, dims, text_sha256, at, vector) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![
                        r.fact_id,
                        r.scope_key,
                        r.record_id,
                        r.dims as i64,
                        r.text_sha256,
                        r.at,
                        encode(&r.vector)
                    ],
                )?;
            }
            tx.commit()?;
            Ok(())
        })
    }

    fn delete_fact(&self, tenant: &str, fact_id: &str) -> Result<(), MemoryError> {
        self.with_conn(tenant, |conn| {
            conn.execute("DELETE FROM fact_vectors WHERE fact_id = ?1", [fact_id])?;
            Ok(())
        })
    }

    fn nearest(
        &self,
        tenant: &str,
        scope_key: &str,
        record_id: &str,
        dims: usize,
        query: &[f32],
        k: usize,
        min: f32,
    ) -> Result<Vec<(String, f32)>, MemoryError> {
        let keys = [scope_key, scope_key];
        self.nearest_in(tenant, keys, record_id, dims, query, k, min)
    }
}

impl Store {
    /// [`VectorIndex::nearest`] over two scope keys as one list: a person's two lists (ME-R310),
    /// or one key twice.
    #[allow(clippy::too_many_arguments)]
    pub fn nearest_in(
        &self,
        tenant: &str,
        keys: [&str; 2],
        record_id: &str,
        dims: usize,
        query: &[f32],
        k: usize,
        min: f32,
    ) -> Result<Vec<(String, f32)>, MemoryError> {
        let query_norm = query.iter().map(|x| x * x).sum::<f32>().sqrt();
        if query.len() != dims || query_norm == 0.0 || !query_norm.is_finite() {
            return Ok(vec![]);
        }
        self.with_conn(tenant, |conn| {
            // The scope keys, the record and the dimensions are in the WHERE: only these rows are
            // ever read, never scored and dropped afterwards (MEB-R13).
            let mut st = conn.prepare(
                "SELECT v.fact_id, v.vector FROM fact_vectors v \
                 JOIN facts f ON f.id = v.fact_id \
                 WHERE v.scope_key IN (?1, ?4) AND v.record_id = ?2 AND v.dims = ?3 \
                 AND f.scope_key = v.scope_key AND f.retired_at IS NULL",
            )?;
            let mut rows = st.query(params![keys[0], record_id, dims as i64, keys[1]])?;
            let mut scored: Vec<(String, f32)> = Vec::new();
            while let Some(r) = rows.next()? {
                let id: String = r.get(0)?;
                let blob: Vec<u8> = r.get(1)?;
                if let Some(score) = cosine(&blob, query, query_norm) {
                    if score >= min {
                        scored.push((id, score));
                    }
                }
            }
            scored.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| b.0.cmp(&a.0)));
            scored.truncate(k);
            Ok(scored)
        })
    }
}

impl Store {
    /// Live texts of the scope key with no vector of this record and dimensions whose hash matches
    /// the text's, oldest first, at most `limit` (MEB-R9, MEB-R10). The hash a vector must match is
    /// the one the fact's `added` event holds.
    pub fn pending(
        &self,
        tenant: &str,
        scope_key: &str,
        record_id: &str,
        dims: usize,
        limit: usize,
    ) -> Result<Vec<super::vectors::PendingText>, MemoryError> {
        self.with_conn(tenant, |conn| {
            let mut st = conn.prepare(
                "SELECT f.id, f.text FROM facts f \
                 WHERE f.scope_key = ?1 AND f.retired_at IS NULL \
                 AND NOT EXISTS (SELECT 1 FROM fact_vectors v \
                    WHERE v.fact_id = f.id AND v.record_id = ?2 AND v.dims = ?3 \
                    AND v.text_sha256 = (SELECT e.text_sha256 FROM events e \
                        WHERE e.fact_id = f.id AND e.kind = 'added' LIMIT 1)) \
                 ORDER BY f.rowid LIMIT ?4",
            )?;
            let rows = st.query_map(
                params![scope_key, record_id, dims as i64, limit as i64],
                |r| {
                    Ok(PendingText {
                        fact_id: r.get(0)?,
                        text: r.get(1)?,
                    })
                },
            )?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
    }

    /// The live facts, never messages, of `scope` and of `also` (the person's other list,
    /// ME-R303), for the check for similar ones (ME-R102), each with its vector of this record and
    /// dimensions if it has one. No other scope key is read. The caps keep the lists short.
    pub fn facts_to_compare(
        &self,
        tenant: &str,
        scope: &super::Scope,
        also: Option<&super::Scope>,
        model: Option<(&str, usize)>,
    ) -> Result<Vec<Candidate>, MemoryError> {
        let (record_id, dims) = model.unwrap_or_default();
        let key = scope.key();
        let other = also.map_or_else(|| key.clone(), super::Scope::key);
        self.with_conn(tenant, |conn| {
            let mut st = conn.prepare(
                "SELECT f.id, f.text, v.vector, v.text_sha256, f.scope FROM facts f \
                 LEFT JOIN fact_vectors v \
                    ON v.fact_id = f.id AND v.record_id = ?2 AND v.dims = ?3 \
                 WHERE f.scope_key IN (?1, ?4) AND f.lobe != 'episode' AND f.retired_at IS NULL \
                 ORDER BY f.rowid",
            )?;
            let rows = st.query_map(params![key, record_id, dims as i64, other], |r| {
                let text: String = r.get(1)?;
                let blob: Option<Vec<u8>> = r.get(2)?;
                let vector = vector_of(&text, blob, r.get(3)?, dims);
                Ok(Candidate {
                    id: r.get(0)?,
                    scope: r.get(4)?,
                    text,
                    vector,
                })
            })?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
    }

    /// The facts `suggest` may show (ME-R404): live, never messages, not pinned and not past
    /// their retention days, of `scope` and of `also`. Reads only: nothing is removed or marked.
    pub fn facts_to_suggest(
        &self,
        tenant: &str,
        scope: &super::Scope,
        also: Option<&super::Scope>,
        model: Option<(&str, usize)>,
    ) -> Result<Vec<Suggestable>, MemoryError> {
        let (record_id, dims) = model.unwrap_or_default();
        let key = scope.key();
        let other = also.map_or_else(|| key.clone(), super::Scope::key);
        // The mirror of `<` in `remove_unused`.
        let cutoff = fmt_ts(self.clock.now() - Duration::days(self.retention_days));
        self.with_conn(tenant, |conn| {
            let mut st = conn.prepare(
                "SELECT f.id, f.scope, f.text, f.valid_from, v.vector, v.text_sha256 FROM facts f \
                 LEFT JOIN fact_vectors v \
                    ON v.fact_id = f.id AND v.scope_key = f.scope_key \
                    AND v.record_id = ?3 AND v.dims = ?4 \
                 WHERE f.scope_key IN (?1, ?2) AND f.lobe != 'episode' AND f.pinned = 0 \
                 AND f.retired_at IS NULL AND COALESCE(f.last_used, f.recorded) >= ?5 \
                 ORDER BY f.rowid",
            )?;
            let rows = st.query_map(params![key, other, record_id, dims as i64, cutoff], |r| {
                let text: String = r.get(2)?;
                let from: String = r.get(3)?;
                let vector = vector_of(&text, r.get(4)?, r.get(5)?, dims);
                Ok(Suggestable {
                    id: r.get(0)?,
                    scope: r.get(1)?,
                    date: from.get(..10).unwrap_or(&from).to_string(),
                    text,
                    vector,
                })
            })?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
    }

    /// Whether the scope key has a live fact with a vector of this record and dimensions.
    pub fn has_vectors(
        &self,
        tenant: &str,
        scope_key: &str,
        record_id: &str,
        dims: usize,
    ) -> Result<bool, MemoryError> {
        self.with_conn(tenant, |conn| {
            Ok(conn.query_row(
                "SELECT EXISTS (SELECT 1 FROM fact_vectors v JOIN facts f ON f.id = v.fact_id \
                 WHERE v.scope_key = ?1 AND v.record_id = ?2 AND v.dims = ?3 \
                 AND f.scope_key = ?1 AND f.retired_at IS NULL)",
                params![scope_key, record_id, dims as i64],
                |r| r.get::<_, i64>(0),
            )? != 0)
        })
    }

    /// The live facts with these ids in the scope key, by id.
    pub fn live_facts_by_ids(
        &self,
        tenant: &str,
        scope_key: &str,
        ids: &[String],
    ) -> Result<HashMap<String, Fact>, MemoryError> {
        self.with_conn(tenant, |conn| {
            let mut st = conn.prepare(&format!(
                "SELECT {FACT_COLS} FROM facts WHERE id = ?1 AND scope_key = ?2 \
                 AND retired_at IS NULL"
            ))?;
            let mut out = HashMap::new();
            for id in ids {
                let mut rows = st.query_map(params![id, scope_key], super::fact_from_row)?;
                if let Some(f) = rows.next() {
                    let f = f?;
                    out.insert(f.id.clone(), f);
                }
            }
            Ok(out)
        })
    }

    /// The number of vector rows of a fact (tests and diagnostics).
    #[cfg(test)]
    pub(crate) fn vector_count(&self, tenant: &str, fact_id: &str) -> usize {
        self.with_conn(tenant, |conn| {
            Ok(conn.query_row(
                "SELECT COUNT(*) FROM fact_vectors WHERE fact_id = ?1",
                [fact_id],
                |r| r.get::<_, i64>(0),
            )? as usize)
        })
        .unwrap_or(0)
    }
}
