//! Saved "Always allow" and "Always deny" choices: one per workspace and tool.
//!
//! A row with a run id is instead a "this run" choice: it allows one tool in one run, and ends
//! with that run. The person's list and reset by id never see it.
//!
//! A call uses a choice only through a [`Clear`], which only
//! [`check_session`](crate::whose_words::check_session) can make, so no code can use a choice
//! before the words driving the run were checked. The person's own list and reset show and remove
//! choices, and never use one.

use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use serde_json::json;

use crate::error::OrchestratorError;
use crate::run_facts::NewRunDecision;
use crate::whose_words::Clear;
use crate::workflow::SqliteWorkflowStore;

/// What the person chose for a tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Allow,
    Deny,
}

impl Decision {
    /// The stored word, in `tool_choices.decision` and in `approvals.remember`.
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Decision::Allow => "allow",
            Decision::Deny => "deny",
        }
    }

    /// How a call that a saved choice decided is recorded for the run. The row is the one the
    /// call would have had, so the scope and rule stay those of the plain ask the choice
    /// answered. It names no approval and no grant: the receipt never shows it as approved by
    /// the person, and finds the call that waited on an "Always" press by itself.
    pub(crate) fn record_on(self, row: &mut NewRunDecision) {
        row.decided_by = crate::run_facts::decided_by::SAVED_CHOICE;
        row.disposition = match self {
            Decision::Allow => "allowed",
            Decision::Deny => "denied",
        };
        row.approval_request_id = None;
        row.via_grant = false;
        if self == Decision::Deny {
            row.constraint_rule = None;
        }
    }
}

/// The word of "Allow for this run" in `approvals.remember`.
const THIS_RUN: &str = "this_run";

/// The button pressed on a card that keeps a choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Button {
    /// "Always allow" or "Always deny".
    Always(Decision),
    /// "Allow for this run".
    ThisRun,
}

impl Button {
    /// The stored word, in `approvals.remember`.
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Button::Always(decision) => decision.as_str(),
            Button::ThisRun => THIS_RUN,
        }
    }
}

/// One of a person's saved choices, as an agent's effective permissions list it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ListedChoice {
    pub choice_id: String,
    pub space_id: String,
    /// The workspace's current name.
    pub space_label: String,
    pub target: String,
    /// `allow` or `deny`.
    pub decision: String,
    /// RFC 3339.
    pub created_at: String,
}

/// The choices that are one person's (?1) for one agent (?2): the workspace's owner decides
/// whose a choice is, and a background job's hidden copy holds none of its own.
macro_rules! own_choices {
    () => {
        "FROM tool_choices c JOIN spaces s ON s.space_id = c.space_id \
         WHERE s.owner_user_id = ?1 AND s.agent_urn = ?2 AND s.hidden_for_job IS NULL \
         AND s.app_place_of IS NULL AND c.run_id = ''"
    };
}

/// The run `r` has not ended. The states are [`crate::receipt::TERMINAL_STATES`].
macro_rules! live_run {
    () => {
        "r.ended_at IS NULL \
         AND r.state NOT IN ('SUCCEEDED','FAILED','CANCELLED','TIMED_OUT','EXPIRED','REJECTED')"
    };
}

/// The audit event of one reset.
const RESET_EVENT: &str = "vam.v1.permission.choice_reset";

/// Saves what the person chose, in the deciding transaction. The same choice again changes
/// nothing. The other one replaces it under a new id, so passes made over the old one no longer
/// count. An "Always deny" also takes over any unused pass made over the deny it keeps.
///
/// Writes only where `owner` can list and reset the choice: a main workspace of their own that
/// belongs to an agent. Anywhere else is [`OrchestratorError::NotFound`] and nothing changes.
pub(crate) fn save_choice_tx(
    connection: &Connection,
    owner: &str,
    workspace: &str,
    target: &str,
    decision: Decision,
    approval_id: &str,
) -> Result<(), OrchestratorError> {
    require_listable(connection, owner, workspace)?;
    connection.execute(
        "INSERT INTO tool_choices \
         (choice_id, space_id, run_id, target, decision, created_at, approval_id) \
         VALUES (?1, ?2, '', ?3, ?4, ?5, ?6) \
         ON CONFLICT (space_id, run_id, target) DO UPDATE SET \
             choice_id = excluded.choice_id, decision = excluded.decision, \
             created_at = excluded.created_at, approval_id = excluded.approval_id \
         WHERE tool_choices.decision IS NOT excluded.decision",
        params![
            crate::spaces::mint_id("chc_"),
            workspace,
            target,
            decision.as_str(),
            crate::catalog::unix_timestamp(),
            approval_id
        ],
    )?;
    if decision == Decision::Deny {
        let choice_id: String = connection.query_row(
            "SELECT choice_id FROM tool_choices \
             WHERE space_id = ?1 AND run_id = '' AND target = ?2",
            params![workspace, target],
            |row| row.get(0),
        )?;
        crate::choice_use::revoke_passes(connection, &choice_id)?;
    }
    Ok(())
}

/// Choices are kept only in a main workspace of `owner`'s own that belongs to an agent.
fn require_listable(
    connection: &Connection,
    owner: &str,
    workspace: &str,
) -> Result<(), OrchestratorError> {
    let listable = connection
        .query_row(
            "SELECT 1 FROM spaces WHERE space_id = ?1 AND owner_user_id = ?2 \
             AND agent_urn IS NOT NULL AND hidden_for_job IS NULL AND app_place_of IS NULL",
            params![workspace, owner],
            |_| Ok(()),
        )
        .optional()?;
    match listable {
        Some(()) => Ok(()),
        None => Err(OrchestratorError::NotFound(
            "no workspace of yours to keep this choice in".into(),
        )),
    }
}

/// Saves "Allow for this run", in the deciding transaction. The same choice again changes
/// nothing. No run, or one that has ended, is [`OrchestratorError::NotFound`]: without a run the
/// row would be an "Always allow".
pub(crate) fn save_run_choice_tx(
    connection: &Connection,
    owner: &str,
    workspace: &str,
    run_id: &str,
    target: &str,
    approval_id: &str,
) -> Result<(), OrchestratorError> {
    require_listable(connection, owner, workspace)?;
    let live = connection
        .query_row(
            concat!("SELECT 1 FROM runs r WHERE r.run_id = ?1 AND ", live_run!()),
            params![run_id],
            |_| Ok(()),
        )
        .optional()?;
    if run_id.is_empty() || live.is_none() {
        return Err(OrchestratorError::NotFound(
            "no run that is going to keep this choice for".into(),
        ));
    }
    connection.execute(
        "INSERT INTO tool_choices \
         (choice_id, space_id, run_id, target, decision, created_at, approval_id) \
         VALUES (?1, ?2, ?3, ?4, 'allow', ?5, ?6) \
         ON CONFLICT (space_id, run_id, target) DO NOTHING",
        params![
            crate::spaces::mint_id("chc_"),
            workspace,
            run_id,
            target,
            crate::catalog::unix_timestamp(),
            approval_id
        ],
    )?;
    Ok(())
}

pub(crate) fn initialize_schema(connection: &Connection) -> Result<(), OrchestratorError> {
    // `space_id` is always the main workspace. A row with a `run_id` is a this-run choice: it is
    // not a workspace choice and is never read as one. The trigger deletes it in the statement
    // that ends its run, also when that run had ended before. It runs after `runs` is made.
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
        );
        CREATE TRIGGER IF NOT EXISTS runs_end_run_choices
        AFTER UPDATE OF state ON runs
        WHEN NEW.state IN ('SUCCEEDED','FAILED','CANCELLED','TIMED_OUT','EXPIRED','REJECTED')
        BEGIN
            DELETE FROM tool_choices WHERE run_id = NEW.run_id AND run_id <> '';
        END;",
    )?;
    Ok(())
}

impl SqliteWorkflowStore {
    /// `owner`'s saved choices for the agent, oldest first, whatever tools a version of it has.
    pub(crate) fn list_saved_choices(
        &self,
        owner: &str,
        agent_urn: &str,
    ) -> Result<Vec<ListedChoice>, OrchestratorError> {
        let connection = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        let mut statement = connection.prepare(concat!(
            "SELECT c.choice_id, c.space_id, s.label, c.target, c.decision, c.created_at ",
            own_choices!(),
            " ORDER BY c.created_at, c.choice_id"
        ))?;
        let rows = statement.query_map(params![owner, agent_urn], |row| {
            Ok(ListedChoice {
                choice_id: row.get(0)?,
                space_id: row.get(1)?,
                space_label: row.get(2)?,
                target: row.get(3)?,
                decision: row.get(4)?,
                created_at: crate::gap_notes::rfc3339(row.get(5)?),
            })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    /// Removes `owner`'s own choice for the agent. Any other id is "not found", and says
    /// nothing about whether someone else holds it. The audit record is written before the
    /// delete commits, and a record that cannot be written leaves the choice in place.
    pub(crate) fn reset_saved_choice(
        &self,
        owner: &str,
        agent_urn: &str,
        choice_id: &str,
    ) -> Result<(), OrchestratorError> {
        let connection = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        let tx = connection.unchecked_transaction()?;
        let found: Option<(String, String, String)> = tx
            .query_row(
                concat!(
                    "SELECT c.space_id, c.target, c.decision ",
                    own_choices!(),
                    " AND c.choice_id = ?3"
                ),
                params![owner, agent_urn, choice_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let Some((space_id, target, decision)) = found else {
            return Err(OrchestratorError::NotFound("saved choice not found".into()));
        };
        tx.execute(
            "DELETE FROM tool_choices WHERE choice_id = ?1",
            params![choice_id],
        )?;
        // The tool asks again in every run that is going, too.
        tx.execute(
            "DELETE FROM tool_choices WHERE space_id = ?1 AND target = ?2 AND run_id <> ''",
            params![space_id, target],
        )?;
        let record = json!({
            "userId": owner,
            "choiceId": choice_id,
            "agentUrn": agent_urn,
            "spaceId": space_id,
            "target": target,
            "decision": decision,
            "resetAt": crate::gap_notes::rfc3339(crate::catalog::unix_timestamp()),
        });
        self.record_identity_audit_event(owner, RESET_EVENT, record.to_string().as_bytes())?;
        tx.commit()?;
        Ok(())
    }

    /// The saved choice for `target` in the checked run's workspace, with its id. An error means
    /// the caller asks: it is never read as "allow", and it says nothing about whose words drive
    /// the run.
    pub(crate) fn saved_choice(
        &self,
        clear: &Clear,
        target: &str,
    ) -> Result<Option<(Decision, String)>, OrchestratorError> {
        let connection = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        let row: Option<(String, String)> = connection
            .query_row(
                "SELECT decision, choice_id FROM tool_choices \
                 WHERE space_id = ?1 AND run_id = '' AND target = ?2",
                params![clear.workspace(), target],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((decision, choice_id)) = row else {
            return Ok(None);
        };
        match decision.as_str() {
            "allow" => Ok(Some((Decision::Allow, choice_id))),
            "deny" => Ok(Some((Decision::Deny, choice_id))),
            _ => Err(OrchestratorError::Core(
                "a saved tool choice has an unknown decision".into(),
            )),
        }
    }

    /// The "Always allow" choices of the checked run's workspace: target, when it was saved and
    /// the approval it was saved from.
    pub(crate) fn allowed_choices(
        &self,
        clear: &Clear,
    ) -> Result<Vec<(String, i64, String)>, OrchestratorError> {
        let connection = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        let mut statement = connection.prepare(
            "SELECT target, created_at, approval_id FROM tool_choices \
             WHERE space_id = ?1 AND run_id = '' AND decision = 'allow'",
        )?;
        let rows = statement.query_map([clear.workspace()], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    /// The this-run choice for `target` in the checked run, with its id. Only "allow" is ever
    /// written; an error means the caller asks.
    pub(crate) fn run_choice(
        &self,
        clear: &Clear,
        target: &str,
    ) -> Result<Option<(Decision, String)>, OrchestratorError> {
        let connection = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        let row: Option<(String, String)> = connection
            .query_row(
                concat!(
                    "SELECT c.decision, c.choice_id FROM tool_choices c \
                     JOIN runs r ON r.run_id = c.run_id \
                     WHERE c.space_id = ?1 AND c.run_id = ?2 AND c.run_id <> '' \
                     AND c.target = ?3 AND ",
                    live_run!()
                ),
                params![clear.workspace(), clear.run_id(), target],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let Some((decision, choice_id)) = row else {
            return Ok(None);
        };
        match decision.as_str() {
            "allow" => Ok(Some((Decision::Allow, choice_id))),
            _ => Err(OrchestratorError::Core(
                "a this-run tool choice does not allow".into(),
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;

    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use tower::ServiceExt;
    use vam_spec::v1::{AgentSpec, ResourceId};

    use super::*;
    use crate::api::auth::ControlPlanePdp;
    use crate::api::{router, AppState};
    use crate::manager::SessionManager;
    use crate::permissions_view::effective_permissions;
    use crate::secrets::SecretsVault;
    use crate::whose_words::testing::{Chat, OWNER};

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

        chat.sql("DROP TRIGGER runs_end_run_choices", []);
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
            Ok(Some((Decision::Deny, _)))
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
            Ok(Some((Decision::Allow, _)))
        ));
        assert!(matches!(child.store.saved_choice(&clear, TARGET), Ok(None)));
        save(&child, "", "deny");
        assert!(matches!(
            child.store.saved_choice(&clear, TARGET),
            Ok(Some((Decision::Deny, _)))
        ));
    }

    const AGENT: &str = "urn:vam:agent:local.vam.dev/acme/helper";
    const OTHER_AGENT: &str = "urn:vam:agent:local.vam.dev/acme/other";

    fn agent(urn: &str) -> AgentSpec {
        AgentSpec {
            resource_id: Some(ResourceId { urn: urn.into() }),
            display_name: "Helper".into(),
            description: "saved choice test".into(),
            role: "assistant".into(),
            instruction_source: Some(
                vam_spec::v1::agent_spec::InstructionSource::SystemInstructions("x".into()),
            ),
            ..Default::default()
        }
    }

    /// A store with the two agents and the two people.
    fn people() -> Arc<SqliteWorkflowStore> {
        let store = Arc::new(SqliteWorkflowStore::in_memory().unwrap());
        for user in [OWNER, "bob"] {
            store.create_user(user, user).unwrap();
        }
        for urn in [AGENT, OTHER_AGENT] {
            store.put_agent_with_owner(&agent(urn), OWNER).unwrap();
        }
        store
    }

    /// A workspace of `owner` for `urn` holding one "allow" choice; returns its id.
    fn choice(store: &SqliteWorkflowStore, owner: &str, urn: &str, label: &str) -> String {
        let space = store
            .create_space(owner, Some(urn), label, "run", None)
            .unwrap()
            .space_id;
        let id = format!("choice-{space}");
        store
            .connection
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO tool_choices \
                 (choice_id, space_id, run_id, target, decision, created_at, approval_id) \
                 VALUES (?1, ?2, '', 'builtin:gone_tool', 'allow', 0, 'a')",
                params![id, space],
            )
            .unwrap();
        id
    }

    fn ids(choices: &[ListedChoice]) -> Vec<&str> {
        choices.iter().map(|c| c.choice_id.as_str()).collect()
    }

    #[test]
    fn choice_for_a_missing_tool_is_still_listed() {
        let store = people();
        let view = |version| {
            effective_permissions(&store, OWNER, false, AGENT, version).expect("effective")
        };
        assert_eq!(
            serde_json::to_value(view(None)).unwrap()["savedChoices"],
            json!([])
        );

        let id = choice(&store, OWNER, AGENT, "Finance");
        let release = crate::catalog_publish::catalog_release_version();
        let release = format!("{}.{}.{}", release.major, release.minor, release.patch);
        for version in [None, Some(release.as_str())] {
            let listed = view(version);
            assert!(listed.tools.iter().all(|t| t.target != "builtin:gone_tool"));
            assert_eq!(ids(&listed.saved_choices), [id.as_str()]);
        }
        let json = serde_json::to_value(view(None)).unwrap();
        let row = &json["savedChoices"][0];
        assert_eq!(row["spaceLabel"], "Finance");
        assert_eq!(row["target"], "builtin:gone_tool");
        assert_eq!(row["decision"], "allow");
        assert_eq!(row["createdAt"], "1970-01-01T00:00:00Z");
        assert!(row["spaceId"].is_string() && row["choiceId"].is_string());

        // An agent on the old policy format lists them too.
        let mut legacy = agent(AGENT);
        legacy.hitl_policy = Some(vam_spec::v1::HitlPolicyRef::default());
        store
            .publish_agent_draft_with_owner(&legacy, OWNER)
            .unwrap();
        let listed = view(None);
        assert!(listed.legacy);
        assert_eq!(ids(&listed.saved_choices), [id.as_str()]);
    }

    #[test]
    fn another_persons_choice_is_not_listed() {
        let store = people();
        let mine = choice(&store, OWNER, AGENT, "mine");
        let theirs = choice(&store, "bob", AGENT, "theirs");
        choice(&store, OWNER, OTHER_AGENT, "another agent");
        let hidden = choice(&store, OWNER, AGENT, "a background copy");
        let run_only = choice(&store, OWNER, AGENT, "one run");
        {
            let connection = store.connection.lock().unwrap();
            connection
                .execute(
                    "UPDATE spaces SET hidden_for_job = 'job' WHERE label = 'a background copy'",
                    [],
                )
                .unwrap();
            connection
                .execute(
                    "UPDATE tool_choices SET run_id = 'run-1' WHERE choice_id = ?1",
                    [&run_only],
                )
                .unwrap();
        }
        let listed = store.list_saved_choices(OWNER, AGENT).unwrap();
        assert_eq!(ids(&listed), [mine.as_str()]);
        let listed = store.list_saved_choices("bob", AGENT).unwrap();
        assert_eq!(ids(&listed), [theirs.as_str()]);
        // None of those can be reset by id either.
        for id in [&theirs, &hidden, &run_only] {
            assert!(matches!(
                store.reset_saved_choice(OWNER, AGENT, id),
                Err(OrchestratorError::NotFound(_))
            ));
        }
    }

    /// A row of `space` for one tool; `run_id` `""` makes it an "Always allow".
    fn row(store: &SqliteWorkflowStore, space: &str, run_id: &str, target: &str) -> String {
        let id = format!("{space}/{run_id}/{target}");
        store
            .connection
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO tool_choices \
                 (choice_id, space_id, run_id, target, decision, created_at, approval_id) \
                 VALUES (?1, ?2, ?3, ?4, 'allow', 0, 'a')",
                params![id, space, run_id, target],
            )
            .unwrap();
        id
    }

    fn workspace(store: &SqliteWorkflowStore, label: &str) -> String {
        store
            .create_space(OWNER, Some(AGENT), label, "run", None)
            .unwrap()
            .space_id
    }

    fn rows_of(store: &SqliteWorkflowStore, space: &str, target: &str) -> i64 {
        store
            .connection
            .lock()
            .unwrap()
            .query_row(
                "SELECT COUNT(*) FROM tool_choices WHERE space_id = ?1 AND target = ?2",
                params![space, target],
                |row| row.get(0),
            )
            .unwrap()
    }

    #[test]
    fn reset_also_ends_this_run_choices() {
        let store = people();
        let space = workspace(&store, "Finance");
        let always = row(&store, &space, "", TARGET);
        row(&store, &space, "run-a", TARGET);
        row(&store, &space, "run-b", TARGET);
        store.reset_saved_choice(OWNER, AGENT, &always).unwrap();
        assert_eq!(rows_of(&store, &space, TARGET), 0);
    }

    #[test]
    fn reset_leaves_other_tools_and_workspaces_alone() {
        let store = people();
        let space = workspace(&store, "Finance");
        let other = workspace(&store, "Sales");
        let always = row(&store, &space, "", TARGET);
        for (space, run_id, target) in [
            (&space, "", "builtin:read_file"),
            (&space, "run-a", "builtin:read_file"),
            (&other, "", TARGET),
            (&other, "run-a", TARGET),
        ] {
            row(&store, space, run_id, target);
        }
        store.reset_saved_choice(OWNER, AGENT, &always).unwrap();
        assert_eq!(rows_of(&store, &space, TARGET), 0);
        assert_eq!(rows_of(&store, &space, "builtin:read_file"), 2);
        assert_eq!(rows_of(&store, &other, TARGET), 2);
    }

    #[test]
    fn this_run_row_is_not_listed_and_not_resettable() {
        let store = people();
        let space = workspace(&store, "Finance");
        let id = row(&store, &space, "run-a", TARGET);
        assert!(store.list_saved_choices(OWNER, AGENT).unwrap().is_empty());
        let view = effective_permissions(&store, OWNER, false, AGENT, None).expect("effective");
        assert_eq!(
            serde_json::to_value(view).unwrap()["savedChoices"],
            json!([])
        );
        assert!(matches!(
            store.reset_saved_choice(OWNER, AGENT, &id),
            Err(OrchestratorError::NotFound(_))
        ));
        assert_eq!(rows_of(&store, &space, TARGET), 1);
    }

    #[test]
    fn leftover_this_run_row_does_nothing() {
        let chat = Chat::new();
        let clear = chat.clear_run("run-1", "sess-1");
        let found = || chat.store.run_choice(&clear, TARGET).expect("read");
        let restate = |state: &str| {
            chat.sql("UPDATE runs SET state = ?1 WHERE run_id = 'run-1'", [state]);
            // `runs_ended_at` stamps an end; take it away so each guard is seen alone.
            chat.sql("UPDATE runs SET ended_at = NULL WHERE run_id = 'run-1'", []);
        };
        let insert = || {
            chat.sql("DELETE FROM tool_choices", []);
            save(&chat, "run-1", "allow");
        };
        insert();
        assert!(matches!(found(), Some((Decision::Allow, _))));

        // A row that the trigger missed, however its run ended.
        for end in crate::receipt::TERMINAL_STATES {
            restate(end);
            insert();
            assert_eq!(found(), None, "{end}");
        }
        restate("RUNNING");
        insert();
        assert!(found().is_some(), "control");
        chat.sql("UPDATE runs SET ended_at = 5 WHERE run_id = 'run-1'", []);
        assert_eq!(found(), None, "ended_at");
        chat.sql("UPDATE runs SET ended_at = NULL WHERE run_id = 'run-1'", []);
        assert!(found().is_some(), "control");
        chat.sql("DELETE FROM runs WHERE run_id = 'run-1'", []);
        assert_eq!(found(), None, "no run");
    }

    #[test]
    fn this_run_save_refuses_no_run_and_an_ended_run() {
        let chat = Chat::new();
        chat.clear_run("run-1", "sess-1");
        let write = |owner: &str, run_id: &str| {
            let connection = chat.store.connection.lock().unwrap();
            save_run_choice_tx(&connection, owner, &chat.space, run_id, TARGET, "a")
        };
        let rows = || rows_of(&chat.store, &chat.space, TARGET);
        let refused = |result: Result<(), OrchestratorError>, why: &str| {
            assert!(
                matches!(result, Err(OrchestratorError::NotFound(_))),
                "{why}: {result:?}"
            );
            assert_eq!(rows(), 0, "{why}");
        };
        // Even a run row with no id takes no choice: it would be an "Always allow".
        chat.sql(
            "INSERT INTO runs (run_id, state, revision) VALUES ('', 'RUNNING', 0)",
            [],
        );
        refused(write(OWNER, ""), "no run");
        refused(write(OWNER, "run-gone"), "missing run");
        refused(write("bob", "run-1"), "not their workspace");
        for end in crate::receipt::TERMINAL_STATES {
            chat.sql("UPDATE runs SET state = ?1 WHERE run_id = 'run-1'", [end]);
            chat.sql("UPDATE runs SET ended_at = NULL WHERE run_id = 'run-1'", []);
            refused(write(OWNER, "run-1"), end);
        }
        chat.sql(
            "UPDATE runs SET state = 'RUNNING', ended_at = 5 WHERE run_id = 'run-1'",
            [],
        );
        refused(write(OWNER, "run-1"), "ended_at");
        chat.sql("UPDATE runs SET ended_at = NULL WHERE run_id = 'run-1'", []);
        write(OWNER, "run-1").expect("a run that is going");
        write(OWNER, "run-1").expect("the same choice again");
        assert_eq!(rows(), 1);
        // The end of that run with no id takes no "Always" row with it.
        save(&chat, "", "allow");
        chat.sql("UPDATE runs SET state = 'FAILED' WHERE run_id = ''", []);
        assert_eq!(rows(), 2);
    }

    fn app(store: &Arc<SqliteWorkflowStore>) -> axum::Router {
        let (manager, _events) = SessionManager::new(
            store.clone(),
            Arc::new(vam_core::CidAllocator::default()),
            Arc::new(|_vm_id, _cid| -> Box<dyn vam_core::Vmm> {
                unreachable!("no session is started")
            }),
        );
        router(AppState {
            store: store.clone(),
            vault: SecretsVault::for_tests(store.clone()),
            manager,
            pdp: Arc::new(ControlPlanePdp::new().unwrap()),
            listen_addr: "127.0.0.1:0".into(),
            draining: Arc::new(AtomicBool::new(false)),
            ready: Arc::new(AtomicBool::new(true)),
            e2e_mock_scripts: false,
        })
    }

    fn key(store: &SqliteWorkflowStore, owner: &str, secret: &str, scopes: &[&str]) {
        let scopes: Vec<String> = scopes.iter().map(|s| (*s).to_string()).collect();
        store
            .create_api_key_owned(secret, secret, secret, "User::\"t\"", &scopes, owner)
            .unwrap();
    }

    async fn send(app: &axum::Router, method: &str, uri: &str, secret: &str) -> StatusCode {
        let request = Request::builder()
            .method(method)
            .uri(uri)
            .header("authorization", format!("Bearer {secret}"))
            .header("idempotency-key", "k")
            .header("content-type", "application/json")
            .body(Body::from(r#"{"remember":"ALWAYS_ALLOW"}"#))
            .unwrap();
        app.clone().oneshot(request).await.unwrap().status()
    }

    fn reset_uri(urn: &str, choice_id: &str) -> String {
        format!("/v1/agents/{urn}/permissions/choices/{choice_id}")
    }

    fn audit_records(ledger: &vam_telemetry::PartitionedAuditLedger) -> usize {
        ledger
            .read_partition(&vam_telemetry::tenant::TenantContext::partition_key(
                vam_telemetry::current_tenant_id().as_str(),
                crate::workflow::IDENTITY_AUDIT_PARTITION,
            ))
            .iter()
            .filter(|r| r.event_type == RESET_EVENT)
            .count()
    }

    #[tokio::test]
    async fn reset_is_in_the_audit_log() {
        let store = people();
        let ledger = Arc::new(vam_telemetry::PartitionedAuditLedger::new());
        store.set_audit_ledger(ledger.clone());
        let id = choice(&store, OWNER, AGENT, "Finance");
        key(&store, OWNER, "alice-key", &["approvals:write"]);
        let app = app(&store);

        let space_id = store.list_saved_choices(OWNER, AGENT).unwrap()[0]
            .space_id
            .clone();
        let uri = reset_uri(AGENT, &id);
        let before = crate::catalog::unix_timestamp();
        assert_eq!(
            send(&app, "DELETE", &uri, "alice-key").await,
            StatusCode::NO_CONTENT
        );
        let after = crate::catalog::unix_timestamp();
        assert!(store.list_saved_choices(OWNER, AGENT).unwrap().is_empty());
        assert_eq!(audit_records(&ledger), 1);
        let records = ledger.read_partition(&vam_telemetry::tenant::TenantContext::partition_key(
            vam_telemetry::current_tenant_id().as_str(),
            crate::workflow::IDENTITY_AUDIT_PARTITION,
        ));
        assert_eq!(records[0].user_id.as_deref(), Some(OWNER));
        // The ledger keeps only the payload's digest, so the record is rebuilt and compared:
        // who, which choice, of which agent and workspace, and when.
        let digests: Vec<String> = (before..=after)
            .map(|at| {
                let record = json!({
                    "userId": OWNER,
                    "choiceId": id,
                    "agentUrn": AGENT,
                    "spaceId": space_id,
                    "target": "builtin:gone_tool",
                    "decision": "allow",
                    "resetAt": crate::gap_notes::rfc3339(at),
                });
                format!(
                    "{:x}",
                    <sha2::Sha256 as sha2::Digest>::digest(record.to_string().as_bytes())
                )
            })
            .collect();
        assert!(digests.contains(&records[0].payload_digest));

        // Already reset.
        assert_eq!(
            send(&app, "DELETE", &uri, "alice-key").await,
            StatusCode::NOT_FOUND
        );
        assert_eq!(audit_records(&ledger), 1);
    }

    #[tokio::test]
    async fn reset_of_another_persons_choice_is_404() {
        let store = people();
        let ledger = Arc::new(vam_telemetry::PartitionedAuditLedger::new());
        store.set_audit_ledger(ledger.clone());
        let id = choice(&store, OWNER, AGENT, "Finance");
        key(&store, "bob", "bob-key", &["approvals:write"]);
        key(&store, OWNER, "alice-key", &["approvals:write"]);
        key(&store, OWNER, "alice-reader", &["sessions:write"]);
        let admin = crate::api::bootstrap_api_key_if_empty(&store, None).unwrap();
        assert!(admin.is_none(), "keys exist already");
        key(
            &store,
            "local",
            "admin-key",
            &["approvals:write", "users:admin"],
        );
        let app = app(&store);

        for (uri, secret) in [
            (reset_uri(AGENT, &id), "bob-key"),
            (reset_uri(AGENT, &id), "admin-key"),
            (reset_uri(OTHER_AGENT, &id), "alice-key"),
            (reset_uri(AGENT, "choice-unknown"), "alice-key"),
        ] {
            assert_eq!(
                send(&app, "DELETE", &uri, secret).await,
                StatusCode::NOT_FOUND,
                "{secret} {uri}"
            );
        }
        assert_eq!(
            send(&app, "DELETE", &reset_uri(AGENT, &id), "alice-reader").await,
            StatusCode::FORBIDDEN
        );
        assert_eq!(store.list_saved_choices(OWNER, AGENT).unwrap().len(), 1);
        assert_eq!(audit_records(&ledger), 0);
    }

    /// A trigger's or a run's credential is a grant, which is no HTTP credential at all.
    #[tokio::test]
    async fn a_key_without_the_approvals_scope_cannot_press() {
        let store = people();
        key(&store, OWNER, "app-key", &["runs:write"]);
        let status = send(&app(&store), "POST", "/v1/approvals/any/decide", "app-key").await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn trigger_credential_cannot_save_or_reset() {
        let store = people();
        let id = choice(&store, OWNER, AGENT, "Finance");
        let bare = "vam_sk_grant_secret";
        store
            .connection
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO api_keys (key_id, name, sha256_secret, principal, scopes, \
                 created_at, owner_user_id, holder) \
                 VALUES ('rg_1', 'g', ?1, 'broker:x', '[\"approvals:write\"]', 1, ?2, 'broker:x')",
                params![crate::keys::hash_api_key_secret(bare), OWNER],
            )
            .unwrap();
        let token = format!("{}{bare}", crate::keys::GRANT_TOKEN_PREFIX);
        let app = app(&store);
        for secret in [bare, token.as_str()] {
            for (method, uri) in [
                ("DELETE", reset_uri(AGENT, &id)),
                ("POST", "/v1/approvals/any/decide".to_string()),
            ] {
                assert_eq!(
                    send(&app, method, &uri, secret).await,
                    StatusCode::UNAUTHORIZED,
                    "{method} {uri}"
                );
            }
        }
        assert_eq!(store.list_saved_choices(OWNER, AGENT).unwrap().len(), 1);
    }
}
