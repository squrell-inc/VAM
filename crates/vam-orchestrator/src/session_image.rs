//! The image and VM size a run's session boots (VAM image I2).
//!
//! `start_run` resolves the agent version's image and the VM size once and writes them here
//! under the session id. The session manager reads the row when it boots the VM, so the
//! `create_session` signature does not change. A session with no row (a chat thread, a test)
//! boots the node's default image at the default size, as before.

use rusqlite::{params, OptionalExtension};

use crate::error::OrchestratorError;
use crate::SqliteWorkflowStore;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionImage {
    /// The held image's short name, `vam/node:1`.
    pub image: String,
    pub vcpu: u8,
    pub mem_mib: usize,
    /// The request was above the operator's cap and the run got the cap.
    pub clamped: bool,
}

pub(crate) fn initialize_schema(
    connection: &rusqlite::Connection,
) -> Result<(), OrchestratorError> {
    connection.execute_batch(
        "CREATE TABLE IF NOT EXISTS session_images (
            session_id TEXT PRIMARY KEY NOT NULL,
            image TEXT NOT NULL,
            vcpu INTEGER NOT NULL,
            mem_mib INTEGER NOT NULL,
            clamped INTEGER NOT NULL DEFAULT 0
        );",
    )?;
    Ok(())
}

impl SqliteWorkflowStore {
    pub fn set_session_image(
        &self,
        session_id: &str,
        image: &SessionImage,
    ) -> Result<(), OrchestratorError> {
        let connection = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        connection.execute(
            "INSERT OR REPLACE INTO session_images (session_id, image, vcpu, mem_mib, clamped)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                session_id,
                image.image,
                image.vcpu as i64,
                image.mem_mib as i64,
                image.clamped as i64
            ],
        )?;
        Ok(())
    }

    pub fn session_image(
        &self,
        session_id: &str,
    ) -> Result<Option<SessionImage>, OrchestratorError> {
        let connection = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        let row = connection
            .query_row(
                "SELECT image, vcpu, mem_mib, clamped FROM session_images WHERE session_id = ?1",
                params![session_id],
                |row| {
                    Ok(SessionImage {
                        image: row.get(0)?,
                        vcpu: row.get::<_, i64>(1)? as u8,
                        mem_mib: row.get::<_, i64>(2)? as usize,
                        clamped: row.get::<_, i64>(3)? != 0,
                    })
                },
            )
            .optional()?;
        Ok(row)
    }

    /// Gives session `to` the image and size row of session `from`, when it has one: a resumed
    /// run's new session boots the machine the run was pinned to, so its snapshot's golden key
    /// (SU-R6) and a fresh boot use the same image and size. Returns whether a row was copied.
    pub fn copy_session_image(&self, from: &str, to: &str) -> Result<bool, OrchestratorError> {
        match self.session_image(from)? {
            Some(image) => {
                self.set_session_image(to, &image)?;
                Ok(true)
            }
            None => Ok(false),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_image_round_trips_and_a_missing_one_is_none() {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        let img = SessionImage {
            image: "vam/node:1".into(),
            vcpu: 2,
            mem_mib: 1024,
            clamped: true,
        };
        assert_eq!(store.session_image("s1").unwrap(), None);
        store.set_session_image("s1", &img).unwrap();
        assert_eq!(store.session_image("s1").unwrap(), Some(img));
    }

    #[test]
    fn a_resumed_session_keeps_the_runs_image_and_size() {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        let img = SessionImage {
            image: "vam/custom:2".to_string(),
            vcpu: 4,
            mem_mib: 2048,
            clamped: false,
        };
        store.set_session_image("parked", &img).unwrap();
        assert!(store.copy_session_image("parked", "resumed").unwrap());
        assert_eq!(store.session_image("resumed").unwrap(), Some(img));
        // A run with no pin leaves the new session on the node's default, as before.
        assert!(!store.copy_session_image("unpinned", "resumed-2").unwrap());
        assert_eq!(store.session_image("resumed-2").unwrap(), None);
    }
}
