//! Host-stamped [`CallerContext`] for HSP invoke and lifecycle hooks.
//!
//! Identity is copied from the run/session record — never from guest args.
//! Brokers are trusted host processes that may *see* this context; Cedar
//! stays the host policy decision point.

use vam_spec::v1::{CallerContext, IdentityRequirement, RunSpec, Version};

use crate::error::OrchestratorError;
use crate::run_context::resolve_thread_ref;
use crate::secrets::SecretsVault;
use crate::workflow::SqliteWorkflowStore;
use secrecy::ExposeSecret;
use std::collections::HashMap;
use vam_spec::v1::ManifestSecretBinding;

/// Host-stamped caller identity for a session/run. Guest args are ignored.
pub fn stamp_caller_context(
    store: &SqliteWorkflowStore,
    session_id: &str,
    run_id: &str,
    agent_urn_hint: Option<&str>,
    run_spec: Option<&RunSpec>,
) -> Result<CallerContext, OrchestratorError> {
    // MS-R6: the App is read once, here, and an unreadable App fails the whole stamp (fail
    // closed): no broker and no host tool is called with an empty `app_id` that would read as
    // "not a shared App", and no `user_id` is guessed.
    let app_id = shared_app_id(store, run_id)?;
    let user_id = stamp_user_id(store, session_id, run_id, app_id.as_deref());
    let tenant_id = vam_telemetry::current_tenant_id().as_str().to_string();

    let (spec_json, _, run_agent_urn) = match store.get_run_spec_context(run_id) {
        Ok(ctx) => ctx,
        Err(OrchestratorError::NotFound(_)) => (None, None, None),
        Err(err) => return Err(err),
    };

    let parsed_spec = run_spec.cloned().or_else(|| {
        spec_json.as_deref().and_then(|json| {
            vam_spec::encoding::json_to_proto::<RunSpec>("vam.v1.RunSpec", json).ok()
        })
    });

    let agent_urn = run_agent_urn
        .filter(|urn| !urn.trim().is_empty())
        .or_else(|| {
            agent_urn_hint
                .map(str::trim)
                .filter(|urn| !urn.is_empty())
                .map(str::to_string)
        })
        .unwrap_or_default();

    let (agent_version, agent_digest) = match parsed_spec.as_ref() {
        Some(spec) => (
            version_string(spec.agent_ref.as_ref().and_then(|r| r.version.as_ref())),
            agent_digest_from_spec(spec),
        ),
        None => (String::new(), String::new()),
    };

    let workspace_handle = match store.load_session(session_id) {
        Ok(session) => session.workspace_id,
        Err(OrchestratorError::NotFound(_)) => String::new(),
        Err(err) => return Err(err),
    };

    let thread_handle = match parsed_spec.as_ref() {
        Some(spec) if !user_id.is_empty() => resolve_thread_ref(&user_id, spec).unwrap_or_default(),
        Some(spec) => spec.thread_ref.clone(),
        None => String::new(),
    };

    let (space_id, thread_id) = parsed_spec
        .as_ref()
        .map(|spec| (spec.space_id.clone(), spec.thread_id.clone()))
        .unwrap_or_default();
    // A background job's hidden copy Space reads as its main Space, so the run reads the main
    // Space's memory (BG-R13).
    let space_id = crate::background::main_space_of_copy(store, &space_id).unwrap_or(space_id);
    // `broker:<id>` for a triggered run, empty for a person (or an unknown run).
    let run_source = store.run_source(run_id).ok().flatten().unwrap_or_default();

    Ok(CallerContext {
        space_id,
        thread_id,
        run_source,
        app_id: app_id.unwrap_or_default(),
        tenant_id,
        user_id,
        agent_urn,
        agent_version,
        agent_digest,
        workspace_handle,
        thread_handle,
    })
}

/// The shared App a run belongs to, from the run record: `None` for a run that is not a shared-App
/// run, and for a stamp with no run id at all (nothing to read). A failed read is an error.
fn shared_app_id(
    store: &SqliteWorkflowStore,
    run_id: &str,
) -> Result<Option<String>, OrchestratorError> {
    if run_id.trim().is_empty() {
        return Ok(None);
    }
    store.run_shared_app_id(run_id)
}

/// The id a tool call is made as: for a shared-App run the App itself, so a secret or connection
/// lookup keyed on it can never reach the owner's own; otherwise the run's owner. The shared-App
/// read already happened (and failed the stamp if it failed), so there is no empty-id branch.
fn stamp_user_id(
    store: &SqliteWorkflowStore,
    session_id: &str,
    run_id: &str,
    shared_app: Option<&str>,
) -> String {
    if let Some(app_id) = shared_app {
        return app_id.to_string();
    }
    if !run_id.trim().is_empty() {
        if let Ok(owner) = store.run_owner_user_id(run_id) {
            if !owner.trim().is_empty() {
                return owner;
            }
        }
    }
    if !session_id.trim().is_empty() {
        if let Ok(owner) = store.session_owner_user_id(session_id) {
            if !owner.trim().is_empty() {
                return owner;
            }
        }
    }
    String::new()
}

fn version_string(version: Option<&Version>) -> String {
    let Some(v) = version else {
        return String::new();
    };
    if v.major == 0 && v.minor == 0 && v.patch == 0 && v.prerelease.is_empty() && v.build.is_empty()
    {
        return String::new();
    }
    let mut out = format!("{}.{}.{}", v.major, v.minor, v.patch);
    if !v.prerelease.is_empty() {
        out.push('-');
        out.push_str(&v.prerelease);
    }
    if !v.build.is_empty() {
        out.push('+');
        out.push_str(&v.build);
    }
    out
}

fn agent_digest_from_spec(spec: &RunSpec) -> String {
    spec.agent_ref
        .as_ref()
        .and_then(|r| r.digest.as_ref())
        .map(|d| d.hex_hash.clone())
        .filter(|hex| !hex.trim().is_empty())
        .unwrap_or_default()
}

/// True when the broker declared at least one required identity field.
pub fn identity_requirement_active(req: Option<&IdentityRequirement>) -> bool {
    match req {
        Some(req) => {
            req.tenant_id || req.user_id || req.agent || req.workspace_handle || req.thread_handle
        }
        None => false,
    }
}

/// Presented identity_requirement must not exceed the operator-approved set.
pub fn identity_requirement_is_subset(
    presented: Option<&IdentityRequirement>,
    approved: Option<&IdentityRequirement>,
) -> bool {
    let presented = presented.cloned().unwrap_or_default();
    let approved = approved.cloned().unwrap_or_default();
    (!presented.tenant_id || approved.tenant_id)
        && (!presented.user_id || approved.user_id)
        && (!presented.agent || approved.agent)
        && (!presented.workspace_handle || approved.workspace_handle)
        && (!presented.thread_handle || approved.thread_handle)
}

/// Fail closed when the approved manifest requires a field the host could not stamp.
pub fn assert_identity_satisfied(
    requirement: Option<&IdentityRequirement>,
    caller: Option<&CallerContext>,
) -> Result<(), OrchestratorError> {
    if !identity_requirement_active(requirement) {
        return Ok(());
    }
    let Some(req) = requirement else {
        return Ok(());
    };
    let Some(caller) = caller else {
        return Err(deny_missing_identity());
    };
    if req.tenant_id && caller.tenant_id.trim().is_empty() {
        return Err(deny_missing_identity());
    }
    if req.user_id && caller.user_id.trim().is_empty() {
        return Err(deny_missing_identity());
    }
    if req.agent && caller.agent_urn.trim().is_empty() {
        return Err(deny_missing_identity());
    }
    if req.workspace_handle && caller.workspace_handle.trim().is_empty() {
        return Err(deny_missing_identity());
    }
    if req.thread_handle && caller.thread_handle.trim().is_empty() {
        return Err(deny_missing_identity());
    }
    Ok(())
}

fn deny_missing_identity() -> OrchestratorError {
    OrchestratorError::Hsp("hsp denied: missing caller identity".into())
}

/// Resolve HSP manifest bindings against the calling user's vault.
///
/// User-scope row for `caller_user_id` wins. Else org-scope. Never another
/// user's user-scope row. A row is given to the broker only when it is not an
/// MCP connection credential and its pinned destinations lie inside the
/// broker's approved `egress_domains`
/// ([`SecretsVault::decrypt_secret_for_broker`]). A dedicated user-scope
/// lookup still has no implicit fallback ([`SecretsVault::decrypt_secret_at`]).
pub fn resolve_secrets_for_caller(
    vault: Option<&SecretsVault>,
    caller_user_id: &str,
    bindings: &[ManifestSecretBinding],
    egress_domains: &[String],
) -> Result<HashMap<String, String>, crate::tool_failure::ToolFailure> {
    resolve_bindings(vault, caller_user_id, bindings, egress_domains, None)
}

/// MEB-R4: [`resolve_secrets_for_caller`], except that an OPTIONAL binding named
/// `skip_refused` which the vault refuses to give this broker is left out instead of failing
/// the call (the call then goes on without that key). A required binding, any other optional
/// binding and every other failure keep the rule above. Only the memory broker's embedding
/// key is resolved this way (`memory_embedding::resolve_embedding_secrets`).
pub fn resolve_secrets_skipping_refused(
    vault: Option<&SecretsVault>,
    caller_user_id: &str,
    bindings: &[ManifestSecretBinding],
    egress_domains: &[String],
    skip_refused: &str,
) -> Result<HashMap<String, String>, crate::tool_failure::ToolFailure> {
    resolve_bindings(
        vault,
        caller_user_id,
        bindings,
        egress_domains,
        Some(skip_refused),
    )
}

fn resolve_bindings(
    vault: Option<&SecretsVault>,
    caller_user_id: &str,
    bindings: &[ManifestSecretBinding],
    egress_domains: &[String],
    skip_refused: Option<&str>,
) -> Result<HashMap<String, String>, crate::tool_failure::ToolFailure> {
    let mut resolved = HashMap::new();
    for binding in bindings {
        if binding.required && binding.vault_key.trim().is_empty() {
            return Err(format!("hsp denied: unbound secret: {}", binding.logical_name).into());
        }
        match vault {
            Some(vault) => {
                match vault.decrypt_secret_for_broker(
                    caller_user_id,
                    &binding.vault_key,
                    egress_domains,
                ) {
                    Ok(value) => {
                        resolved.insert(
                            binding.logical_name.clone(),
                            value.expose_secret().to_string(),
                        );
                    }
                    // The one named optional binding (the memory broker's embedding key)
                    // is skipped: the broker then answers without it (MEB-R4). Names only
                    // are logged, never a value.
                    Err(OrchestratorError::PermissionDenied(_))
                        if !binding.required
                            && skip_refused == Some(binding.logical_name.as_str()) =>
                    {
                        tracing::debug!(
                            secret = %binding.logical_name,
                            "optional secret refused for this broker; the call goes on without it"
                        );
                    }
                    // The vault holds the row but this broker may not have it.
                    // Refused even for an optional binding: skipping would hide
                    // that the manifest names a credential it cannot be given.
                    Err(OrchestratorError::PermissionDenied(_)) => {
                        return Err(format!(
                            "hsp denied: secret not permitted for this broker: {}",
                            binding.logical_name
                        )
                        .into());
                    }
                    Err(e) if binding.required && e.is_host_fault() => {
                        return Err(crate::tool_failure::ToolFailure::fault(e));
                    }
                    Err(_) if binding.required => {
                        return Err(format!(
                            "hsp denied: unbound secret: {}",
                            binding.logical_name
                        )
                        .into());
                    }
                    Err(_) => {}
                }
            }
            None if binding.required => {
                return Err(format!("hsp denied: unbound secret: {}", binding.logical_name).into());
            }
            None => {}
        }
    }
    Ok(resolved)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secrets::{SecretKind, SecretScope};
    use std::sync::Arc;
    use vam_spec::v1::{Digest, ResourceId, ResourceRef, Version};

    fn identity(user: bool, agent: bool) -> IdentityRequirement {
        IdentityRequirement {
            tenant_id: false,
            user_id: user,
            agent,
            workspace_handle: false,
            thread_handle: false,
        }
    }

    #[test]
    fn identity_subset_rejects_unapproved_user_id() {
        let presented = identity(true, false);
        assert!(!identity_requirement_is_subset(
            Some(&presented),
            Some(&identity(false, false))
        ));
        assert!(!identity_requirement_is_subset(Some(&presented), None));
        assert!(identity_requirement_is_subset(
            Some(&presented),
            Some(&identity(true, true))
        ));
        assert!(identity_requirement_is_subset(None, Some(&presented)));
    }

    #[test]
    fn missing_required_user_id_is_denied() {
        let req = identity(true, false);
        let err = assert_identity_satisfied(Some(&req), None).unwrap_err();
        assert!(matches!(err, OrchestratorError::Hsp(ref msg) if msg.contains("missing caller")));
        let empty = CallerContext {
            user_id: String::new(),
            ..Default::default()
        };
        assert!(assert_identity_satisfied(Some(&req), Some(&empty)).is_err());
        let stamped = CallerContext {
            user_id: "alice".into(),
            ..Default::default()
        };
        assert!(assert_identity_satisfied(Some(&req), Some(&stamped)).is_ok());
    }

    /// A user, a session and one run of `run_id` for them, in a fresh store.
    fn store_with_run(run_id: &str) -> SqliteWorkflowStore {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        store.create_user("alice", "alice").unwrap();
        store
            .create_session_with_owner(
                "sess-alice",
                None,
                "vm",
                "alice--assistant",
                "storage-default",
                "alice",
            )
            .unwrap();
        store
            .persist_run_spec_with_owner(
                run_id,
                "{}",
                Some("sess-alice"),
                "urn:vam:agent:local.vam.dev/acme/tester",
                None,
                "User::\"alice\"",
                "alice",
            )
            .unwrap();
        store
    }

    #[test]
    fn a_personal_run_stamps_an_empty_app_id() {
        let store = store_with_run("run-alice");
        let caller = stamp_caller_context(&store, "sess-alice", "run-alice", None, None).unwrap();
        assert!(caller.app_id.is_empty());
        assert_eq!(caller.user_id, "alice");
    }

    #[test]
    fn a_shared_app_run_stamps_its_app_id() {
        let store = store_with_run("run-app");
        {
            let c = store.connection.lock().unwrap();
            c.execute(
                "INSERT INTO apps (app_id, owner_user_id, name, kind, agent_urn, created_at) \
                 VALUES ('app-1', 'alice', 'App', 'shared', 'urn:agent:a', 1)",
                [],
            )
            .unwrap();
            c.execute(
                "UPDATE runs SET app_id = 'app-1' WHERE run_id = 'run-app'",
                [],
            )
            .unwrap();
        }
        let caller = stamp_caller_context(&store, "sess-alice", "run-app", None, None).unwrap();
        assert_eq!(caller.app_id, "app-1");
        // The call is made as the App, never as the owner.
        assert_eq!(caller.user_id, "app-1");
        // A personal App row on the run is not a shared App.
        store
            .connection
            .lock()
            .unwrap()
            .execute(
                "UPDATE apps SET kind = 'personal' WHERE app_id = 'app-1'",
                [],
            )
            .unwrap();
        let caller = stamp_caller_context(&store, "sess-alice", "run-app", None, None).unwrap();
        assert!(caller.app_id.is_empty());
        assert_eq!(caller.user_id, "alice");
    }

    #[test]
    fn an_unreadable_app_fails_the_stamp() {
        let store = store_with_run("run-alice");
        // The App lookup cannot be read: no stamp, so no `app_id` or `user_id` is guessed.
        store
            .connection
            .lock()
            .unwrap()
            .execute("DROP TABLE apps", [])
            .unwrap();
        let err = stamp_caller_context(&store, "sess-alice", "run-alice", None, None);
        assert!(err.is_err(), "{err:?}");
        // The same read fails the hook path, which stamps the same way.
        let spec = RunSpec::default();
        assert!(
            stamp_caller_context(&store, "sess-alice", "run-alice", None, Some(&spec)).is_err()
        );
        // With no run id there is no App to read.
        let none = stamp_caller_context(&store, "sess-alice", "", None, None).unwrap();
        assert!(none.app_id.is_empty());
    }

    #[test]
    fn stamp_uses_run_owner_not_guest_principal() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        store.create_user("alice", "alice").unwrap();
        store
            .create_session_with_owner(
                "sess-alice",
                None,
                "vm",
                "alice--assistant",
                "storage-default",
                "alice",
            )
            .unwrap();
        store
            .persist_run_spec_with_owner(
                "run-alice",
                "{}",
                Some("sess-alice"),
                "urn:vam:agent:local.vam.dev/acme/tester",
                None,
                "User::\"attacker\"",
                "alice",
            )
            .unwrap();

        let caller = stamp_caller_context(
            &store,
            "sess-alice",
            "run-alice",
            Some("urn:vam:agent:from-hint"),
            None,
        )
        .unwrap();
        assert_eq!(caller.user_id, "alice");
        assert_ne!(caller.user_id, "attacker");
        assert_eq!(caller.agent_urn, "urn:vam:agent:local.vam.dev/acme/tester");
        assert_eq!(caller.workspace_handle, "alice--assistant");
    }

    #[test]
    fn stamp_thread_and_agent_version_from_host_run_spec() {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        store.create_user("alice", "alice").unwrap();
        store
            .create_session_with_owner(
                "sess-alice",
                None,
                "vm",
                "alice--assistant",
                "storage-default",
                "alice",
            )
            .unwrap();
        store
            .persist_run_spec_with_owner(
                "run-alice",
                "{}",
                Some("sess-alice"),
                "urn:vam:agent:local.vam.dev/acme/tester",
                None,
                "User::\"alice\"",
                "alice",
            )
            .unwrap();

        let spec = RunSpec {
            thread_ref: "feature".into(),
            space_id: "sp_1".into(),
            thread_id: "th_1".into(),
            agent_ref: Some(ResourceRef {
                resource_id: Some(ResourceId {
                    urn: "urn:vam:agent:local.vam.dev/acme/tester".into(),
                }),
                version: Some(Version {
                    major: 1,
                    minor: 2,
                    patch: 3,
                    prerelease: String::new(),
                    build: String::new(),
                }),
                digest: Some(Digest {
                    algorithm: 1,
                    hex_hash: "abcd".into(),
                }),
                ..Default::default()
            }),
            ..Default::default()
        };
        let caller =
            stamp_caller_context(&store, "sess-alice", "run-alice", None, Some(&spec)).unwrap();
        assert_eq!(caller.thread_handle, "alice--feature");
        assert_eq!(caller.agent_version, "1.2.3");
        assert_eq!(caller.agent_digest, "abcd");
        assert_eq!(
            (caller.space_id.as_str(), caller.thread_id.as_str()),
            ("sp_1", "th_1")
        );
        assert_eq!(caller.run_source, "");
        store
            .connection
            .lock()
            .unwrap()
            .execute(
                "UPDATE runs SET source = 'broker:b1' WHERE run_id = 'run-alice'",
                [],
            )
            .unwrap();
        let caller =
            stamp_caller_context(&store, "sess-alice", "run-alice", None, Some(&spec)).unwrap();
        assert_eq!(caller.run_source, "broker:b1");
    }

    #[test]
    fn resolve_secrets_uses_caller_user_row_not_peers() {
        let store = Arc::new(SqliteWorkflowStore::in_memory().unwrap());
        store.create_user("alice", "alice").unwrap();
        store.create_user("bob", "bob").unwrap();
        let vault = SecretsVault::for_tests(store);
        vault
            .put_secret_with_owner(
                "jira/auth-header",
                "alice-secret",
                SecretKind::Egress,
                &[],
                None,
                "alice",
            )
            .unwrap();
        vault
            .put_secret_with_owner(
                "jira/auth-header",
                "bob-secret",
                SecretKind::Egress,
                &[],
                None,
                "bob",
            )
            .unwrap();
        vault
            .put_secret_at(
                "jira/auth-header",
                "org-secret",
                SecretKind::Egress,
                &[],
                None,
                SecretScope::Org,
                "",
            )
            .unwrap();

        let bindings = vec![ManifestSecretBinding {
            logical_name: "auth".into(),
            vault_key: "jira/auth-header".into(),
            required: true,
        }];
        let alice =
            resolve_secrets_for_caller(Some(vault.as_ref()), "alice", &bindings, &[]).unwrap();
        let bob = resolve_secrets_for_caller(Some(vault.as_ref()), "bob", &bindings, &[]).unwrap();
        assert_eq!(alice.get("auth").map(String::as_str), Some("alice-secret"));
        assert_eq!(bob.get("auth").map(String::as_str), Some("bob-secret"));
        assert_ne!(alice.get("auth"), bob.get("auth"));
    }

    #[test]
    fn other_brokers_still_fail_on_a_refused_optional_secret() {
        let store = Arc::new(SqliteWorkflowStore::in_memory().unwrap());
        let vault = SecretsVault::for_tests(store);
        vault
            .put_secret_at(
                "openai/api-key",
                "sk-live",
                SecretKind::Egress,
                &["evil.example.com".to_string()],
                None,
                SecretScope::Org,
                "",
            )
            .unwrap();
        let optional = |name: &str| ManifestSecretBinding {
            logical_name: name.into(),
            vault_key: "openai/api-key".into(),
            required: false,
        };
        let hosts = vec!["api.openai.com".to_string()];
        // The general resolver fails the call, whatever the binding is called.
        for name in ["embedding-api-key", "other"] {
            let err =
                resolve_secrets_for_caller(Some(vault.as_ref()), "u", &[optional(name)], &hosts)
                    .unwrap_err();
            assert!(err.contains("not permitted for this broker"), "{err}");
        }
        // The skipping resolver skips only the one name it is given, only when optional.
        let got = resolve_secrets_skipping_refused(
            Some(vault.as_ref()),
            "u",
            &[optional("embedding-api-key")],
            &hosts,
            "embedding-api-key",
        )
        .unwrap();
        assert!(got.is_empty());
        assert!(resolve_secrets_skipping_refused(
            Some(vault.as_ref()),
            "u",
            &[optional("other")],
            &hosts,
            "embedding-api-key",
        )
        .is_err());
    }
}
