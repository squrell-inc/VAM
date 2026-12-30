//! The company's rules for apps: one text that an admin saves beside the org theme
//! (full-apps FA-R200 to FA-R203), and which agents get it (FA-R208). It is never part of the
//! theme that pages are drawn with.

use rusqlite::OptionalExtension;
use sha2::{Digest, Sha256};

use crate::error::OrchestratorError;
use crate::workflow::SqliteWorkflowStore;

/// The most the rules may be, in bytes of UTF-8, once tidied.
pub const MAX_BYTES: usize = 4096;

/// The text as it is kept: line ends as `\n` and no white space at either end. `""` removes the
/// rules. A refusal names `appRules` and never holds the text.
pub(crate) fn tidy(raw: &serde_json::Value) -> Result<String, OrchestratorError> {
    let refused = |why: String| OrchestratorError::InvalidContract(format!("`appRules` {why}"));
    let Some(raw) = raw.as_str() else {
        return Err(refused("must be text".into()));
    };
    let text = raw.replace("\r\n", "\n").replace(
        ['\r', '\u{B}', '\u{C}', '\u{85}', '\u{2028}', '\u{2029}'],
        "\n",
    );
    let text = text.trim();
    if text.len() > MAX_BYTES {
        return Err(refused(format!(
            "has {} bytes; at most {} fit",
            grouped(text.len()),
            grouped(MAX_BYTES)
        )));
    }
    if text
        .chars()
        .any(|c| c.is_control() && c != '\n' && c != '\t')
    {
        return Err(refused("holds a control character".into()));
    }
    Ok(text.to_string())
}

/// The rules for the agent of `session_id`, `""` when it gets none: there are none, the session
/// has no run, or the run is a shared App's or works in one's workspace, where outsiders write to
/// the agent (FA-R208). What can't be read gives none too, and a log line without the text
/// (FA-R209).
pub(crate) fn for_session(store: &SqliteWorkflowStore, session_id: &str) -> String {
    read_for(store, session_id).unwrap_or_else(|why| {
        tracing::warn!(
            session = %session_id,
            "the company's rules for apps are left out; they could not be read: {why}"
        );
        String::new()
    })
}

/// [`for_session`] for the guide of a session that starts, noted on it first: where that can't
/// be noted, the guide gets no rules (FA-R209), so what is noted is what the machine has.
pub(crate) fn noted_for_session(store: &SqliteWorkflowStore, session_id: &str) -> String {
    let rules = for_session(store, session_id);
    match store.note_app_rules(session_id, &rules) {
        Ok(()) => rules,
        Err(why) => {
            tracing::warn!(
                session = %session_id,
                "the company's rules for apps are left out; which ones it has was not noted: {why}"
            );
            String::new()
        }
    }
}

/// Stands for a digest that can't be read. It is the digest of no rules.
const UNKNOWN: &str = "unknown";

/// A kept disk whose guide has other rules than the session that boots from it was given.
pub(crate) struct OlderRules {
    /// The digest to note while the kept disk is the session's.
    pub(crate) kept: Option<String>,
    /// What the session had noted, for when its own image goes back.
    pub(crate) fresh: Option<String>,
}

/// For a run that comes back on its own parked machine: `None` when the session it was parked on
/// had the same rules as `session_id`, the one that boots now.
pub(crate) fn older_rules(
    store: &SqliteWorkflowStore,
    run_id: &str,
    session_id: &str,
) -> Option<OlderRules> {
    let parked = crate::suspend::parked_session(store, run_id)
        .and_then(|parked| store.noted_app_rules(&parked).ok());
    let fresh = store.noted_app_rules(session_id).ok();
    if parked.is_some() && parked == fresh {
        return None;
    }
    let unknown = || Some(UNKNOWN.to_string());
    Some(OlderRules {
        kept: parked.unwrap_or_else(unknown),
        fresh: fresh.unwrap_or_else(unknown),
    })
}

fn read_for(store: &SqliteWorkflowStore, session_id: &str) -> Result<String, OrchestratorError> {
    let rules = store.app_rules()?;
    if rules.is_empty() {
        return Ok(rules);
    }
    let Some((run_id, _)) = store.run_binding_for_session(session_id)? else {
        return Ok(String::new());
    };
    let named = crate::policy_legacy::load_run_spec(store, session_id)?.map(|spec| spec.space_id);
    if crate::every_agent::in_a_shared_app(store, session_id, &run_id, named.as_deref())? {
        return Ok(String::new());
    }
    Ok(rules)
}

impl SqliteWorkflowStore {
    /// Notes which rules the guide of this session was written with, so that a machine kept from
    /// it is not used under other rules (FA-R207). No rules: none noted.
    pub(crate) fn note_app_rules(
        &self,
        session_id: &str,
        rules: &str,
    ) -> Result<(), OrchestratorError> {
        let digest = (!rules.is_empty()).then(|| format!("{:x}", Sha256::digest(rules.as_bytes())));
        self.set_noted_app_rules(session_id, digest.as_deref())
    }

    /// Puts `digest` as what [`Self::noted_app_rules`] answers.
    pub(crate) fn set_noted_app_rules(
        &self,
        session_id: &str,
        digest: Option<&str>,
    ) -> Result<(), OrchestratorError> {
        self.connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?
            .execute(
                "UPDATE sessions SET app_rules_digest = ?2 WHERE session_id = ?1",
                rusqlite::params![session_id, digest],
            )?;
        Ok(())
    }

    /// What [`Self::note_app_rules`] noted.
    pub(crate) fn noted_app_rules(
        &self,
        session_id: &str,
    ) -> Result<Option<String>, OrchestratorError> {
        Ok(self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?
            .query_row(
                "SELECT app_rules_digest FROM sessions WHERE session_id = ?1",
                [session_id],
                |row| row.get(0),
            )
            .optional()?
            .flatten())
    }
}

/// `4097` as `4,097`.
fn grouped(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

#[cfg(test)]
mod tests {
    use serde_json::{json, Value};

    use super::*;
    use crate::node_theme::Theme;
    use crate::security::permissions_mode_tests::{
        agent, draft_ver, release_ver, setup, setup_agent, AGENT, SESSION,
    };
    use crate::users::LOCAL_USER_ID;

    fn refusal(raw: Value) -> String {
        match tidy(&raw) {
            Err(OrchestratorError::InvalidContract(message)) => message,
            other => panic!("not refused: {other:?}"),
        }
    }

    #[test]
    fn every_line_end_becomes_one_newline() {
        for end in [
            "\r\n", "\r", "\n", "\u{B}", "\u{C}", "\u{85}", "\u{2028}", "\u{2029}",
        ] {
            assert_eq!(tidy(&json!(format!("a{end}b"))).unwrap(), "a\nb", "{end:?}");
        }
        assert_eq!(tidy(&json!("a\r\n\r\nb")).unwrap(), "a\n\nb");
    }

    #[test]
    fn white_space_at_both_ends_goes_and_an_empty_text_stays_empty() {
        assert_eq!(tidy(&json!("\r\n\n  a\tb \u{85}\n")).unwrap(), "a\tb");
        for empty in ["", "   ", "\r\n\t\u{2028}"] {
            assert_eq!(tidy(&json!(empty)).unwrap(), "", "{empty:?}");
        }
    }

    #[test]
    fn what_is_no_text_is_refused() {
        for raw in [json!(null), json!(5), json!(true), json!(["a"]), json!({})] {
            assert_eq!(refusal(raw), "`appRules` must be text");
        }
    }

    #[test]
    fn the_limit_counts_bytes_of_the_tidied_text() {
        let full = "a".repeat(MAX_BYTES);
        assert_eq!(tidy(&json!(full)).unwrap(), full);
        assert_eq!(tidy(&json!(format!("  {full}\r\n"))).unwrap(), full);
        assert_eq!(
            refusal(json!("a".repeat(MAX_BYTES + 1))),
            "`appRules` has 4,097 bytes; at most 4,096 fit"
        );
        // Letters of 3 bytes: 1,365 of them and one of 1 byte fit, one more byte does not.
        let euros = format!("{}a", "€".repeat(1365));
        assert_eq!(euros.len(), MAX_BYTES);
        assert_eq!(tidy(&json!(euros)).unwrap(), euros);
        assert!(refusal(json!(format!("{euros}a"))).contains("4,097 bytes"));
        // `\r\n` counts as the one byte it becomes.
        let lines = "a\r\n".repeat(MAX_BYTES / 2 - 1) + "a";
        assert!(tidy(&json!(lines)).is_ok());
    }

    #[test]
    fn a_control_character_is_refused_and_the_text_is_not_said() {
        for c in ['\0', '\u{1}', '\u{1B}', '\u{7F}', '\u{9F}'] {
            assert_eq!(
                refusal(json!(format!("secret{c}text"))),
                "`appRules` holds a control character",
                "{c:?}"
            );
        }
    }

    // ---- who gets them ---------------------------------------------------------------------

    const RULES: &str = "Always show amounts in euros.";

    /// A run of a person's own agent on a node with rules.
    fn node() -> SqliteWorkflowStore {
        let store = setup(None, release_ver());
        with_rules_saved(&store);
        store
    }

    fn with_rules_saved(store: &SqliteWorkflowStore) {
        store
            .put_node_theme("admin", &Theme::default(), Some(RULES))
            .expect("saved");
    }

    fn sql(store: &SqliteWorkflowStore, statement: &str, value: &str) {
        let changed = store
            .connection
            .lock()
            .expect("lock")
            .execute(statement, [value])
            .expect("sql");
        assert!(changed > 0, "{statement}");
    }

    fn shared_app(store: &SqliteWorkflowStore) -> String {
        store
            .create_shared_app_once(LOCAL_USER_ID, "key", "shared", AGENT, "1.0.0")
            .expect("app")
            .app_id
    }

    #[test]
    fn a_persons_run_gets_the_rules_also_in_the_background() {
        assert_eq!(for_session(&node(), SESSION), RULES);
        for source in [
            format!("{}job", crate::background::SOURCE_PREFIX),
            "User::\"local\"".to_string(),
        ] {
            let store = node();
            sql(&store, "UPDATE runs SET source = ?1", &source);
            assert_eq!(for_session(&store, SESSION), RULES, "{source}");
        }
        assert_eq!(for_session(&setup(None, release_ver()), SESSION), "");
    }

    #[test]
    fn a_session_whose_rules_cannot_be_noted_gets_none() {
        let store = node();
        assert_eq!(noted_for_session(&store, SESSION), RULES);
        assert!(store.noted_app_rules(SESSION).unwrap().is_some());
        store
            .connection
            .lock()
            .expect("lock")
            .execute_batch(
                "CREATE TRIGGER no_note BEFORE UPDATE OF app_rules_digest ON sessions
                 BEGIN SELECT RAISE(ABORT, 'no'); END",
            )
            .expect("trigger");
        assert_eq!(noted_for_session(&store, SESSION), "");
    }

    #[test]
    fn a_shared_apps_run_or_workspace_gets_no_rules() {
        let store = node();
        let app = shared_app(&store);
        sql(&store, "UPDATE runs SET app_id = ?1", &app);
        assert_eq!(for_session(&store, SESSION), "", "a shared App's run");

        // A run that names a shared App's Space, and one whose session holds it.
        for statement in [
            "UPDATE runs SET spec_json = json_set(spec_json, '$.spaceId', ?1)",
            "UPDATE sessions SET workspace_id = ?1",
        ] {
            let store = node();
            let app = shared_app(&store);
            let space = store
                .create_space(LOCAL_USER_ID, Some(AGENT), "s", "run", None)
                .expect("space")
                .space_id;
            sql(&store, statement, &space);
            assert_eq!(
                for_session(&store, SESSION),
                RULES,
                "their own: {statement}"
            );
            sql(&store, "UPDATE spaces SET app_id = ?1", &app);
            assert_eq!(for_session(&store, SESSION), "", "{statement}");
        }
    }

    #[test]
    fn without_a_run_or_where_it_cannot_be_read_there_are_no_rules() {
        assert_eq!(for_session(&node(), "no-such-session"), "");
        for statement in [
            "UPDATE runs SET session_id = ?1",
            "UPDATE sessions SET workspace_id = ?1",
        ] {
            let store = node();
            let value = if statement.contains("runs") {
                "gone"
            } else {
                ""
            };
            sql(&store, statement, value);
            assert_eq!(for_session(&store, SESSION), "", "{statement}");
        }
        let store = node();
        sql(&store, "UPDATE runs SET spec_json = ?1", "{broken");
        assert_eq!(for_session(&store, SESSION), "", "the run's Space");
        let store = node();
        sql(
            &store,
            "UPDATE node_theme SET app_rules = CAST(?1 AS BLOB)",
            "x",
        );
        assert_eq!(for_session(&store, SESSION), "", "the rules themselves");
        for table in ["spaces", "apps", "node_theme"] {
            let store = node();
            store
                .connection
                .lock()
                .expect("lock")
                .execute_batch(&format!(
                    "PRAGMA foreign_keys = OFF; ALTER TABLE {table} RENAME TO gone"
                ))
                .expect("rename");
            assert_eq!(for_session(&store, SESSION), "", "{table}");
        }
    }

    /// A session start reads them once and gives that to both places that write the skill, so
    /// an admin's change in between is for the next session (FA-R207).
    #[test]
    fn both_places_that_write_the_skill_get_the_same_text() {
        let store = node();
        let (first, second) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let rules = for_session(&store, SESSION);
        crate::pages_skill::seed(first.path(), &rules).expect("first");
        store
            .put_node_theme("admin", &Theme::default(), Some("Rupees."))
            .expect("changed");
        crate::pages_skill::seed(second.path(), &rules).expect("second");
        let guide = |dir: &tempfile::TempDir| {
            std::fs::read_to_string(dir.path().join("vam-pages/apps.md")).expect("guide")
        };
        assert_eq!(guide(&first), guide(&second));
        assert!(guide(&second).contains("\n> Always show amounts in euros.\n"));
        assert_eq!(for_session(&store, SESSION), "Rupees.");
    }

    /// `every_agent::here` is another test: it says no to this agent, which still gets the rules.
    #[test]
    fn an_agent_whose_old_policy_is_missing_still_gets_the_rules() {
        const POLICY: &str = "urn:vam:policy:local.vam.dev/acme/old";
        let mut spec = agent(None);
        spec.capability_policy = Some(vam_spec::v1::CapabilityPolicyRef {
            policy_ref: Some(vam_spec::v1::ResourceRef {
                resource_id: Some(vam_spec::v1::ResourceId {
                    urn: POLICY.to_string(),
                }),
                ..Default::default()
            }),
            ..Default::default()
        });
        let store = setup_agent(
            spec,
            draft_ver(),
            Some((POLICY, "permit (principal, action, resource);")),
        );
        sql(&store, "UPDATE policies SET urn = ?1", "urn:gone");
        with_rules_saved(&store);
        assert!(!crate::every_agent::here(&store, SESSION));
        assert_eq!(for_session(&store, SESSION), RULES);
    }
}
