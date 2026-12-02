//! Image drafts: a recipe a member with publish rights uploaded, kept beside the installed
//! marketplace images (`image_releases`) with channel `draft` and the uploader as owner. The node
//! builds it like an installed listing; `release` turns the draft into a released row once the
//! image is ready.

use rusqlite::{params, OptionalExtension};

use crate::error::OrchestratorError;
use crate::workflow::SqliteWorkflowStore;

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or_default()
}

fn parts(version: &str) -> Result<(i64, i64, i64), OrchestratorError> {
    let mut it = version.split('.').filter_map(|n| n.parse::<i64>().ok());
    match (it.next(), it.next(), it.next()) {
        (Some(a), Some(b), Some(c)) => Ok((a, b, c)),
        _ => Err(OrchestratorError::InvalidContract(format!(
            "image version `{version}` is not major.minor.patch"
        ))),
    }
}

impl SqliteWorkflowStore {
    /// Stores (or replaces) the caller's draft of `urn` at `version`. A version that is already
    /// released, or is another owner's draft, is refused.
    pub fn put_image_draft(
        &self,
        urn: &str,
        version: &str,
        digest: &str,
        archive: &[u8],
        owner: &str,
    ) -> Result<(), OrchestratorError> {
        let (a, b, c) = parts(version)?;
        let conn = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        let existing: Option<(String, String)> = conn
            .query_row(
                "SELECT channel, owner_user_id FROM image_releases
                 WHERE urn = ?1 AND major = ?2 AND minor = ?3 AND patch = ?4 AND prerelease = ''",
                params![urn, a, b, c],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        match existing {
            Some((channel, _)) if channel != "draft" => {
                return Err(OrchestratorError::Conflict(format!(
                    "image `{urn}` {version} is already released; release a new version"
                )))
            }
            Some((_, o)) if o != owner => {
                return Err(OrchestratorError::Conflict(format!(
                    "image `{urn}` {version} is another member's draft"
                )))
            }
            _ => {}
        }
        let at = now();
        conn.execute(
            "INSERT OR REPLACE INTO image_releases (
                urn, major, minor, patch, prerelease, channel, revision, digest, spec_bytes,
                created_at, updated_at, owner_user_id, catalog_tier
             ) VALUES (?1, ?2, ?3, ?4, '', 'draft', 1, ?5, ?6, ?7, ?7, ?8, 'user')",
            params![urn, a, b, c, digest, archive, at, owner],
        )?;
        Ok(())
    }

    /// Releases the caller's draft of `urn` at `version`.
    pub fn release_image_draft(
        &self,
        urn: &str,
        version: &str,
        by: &str,
        note: &str,
    ) -> Result<(), OrchestratorError> {
        let (a, b, c) = parts(version)?;
        let conn = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        let n = conn.execute(
            "UPDATE image_releases
                SET channel = 'released', release_note = ?5, released_by = ?6, updated_at = ?7
              WHERE urn = ?1 AND major = ?2 AND minor = ?3 AND patch = ?4
                AND prerelease = '' AND channel = 'draft'",
            params![urn, a, b, c, note, by, now()],
        )?;
        if n == 0 {
            return Err(OrchestratorError::NotFound(format!(
                "no draft of image `{urn}` {version}"
            )));
        }
        Ok(())
    }

    /// The latest draft of an image named `ns/name` at `major`: `(urn, version, owner)`.
    pub fn find_image_draft(
        &self,
        name: &str,
        major: u32,
    ) -> Result<Option<(String, String, String)>, OrchestratorError> {
        let conn = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        let mut stmt = conn.prepare(
            "SELECT urn, major, minor, patch, owner_user_id FROM image_releases
              WHERE channel = 'draft' AND major = ?1 AND urn LIKE ?2
              ORDER BY minor DESC, patch DESC",
        )?;
        let pattern = format!("%/{name}");
        let rows = stmt.query_map(params![major, pattern], |r| {
            Ok((
                r.get::<_, String>(0)?,
                format!(
                    "{}.{}.{}",
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?
                ),
                r.get::<_, String>(4)?,
            ))
        })?;
        for row in rows {
            let row = row?;
            if vam_spec::image_dir::name_of(&row.0) == Some(name) {
                return Ok(Some(row));
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_draft_is_replaced_by_its_owner_and_released_once() {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        let urn = "urn:vam:image:vam.example/ns/pdf";
        store
            .put_image_draft(urn, "1.0.0", "d1", b"a", "alice")
            .unwrap();
        store
            .put_image_draft(urn, "1.0.0", "d2", b"b", "alice")
            .unwrap();
        assert!(store
            .put_image_draft(urn, "1.0.0", "d3", b"c", "bob")
            .is_err());
        let found = store.find_image_draft("ns/pdf", 1).unwrap().expect("draft");
        assert_eq!(found.1, "1.0.0");
        store
            .release_image_draft(urn, "1.0.0", "alice", "")
            .unwrap();
        assert!(store
            .release_image_draft(urn, "1.0.0", "alice", "")
            .is_err());
        assert!(store
            .put_image_draft(urn, "1.0.0", "d4", b"d", "alice")
            .is_err());
    }
}
