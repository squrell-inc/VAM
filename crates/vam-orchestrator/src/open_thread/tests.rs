use serde_json::json;
use vam_spec::v1::tool_intent_response::Disposition;
use vam_spec::v1::{PermissionDecision, ToolDefault};

use super::*;
use crate::chores::tests::{caller, sql, started_by};
use crate::outbox::tests::{fixture_for, intent_signed, Fx, Perms, AGENT, SESSION};
use crate::users::UserRole;

const RULE: (&str, PermissionDecision) = (TARGET, PermissionDecision::Allow);

/// A run that `ada` started herself in a chat of her own workspace.
struct World {
    fx: Fx,
    space: String,
    thread: String,
}

fn world() -> World {
    world_with(Perms::Rules(ToolDefault::Deny, vec![RULE]))
}

fn world_with(perms: Perms) -> World {
    let fx = fixture_for("ada", perms, json!({}));
    started_by(&fx, &caller("ada", UserRole::Member));
    let made = fx
        .store
        .create_space("ada", Some(AGENT), "Work", "api", None);
    let space = made.unwrap().space_id;
    let made = fx.store.create_thread("ada", &space, "Chat", "api");
    let thread = made.unwrap().thread_id;
    let run = fx.run.clone();
    place(&fx, &run, &space, &thread);
    crate::whose_words::screen_run(&fx.store, &run, &[], true);
    World { fx, space, thread }
}

/// Writes the run's workspace and chat, as a start records them.
fn place(fx: &Fx, run: &str, space: &str, thread: &str) {
    sql(
        fx,
        &format!(
            "UPDATE runs SET space_id = '{space}', spec_json = \
             json_set(spec_json, '$.spaceId', '{space}', '$.threadId', '{thread}') \
             WHERE run_id = '{run}'"
        ),
    );
}

fn offered(store: &SqliteWorkflowStore) -> bool {
    let mut tools = Vec::new();
    crate::session::gate_open_thread(&mut tools, store, SESSION);
    tools.iter().any(|tool| tool.tool_name == TOOL)
}

// ---- who may open one ------------------------------------------------------------------------

#[test]
fn open_thread_needs_its_own_rule() {
    use PermissionDecision::{Allow, Ask, Deny};
    assert!(offered(&world().fx.store));
    for perms in [
        Perms::Rules(ToolDefault::Deny, vec![]),
        Perms::Rules(ToolDefault::Allow, vec![]),
        Perms::Rules(ToolDefault::Deny, vec![("tools:*", Allow)]),
        Perms::Rules(ToolDefault::Deny, vec![("builtin:delegate_run", Allow)]),
        Perms::Rules(ToolDefault::Allow, vec![(TARGET, Ask)]),
        Perms::Rules(ToolDefault::Allow, vec![(TARGET, Deny)]),
        Perms::Legacy,
    ] {
        assert!(!offered(&world_with(perms).fx.store));
    }
}

#[test]
fn a_company_rule_still_asks_or_denies() {
    let w = world();
    let mut catalog = crate::session::builtin_tool_catalog();
    catalog.extend(crate::outbox::catalog_entries());
    crate::session::gate_open_thread(&mut catalog, &w.fx.store, SESSION);
    w.fx.store.record_tool_catalog(SESSION, &catalog).unwrap();
    crate::session_targets::assemble_session_targets(&w.fx.store, SESSION, &catalog, &[]).unwrap();
    let args = vam_spec::harness::json_to_struct(&json!({
        "title": "Units", "message": "How many?", "key": "k"
    }))
    .unwrap();
    let ask = || {
        let digest = vam_spec::validation::host_tool_digest(TOOL);
        intent_signed(&w.fx, TOOL, &args, digest)
    };
    let company = |rule: &str| {
        sql(
            &w.fx,
            &format!(
                "UPDATE session_tool_targets SET org_rule = '{rule}' WHERE tool_name = '{TOOL}'"
            ),
        );
    };

    let free = ask();
    assert_eq!(
        free.disposition,
        Disposition::Authorized as i32,
        "{:?}",
        free.error
    );
    assert!(free.approval_request_id.is_none());

    company("deny");
    assert_eq!(ask().disposition, Disposition::Denied as i32);
    company("ask");
    let asked = ask();
    assert_eq!(asked.disposition, Disposition::Suspended as i32);
    assert!(asked.approval_request_id.is_some());
}

#[test]
fn a_skill_tool_named_open_thread_is_refused() {
    use crate::session::{builtin_tool_catalog, merge_tool_catalog};
    let clash = ToolCatalogEntry {
        command: "bun".to_string(),
        skill_name: "tidy".to_string(),
        ..catalog_entry()
    };
    // Also in a session that isn't offered the tool.
    let plain = builtin_tool_catalog();
    let mut offered = plain.clone();
    offered.push(catalog_entry());
    assert!(merge_tool_catalog(offered.clone(), vec![], vec![]).is_ok());
    for builtins in [plain, offered] {
        for (skills, hosted) in [(vec![clash.clone()], vec![]), (vec![], vec![clash.clone()])] {
            let refused = merge_tool_catalog(builtins.clone(), skills, hosted).unwrap_err();
            assert!(refused
                .to_string()
                .contains("name collision: 'open_thread'"));
        }
    }
}
