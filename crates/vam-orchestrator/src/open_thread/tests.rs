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

/// Records another run of the session, as a start records it.
fn another_run(w: &World, run: &str, source: Option<&str>) {
    let mut spec = json!({ "spaceId": w.space, "threadId": w.thread });
    let stored: String = {
        let conn = w.fx.store.connection.lock().unwrap();
        conn.query_row(
            "SELECT spec_json FROM runs WHERE run_id = ?1",
            [&w.fx.run],
            |row| row.get(0),
        )
        .unwrap()
    };
    let mut stored: serde_json::Value = serde_json::from_str(&stored).unwrap();
    stored
        .as_object_mut()
        .unwrap()
        .append(spec.as_object_mut().unwrap());
    let stored = stored.to_string();
    w.fx.store
        .persist_run_spec_with_origin(
            run,
            &stored,
            Some(SESSION),
            AGENT,
            None,
            "User::\"ada\"",
            "ada",
            source,
            None,
        )
        .unwrap();
    w.fx.store
        .record_run_request_for(run, &caller("ada", UserRole::Member))
        .unwrap();
}

/// Turns the world's run into one kind of run.
type MakeKind = Box<dyn Fn(&World)>;

/// What each kind of run is, and whether it may open a thread.
fn kinds_of_run() -> Vec<(&'static str, bool, MakeKind)> {
    fn from(source: &'static str) -> MakeKind {
        Box::new(move |w| {
            sql(
                &w.fx,
                &format!(
                    "UPDATE runs SET source = '{source}' WHERE run_id = '{}'",
                    w.fx.run
                ),
            )
        })
    }
    fn does(f: fn(&World)) -> MakeKind {
        Box::new(f)
    }
    fn shared_app(w: &World) {
        sql(
            &w.fx,
            "INSERT INTO apps (app_id, owner_user_id, name, kind, agent_urn, created_at) \
             VALUES ('app_shared', 'ada', 'n', 'shared', 'urn:agent:a', 0)",
        );
    }
    vec![
        ("the person's own run", true, does(|_| {})),
        ("an empty source", true, from("")),
        ("a schedule's run", true, from("broker:vam.schedule")),
        ("the report of a hand-off", true, from("report:run-child")),
        ("a hand-off's child", false, from("delegate:run-parent")),
        ("a background job", false, from("background:bg_1")),
        (
            "a colleague's request or reply",
            false,
            from("request:rq_1"),
        ),
        ("another trigger", false, from("broker:vam.web")),
        (
            "a broker like the schedule's",
            false,
            from("broker:vam.schedule2"),
        ),
        ("a card refresh", false, from("card_refresh:pin_1")),
        ("a stored call", false, from("pin_stored_call:pin_1")),
        ("a source nobody knows", false, from("something:new")),
        (
            "a page button's run",
            false,
            does(|w| {
                let run = format!("{}c1", crate::outside_action_confirm::SYSTEM_RUN_PREFIX);
                another_run(w, &run, None);
            }),
        ),
        (
            "a shared App's run",
            false,
            does(|w| {
                shared_app(w);
                sql(&w.fx, "UPDATE runs SET app_id = 'app_shared'");
            }),
        ),
        (
            "a shared App's workspace",
            false,
            does(|w| {
                shared_app(w);
                sql(&w.fx, "UPDATE spaces SET app_id = 'app_shared'");
            }),
        ),
        (
            "a workspace of an App that can't be read",
            false,
            does(|w| sql(&w.fx, "UPDATE spaces SET app_id = 'app_gone'")),
        ),
        (
            "a run an App key started",
            false,
            does(|w| {
                let store = &w.fx.store;
                store
                    .create_api_key_owned("app-key", "k", "secret-app", "ada", &[], "ada")
                    .unwrap();
                sql(
                    &w.fx,
                    "UPDATE api_keys SET target_kind = 'app', target_id = 'app_1' \
                     WHERE key_id = 'app-key'",
                );
                let mut by_key = caller("ada", UserRole::Member);
                by_key.session_token = false;
                by_key.key_id = "app-key".into();
                started_by(&w.fx, &by_key);
            }),
        ),
        (
            "a deactivated person",
            false,
            does(|w| {
                w.fx.store.deactivate_user("ada").unwrap();
            }),
        ),
        (
            "a run with no record of who started it",
            false,
            does(|w| sql(&w.fx, "DELETE FROM run_requests")),
        ),
        (
            "a run with no chat",
            false,
            does(|w| {
                sql(
                    &w.fx,
                    "UPDATE runs SET spec_json = json_remove(spec_json, '$.threadId')",
                )
            }),
        ),
        (
            "a run whose spec can't be read",
            false,
            does(|w| sql(&w.fx, "UPDATE runs SET spec_json = '{'")),
        ),
        (
            "a session with no run",
            false,
            does(|w| sql(&w.fx, "UPDATE runs SET session_id = 'another'")),
        ),
    ]
}

#[test]
fn each_kind_of_run_may_or_may_not_open_a_thread() {
    for (kind, may, make) in kinds_of_run() {
        let w = world();
        make(&w);
        assert_eq!(offered(&w.fx.store), may, "{kind}");
    }
}
