//! Making, testing and using apps made of files is part of VAM (full-apps FA-R120 to FA-R134).
//!
//! An agent with no rule that names one of [`TOOLS`] is offered it, and may make the calls that
//! [`is_app_call`] takes, whatever its default says. It gets nothing beyond apps: a call that
//! can't be judged here is no app call. The row of a session keeps the decision of own settings
//! and only gets the mark "for app calls"
//! ([`crate::session_targets::SessionToolTarget::for_app_calls`]).

use prost_types::value::Kind;
use vam_security::{EvaluationRequest, PolicyDecisionPoint};
use vam_spec::permissions::Target;
use vam_spec::v1::AgentPermissions;

use crate::error::OrchestratorError;
use crate::security::PolicyResolutionKind;
use crate::session_targets::{SessionToolTarget, SourceKind};
use crate::workflow::SqliteWorkflowStore;

/// The tools an agent has for apps (FA-R120).
pub(crate) const TOOLS: [&str; 9] = [
    "page_publish",
    "try_app",
    "use_app",
    "load_skill",
    "read_file",
    "write_file",
    "edit_file",
    "delete_file",
    "glob",
];

/// The rule that an allowed app call is recorded with (FA-R133).
pub(crate) const RULE: &str = "apps are part of VAM";

/// Whether a rule names `tool`: its target is exactly `builtin:<tool>`. `tools:*` is a default
/// and names nothing.
pub(crate) fn names(permissions: &AgentPermissions, tool: &str) -> bool {
    // Fail closed: what can't be read counts as named.
    let Ok(target) = Target::parse(&format!("builtin:{tool}")) else {
        return true;
    };
    permissions.tools.as_ref().is_some_and(|tools| {
        tools
            .rules
            .iter()
            .any(|rule| Target::parse(&rule.target).is_ok_and(|t| t == target))
    })
}

/// Whether the mark belongs on `row`: the host's own tool of one of [`TOOLS`] that no rule
/// names. `permissions` is `None` for an agent with a policy in the old format, where the policy
/// is asked at each use instead ([`unpermitted`]).
pub(crate) fn gets(row: &SessionToolTarget, permissions: Option<&AgentPermissions>) -> bool {
    row.source_kind == SourceKind::Builtin
        && TOOLS.contains(&row.tool_name.as_str())
        && row.target == format!("builtin:{}", row.tool_name)
        && !permissions.is_some_and(|p| names(p, &row.tool_name))
}

/// Old format (FA-R129): whether the policy says nothing of this request, neither without an
/// approval nor with one. A `forbid` that hits, a tool that the policy asks for and an
/// evaluation error all say something.
pub(crate) fn unpermitted(pdp: &dyn PolicyDecisionPoint, mut request: EvaluationRequest) -> bool {
    request.context.hitl_approved = None;
    let first = pdp.evaluate(&request).nothing_permits();
    request.context.hitl_approved = Some(true);
    first && pdp.evaluate(&request).nothing_permits()
}

/// The session's marked row of `tool`, and whether this call of it is an app call (FA-R122,
/// FA-R124). If it is none, the error is what a refusal by own settings adds (FA-R123), if a
/// sentence is true. `None`: the tool gets nothing of FA5 here. What can't be read gives nothing.
pub(crate) fn judge(
    store: &SqliteWorkflowStore,
    session_id: &str,
    tool: &str,
    args: Option<&prost_types::Struct>,
) -> Option<(SessionToolTarget, Result<(), Option<&'static str>>)> {
    let row = crate::session_targets::target_for(store, session_id, tool)
        .ok()
        .flatten()
        .filter(|row| row.for_app_calls)?;
    if !here(store, session_id) {
        return None;
    }
    let none = prost_types::Struct::default();
    let args = args.unwrap_or(&none);
    let call = if is_app_call(tool, args) {
        outside_old_apps(store, session_id, tool, args)
    } else {
        Err(limit_sentence(tool))
    };
    Some((row, call))
}

/// What a refusal adds for a write into the folder of a published old app.
pub(crate) const IN_OLD_APP: &str = "Without a permission of its own, this agent may not change files in the folder of a published app with page.json.";

/// Whether no published old app's folder holds the file that a write names (FA-R124): the old
/// app's program runs there and could read it. Any other tool writes no file.
fn outside_old_apps(
    store: &SqliteWorkflowStore,
    session_id: &str,
    tool: &str,
    args: &prost_types::Struct,
) -> Result<(), Option<&'static str>> {
    if !matches!(tool, "write_file" | "edit_file" | "delete_file") {
        return Ok(());
    }
    let Some(Named::Workspace(parts)) = file_path(args).and_then(named) else {
        return Err(None);
    };
    match in_an_old_app(store, session_id, &parts.join("/")) {
        Ok(false) => Ok(()),
        Ok(true) => Err(Some(IN_OLD_APP)),
        Err(_) => Err(None),
    }
}

/// Whether the folder of an old app, published in a workspace of the session, holds `file`.
fn in_an_old_app(
    store: &SqliteWorkflowStore,
    session_id: &str,
    file: &str,
) -> Result<bool, OrchestratorError> {
    for space_id in workspaces(store, session_id)? {
        for (_, page, _) in store.app_pages_in_space(&space_id)? {
            if vam_spec::small_app::is_small_app(&page) {
                continue;
            }
            let folder = page.rsplit_once('/').map_or("", |(folder, _)| folder);
            let inside = |rest: &str| rest.starts_with('/');
            if folder.is_empty() || file.strip_prefix(folder).is_some_and(inside) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// The workspaces a write of the session can reach: the one it holds, the Space its run names,
/// and for a background job's copy the job's main one.
fn workspaces(
    store: &SqliteWorkflowStore,
    session_id: &str,
) -> Result<Vec<String>, OrchestratorError> {
    let held = store.session_workspace_id(session_id)?;
    let named = crate::policy_legacy::load_session_agent(store, session_id, None)?
        .run_spec
        .map(|spec| spec.space_id.trim().to_string())
        .filter(|space_id| !space_id.is_empty() && *space_id != held);
    let mut all: Vec<String> = std::iter::once(held).chain(named).collect();
    let connection = store
        .connection
        .lock()
        .map_err(|_| OrchestratorError::StorageUnavailable)?;
    let mut main_of =
        connection.prepare("SELECT main_space_id FROM background_jobs WHERE copy_space_id = ?1")?;
    let mut mains = Vec::new();
    for space_id in &all {
        for main in main_of.query_map([space_id], |row| row.get::<_, String>(0))? {
            mains.push(main?);
        }
    }
    all.append(&mut mains);
    Ok(all)
}

/// Whether the session gets any of this: it has a run of a known agent, that run neither
/// belongs to a shared App nor works in one's workspace (FA-R128), and a policy in the old
/// format that the agent declares is there to be asked. What can't be read answers no.
pub(crate) fn here(store: &SqliteWorkflowStore, session_id: &str) -> bool {
    judged_here(store, session_id).unwrap_or(false)
}

fn judged_here(store: &SqliteWorkflowStore, session_id: &str) -> Result<bool, OrchestratorError> {
    let Some((run_id, agent_urn)) = store.run_binding_for_session(session_id)? else {
        return Ok(false);
    };
    if agent_urn.is_none_or(|urn| urn.is_empty()) || store.run_shared_app_id(&run_id)?.is_some() {
        return Ok(false);
    }
    let mut session = crate::policy_legacy::load_session_agent(store, session_id, None)?;
    let Some(agent) = session.agent.as_ref() else {
        return Ok(false);
    };
    // A declared policy that the catalog lacks may forbid the very tools.
    if agent.permissions.is_none() {
        session.quiet = true;
        let policy =
            crate::policy_legacy::resolve_legacy_policy_of(store, session_id, None, &session)?;
        if policy.kind == PolicyResolutionKind::DeclaredButMissing {
            return Ok(false);
        }
    }
    // The workspace the session holds, and the Space the run names.
    let held = store.session_workspace_id(session_id)?;
    let named = session.run_spec.map(|spec| spec.space_id);
    for space_id in std::iter::once(held).chain(named) {
        if store.is_shared_app_workspace(space_id.trim())? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Whether this call of `tool` is one of those FA-R122 lists. Each argument is read as the code
/// that runs the call reads it.
pub(crate) fn is_app_call(tool: &str, args: &prost_types::Struct) -> bool {
    match tool {
        "read_file" => file_path(args).is_some_and(|path| is_read_in_apps(path, false)),
        // `glob` ignores `filepath` and searches everything without a `path`.
        "glob" => string(args, "path").is_some_and(|path| is_read_in_apps(path, true)),
        "write_file" | "edit_file" | "delete_file" => file_path(args).is_some_and(is_app_source),
        "page_publish" => publishes_an_app(args),
        "try_app" => string(args, "path")
            .is_some_and(|path| matches!(vam_spec::small_app::tested_app(path), Some((_, true)))),
        "use_app" => true,
        "load_skill" => string(args, "skill") == Some(crate::pages_skill::SKILL_ID),
        _ => false,
    }
}

fn string<'a>(args: &'a prost_types::Struct, name: &str) -> Option<&'a str> {
    match args.fields.get(name)?.kind.as_ref()? {
        Kind::StringValue(text) => Some(text),
        _ => None,
    }
}

/// The path of a file tool, as the machine reads it: `path` if it is a string, an empty one too,
/// else `filepath`.
fn file_path(args: &prost_types::Struct) -> Option<&str> {
    string(args, "path").or_else(|| string(args, "filepath"))
}

/// What a file tool's path names.
enum Named<'a> {
    /// Its parts inside the workspace.
    Workspace(Vec<&'a str>),
    /// Its parts inside the app guide's folder.
    Guide(Vec<&'a str>),
}

/// `path` part by part, without empty parts and `.` (FA-R125). `None` for `..`, a null byte and
/// an absolute path that is neither in the workspace nor in the guide.
fn named(path: &str) -> Option<Named<'_>> {
    if path.contains('\0') {
        return None;
    }
    let mut parts: Vec<&str> = path
        .split('/')
        .filter(|part| !matches!(*part, "" | "."))
        .collect();
    if parts.contains(&"..") {
        return None;
    }
    if !path.starts_with('/') {
        return Some(Named::Workspace(parts));
    }
    if parts.starts_with(&["mnt", "drive9", "workspace"]) {
        parts.drain(..3);
        return Some(Named::Workspace(parts));
    }
    if parts.starts_with(&["mnt", "drive9", "skills", crate::pages_skill::SKILL_ID]) {
        parts.drain(..4);
        return Some(Named::Guide(parts));
    }
    None
}

/// Whether reading `path` stays in `apps/` or in the guide. A folder is searched, not read: only
/// `folder` takes `apps` or the guide's folder itself.
fn is_read_in_apps(path: &str, folder: bool) -> bool {
    match named(path) {
        Some(Named::Workspace(parts)) => {
            parts.first() == Some(&"apps") && (folder || parts.len() > 1)
        }
        Some(Named::Guide(parts)) => folder || !parts.is_empty(),
        None => false,
    }
}

/// Whether `path` is a file that an agent writes for a small app (FA-R124):
/// `apps/<name>/` with a name that the shared reader takes.
fn is_app_source(path: &str) -> bool {
    let Some(Named::Workspace(parts)) = named(path) else {
        return false;
    };
    let ["apps", name, rest @ ..] = parts.as_slice() else {
        return false;
    };
    vam_spec::small_app::is_small_app(&format!("apps/{name}/app.blocks"))
        && vam_spec::app_files::is_app_file(&rest.join("/"))
}

/// `page_publish` of an app made of files, with the path as the tool itself reads it. A path
/// with `..` is none, though the tool would resolve it (FA-R125).
fn publishes_an_app(args: &prost_types::Struct) -> bool {
    let up = |part: &str| part.trim() == "..";
    string(args, "kind") == Some("app")
        && string(args, "path")
            .filter(|raw| !raw.split(['/', '\\']).any(up))
            .and_then(|raw| crate::page_publish::normalize_entry_path(raw).ok())
            .is_some_and(|path| vam_spec::small_app::is_small_app(&path))
}

/// What a refusal by own settings adds for `tool` (FA-R123). `use_app` has no limit of its own.
pub(crate) fn limit_sentence(tool: &str) -> Option<&'static str> {
    Some(match tool {
        "read_file" => "Without a permission of its own, this agent may read only the files in apps/ and the app guide in /mnt/drive9/skills/vam-pages/.",
        "glob" => "Without a permission of its own, this agent may search only apps/ and /mnt/drive9/skills/vam-pages/, and must give path.",
        "write_file" => "Without a permission of its own, this agent may write only an app's files: app.blocks, queries.sql, actions.sql, tables.sql, sample.sql and changes/ in apps/<name>/.",
        "edit_file" => "Without a permission of its own, this agent may edit only an app's files: app.blocks, queries.sql, actions.sql, tables.sql, sample.sql and changes/ in apps/<name>/.",
        "delete_file" => "Without a permission of its own, this agent may delete only an app's files: app.blocks, queries.sql, actions.sql, tables.sql, sample.sql and changes/ in apps/<name>/.",
        "page_publish" => "Without a permission of its own, this agent may publish only an app made of files: kind app with the path apps/<name>/app.blocks.",
        "try_app" => "Without a permission of its own, this agent may test only an app made of files: apps/<name>/app.blocks.",
        "load_skill" => "Without a permission of its own, this agent may load only the vam-pages skill.",
        _ => return None,
    })
}

#[cfg(test)]
mod tests;
