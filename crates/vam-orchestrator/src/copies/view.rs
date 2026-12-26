//! What `GET /v1/node/copies` says (DS-R601, R625).

use std::collections::BTreeSet;
use std::time::Duration;

use serde_json::{json, Value};
use vam_storage::history_file::copy::{Due, SummedVersion};
use vam_storage::Drive9Layout;

use super::facts::{digest, of_app, only_this_app};
use super::records::{CopyRow, SetRow, SetState};
use super::sending::due_since;
use super::storage::join;
use super::{rfc3339, Code};
use crate::data_sets::histories;
use crate::error::OrchestratorError;
use crate::node_copies::FORGOTTEN;
use crate::workflow::SqliteWorkflowStore;

/// How long the answer waits for a history that is in use. One that is counts as waiting.
const WAIT: Duration = Duration::from_millis(500);
const MOST_PROBLEMS: usize = 20;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Numbers {
    pub copied: usize,
    pub waiting: usize,
    pub deletions: usize,
    /// The list of people and apps isn't up to date on the storage.
    pub list_waits: bool,
}

impl Numbers {
    pub fn nothing_waits(self) -> bool {
        self.waiting == 0 && self.deletions == 0 && !self.list_waits
    }
}

fn kept(layout: &Drive9Layout, page: &str) -> Option<Vec<SummedVersion>> {
    let mut history = histories(layout).open(page, WAIT).ok()?;
    history.sums().ok()
}

/// Counts what is there and what isn't, against the data as it is now and not as the last round
/// saw it.
pub(crate) fn numbers(
    store: &SqliteWorkflowStore,
    layout: &Drive9Layout,
) -> Result<Numbers, OrchestratorError> {
    let sets = store.copy_sets()?;
    let today = sets.iter().find(|set| set.state == SetState::Current);
    let rows = match today {
        Some(set) => store.copies_of_set(&set.name)?,
        None => Vec::new(),
    };
    let apps: BTreeSet<String> = {
        let conn = store.pages_conn()?;
        let mut stmt = conn
            .prepare("SELECT d.page_id FROM data_sets d JOIN pages p ON p.page_id = d.page_id")?;
        let pages = stmt.query_map([], |r| r.get(0))?;
        pages.collect::<rusqlite::Result<_>>()?
    };
    let mut numbers = Numbers::default();
    for row in &rows {
        let there = row.confirmed.is_some() && !row.app_deleted();
        numbers.copied += usize::from(there);
    }
    for page in &apps {
        let row = rows.iter().find(|row| row.page_id == *page);
        let up_to_date = match row {
            Some(row) => is_up_to_date(store, layout, row)?,
            None => false,
        };
        numbers.waiting += usize::from(!up_to_date);
    }
    // Apps whose rows VAM lost: nobody deleted them, so they are no deletions.
    let lost = rows.iter().filter(|row| {
        row.folder.is_some() && row.removal.is_none() && !apps.contains(&row.page_id)
    });
    numbers.waiting += lost.count();
    numbers.deletions = deletions(store, &sets)?;
    numbers.list_waits = match today {
        Some(set) => !store.set_list_is_current(set)?,
        None => true,
    };
    Ok(numbers)
}

fn is_up_to_date(
    store: &SqliteWorkflowStore,
    layout: &Drive9Layout,
    row: &CopyRow,
) -> Result<bool, OrchestratorError> {
    let Some(confirmed) = &row.confirmed else {
        return Ok(false);
    };
    // An old file that can't be deleted keeps nothing new out of the copy.
    let problem = row.problem.filter(|code| *code != Code::CantDelete);
    if problem.is_some() || row.removal.is_some() || confirmed.broken {
        return Ok(false);
    }
    let Some(facts) = of_app(store, &row.page_id).or_else(only_this_app)? else {
        return Ok(false);
    };
    if confirmed.facts != digest(&facts)? || confirmed.page_version != facts.page.version {
        return Ok(false);
    }
    let due = kept(layout, &row.page_id).map(|kept| due_since(confirmed, &kept, row.last_full_at));
    Ok(due == Some(Due::Nothing))
}

/// The apps that a person deleted, or emptied, and that are still in a set VAM works on.
fn deletions(store: &SqliteWorkflowStore, sets: &[SetRow]) -> Result<usize, OrchestratorError> {
    let begun = store.deletes_begun()?;
    let mut pages: BTreeSet<String> = BTreeSet::new();
    for set in sets.iter().filter(|set| set.state != SetState::Left) {
        for row in store.copies_of_set(&set.name)? {
            let asked = row.removal.is_some() || begun.contains(&row.page_id);
            let still = asked && row.may_be_there() && !row.files_gone;
            if still || row.leaving && !row.files_gone {
                pages.insert(row.page_id);
            }
        }
    }
    Ok(pages.len())
}

/// The answer of the route. `operator` decides which fields it has.
pub(crate) fn view(
    store: &SqliteWorkflowStore,
    layout: &Drive9Layout,
    operator: bool,
) -> Result<Value, OrchestratorError> {
    let Some(status) = store.copies_status()? else {
        let mut body = json!({
            "enabled": false, "state": "off", "stateSince": null, "lastCopyAt": null,
            "appsCopied": 0, "appsWaiting": 0, "deletionsWaiting": 0, "lastError": null,
            "problems": [], "storageKeepsOldFiles": false, "updatedAt": null,
        });
        if operator {
            body["storage"] = Value::Null;
            body["key"] = Value::Null;
            body["olderCopies"] = json!([]);
        }
        return Ok(body);
    };
    let sets = store.copy_sets()?;
    let numbers = match status.set_name {
        Some(_) => numbers(store, layout)?,
        None => Numbers::default(),
    };
    let error = status.last_error.as_ref().map(|e| {
        let mut error = json!({ "code": e.code, "at": rfc3339(e.at) });
        if operator {
            error["storageCode"] = json!(e.storage_code);
        }
        error
    });
    let mut body = json!({
        "enabled": status.settings.enabled,
        "state": status.state,
        "stateSince": rfc3339(status.state_since),
        "lastCopyAt": status.last_copy_at.map(rfc3339),
        "appsCopied": numbers.copied,
        "appsWaiting": numbers.waiting,
        "deletionsWaiting": numbers.deletions,
        "lastError": error,
        "problems": problems(store, layout, &sets)?,
        "storageKeepsOldFiles": status.keeps_old_files,
        "updatedAt": rfc3339(status.updated_at * 1000),
    });
    if operator {
        body["storage"] = json!(status.settings.storage);
        body["key"] = match &status.settings.recipient {
            Some(recipient) => json!({ "recipient": recipient }),
            None => Value::Null,
        };
        body["olderCopies"] = older(store, &sets, &status.unknown_sets)?;
    }
    Ok(body)
}

fn problems(
    store: &SqliteWorkflowStore,
    layout: &Drive9Layout,
    sets: &[SetRow],
) -> Result<Vec<Value>, OrchestratorError> {
    let mut problems = Vec::new();
    let mut named: BTreeSet<String> = BTreeSet::new();
    let mut live: Vec<&SetRow> = sets
        .iter()
        .filter(|set| set.state != SetState::Left)
        .collect();
    live.sort_by_key(|set| set.state != SetState::Current);
    let mut nobodys: Vec<Code> = Vec::new();
    for set in &live {
        let unknown = store.copies_line.looked(&set.name) == Some(super::line::Looked::Unknown);
        nobodys.extend(set.problem);
        // A folder that didn't come back is unknown for a good reason (DS-R725).
        let unknown = unknown && !set.is_restored();
        nobodys.extend(unknown.then_some(Code::RecordsMissing));
    }
    for (at, code) in nobodys.iter().enumerate() {
        if !nobodys[..at].contains(code) {
            let code = code.as_str();
            problems.push(json!({ "pageId": null, "code": code, "versionsNotCopied": null }));
        }
    }
    for page in newer_in_old_copy(store)? {
        if problems.len() == MOST_PROBLEMS {
            return Ok(problems);
        }
        named.extend(page.clone());
        let code = Code::NewerInOldCopy.as_str();
        problems.push(json!({ "pageId": page, "code": code, "versionsNotCopied": null }));
    }
    for set in live {
        for row in store.copies_of_set(&set.name)? {
            let Some(code) = row.problem else { continue };
            if problems.len() == MOST_PROBLEMS {
                return Ok(problems);
            }
            if !named.insert(row.page_id.clone()) {
                continue;
            }
            let to = row.confirmed.as_ref().map_or(0, |w| w.to);
            let behind = kept(layout, &row.page_id)
                .map(|kept| kept.iter().filter(|v| v.version.number > to).count());
            problems.push(json!({
                "pageId": row.page_id, "code": code.as_str(), "versionsNotCopied": behind,
            }));
        }
    }
    Ok(problems)
}

/// Where the copy this machine was restored from differs: newer data, or an app that is no longer
/// there. `None`: an app that nobody knows here.
fn newer_in_old_copy(
    store: &SqliteWorkflowStore,
) -> Result<Vec<Option<String>>, OrchestratorError> {
    let conn = store.pages_conn()?;
    let Some(found) = super::restored::newer_in(&conn)? else {
        return Ok(Vec::new());
    };
    let unknown = (!found.new_folders.is_empty()).then_some(None);
    Ok(unknown
        .into_iter()
        .chain(found.changed.into_iter().map(Some))
        .chain(found.gone.into_iter().map(Some))
        .chain(found.deleted.into_iter().map(Some))
        .collect())
}

/// Every set that isn't today's, and where it lies.
fn older(
    store: &SqliteWorkflowStore,
    sets: &[SetRow],
    unknown: &[String],
) -> Result<Value, OrchestratorError> {
    let mut older = Vec::new();
    for set in sets.iter().filter(|set| set.state != SetState::Current) {
        let why = set.why.as_deref().unwrap_or("unknown");
        // One whose list is deleted is gone. Its row waits a day for late requests.
        let gone = set.state == SetState::Replaced
            && set.confirmed.is_none()
            && set.intended.is_empty()
            && set.state_at > set.created_at
            && store
                .copies_of_set(&set.name)?
                .iter()
                .all(|row| row.files_gone || !row.may_be_there());
        if why == FORGOTTEN || gone {
            continue;
        }
        let rows = store.copies_of_set(&set.name)?;
        let deleted = rows.iter().filter(|row| {
            !row.files_gone && (row.leaving || row.removal.is_some() && row.may_be_there())
        });
        older.push(json!({
            "endpoint": set.place.endpoint, "bucket": set.place.bucket, "path": set.path(),
            "why": why, "since": rfc3339(set.state_at), "deletedInside": deleted.count(),
        }));
    }
    if let Some(today) = sets.iter().find(|set| set.state == SetState::Current) {
        for name in unknown {
            older.push(json!({
                "endpoint": today.place.endpoint, "bucket": today.place.bucket,
                "path": join(&today.place.folder, name), "why": "unknown", "since": null,
                "deletedInside": 0,
            }));
        }
    }
    Ok(json!(older))
}
