//! What the secrets routes do with the names `copies/...` and with a recovery key (DS-R604, R610,
//! R612). Only a caller with `brokers:admin` may write, see, resolve or delete such a name.

use axum::response::Response;
use serde_json::Value;

use crate::api::auth::AuthContext;
use crate::api::error::ApiError;
use crate::api::page_calls::reply_response;
use crate::api::AppState;
use crate::error::OrchestratorError;
use crate::keys::BROKERS_ADMIN_SCOPE;
use crate::page_calls::Reply;
use crate::secret_requirements::{RequirementScope, SatisfiedScope};
use crate::secrets::{is_copies_name, HostSecretMetadata, SecretScope};
use vam_spec::secret_auth::SecretAuth;

/// Refuses a body that holds a recovery key, before anything else reads it. The text is fixed, so
/// nothing of the input is repeated.
pub(crate) fn refuse_recovery_key(body: &str) -> Result<(), ApiError> {
    if !holds_recovery_key(body) {
        return Ok(());
    }
    Err(OrchestratorError::InvalidContract(
        "this looks like a recovery key. VAM must never get it, so nothing was read or stored"
            .into(),
    )
    .into())
}

pub(crate) fn holds_recovery_key(body: &str) -> bool {
    // An escaped letter in the JSON doesn't hide it.
    fn in_value(value: &Value) -> bool {
        match value {
            Value::String(text) => in_text(text),
            Value::Array(items) => items.iter().any(in_value),
            Value::Object(fields) => fields.iter().any(|(k, v)| in_text(k) || in_value(v)),
            _ => false,
        }
    }
    fn in_text(text: &str) -> bool {
        let marker = vam_storage::copy_format::RECOVERY_KEY_PREFIX.as_bytes();
        let mut windows = text.as_bytes().windows(marker.len());
        windows.any(|part| part.eq_ignore_ascii_case(marker))
    }
    in_text(body)
        || body.contains('\\') && serde_json::from_str(body).is_ok_and(|body| in_value(&body))
}

/// The key type in the body of a route that saves a secret, checked before anything else reads the
/// body (KT-R101).
pub(crate) fn key_type(body: &str) -> Result<Option<SecretAuth>, ApiError> {
    SecretAuth::from_body(body).map_err(|e| OrchestratorError::InvalidContract(e).into())
}

fn is_operator(state: &AppState, auth: &AuthContext) -> bool {
    let asked = state
        .pdp
        .authorize(auth, "UseCopiesSecret", BROKERS_ADMIN_SCOPE);
    asked.is_ok()
}

/// Whether `name` is one of the copies' secrets. 403 when it is and the caller isn't the operator.
pub(crate) fn is_for_operator(
    state: &AppState,
    auth: &AuthContext,
    name: &str,
) -> Result<bool, ApiError> {
    if !is_copies_name(name) {
        return Ok(false);
    }
    if !is_operator(state, auth) {
        return Err(OrchestratorError::PermissionDenied(
            "secrets named copies/... are only for the operator".into(),
        )
        .into());
    }
    Ok(true)
}

/// Adds the copies' secrets to a list, for the operator only.
pub(crate) fn add_to_list(
    state: &AppState,
    auth: &AuthContext,
    list: &mut Vec<HostSecretMetadata>,
) -> Result<(), ApiError> {
    if is_operator(state, auth) {
        list.extend(state.vault.list_copies_secrets(auth.owner_user_id())?);
    }
    Ok(())
}

/// Marks the copies' secrets that are stored. Everyone else's look at requirements says that such a
/// name isn't there.
pub(crate) fn mark_stored(
    state: &AppState,
    statuses: &mut [vam_spec::v1::SecretRequirementStatus],
) -> Result<(), ApiError> {
    let user = RequirementScope::User.to_proto();
    let ours = |s: &&mut vam_spec::v1::SecretRequirementStatus| {
        s.scope != user && is_copies_name(&s.binding_id)
    };
    for status in statuses.iter_mut().filter(ours) {
        let (scope, name) = (SecretScope::Org, &status.binding_id);
        match state.vault.copies_secret_metadata(scope, "", name) {
            Ok(_) => {
                status.configured = true;
                status.satisfied_scope = SatisfiedScope::Org.to_host_scope_proto();
            }
            Err(OrchestratorError::NotFound(_)) => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

/// The copies' secrets are used by VAM itself, so they have no key type (KT-R102).
pub(crate) fn no_key_type(auth: &Option<SecretAuth>) -> Result<(), ApiError> {
    if auth.is_none() {
        return Ok(());
    }
    Err(OrchestratorError::InvalidContract(
        "auth: secrets named copies/... have no key type".into(),
    )
    .into())
}

/// Org scope is the only one that the copies use.
pub(crate) fn org_scope_only(scope: SecretScope) -> Result<(), ApiError> {
    if scope == SecretScope::Org {
        return Ok(());
    }
    Err(
        OrchestratorError::InvalidContract("secrets named copies/... are in org scope".into())
            .into(),
    )
}

/// The answer to a write or delete that the vault refused: 409 `copies_check_code_in_use`, or the
/// error as any route gives it.
pub(crate) fn refused(error: OrchestratorError) -> Result<Response, ApiError> {
    if !matches!(error, OrchestratorError::CopiesCheckCodeInUse) {
        return Err(error.into());
    }
    Ok(reply_response(Reply::error(
        409,
        "FailedPrecondition",
        "copies_check_code_in_use",
        error.to_string(),
    )))
}
