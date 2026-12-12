//! The work ledger (ledger views LV1, `design/ledger-views.md`): one run's records read as one
//! typed, time-ordered list of items that point at their source rows.
//!
//! The ledger is a view, not a store: it is built on demand from tables vamd already keeps and
//! writes nothing (LV-R5). Items carry ids, states, fixed non-text facts and digests, never free
//! text (LV-R3), so erase paths that remove a source row also remove its item (LV-R9) and no copy
//! of a person's or the model's words can outlive them. This is harness decision 9: the ledger is
//! host truth about work; memory text never enters it.
//!
//! Not to be confused with the audit hash chain the evidence pack also carries
//! (`vam_telemetry::verify_ledger_chain`): this one is exported as `ledger.json`.

use std::collections::BTreeMap;

use rusqlite::{Connection, OptionalExtension};
use serde::Serialize;
use serde_json::{json, Value};

use crate::error::OrchestratorError;
use crate::workflow::SqliteWorkflowStore;

/// The ledger document's format version.
pub const VERSION: u32 = 1;
/// The most items one ledger holds; past it the ledger is marked partial (LV-R8).
pub const MAX_ITEMS: usize = 10_000;

/// Where an item's row lives.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ItemRef {
    pub table: &'static str,
    pub key: String,
}

/// One ledger item (LV-R2).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    pub kind: &'static str,
    #[serde(rename = "ref")]
    pub reference: ItemRef,
    /// Unix milliseconds.
    pub at: i64,
    pub state: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub step_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub digest: Option<String>,
    /// Fixed, non-text facts for the kind (design section 4).
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub facts: BTreeMap<&'static str, Value>,
}

/// One run's work ledger (LV-R6).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Ledger {
    pub version: u32,
    pub run_id: String,
    pub items: Vec<Item>,
    pub partial: bool,
    pub digest: String,
}

impl Ledger {
    pub fn to_json(&self) -> Result<String, OrchestratorError> {
        serde_json::to_string(self)
            .map_err(|e| OrchestratorError::Core(format!("failed to serialize ledger.json: {e}")))
    }
}

impl SqliteWorkflowStore {
    /// Builds the run's work ledger from the rows as they are now. Reads only.
    pub fn work_ledger(&self, run_id: &str) -> Result<Ledger, OrchestratorError> {
        let connection = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        Ok(build(&connection, run_id))
    }
}

/// Seconds or milliseconds to milliseconds: host tables differ in their unit.
fn millis(at: i64) -> i64 {
    if at.abs() < 100_000_000_000 {
        at.saturating_mul(1000)
    } else {
        at
    }
}

fn sha256(text: &str) -> String {
    vam_telemetry::sha256_hex(text.as_bytes())
}

/// A source's items and whether any of its rows could not be read.
type Found = (Vec<Item>, bool);
type Source = fn(&Connection, &str) -> rusqlite::Result<Found>;

/// Keeps the rows that read; an unreadable row is left out and marks the ledger partial (LV-R8).
fn keep<I: Iterator<Item = rusqlite::Result<Item>>>(rows: I) -> Found {
    let mut skipped = false;
    let items = rows
        .filter_map(|row| match row {
            Ok(item) => Some(item),
            Err(error) => {
                tracing::debug!(%error, "work ledger row unreadable; left out");
                skipped = true;
                None
            }
        })
        .collect();
    (items, skipped)
}

/// A plan step id is chosen by the model (`todo_write`). A short plain id travels as it is;
/// anything else travels as a digest, so no model text reaches the ledger (LV-R3).
pub(crate) fn plain_id(id: &str) -> String {
    let plain = !id.is_empty()
        && id.len() <= 32
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.');
    if plain {
        id.to_string()
    } else {
        format!("sha256:{}", &sha256(id)[..16])
    }
}

/// The kind of a plan step's assignee (`self`, `background`, `agent`, `person`, ...): the name
/// or person id after the colon is left out (LV-R3).
fn assignee_kind(assignee: &str) -> String {
    let kind = assignee.split(':').next().unwrap_or_default();
    if !kind.is_empty() && kind.len() <= 16 && kind.bytes().all(|b| b.is_ascii_lowercase()) {
        kind.to_string()
    } else {
        "other".to_string()
    }
}

/// The judge verdicts the receipt may carry; anything else reads as `other`.
const VERDICTS: &[&str] = &["pass", "fail_then_pass", "fail", "error"];

const SOURCES: &[Source] = &[
    routes, steps, decisions, denials, effects, gaps, background, suspend, receipts,
];

/// Builds the ledger over an open connection (LV-R1, LV-R4, LV-R8).
pub fn build(connection: &Connection, run_id: &str) -> Ledger {
    let mut items = Vec::new();
    let mut partial = false;
    for source in SOURCES {
        match source(connection, run_id) {
            Ok((mut found, skipped)) => {
                items.append(&mut found);
                partial |= skipped;
            }
            Err(error) => {
                tracing::debug!(%error, run_id, "work ledger source unreadable; ledger is partial");
                partial = true;
            }
        }
    }
    items.sort_by(|a, b| (a.at, a.kind, &a.reference.key).cmp(&(b.at, b.kind, &b.reference.key)));
    if items.len() > MAX_ITEMS {
        items.truncate(MAX_ITEMS);
        partial = true;
    }
    let digest = sha256(&serde_json::to_string(&items).unwrap_or_default());
    Ledger {
        version: VERSION,
        run_id: run_id.to_string(),
        items,
        partial,
        digest,
    }
}

fn facts<const N: usize>(pairs: [(&'static str, Value); N]) -> BTreeMap<&'static str, Value> {
    pairs.into_iter().filter(|(_, v)| !v.is_null()).collect()
}

fn routes(c: &Connection, run_id: &str) -> rusqlite::Result<Found> {
    let mut s =
        c.prepare("SELECT seq, route, prior_calls, picked_at FROM run_routes WHERE run_id = ?1")?;
    let rows = s.query_map([run_id], |r| {
        let route: String = r.get(1)?;
        Ok(Item {
            kind: "route",
            reference: ItemRef {
                table: "run_routes",
                key: format!("{run_id}:{}", r.get::<_, i64>(0)?),
            },
            at: millis(r.get(3)?),
            state: "picked".into(),
            step_id: None,
            digest: None,
            facts: facts([
                ("route", json!(route)),
                ("priorCalls", json!(r.get::<_, i64>(2)?)),
            ]),
        })
    })?;
    Ok(keep(rows))
}

fn steps(c: &Connection, run_id: &str) -> rusqlite::Result<Found> {
    let mut s = c.prepare(
        "SELECT space_id, thread_id, step_id, position, content, state, assignee, link_kind,
                link_id, version, updated_at
         FROM run_plans WHERE run_id = ?1",
    )?;
    let rows = s.query_map([run_id], |r| {
        let step_id = plain_id(&r.get::<_, String>(2)?);
        let content: String = r.get(4)?;
        Ok(Item {
            kind: "step",
            reference: ItemRef {
                table: "run_plans",
                key: format!(
                    "{}:{}:{step_id}",
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?
                ),
            },
            at: millis(r.get(10)?),
            state: r.get(5)?,
            step_id: Some(step_id),
            // The step's own words stay in its row; only their digest travels (LV-R3).
            digest: Some(sha256(&content)),
            facts: facts([
                ("position", json!(r.get::<_, i64>(3)?)),
                (
                    "assigneeKind",
                    json!(assignee_kind(&r.get::<_, String>(6)?)),
                ),
                ("linkKind", json!(r.get::<_, Option<String>>(7)?)),
                ("linkId", json!(r.get::<_, Option<String>>(8)?)),
                ("version", json!(r.get::<_, i64>(9)?)),
            ]),
        })
    })?;
    Ok(keep(rows))
}

fn decisions(c: &Connection, run_id: &str) -> rusqlite::Result<Found> {
    let mut s = c.prepare(
        "SELECT seq, decided_at, tool_name, side_effect, disposition, deciding_scope, args_digest,
                approval_request_id, via_grant
         FROM run_decisions WHERE run_id = ?1",
    )?;
    let rows = s.query_map([run_id], |r| {
        Ok(Item {
            kind: "decision",
            reference: ItemRef {
                table: "run_decisions",
                key: format!("{run_id}:{}", r.get::<_, i64>(0)?),
            },
            at: millis(r.get(1)?),
            state: r.get(4)?,
            step_id: None,
            digest: Some(r.get(6)?),
            facts: facts([
                ("toolName", json!(r.get::<_, String>(2)?)),
                ("sideEffect", json!(r.get::<_, i64>(3)? != 0)),
                ("decidingScope", json!(r.get::<_, String>(5)?)),
                ("approvalRequestId", json!(r.get::<_, Option<String>>(7)?)),
                ("viaGrant", json!(r.get::<_, i64>(8)? != 0)),
            ]),
        })
    })?;
    Ok(keep(rows))
}

fn denials(c: &Connection, run_id: &str) -> rusqlite::Result<Found> {
    let mut s = c.prepare("SELECT id, reason, created_at FROM denials WHERE run_id = ?1")?;
    let rows = s.query_map([run_id], |r| {
        Ok(Item {
            kind: "denial",
            reference: ItemRef {
                table: "denials",
                key: r.get(0)?,
            },
            at: millis(r.get(2)?),
            state: "denied".into(),
            step_id: None,
            digest: None,
            facts: facts([("reason", json!(r.get::<_, String>(1)?))]),
        })
    })?;
    Ok(keep(rows))
}

fn effects(c: &Connection, run_id: &str) -> rusqlite::Result<Found> {
    let mut s = c.prepare(
        "SELECT call_id, tool, class, state, attempts, result_digest, updated_at
         FROM effect_journal WHERE run_id = ?1",
    )?;
    let rows = s.query_map([run_id], |r| {
        Ok(Item {
            kind: "effect",
            reference: ItemRef {
                table: "effect_journal",
                // The call id is chosen by the model: plain ids only, else a digest (LV-R3).
                key: format!("{run_id}:{}", plain_id(&r.get::<_, String>(0)?)),
            },
            at: millis(r.get(6)?),
            state: r.get(3)?,
            step_id: None,
            digest: r.get(5)?,
            facts: facts([
                ("tool", json!(r.get::<_, String>(1)?)),
                ("class", json!(r.get::<_, String>(2)?)),
                ("attempts", json!(r.get::<_, i64>(4)?)),
            ]),
        })
    })?;
    Ok(keep(rows))
}

fn gaps(c: &Connection, run_id: &str) -> rusqlite::Result<Found> {
    // The query lives in `gap_notes`, the one reader of that table (GN-R52).
    let rows = crate::gap_notes::ledger_rows(c, run_id)?;
    Ok(keep(rows.into_iter().map(|row| {
        row.map(|(id, kind, reason, hits, created_at)| Item {
            kind: "gap",
            reference: ItemRef {
                table: "gap_notes",
                key: id,
            },
            at: millis(created_at),
            state: "noted".into(),
            step_id: None,
            digest: None,
            facts: facts([
                ("kind", json!(kind)),
                ("reason", json!(reason)),
                ("hits", json!(hits)),
            ]),
        })
    })))
}

fn background(c: &Connection, run_id: &str) -> rusqlite::Result<Found> {
    let mut s = c.prepare(
        "SELECT job_id, state, plan_step, created_at FROM background_jobs WHERE parent_run_id = ?1",
    )?;
    let rows = s.query_map([run_id], |r| {
        Ok(Item {
            kind: "background",
            reference: ItemRef {
                table: "background_jobs",
                key: r.get(0)?,
            },
            at: millis(r.get(3)?),
            state: r.get(1)?,
            step_id: r.get::<_, Option<String>>(2)?.as_deref().map(plain_id),
            digest: None,
            facts: BTreeMap::new(),
        })
    })?;
    Ok(keep(rows))
}

fn suspend(c: &Connection, run_id: &str) -> rusqlite::Result<Found> {
    let mut s =
        c.prepare("SELECT state, vm_size, created_at FROM run_suspend WHERE run_id = ?1")?;
    let rows = s.query_map([run_id], |r| {
        Ok(Item {
            kind: "suspend",
            reference: ItemRef {
                table: "run_suspend",
                key: run_id.to_string(),
            },
            at: millis(r.get(2)?),
            state: r.get(0)?,
            step_id: None,
            digest: None,
            facts: facts([("vmSize", json!(r.get::<_, String>(1)?))]),
        })
    })?;
    Ok(keep(rows))
}

/// The newest receipt generation gives a `receipt` item and, when it holds a `review` object
/// with a judge or advisor call, a `review` item. No receipt, no items.
fn receipts(c: &Connection, run_id: &str) -> rusqlite::Result<Found> {
    let row = c
        .query_row(
            "SELECT generation, document, digest, created_at FROM run_receipts
             WHERE run_id = ?1 ORDER BY generation DESC LIMIT 1",
            [run_id],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?,
                ))
            },
        )
        .optional()?;
    let Some((generation, document, digest, created_at)) = row else {
        return Ok((Vec::new(), false));
    };
    let key = format!("{run_id}:{generation}");
    let at = millis(created_at);
    let mut items = vec![Item {
        kind: "receipt",
        reference: ItemRef {
            table: "run_receipts",
            key: key.clone(),
        },
        at,
        state: "issued".into(),
        step_id: None,
        digest: Some(digest),
        facts: facts([("generation", json!(generation))]),
    }];
    // An unreadable stored document keeps the receipt item and marks the ledger partial (LV-R8).
    let Ok(parsed) = serde_json::from_str::<Value>(&document) else {
        return Ok((items, true));
    };
    let review = parsed.pointer("/receipt/review").cloned();
    if let Some(review) = review {
        let judge_calls = review.get("judgeCalls").and_then(Value::as_i64);
        let advisor_calls = review.get("advisorCalls").and_then(Value::as_i64);
        if judge_calls.is_some() || advisor_calls.is_some() {
            let verdict = review
                .get("judgeVerdict")
                .and_then(Value::as_str)
                .map(|v| if VERDICTS.contains(&v) { v } else { "other" })
                .unwrap_or("none");
            items.push(Item {
                kind: "review",
                reference: ItemRef {
                    table: "run_receipts",
                    key,
                },
                at,
                state: verdict.to_string(),
                step_id: None,
                digest: None,
                facts: facts([
                    ("judgeCalls", json!(judge_calls)),
                    ("advisorCalls", json!(advisor_calls)),
                ]),
            });
        }
    }
    Ok((items, false))
}

#[cfg(test)]
mod tests;
