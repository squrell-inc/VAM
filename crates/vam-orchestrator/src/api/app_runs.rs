//! Which App a run belongs to, resolved once in `start_run`.
//!
//! An App key starts a run in one of its own App's Spaces, on the App's pin, as the App's owner.
//! A personal key (the owner's own, a grant, a queued message of either) never starts a run in a
//! shared App's Space: those Spaces are the App's, not the owner's workspaces. The client's word
//! (`spec.app_id`) is a request to check, never a fact: it is cleared and stamped from the key.

use vam_spec::v1::{ResourceId, ResourceRef, RunSpec, Version};

use super::run_start::RunCaller;
use super::AppState;
use crate::apps::AppRow;
use crate::error::OrchestratorError;
use crate::spaces::SpaceRow;

/// The App key capability that starts a run.
pub const CAP_START: &str = "runs:start";

const OWN_APP_ONLY: &str = "an App key reaches only its own App";

fn space_not_found() -> OrchestratorError {
    OrchestratorError::NotFound("space not found".into())
}

/// `X.Y.Z` of a stored released pin, or None when it does not parse.
fn parse_pin(raw: &str) -> Option<Version> {
    let mut it = raw.split('.');
    let mut num = || {
        let part = it.next()?;
        part.bytes()
            .all(|b| b.is_ascii_digit())
            .then(|| part.parse::<i32>().ok())
            .flatten()
    };
    let (major, minor, patch) = (num()?, num()?, num()?);
    if it.next().is_some() {
        return None;
    }
    Some(Version {
        major,
        minor,
        patch,
        prerelease: String::new(),
        build: String::new(),
    })
}

fn same_release(a: &Version, b: &Version) -> bool {
    a.major == b.major
        && a.minor == b.minor
        && a.patch == b.patch
        && a.prerelease == b.prerelease
        && a.build == b.build
}

fn label(v: &Version) -> String {
    if v.prerelease.is_empty() {
        format!("{}.{}.{}", v.major, v.minor, v.patch)
    } else {
        format!("{}.{}.{}-{}", v.major, v.minor, v.patch, v.prerelease)
    }
}

/// What an App run resolved to, before the Space is looked up by the shared path.
pub struct AppRun {
    pub app: AppRow,
}

/// Resolves the App of a run and narrows the request to it.
///
/// - A personal caller: `spec.app_id` is cleared (never trusted). Nothing else changes here; the
///   Space is checked after it resolves ([`check_place`]).
/// - An App key: needs `runs:start`; the App must be a live shared App of the key's owner; the
///   request must name one of the App's Spaces; it may name only the App's own agent and pin; the
///   agent and pin are then written into the request, and `spec.app_id` is stamped.
pub fn resolve(
    state: &AppState,
    caller: &RunCaller,
    spec: &mut RunSpec,
) -> Result<Option<AppRun>, OrchestratorError> {
    let Some(key_app) = caller.app_id.as_deref() else {
        spec.app_id = String::new();
        return Ok(None);
    };
    if !caller.scopes.iter().any(|s| s == CAP_START) {
        return Err(OrchestratorError::PermissionDenied(format!(
            "an App key needs {CAP_START} to start a run"
        )));
    }
    let requested_app = spec.app_id.trim();
    if !requested_app.is_empty() && requested_app != key_app {
        return Err(OrchestratorError::PermissionDenied(OWN_APP_ONLY.into()));
    }
    if spec.playbook_ref.is_some() {
        return Err(OrchestratorError::InvalidContract(
            "an App run takes no playbookRef: it runs the App's pinned agent".into(),
        ));
    }
    let owner = caller.owner_user_id.as_str();
    let app = state.store.get_app(owner, key_app, false)?;
    if app.kind != "shared" {
        return Err(OrchestratorError::PermissionDenied(OWN_APP_ONLY.into()));
    }
    if app.deactivated_at.is_some() {
        return Err(OrchestratorError::Conflict(
            "the App is deactivated and starts no runs".into(),
        ));
    }
    let space_id = spec.space_id.trim();
    if space_id.is_empty() {
        return Err(OrchestratorError::InvalidContract(
            "an App run names no Space; make one with POST /v1/apps/{id}/spaces and pass its spaceId"
                .into(),
        ));
    }
    // The Space must be this App's; any other (a personal one, another App's) is not found.
    state.store.get_app_space(owner, key_app, space_id)?;

    let pin = app
        .agent_version
        .as_deref()
        .and_then(parse_pin)
        .ok_or_else(|| {
            OrchestratorError::InvalidContract("the App has no released version pinned".into())
        })?;
    if let Some(requested) = spec.agent_ref.as_ref() {
        let urn = requested
            .resource_id
            .as_ref()
            .map(|r| r.urn.as_str())
            .unwrap_or_default();
        if !urn.is_empty() && urn != app.agent_urn {
            return Err(OrchestratorError::PermissionDenied(
                "an App runs only its own agent".into(),
            ));
        }
        if let Some(version) = requested.version.as_ref() {
            if !same_release(version, &pin) {
                return Err(OrchestratorError::AgentWorkspaceVersionMismatch {
                    workspace_id: space_id.to_string(),
                    bound: label(&pin),
                    requested: label(version),
                });
            }
        }
    }
    spec.agent_ref = Some(ResourceRef {
        resource_id: Some(ResourceId {
            urn: app.agent_urn.clone(),
        }),
        version: Some(pin),
        digest: None,
        locators: Vec::new(),
    });
    spec.app_id = app.app_id.clone();
    Ok(Some(AppRun { app }))
}

/// After the Space resolves: a personal caller never lands in a shared App's Space (the personal
/// surface answers 404, as for every other personal route), and an App caller lands only in a
/// Space of its own App.
pub fn check_place(
    state: &AppState,
    caller: &RunCaller,
    space: &SpaceRow,
) -> Result<(), OrchestratorError> {
    match caller.app_id.as_deref() {
        None if state.store.is_shared_app_space(space) => Err(space_not_found()),
        Some(app) if space.app_id.as_deref() != Some(app) => Err(space_not_found()),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pin_is_exactly_x_y_z() {
        let v = parse_pin("1.2.3").expect("released");
        assert_eq!((v.major, v.minor, v.patch), (1, 2, 3));
        assert_eq!(label(&v), "1.2.3");
        for bad in [
            "",
            "1",
            "1.2",
            "1.2.3.4",
            "1.2.x",
            "1.2.3-draft",
            "-1.2.3",
            "1..3",
        ] {
            assert!(parse_pin(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn a_draft_is_never_the_pin() {
        let pin = parse_pin("1.0.0").unwrap();
        let mut draft = pin.clone();
        draft.prerelease = "draft".into();
        assert!(same_release(&pin, &pin.clone()));
        assert!(!same_release(&pin, &draft));
        assert_eq!(label(&draft), "1.0.0-draft");
    }
}
