//! Notes the newest version VAM saw of each app, so that a history that was set back is noticed
//! (DS-R632). It never contacts the storage, and runs while copies are off or failing.

use rusqlite::params;
use vam_storage::history_file::copy::SummedVersion;
use vam_storage::Drive9Layout;

use super::records::{copy_in, sets_in, signed, SetState};
use super::sending::went_back;
use super::Code;
use crate::data_sets::{histories, HISTORY_WAIT};
use crate::error::OrchestratorError;
use crate::workflow::SqliteWorkflowStore;

pub(crate) fn note_seen(
    store: &SqliteWorkflowStore,
    layout: &Drive9Layout,
) -> Result<(), OrchestratorError> {
    let (today, apps) = {
        let conn = store.pages_conn()?;
        let sets = sets_in(&conn)?;
        let today = sets.into_iter().find(|set| set.state == SetState::Current);
        let Some(today) = today else {
            return Ok(());
        };
        let mut stmt = conn.prepare(
            "SELECT d.page_id, coalesce(c.removal_no, -1)
             FROM data_sets d JOIN pages p ON p.page_id = d.page_id
             LEFT JOIN data_copies c ON c.page_id = d.page_id AND c.set_name = ?1",
        )?;
        let rows = stmt.query_map([&today.name], |r| Ok((r.get(0)?, r.get(1)?)))?;
        let apps: Vec<(String, i64)> = rows.collect::<rusqlite::Result<_>>()?;
        (today.name, apps)
    };
    for (page, removal_no) in apps {
        let read = histories(layout).open(&page, HISTORY_WAIT);
        // One that can't be read is the sender's to report.
        let Ok(kept) = read.and_then(|mut history| history.sums()) else {
            continue;
        };
        store.note_seen_of(&today, &page, removal_no, &kept)?;
    }
    Ok(())
}

impl SqliteWorkflowStore {
    fn note_seen_of(
        &self,
        set: &str,
        page: &str,
        removal_no: i64,
        kept: &[SummedVersion],
    ) -> Result<(), OrchestratorError> {
        let Some(newest) = kept.last() else {
            return Ok(());
        };
        let (n, sum) = (
            newest.version.number,
            vam_storage::copy_format::hex(&newest.checksum),
        );
        // Most looks see nothing new, and then nothing is written.
        let known = self.copy_of(set, page)?.and_then(|row| row.seen);
        if known.is_some_and(|seen| seen.0 == n && seen.1 == sum) {
            return Ok(());
        }
        let back = self.durably(|conn| {
            let tx = conn.transaction()?;
            let row = copy_in(&tx, set, page)?;
            let begun: bool = tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM data_removals
                    WHERE page_id = ?1 AND state = 'started' AND kind IN ('data', 'app'))",
                [page],
                |r| r.get(0),
            )?;
            // A delete since the history was read: what was read says nothing any more.
            let now = row.as_ref().map_or(-1, |row| row.removal_no);
            let deleting = row.as_ref().is_some_and(|row| row.removal.is_some());
            if begun || deleting || now != removal_no {
                return Ok(false);
            }
            let seen = row.as_ref().and_then(|row| row.seen.as_ref());
            let back = went_back(seen, kept);
            if back {
                tx.execute(
                    "UPDATE data_copies SET problem = ?3 WHERE set_name = ?1 AND page_id = ?2",
                    params![set, page, Code::DataWentBack.as_str()],
                )?;
            } else {
                tx.execute(
                    "INSERT INTO data_copies (set_name, page_id, seen_n, seen_sum)
                     VALUES (?1, ?2, ?3, ?4)
                     ON CONFLICT(set_name, page_id) DO UPDATE SET seen_n = excluded.seen_n,
                        seen_sum = excluded.seen_sum",
                    params![set, page, signed(n), sum],
                )?;
            }
            tx.commit()?;
            Ok(back)
        })?;
        if back {
            tracing::warn!(page, "copies: the data here is older than what was copied");
        }
        Ok(())
    }
}
