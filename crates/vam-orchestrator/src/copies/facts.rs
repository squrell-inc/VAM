//! What a list says besides the data: people, and for each app its page, workspace and agent
//! (DS-R616, R617, R618).

use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use sha2::{Digest, Sha256};
use vam_storage::copy_format::{
    hex, AgentFacts, DataSetFacts, Needs, PageFacts, Person, SharedApp, WorkspaceFacts,
};

use crate::agent_access::{agent_access_on, read_policy, AccessMode, AgentAccess, Visibility};
use crate::error::OrchestratorError;
use crate::page_share::is_nameable_user_id;
use crate::pages::{page_from_row, PageRow, PAGE_COLUMNS};
use crate::workflow::SqliteWorkflowStore;

/// A checksum of anything that goes into a list, to see whether it changed.
pub(crate) fn digest(facts: &impl Serialize) -> Result<String, OrchestratorError> {
    let json = serde_json::to_vec(facts)
        .map_err(|e| OrchestratorError::Core(format!("facts of a copy: {e}")))?;
    Ok(hex(&Sha256::digest(json)))
}

/// Everybody except VAM's built-in users.
pub(crate) fn people_in(conn: &Connection) -> rusqlite::Result<Vec<Person>> {
    let mut stmt = conn.prepare(
        "SELECT user_id, username, display_name, namespace, tenant_id, role, password_hash,
                password_updated_at, created_at, deactivated_at
         FROM users ORDER BY user_id",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok(Person {
            user_id: r.get(0)?,
            username: r.get(1)?,
            display_name: r.get(2)?,
            namespace: r.get(3)?,
            tenant_id: r.get(4)?,
            role: r.get(5)?,
            password_hash: r.get(6)?,
            password_updated_at: r.get(7)?,
            created_at: r.get(8)?,
            deactivated_at: r.get(9)?,
        })
    })?;
    let mut people = rows.collect::<rusqlite::Result<Vec<_>>>()?;
    people.retain(|person| is_nameable_user_id(&person.user_id));
    Ok(people)
}

/// What an app's list says besides the data.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AppFacts {
    pub page: PageFacts,
    pub workspace: WorkspaceFacts,
    pub agent: AgentFacts,
    pub data_set: DataSetFacts,
    /// Where the published files are. Not in the list.
    #[serde(skip)]
    pub manifest_hash: String,
}

impl AppFacts {
    /// The people it names that VAM knows. One of them missing later means a lost row, because
    /// VAM never deletes a user (DS-R634).
    pub(super) fn people(&self, known: &[Person]) -> Vec<String> {
        let names = |id: &String| {
            let one = [
                &self.page.owner_user_id,
                &self.workspace.owner_user_id,
                &self.agent.owner_user_id,
            ];
            let more = self.page.audience_user_ids.iter();
            let mut all = one.into_iter().chain(more).chain(&self.agent.user_ids);
            all.any(|name| name == id)
        };
        let ids = known.iter().map(|person| person.user_id.clone());
        ids.filter(names).collect()
    }
}

/// An app whose own rows can't be understood has no facts, and the others go on (DS-R639). A
/// database that doesn't answer stays an error.
pub(crate) fn only_this_app(e: OrchestratorError) -> Result<Option<AppFacts>, OrchestratorError> {
    use OrchestratorError::{Database, StorageUnavailable};
    match e {
        StorageUnavailable | Database(rusqlite::Error::SqliteFailure(..)) => Err(e),
        e => {
            tracing::warn!("copies: the rows of an app can't be read: {e}");
            Ok(None)
        }
    }
}

/// The facts of an app, or `None` when a row that they need is gone.
pub(crate) fn of_app(
    store: &SqliteWorkflowStore,
    page_id: &str,
) -> Result<Option<AppFacts>, OrchestratorError> {
    let (page, version, data_set, workspace, agent_urn) = {
        let conn = store.pages_conn()?;
        let sql = format!("SELECT {PAGE_COLUMNS} FROM pages WHERE page_id = ?1");
        let Some(page) = conn.query_row(&sql, [page_id], page_from_row).optional()? else {
            return Ok(None);
        };
        let data_set = conn
            .query_row(
                "SELECT folder, created_at FROM data_sets WHERE page_id = ?1",
                [page_id],
                |r| {
                    Ok(DataSetFacts {
                        folder: r.get(0)?,
                        created_at: r.get(1)?,
                    })
                },
            )
            .optional()?;
        let version: Option<(String, i64)> = conn
            .query_row(
                "SELECT manifest_hash, created_at FROM page_versions
                 WHERE page_id = ?1 AND version = ?2",
                params![page_id, page.current_version],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let space = workspace_in(&conn, &page.space_id)?;
        let (Some(data_set), Some(version), Some((workspace, bound))) = (data_set, version, space)
        else {
            return Ok(None);
        };
        // The agent that a press starts: the workspace's, else the page's.
        let agent_urn = bound.unwrap_or_else(|| page.agent_urn.clone());
        (page, version, data_set, workspace, agent_urn)
    };
    let mut audience_user_ids = match page.audience.as_str() {
        // With `org`, only an app keeps names beside the company (team-apps TA-R61).
        "users" | "org" => store.page_audience_user_ids(page_id)?,
        _ => Vec::new(),
    };
    audience_user_ids.sort();
    let org_level = store.page_org_level(page_id)?;
    let audience_levels = store.page_audience_levels(page_id)?;
    let approvers = store.page_approvers(page_id)?;
    let agent = agent_of(store, &page, &agent_urn, &audience_user_ids)?;
    Ok(Some(AppFacts {
        page: PageFacts {
            page_id: page.page_id,
            owner_user_id: page.owner_user_id,
            path: page.path,
            title: page.title,
            size: page.size.map(|size| size.old_name().to_string()),
            refresh_note: page.refresh_note,
            version: page.current_version,
            version_created_at: version.1,
            created_at: page.created_at,
            updated_at: page.updated_at,
            template_scope: page.template_scope,
            audience: page.audience,
            audience_user_ids,
            org_level: org_level.map(|level| level.as_str().to_string()),
            audience_levels,
            approvers,
        },
        workspace,
        agent,
        data_set,
        manifest_hash: version.0,
    }))
}

/// A workspace and the agent it is bound to.
fn workspace_in(
    conn: &Connection,
    space_id: &str,
) -> rusqlite::Result<Option<(WorkspaceFacts, Option<String>)>> {
    let space = conn
        .query_row(
            "SELECT label, owner_user_id, app_id, agent_urn, app_place_of IS NOT NULL
             FROM spaces WHERE space_id = ?1",
            [space_id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, bool>(4)?,
                ))
            },
        )
        .optional()?;
    let Some((label, owner_user_id, app_id, agent_urn, app_place)) = space else {
        return Ok(None);
    };
    let app = conn
        .query_row(
            "SELECT app_id, name, kind, owner_user_id, created_at, deactivated_at, retention_json,
                    stage
             FROM apps WHERE app_id = ?1",
            [app_id],
            |r| {
                let retention: Option<String> = r.get(6)?;
                Ok(SharedApp {
                    app_id: r.get(0)?,
                    name: r.get(1)?,
                    kind: r.get(2)?,
                    owner_user_id: r.get(3)?,
                    created_at: r.get(4)?,
                    deactivated_at: r.get(5)?,
                    retention: retention.and_then(|json| serde_json::from_str(&json).ok()),
                    stage: r.get(7)?,
                })
            },
        )
        .optional()?;
    let ref_key = conn
        .query_row(
            "SELECT idempotency_key FROM space_create_keys WHERE space_id = ?1",
            [space_id],
            |r| r.get(0),
        )
        .optional()?;
    let facts = WorkspaceFacts {
        space_id: space_id.to_string(),
        label,
        owner_user_id,
        app,
        ref_key,
        app_place,
    };
    Ok(Some((facts, agent_urn.filter(|urn| !urn.is_empty()))))
}

fn agent_of(
    store: &SqliteWorkflowStore,
    page: &PageRow,
    urn: &str,
    audience: &[String],
) -> Result<AgentFacts, OrchestratorError> {
    let owner = page.owner_user_id.as_str();
    let (record, visibility, mode, user_ids) = {
        let conn = store.pages_conn()?;
        let record = match crate::catalog::agent_record_admitted_on(&conn, urn, owner, true) {
            Ok(record) => Some(record),
            // An agent that isn't installed any more: its name is all there is.
            Err(OrchestratorError::NotFound(_)) => None,
            Err(e) => return Err(e),
        };
        let policy = read_policy(&conn, urn)?;
        let (visibility, mode) = policy.map_or((Visibility::Org, AccessMode::Everyone), |p| {
            (p.visibility, p.mode)
        });
        let people = match page.audience.as_str() {
            "org" => {
                let mut people = people_in(&conn)?;
                people.retain(|person| person.deactivated_at.is_none());
                people.into_iter().map(|person| person.user_id).collect()
            }
            _ => audience.to_vec(),
        };
        let mut user_ids = Vec::new();
        for person in people.into_iter().chain([owner.to_string()]) {
            let own_draft = record.as_ref().is_some_and(|r| {
                r.owner_user_id == person
                    && r.version.as_ref().is_some_and(|v| !v.prerelease.is_empty())
            });
            if agent_access_on(&conn, urn, &person, false, own_draft)? == AgentAccess::Usable {
                user_ids.push(person);
            }
        }
        user_ids.sort();
        user_ids.dedup();
        (record, visibility, mode, user_ids)
    };
    // After a restore the copy that was brought back knows the agent until it is installed again
    // (DS-R718). So does the next copy, or a second restore would lose its machine.
    if record.is_none() {
        let known = super::restored::waiting_agent(&*store.pages_conn()?, &page.page_id)?;
        if let Some(known) = known.filter(|known| known.urn == urn) {
            return Ok(AgentFacts {
                visibility: visibility.as_str().to_string(),
                access_mode: mode.as_str().to_string(),
                user_ids,
                ..known
            });
        }
    }
    let spec = record.as_ref().and_then(|record| record.spec.as_ref());
    let version = record.as_ref().and_then(|record| record.version.as_ref());
    let size = spec.and_then(|spec| spec.resource_requirements.as_ref());
    let vm_size = size.map_or_else(
        || serde_json::json!({}),
        |size| {
            serde_json::json!({
                "vcpuCount": size.vcpu_count,
                "memoryMib": size.memory_mib,
                "storageGib": size.storage_gib,
                "networkMode": size.network_mode().as_str_name(),
            })
        },
    );
    Ok(AgentFacts {
        urn: urn.to_string(),
        display_name: spec
            .map(|spec| spec.display_name.clone())
            .unwrap_or_default(),
        version: version.map_or(page.agent_version.clone(), crate::security::version_text),
        owner_user_id: record
            .as_ref()
            .map(|r| r.owner_user_id.clone())
            .unwrap_or_default(),
        image_ref: spec
            .and_then(|spec| spec.image_ref.as_ref())
            .and_then(vam_spec::image_ref::ref_to_short),
        vm_size,
        visibility: visibility.as_str().to_string(),
        access_mode: mode.as_str().to_string(),
        user_ids,
        needs: match spec {
            Some(spec) => needs_of(store, spec, owner)?,
            None => Needs::default(),
        },
    })
}

/// The names of the passwords and connections that an agent's skills ask for.
fn needs_of(
    store: &SqliteWorkflowStore,
    spec: &vam_spec::v1::AgentSpec,
    owner: &str,
) -> Result<Needs, OrchestratorError> {
    let named: Vec<(String, String)> = spec.skill_refs.iter().map(name_of).collect();
    let key = digest(&(named, owner))?;
    let known = &store.copies_line.needs;
    if let Some(needs) = known.lock().unwrap_or_else(|p| p.into_inner()).get(&key) {
        return Ok(needs.clone());
    }
    let mut needs = Needs::default();
    for skill in &spec.skill_refs {
        // A skill that can't be read leaves out its names. It must not hold up an app's data.
        let manifest = crate::skill_package_resolve::skill_manifest_of(store, skill, owner);
        let Ok(Some(manifest)) = manifest else {
            continue;
        };
        if !manifest.requires_connector.is_empty() {
            needs.connections.push(manifest.requires_connector.clone());
        }
        let secrets = crate::secret_requirements::collect_skill_requirements(&[manifest]);
        needs
            .passwords
            .extend(secrets.into_iter().map(|secret| secret.name));
    }
    for names in [&mut needs.passwords, &mut needs.connections] {
        names.sort();
        names.dedup();
    }
    known
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(key, needs.clone());
    Ok(needs)
}

fn name_of(skill: &vam_spec::v1::ResourceRef) -> (String, String) {
    let id = skill.resource_id.as_ref();
    let version = skill.version.as_ref();
    (
        id.map(|id| id.urn.clone()).unwrap_or_default(),
        version
            .map(crate::security::version_text)
            .unwrap_or_default(),
    )
}
