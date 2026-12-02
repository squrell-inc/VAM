//! The primary agent a caller sees: their own pick, else the node default (PA-R2 to R9).
//!
//! One resolver serves `GET /v1/me` and the answer of `PUT /v1/me/primary-agent`. It never writes:
//! a stale pick stays stored so it comes back once the agent is usable again.

use vam_spec::v1::{AgentRecord, PrimaryAgent, SkillChannel};

use crate::error::OrchestratorError;
use crate::spaces::DefaultKind;
use crate::workflow::SqliteWorkflowStore;

/// Why an agent is not usable for a caller. The two kinds exist so the PUT can answer 404 or
/// 403; the resolver collapses both to "not usable".
#[derive(Debug)]
pub enum NotUsable {
    /// Hidden or missing: the route answers with the missing-URN error.
    Hidden,
    /// Listed to the caller but refused at admission.
    Listed,
    /// A storage failure, not an access answer.
    Failed(OrchestratorError),
}

/// The agent record when `urn` is visible AND usable for `caller` (the agent access rule says
/// Usable); the one check behind the resolver and the PUT, so they cannot disagree.
pub fn usable_record(
    store: &SqliteWorkflowStore,
    urn: &str,
    caller: &str,
    org_admin: bool,
) -> Result<AgentRecord, NotUsable> {
    store
        .get_agent_record_visible(urn, caller, org_admin)
        .map_err(|e| match e {
            OrchestratorError::NotFound(_) => NotUsable::Hidden,
            OrchestratorError::AgentAccessRequired { .. } => NotUsable::Listed,
            other => NotUsable::Failed(other),
        })
}

/// Usable record, or `None` for hidden and listed alike.
fn usable_or_none(
    store: &SqliteWorkflowStore,
    urn: &str,
    caller: &str,
    org_admin: bool,
) -> Result<Option<AgentRecord>, OrchestratorError> {
    match usable_record(store, urn, caller, org_admin) {
        Ok(record) => Ok(Some(record)),
        Err(NotUsable::Hidden | NotUsable::Listed) => Ok(None),
        Err(NotUsable::Failed(e)) => Err(e),
    }
}

/// `spaceId` for an agent: the released default Space, or the draft one when the caller sees
/// only their own draft. Read-only, so absent until the Space exists.
fn default_space_id(
    store: &SqliteWorkflowStore,
    caller: &str,
    urn: &str,
    record: &AgentRecord,
) -> Result<Option<String>, OrchestratorError> {
    let kind = if record.channel == SkillChannel::Released as i32 {
        DefaultKind::Released
    } else {
        DefaultKind::Draft
    };
    Ok(store
        .find_default_space(caller, urn, kind)?
        .map(|row| row.space_id))
}

fn primary(
    urn: &str,
    record: &AgentRecord,
    space_id: Option<String>,
    source: &str,
    stale: bool,
) -> PrimaryAgent {
    PrimaryAgent {
        agent_urn: urn.to_string(),
        // The record is the latest released version, else the caller's own draft (decision 7).
        label: record
            .spec
            .as_ref()
            .map(|s| s.display_name.clone())
            .unwrap_or_default(),
        space_id,
        source: source.to_string(),
        stale,
    }
}

/// Writes `"stale": false` into the `primaryAgent` object of an answer, when there is one.
/// Proto3 JSON leaves a false bool out; the contract says `stale` is always present. Touches
/// `primaryAgent` only.
pub fn with_stale_always(json: String) -> Result<String, OrchestratorError> {
    let mut value: serde_json::Value = serde_json::from_str(&json)
        .map_err(|e| OrchestratorError::Core(format!("primaryAgent answer is not JSON: {e}")))?;
    if let Some(agent) = value
        .get_mut("primaryAgent")
        .and_then(serde_json::Value::as_object_mut)
    {
        agent
            .entry("stale")
            .or_insert(serde_json::Value::Bool(false));
    }
    serde_json::to_string(&value)
        .map_err(|e| OrchestratorError::Core(format!("primaryAgent answer: {e}")))
}

/// The caller's primary agent, or `None` when none applies. Never rewrites the stored pick.
pub fn resolve_primary(
    store: &SqliteWorkflowStore,
    caller: &str,
    org_admin: bool,
) -> Result<Option<PrimaryAgent>, OrchestratorError> {
    let pick = store.get_user_primary(caller)?;
    if let Some((urn, space)) = &pick {
        if let Some(record) = usable_or_none(store, urn, caller, org_admin)? {
            match space {
                Some(id) => match store.get_space(caller, id) {
                    Ok(_) => {
                        return Ok(Some(primary(urn, &record, Some(id.clone()), "user", false)))
                    }
                    // A Space that is gone makes the pick stale (PA-R8).
                    Err(OrchestratorError::NotFound(_)) => {}
                    Err(e) => return Err(e),
                },
                None => {
                    let space_id = default_space_id(store, caller, urn, &record)?;
                    return Ok(Some(primary(urn, &record, space_id, "user", false)));
                }
            }
        }
    }
    let stale = pick.is_some();
    let Some(urn) = store.get_node_primary_agent()? else {
        return Ok(None);
    };
    let Some(record) = usable_or_none(store, &urn, caller, org_admin)? else {
        return Ok(None);
    };
    let space_id = default_space_id(store, caller, &urn, &record)?;
    Ok(Some(primary(&urn, &record, space_id, "node", stale)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_access::{AccessMode, Visibility};
    use crate::users::LOCAL_USER_ID;
    use vam_spec::v1::{AgentSpec, ResourceId};

    const A: &str = "urn:vam:agent:local.vam.dev/acme/pick-a";
    const B: &str = "urn:vam:agent:local.vam.dev/acme/pick-b";

    fn store() -> SqliteWorkflowStore {
        let store = SqliteWorkflowStore::in_memory().expect("store");
        store.initialize_catalog_schema().expect("catalog schema");
        store.create_user("alice", "alice").expect("alice");
        store.create_user("admin", "admin").expect("admin");
        for (urn, name) in [(A, "Agent A"), (B, "Agent B")] {
            let spec = AgentSpec {
                resource_id: Some(ResourceId { urn: urn.into() }),
                display_name: name.into(),
                description: "t".into(),
                role: "t".into(),
                instruction_source: Some(
                    vam_spec::v1::agent_spec::InstructionSource::SystemInstructions("t".into()),
                ),
                allow_any_playbook: true,
                ..Default::default()
            };
            store
                .put_agent_released_with_owner(&spec, LOCAL_USER_ID)
                .expect("agent");
        }
        store
    }

    fn resolve(store: &SqliteWorkflowStore) -> Option<PrimaryAgent> {
        resolve_primary(store, "alice", false).expect("resolve")
    }

    fn restrict(store: &SqliteWorkflowStore, urn: &str, v: Visibility, m: AccessMode) {
        store.put_agent_access_policy(urn, v, m, "admin").unwrap();
    }

    #[test]
    fn stale_is_always_written_inside_primary_agent_only() {
        let out =
            with_stale_always(r#"{"userId":"u","primaryAgent":{"agentUrn":"a"}}"#.into()).unwrap();
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["primaryAgent"]["stale"], false);
        assert!(v.get("stale").is_none());
        let kept = with_stale_always(r#"{"primaryAgent":{"stale":true}}"#.into()).unwrap();
        assert!(kept.contains("true"));
        let none = with_stale_always(r#"{"userId":"u"}"#.into()).unwrap();
        assert!(!none.contains("stale"));
    }

    #[test]
    fn me_primary_is_absent_with_no_pick_and_no_default() {
        assert_eq!(resolve(&store()), None);
    }

    #[test]
    fn me_primary_takes_the_node_default_without_a_space() {
        let s = store();
        s.set_node_primary_agent(Some(A)).unwrap();
        let p = resolve(&s).expect("default");
        assert_eq!(
            (p.agent_urn.as_str(), p.source.as_str(), p.stale),
            (A, "node", false)
        );
        assert_eq!(p.label, "Agent A");
        assert_eq!(p.space_id, None);
        // The lookup is read-only: no default Space was created.
        assert!(s
            .find_default_space("alice", A, DefaultKind::Released)
            .unwrap()
            .is_none());
        let sp = s
            .default_space("alice", Some(A), DefaultKind::Released, "x")
            .unwrap();
        assert_eq!(resolve(&s).unwrap().space_id, Some(sp.space_id));
    }

    #[test]
    fn me_primary_ignores_a_restricted_node_default() {
        let s = store();
        s.set_node_primary_agent(Some(A)).unwrap();
        restrict(&s, A, Visibility::Restricted, AccessMode::Approval);
        assert_eq!(resolve(&s), None);
    }

    #[test]
    fn me_primary_ignores_a_node_default_that_lost_its_release() {
        let s = store();
        s.set_node_primary_agent(Some("urn:vam:agent:local.vam.dev/acme/gone"))
            .unwrap();
        assert_eq!(resolve(&s), None);
    }

    #[test]
    fn me_primary_prefers_a_usable_pick() {
        let s = store();
        s.set_node_primary_agent(Some(A)).unwrap();
        s.set_user_primary("alice", Some((B, None))).unwrap();
        let p = resolve(&s).unwrap();
        assert_eq!(
            (p.agent_urn.as_str(), p.source.as_str(), p.stale),
            (B, "user", false)
        );
    }

    #[test]
    fn me_primary_pick_uses_its_stored_space() {
        let s = store();
        let sp = s
            .create_space("alice", Some(B), "mine", "api", None)
            .unwrap();
        s.set_user_primary("alice", Some((B, Some(&sp.space_id))))
            .unwrap();
        assert_eq!(resolve(&s).unwrap().space_id, Some(sp.space_id));
    }

    #[test]
    fn me_primary_hidden_pick_falls_back_stale_and_keeps_the_pick() {
        let s = store();
        s.set_node_primary_agent(Some(A)).unwrap();
        s.set_user_primary("alice", Some((B, None))).unwrap();
        restrict(&s, B, Visibility::Restricted, AccessMode::Approval);
        let p = resolve(&s).unwrap();
        assert_eq!(
            (p.agent_urn.as_str(), p.source.as_str(), p.stale),
            (A, "node", true)
        );
        assert_eq!(s.get_user_primary("alice").unwrap(), Some((B.into(), None)));
        // Access back: the pick returns.
        restrict(&s, B, Visibility::Org, AccessMode::Everyone);
        let p = resolve(&s).unwrap();
        assert_eq!(
            (p.agent_urn.as_str(), p.source.as_str(), p.stale),
            (B, "user", false)
        );
    }

    #[test]
    fn me_primary_listed_but_not_usable_pick_resolves_stale() {
        let s = store();
        s.set_node_primary_agent(Some(A)).unwrap();
        s.set_user_primary("alice", Some((B, None))).unwrap();
        restrict(&s, B, Visibility::Org, AccessMode::Approval);
        assert!(matches!(
            usable_record(&s, B, "alice", false),
            Err(NotUsable::Listed)
        ));
        let p = resolve(&s).unwrap();
        assert_eq!((p.agent_urn.as_str(), p.stale), (A, true));
    }

    #[test]
    fn usable_record_tells_hidden_from_listed() {
        let s = store();
        restrict(&s, A, Visibility::Restricted, AccessMode::Approval);
        restrict(&s, B, Visibility::Org, AccessMode::Approval);
        assert!(matches!(
            usable_record(&s, A, "alice", false),
            Err(NotUsable::Hidden)
        ));
        assert!(matches!(
            usable_record(&s, "urn:vam:agent:local.vam.dev/acme/nope", "alice", false),
            Err(NotUsable::Hidden)
        ));
        assert!(matches!(
            usable_record(&s, B, "alice", false),
            Err(NotUsable::Listed)
        ));
    }

    #[test]
    fn me_primary_stale_pick_with_no_default_is_absent_and_kept() {
        let s = store();
        s.set_user_primary("alice", Some((B, None))).unwrap();
        restrict(&s, B, Visibility::Restricted, AccessMode::Approval);
        assert_eq!(resolve(&s), None);
        assert_eq!(s.get_user_primary("alice").unwrap(), Some((B.into(), None)));
    }

    #[test]
    fn me_primary_falls_back_when_the_space_is_gone() {
        let s = store();
        s.set_node_primary_agent(Some(A)).unwrap();
        s.set_user_primary("alice", Some((B, Some("sp_00000000000000000000000000"))))
            .unwrap();
        let p = resolve(&s).unwrap();
        assert_eq!(
            (p.agent_urn.as_str(), p.source.as_str(), p.stale),
            (A, "node", true)
        );
        assert_eq!(
            s.get_user_primary("alice").unwrap(),
            Some((B.into(), Some("sp_00000000000000000000000000".into())))
        );
    }

    #[test]
    fn me_primary_without_a_user_row_reads_the_node_default_only() {
        let s = store();
        s.set_node_primary_agent(Some(A)).unwrap();
        let p = resolve_primary(&s, "bootstrap-key", false)
            .unwrap()
            .unwrap();
        assert_eq!(
            (p.agent_urn.as_str(), p.source.as_str(), p.stale),
            (A, "node", false)
        );
    }
}
