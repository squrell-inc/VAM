//! The App limit: a forbid-only Cedar policy set that can only take authority away from runs of
//! one shared App (design `vam-apps-spaces.md`, Phase 5).
//!
//! A limit is accepted only when every policy is a plain `forbid` whose principal is exactly
//! `in App::"<this app>"`, has no `unless` clause and no template slot, and the set passes the
//! strict schema validation. Anything that could widen authority (a `permit`, an `unless`, a
//! scope that names another App or no App) is refused with a message the owner can read.

use crate::engine::DEFAULT_CEDAR_SCHEMA;
use cedar_policy::{
    Effect, EntityUid, PolicySet, PrincipalConstraint, Schema, ValidationMode, Validator,
};
use sha2::{Digest, Sha256};
use std::str::FromStr;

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

    #[test]
    fn mentions_app_finds_an_app_scope_and_nothing_else() {
        assert!(mentions_app(&forbid("action, resource")));
        assert!(!mentions_app("forbid (principal, action, resource);"));
        assert!(!mentions_app("not cedar"));
    }
}
