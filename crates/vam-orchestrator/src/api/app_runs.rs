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

/// A shared-App run's effective switches, worked out once after the App resolves (spec AS2).
pub struct SurfacePlan {
    pub surface: crate::app_surface::Surface,
    /// The run's `inputs.surface` changed something.
    pub narrowed: bool,
    /// The request carried `inputs.surface` at all (a steer compares it, AS-R21).
    pub requested: bool,
}

fn caller_input<'a>(spec: &'a RunSpec, key: &str) -> Option<&'a prost_types::Value> {
    spec.inputs.as_ref().and_then(|i| i.fields.get(key))
}

/// The run's switches (AS-R16 to AS-R19, AS-R22, AS-R23, AS-R32): `None` for a run that is not
/// a shared App's. A run that is not an App key's may not carry `inputs.surface`; an App key's
/// may not carry `inputs.harness`. The App's record (the answer preset when none is stored) is
/// narrowed by the run's object and then by what the client can show.
/// The App's latest record, or the answer preset when none is stored (AS-R16). A stored row
/// that does not read stops the run (AS-R23): never the default or a wider set in its place.
pub(crate) fn base_surface(
    app_id: &str,
    row: Option<&crate::apps::AppSurfaceRow>,
) -> Result<crate::app_surface::Surface, OrchestratorError> {
    use crate::app_surface::Surface;
    match row {
        None => Ok(Surface::default_record()),
        Some(row) => Surface::from_stored(&row.surface_json).map_err(|e| {
            OrchestratorError::Core(format!("the switches of App {app_id} are unusable: {e}"))
        }),
    }
}

pub fn plan_surface(
    state: &AppState,
    app: Option<&AppRun>,
    spec: &RunSpec,
) -> Result<Option<SurfacePlan>, OrchestratorError> {
    use crate::app_surface::INPUT_KEY;
    let given = caller_input(spec, INPUT_KEY);
    let Some(app) = app else {
        if given.is_some() {
            return Err(OrchestratorError::InvalidContract(
                "inputs.surface is for shared App runs".into(),
            ));
        }
        return Ok(None);
    };
    if caller_input(spec, vam_spec::harness::INPUT_KEY).is_some() {
        return Err(OrchestratorError::InvalidContract(
            "inputs.harness is for the bench; App keys use inputs.surface".into(),
        ));
    }
    let app_id = app.app.app_id.as_str();
    let base = base_surface(app_id, state.store.current_app_surface(app_id)?.as_ref())?;
    let (mut surface, narrowed) = match given {
        None => (base, false),
        Some(v) => {
            let json = match v.kind.as_ref() {
                Some(prost_types::value::Kind::StructValue(s)) => {
                    vam_spec::harness::struct_to_json(s)
                }
                _ => {
                    return Err(OrchestratorError::InvalidContract(
                        "inputs.surface must be an object".into(),
                    ))
                }
            };
            base.narrow(&json)
                .map_err(OrchestratorError::InvalidContract)?
        }
    };
    surface.apply_show();
    Ok(Some(SurfacePlan {
        surface,
        narrowed,
        requested: given.is_some(),
    }))
}

/// Writes the stamped record and the model's note onto the run (AS-R16, AS-R30), dropping any
/// caller value of either first; a run with no plan carries neither (AS-R33).
pub fn stamp_surface(spec: &mut RunSpec, plan: Option<&SurfacePlan>) {
    use crate::app_surface::{INPUT_KEY, NOTE_FIELD};
    let mut inputs = spec.inputs.take().unwrap_or_default();
    inputs.fields.remove(INPUT_KEY);
    inputs.fields.remove(NOTE_FIELD);
    if let Some(plan) = plan {
        if let Some(record) = vam_spec::harness::json_to_struct(&plan.surface.record(plan.narrowed))
        {
            inputs.fields.insert(
                INPUT_KEY.to_string(),
                prost_types::Value {
                    kind: Some(prost_types::value::Kind::StructValue(record)),
                },
            );
        }
        let note = plan.surface.note();
        if !note.is_empty() {
            inputs.fields.insert(
                NOTE_FIELD.to_string(),
                prost_types::Value {
                    kind: Some(prost_types::value::Kind::StringValue(note)),
                },
            );
        }
    }
    spec.inputs = Some(inputs);
}

/// The digest stamped on a stored run spec, if it has one.
pub fn stamped_digest(spec: &RunSpec) -> Option<String> {
    match caller_input(spec, crate::app_surface::INPUT_KEY)?
        .kind
        .as_ref()?
    {
        prost_types::value::Kind::StructValue(s) => match s.fields.get("digest")?.kind.as_ref()? {
            prost_types::value::Kind::StringValue(d) => Some(d.clone()),
            _ => None,
        },
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unreadable_record_stops_the_run() {
        let app = "app_aaaaaaaaaaaaaaaaaaaaaaaaaa";
        let row = |json: &str| crate::apps::AppSurfaceRow {
            seq: 1,
            surface_json: json.to_string(),
            digest: String::new(),
            set_by: "u".into(),
            set_at: 0,
        };
        // Nothing stored: the answer preset.
        let none = base_surface(app, None).expect("default");
        assert_eq!(none.preset, "answer");
        // A stored row that reads is used as stored.
        let agent = crate::app_surface::Surface::preset("agent").expect("agent");
        let used = base_surface(app, Some(&row(&agent.canonical_text()))).expect("stored");
        assert_eq!(used.digest(), agent.digest());
        // A row that does not read is a server error naming the App, never the default.
        for bad in ["not json", "{}", r#"{"preset":"answer","make":"maybe"}"#] {
            match base_surface(app, Some(&row(bad))) {
                Err(OrchestratorError::Core(msg)) => assert!(msg.contains(app), "{msg}"),
                other => panic!("{bad}: {other:?}"),
            }
        }
    }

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
