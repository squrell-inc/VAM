//! Saved "Always allow" and "Always deny" choices: one per workspace and tool.
//!
//! A choice is read only with a [`Clear`], which only
//! [`check_session`](crate::whose_words::check_session) can make, so no code can use a choice
//! before the words driving the run were checked.

use rusqlite::{params, Connection, OptionalExtension};

use crate::error::OrchestratorError;
use crate::whose_words::Clear;
use crate::workflow::SqliteWorkflowStore;

/// What the person chose for a tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Allow,
    Deny,
}

pub(crate) fn initialize_schema(connection: &Connection) -> Result<(), OrchestratorError> {
    // `space_id` is always the main workspace. `run_id` is for choices that last one run; a row
    // that has one is not a workspace choice and is never read as one.
    connection.execute_batch(
        "CREATE TABLE IF NOT EXISTS tool_choices (
            choice_id TEXT PRIMARY KEY NOT NULL,
            space_id TEXT NOT NULL,
            run_id TEXT NOT NULL DEFAULT '',
            target TEXT NOT NULL,
            decision TEXT NOT NULL CHECK (decision IN ('allow','deny')),
            created_at INTEGER NOT NULL,
            approval_id TEXT NOT NULL,
            UNIQUE (space_id, run_id, target)
        );",
    )?;
    Ok(())
}

impl SqliteWorkflowStore {
    /// The saved choice for `target` in the checked run's workspace. An error means the caller
    /// asks: it is never read as "allow", and it says nothing about whose words drive the run.
    #[allow(dead_code, reason = "no call uses a saved choice yet")]
    pub(crate) fn saved_choice(
        &self,
        clear: &Clear,
        target: &str,
    ) -> Result<Option<Decision>, OrchestratorError> {
        let connection = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        let decision: Option<String> = connection
            .query_row(
                "SELECT decision FROM tool_choices \
                 WHERE space_id = ?1 AND run_id = '' AND target = ?2",
                params![clear.workspace(), target],
                |row| row.get(0),
            )
            .optional()?;
        match decision.as_deref() {
            None => Ok(None),
            Some("allow") => Ok(Some(Decision::Allow)),
            Some("deny") => Ok(Some(Decision::Deny)),
            Some(_) => Err(OrchestratorError::Core(
                "a saved tool choice has an unknown decision".into(),
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::whose_words::testing::Chat;

    const TARGET: &str = "builtin:write_file";

    fn save(chat: &Chat, run_id: &str, decision: &str) {
        chat.sql(
            "INSERT INTO tool_choices \
             (choice_id, space_id, run_id, target, decision, created_at, approval_id) \
             VALUES (?1 || ?2, ?1, ?2, ?3, ?4, 0, 'a')",
            params![chat.space, run_id, TARGET, decision],
        );
    }

    #[test]
    fn unreadable_choices_ask() {
        let chat = Chat::new();
        let clear = chat.clear_run("run-1", "sess-1");
        assert!(matches!(chat.store.saved_choice(&clear, TARGET), Ok(None)));

        chat.sql("PRAGMA ignore_check_constraints = ON", []);
        save(&chat, "", "maybe");
        assert!(chat.store.saved_choice(&clear, TARGET).is_err());

        chat.sql("DROP TABLE tool_choices", []);
        assert!(chat.store.saved_choice(&clear, TARGET).is_err());
    }

    #[test]
    fn a_row_with_a_run_is_ignored() {
        let chat = Chat::new();
        let clear = chat.clear_run("run-1", "sess-1");
        save(&chat, "run-1", "allow");
        assert!(matches!(chat.store.saved_choice(&clear, TARGET), Ok(None)));

        // The same row without a run is read, so the case above is not passing by accident.
        save(&chat, "", "deny");
        assert!(matches!(
            chat.store.saved_choice(&clear, TARGET),
            Ok(Some(Decision::Deny))
        ));
    }

    #[test]
    fn hand_off_uses_its_own_workspaces_choices() {
        let parent = Chat::new();
        let parent_clear = parent.clear_run("run-p", "sess-p");
        save(&parent, "", "allow");
        let child = parent.elsewhere();
        let verdict = child.screened("run-c", "sess-c", Some("delegate:run-p"), &[]);
        let crate::whose_words::Verdict::Clear(clear) = verdict else {
            panic!("expected a clear hand-off, got {verdict:?}");
        };
        assert!(matches!(
            child.store.saved_choice(&parent_clear, TARGET),
            Ok(Some(Decision::Allow))
        ));
        assert!(matches!(child.store.saved_choice(&clear, TARGET), Ok(None)));
        save(&child, "", "deny");
        assert!(matches!(
            child.store.saved_choice(&clear, TARGET),
            Ok(Some(Decision::Deny))
        ));
    }
}
