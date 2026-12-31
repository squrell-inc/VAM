//! The App limit: a forbid-only Cedar policy set that can only take authority away from runs of
//! one shared App (design `vam-apps-spaces.md`, Phase 5).
//!
//! A limit is accepted only when every policy is a plain `forbid` whose principal is exactly
//! `in App::"<this app>"`, has no `unless` clause and no template slot, and the set passes the
//! strict schema validation. Anything that could widen authority (a `permit`, an `unless`, a
//! scope that names another App or no App) is refused with a message the owner can read.

use crate::engine::{CedarPolicyEngine, DEFAULT_CEDAR_SCHEMA};
use crate::path_rules::FolderSearch;
use crate::pdp::{
    DecisionOutcome, EvaluationContext, EvaluationRequest, PolicyDecisionPoint, PolicyMode,
};
use cedar_policy::{
    Effect, EntityUid, PolicySet, PrincipalConstraint, Schema, ValidationMode, Validator,
};
use sha2::{Digest, Sha256};
use std::str::FromStr;
use std::sync::Arc;

/// Longest limit text accepted, in bytes.
pub const APP_LIMIT_MAX_BYTES: usize = 16 * 1024;

/// A limit that passed [`validate_app_limit`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedLimit {
    pub policy_count: usize,
    /// `sha256:<hex>` of the exact text.
    pub digest: String,
}

/// `sha256:<hex>` of a limit text.
pub fn limit_digest(text: &str) -> String {
    format!("sha256:{}", hex_lower(&Sha256::digest(text.as_bytes())))
}

fn hex_lower(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Checks a limit for `app_id`. The error text names the first problem.
pub fn validate_app_limit(text: &str, app_id: &str) -> Result<ValidatedLimit, String> {
    if text.trim().is_empty() {
        return Err("the limit is empty; use clear to remove it".into());
    }
    if text.len() > APP_LIMIT_MAX_BYTES {
        return Err(format!("the limit is over {APP_LIMIT_MAX_BYTES} bytes"));
    }
    let set = PolicySet::from_str(text).map_err(|e| format!("the limit does not parse: {e}"))?;
    if set.templates().next().is_some() {
        return Err("a limit cannot use policy templates".into());
    }
    let own = EntityUid::from_str(&format!("App::\"{app_id}\""))
        .map_err(|e| format!("invalid App id: {e}"))?;
    let mut count = 0usize;
    for policy in set.policies() {
        count += 1;
        let n = count;
        if policy.effect() != Effect::Forbid {
            return Err(format!(
                "policy {n} is a permit; a limit may only forbid, never add authority"
            ));
        }
        match policy.principal_constraint() {
            PrincipalConstraint::In(_) => {
                let json = policy
                    .to_json()
                    .map_err(|e| format!("policy {n} cannot be read: {e}"))?;
                let uid = json
                    .pointer("/principal/entity")
                    .map(|e| {
                        format!(
                            "{}::{:?}",
                            e["type"].as_str().unwrap_or_default(),
                            e["id"].as_str().unwrap_or_default()
                        )
                    })
                    .unwrap_or_default();
                if json.pointer("/principal/op").and_then(|v| v.as_str()) != Some("in")
                    || uid != format!("{}::{:?}", own.type_name(), app_id)
                {
                    return Err(format!(
                        "policy {n} must be scoped to this App: principal in App::\"{app_id}\""
                    ));
                }
                if let Some(conds) = json.get("conditions").and_then(|c| c.as_array()) {
                    if conds.iter().any(|c| c["kind"].as_str() == Some("unless")) {
                        return Err(format!(
                            "policy {n} uses unless; a limit may only use when, so it can never add authority"
                        ));
                    }
                }
            }
            _ => {
                return Err(format!(
                    "policy {n} must be scoped to this App: principal in App::\"{app_id}\""
                ))
            }
        }
    }
    if count == 0 {
        return Err("the limit has no policy".into());
    }
    let (schema, _) = Schema::from_cedarschema_str(DEFAULT_CEDAR_SCHEMA)
        .map_err(|e| format!("schema unavailable: {e}"))?;
    let result = Validator::new(schema).validate(&set, ValidationMode::Strict);
    if !result.validation_passed() {
        let errors: Vec<String> = result.validation_errors().map(|e| e.to_string()).collect();
        return Err(format!(
            "the limit does not fit the schema: {}",
            errors.join("; ")
        ));
    }
    Ok(ValidatedLimit {
        policy_count: count,
        digest: limit_digest(text),
    })
}

/// How every denial by an App limit begins, so a host can tell it from the agent's own rules.
pub const APP_LIMIT_REASON_PREFIX: &str = "denied by the App limit of ";

/// The policy id a denial by an App limit carries in `matching_policies`.
pub const APP_LIMIT_POLICY_ID: &str = "app-limit";

/// A run's App limit, ready to ask "does a forbid of the limit match this request?". Built from
/// the stored text of a limit that passed [`validate_app_limit`]. The engine holds a blanket
/// `permit` ahead of the limit, so a Deny means a forbid of the limit fired, never "nothing
/// permitted it".
pub struct AppLimitGate {
    app_id: String,
    digest: String,
    engine: CedarPolicyEngine,
    /// A denial's reason text; `{tool}` is replaced by the requested tool's name. `None` is the
    /// App limit's own reason.
    reason: Option<String>,
    policy_id: &'static str,
}

/// The policy id a denial by a generated App switch forbid carries (spec AS2).
pub const APP_SWITCH_POLICY_ID: &str = "app-switch";

impl AppLimitGate {
    /// Builds the gate. A text that no longer validates for `app_id` is an error, so the caller
    /// can refuse the session instead of running it without its limit.
    pub fn new(app_id: &str, limit_text: &str) -> Result<Self, String> {
        validate_app_limit(limit_text, app_id)?;
        let src = format!("permit (principal, action, resource);\n{limit_text}");
        let engine = CedarPolicyEngine::from_default_schema(&src, PolicyMode::Enforce, 1)
            .map_err(|e| format!("the limit does not compile: {e}"))?;
        Ok(Self {
            app_id: app_id.to_string(),
            digest: limit_digest(limit_text),
            engine,
            reason: None,
            policy_id: APP_LIMIT_POLICY_ID,
        })
    }

    /// A gate for host-generated App switch forbids: the same checks as [`Self::new`], with its
    /// own reason text (`{tool}` is replaced by the requested tool) and policy id.
    pub fn for_switch(app_id: &str, text: &str, reason: &str) -> Result<Self, String> {
        let mut gate = Self::new(app_id, text)?;
        gate.reason = Some(reason.to_string());
        gate.policy_id = APP_SWITCH_POLICY_ID;
        Ok(gate)
    }

    /// The policy id a denial by this gate carries.
    pub fn policy_id(&self) -> &'static str {
        self.policy_id
    }

    pub fn app_id(&self) -> &str {
        &self.app_id
    }

    /// `sha256:<hex>` of the limit text this gate enforces.
    pub fn digest(&self) -> &str {
        &self.digest
    }

    /// The reason text a denial by this limit carries.
    pub fn reason(&self) -> String {
        format!("{APP_LIMIT_REASON_PREFIX}{}", self.app_id)
    }

    /// `Some(reason)` when a forbid of the limit matches `req` for this App's agent.
    pub fn forbids(&self, req: &EvaluationRequest) -> Option<String> {
        match PolicyDecisionPoint::evaluate_in_app(&self.engine, req, &self.app_id) {
            DecisionOutcome::Deny { .. } => Some(match &self.reason {
                None => self.reason(),
                Some(template) => template.replace("{tool}", tool_of(&req.resource)),
            }),
            _ => None,
        }
    }

    /// `true` when a forbid of the limit matches an egress request to `host`.
    pub fn forbids_egress(&self, host: &str) -> bool {
        let req = EvaluationRequest {
            principal: "Agent::\"egress\"".to_string(),
            action: "Action::\"EgressRequest\"".to_string(),
            resource: "Host::\"egress\"".to_string(),
            context: EvaluationContext {
                host: Some(host.to_string()),
                ..Default::default()
            },
            entities: Vec::new(),
        };
        self.forbids(&req).is_some()
    }
}

/// A decision point under an App limit: the inner point decides, and an Allow becomes a Deny
/// when a forbid of the limit matches. The limit can only take authority away.
pub struct AppLimitedPdp {
    inner: Arc<dyn PolicyDecisionPoint>,
    gate: Arc<AppLimitGate>,
}

impl AppLimitedPdp {
    pub fn new(inner: Arc<dyn PolicyDecisionPoint>, gate: Arc<AppLimitGate>) -> Self {
        Self { inner, gate }
    }
}

impl PolicyDecisionPoint for AppLimitedPdp {
    fn evaluate(&self, req: &EvaluationRequest) -> DecisionOutcome {
        let out = self.inner.evaluate(req);
        if out.is_allowed() {
            if let Some(reason) = self.gate.forbids(req) {
                return DecisionOutcome::Deny {
                    diagnostic_message: reason,
                    matching_policies: vec![self.gate.policy_id().to_string()],
                };
            }
        }
        out
    }
    fn search_reaches_closed(&self, search: &FolderSearch) -> bool {
        self.inner.search_reaches_closed(search)
            || self
                .gate
                .engine
                .closes_below(search, Some(&self.gate.app_id))
    }
    fn mode(&self) -> PolicyMode {
        self.inner.mode()
    }
    fn generation(&self) -> u64 {
        self.inner.generation()
    }
    fn policy_bundle_digest(&self) -> String {
        // The limit is part of what decided, so it is part of the digest.
        format!(
            "{}+{}",
            self.inner.policy_bundle_digest(),
            self.gate.app_id()
        )
    }
}

/// The name in `Tool::"<name>"`, or the whole resource text when it is not a tool.
fn tool_of(resource: &str) -> &str {
    resource
        .strip_prefix("Tool::\"")
        .and_then(|r| r.strip_suffix('"'))
        .unwrap_or(resource)
}

/// Whether a policy text mentions the `App` entity type anywhere: agent and org policies must
/// not (only an App limit may, and only in its scope). A text that does not parse reports
/// `false`; the caller's own parse refuses it.
pub fn mentions_app(text: &str) -> bool {
    let Ok(set) = PolicySet::from_str(text) else {
        return false;
    };
    let found = set.policies().any(|p| {
        p.to_json()
            .map(|j| j.to_string().contains("\"App\""))
            .unwrap_or(false)
    });
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    const APP: &str = "app_aaaaaaaaaaaaaaaaaaaaaaaaaa";

    fn forbid(rest: &str) -> String {
        format!("forbid (principal in App::\"{APP}\", {rest});")
    }

    #[test]
    fn a_plain_forbid_scoped_to_the_app_is_accepted() {
        let ok =
            validate_app_limit(&forbid("action == Action::\"WriteFile\", resource"), APP).unwrap();
        assert_eq!(ok.policy_count, 1);
        assert!(ok.digest.starts_with("sha256:"));
    }

    #[test]
    fn a_when_clause_is_accepted() {
        let text = format!(
            "forbid (principal in App::\"{APP}\", action == Action::\"EgressRequest\", resource) when {{ context.host == \"a.test\" }};"
        );
        validate_app_limit(&text, APP).unwrap();
    }

    #[test]
    fn a_permit_is_refused() {
        let text = format!("permit (principal in App::\"{APP}\", action, resource);");
        assert!(validate_app_limit(&text, APP)
            .unwrap_err()
            .contains("permit"));
    }

    #[test]
    fn an_unless_is_refused() {
        let text = format!(
            "forbid (principal in App::\"{APP}\", action == Action::\"WriteFile\", resource) unless {{ context.file_size_bytes < 10 }};"
        );
        assert!(validate_app_limit(&text, APP)
            .unwrap_err()
            .contains("unless"));
    }

    #[test]
    fn another_apps_id_or_no_app_is_refused() {
        let other =
            "forbid (principal in App::\"app_bbbbbbbbbbbbbbbbbbbbbbbbbb\", action, resource);";
        assert!(validate_app_limit(other, APP)
            .unwrap_err()
            .contains("scoped"));
        assert!(
            validate_app_limit("forbid (principal, action, resource);", APP)
                .unwrap_err()
                .contains("scoped")
        );
        let eq = format!("forbid (principal == App::\"{APP}\", action, resource);");
        assert!(validate_app_limit(&eq, APP).is_err());
    }

    #[test]
    fn empty_and_unparsable_text_is_refused() {
        assert!(validate_app_limit("  ", APP).is_err());
        assert!(validate_app_limit("forbid (", APP).is_err());
    }

    fn req(action: &str, resource: &str) -> EvaluationRequest {
        EvaluationRequest {
            principal: "Agent::\"urn:vam:agent:x\"".to_string(),
            action: format!("Action::\"{action}\""),
            resource: resource.to_string(),
            context: EvaluationContext {
                path: Some("/mnt/drive9/workspace/a".to_string()),
                file_size_bytes: (action == "WriteFile").then_some(1),
                ..Default::default()
            },
            entities: Vec::new(),
        }
    }

    #[test]
    fn the_gate_fires_only_for_what_the_limit_forbids() {
        let gate =
            AppLimitGate::new(APP, &forbid("action == Action::\"WriteFile\", resource")).unwrap();
        assert!(gate
            .forbids(&req("WriteFile", "Path::\"/mnt/drive9/workspace/a\""))
            .is_some());
        assert!(gate
            .forbids(&req("ReadFile", "Path::\"/mnt/drive9/workspace/a\""))
            .is_none());
        assert!(!gate.forbids_egress("a.test"));
    }

    #[test]
    fn the_gate_matches_an_egress_host() {
        let text = format!(
            "forbid (principal in App::\"{APP}\", action == Action::\"EgressRequest\", resource) when {{ context.host == \"a.test\" }};"
        );
        let gate = AppLimitGate::new(APP, &text).unwrap();
        assert!(gate.forbids_egress("a.test"));
        assert!(!gate.forbids_egress("b.test"));
    }

    #[test]
    fn a_limit_turns_an_allow_into_a_deny_and_never_a_deny_into_an_allow() {
        struct Fixed(bool);
        impl PolicyDecisionPoint for Fixed {
            fn evaluate(&self, _: &EvaluationRequest) -> DecisionOutcome {
                if self.0 {
                    DecisionOutcome::Allow {
                        matching_policies: vec![],
                    }
                } else {
                    DecisionOutcome::Deny {
                        diagnostic_message: "inner".into(),
                        matching_policies: vec![],
                    }
                }
            }
            fn mode(&self) -> PolicyMode {
                PolicyMode::Enforce
            }
            fn generation(&self) -> u64 {
                1
            }
            fn policy_bundle_digest(&self) -> String {
                "d".into()
            }
        }
        let gate = Arc::new(
            AppLimitGate::new(APP, &forbid("action == Action::\"WriteFile\", resource")).unwrap(),
        );
        let write = req("WriteFile", "Path::\"/mnt/drive9/workspace/a\"");
        let read = req("ReadFile", "Path::\"/mnt/drive9/workspace/a\"");
        let allow = AppLimitedPdp::new(Arc::new(Fixed(true)), gate.clone());
        assert!(allow.evaluate(&write).is_denied());
        assert!(allow.evaluate(&read).is_allowed());
        let deny = AppLimitedPdp::new(Arc::new(Fixed(false)), gate);
        assert!(deny.evaluate(&read).is_denied());
        match allow.evaluate(&write) {
            DecisionOutcome::Deny {
                matching_policies,
                diagnostic_message,
            } => {
                assert_eq!(matching_policies, vec![APP_LIMIT_POLICY_ID.to_string()]);
                assert!(diagnostic_message.contains("App limit"));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn mentions_app_finds_an_app_scope_and_nothing_else() {
        assert!(mentions_app(&forbid("action, resource")));
        assert!(!mentions_app("forbid (principal, action, resource);"));
        assert!(!mentions_app("not cedar"));
    }
}
