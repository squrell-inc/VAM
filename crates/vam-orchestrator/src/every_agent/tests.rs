use std::collections::BTreeSet;

use serde_json::{json, Value};
use vam_security::{CedarPolicyEngine, PolicyMode, ScopeRule};
use vam_spec::v1::{PermissionDecision, ToolDefault};

use super::*;
use crate::security::permissions_mode_tests::{
    catalog, context, permissions, release_ver, setup, AGENT, RUN, SESSION,
};
use crate::security::SessionSecurityContext;
use crate::session::ToolCatalogEntry;
use crate::session_targets::{assemble_session_targets, target_for, PlannedMcpTool};
use crate::users::LOCAL_USER_ID;

fn call(tool: &str, args: Value) -> bool {
    is_app_call(
        tool,
        &vam_spec::harness::json_to_struct(&args).expect("an object"),
    )
}

const FILE_TOOLS: [&str; 4] = ["read_file", "write_file", "edit_file", "delete_file"];
const WRITE_TOOLS: [&str; 3] = ["write_file", "edit_file", "delete_file"];

#[test]
fn reading_stays_in_apps_and_the_guide() {
    for path in [
        "apps/todo/app.blocks",
        "apps/todo/data/app.db",
        "apps/todo/handler.py",
        "apps/notes.md",
        "./apps/x",
        "apps//x",
        "apps/./x",
        "apps/x/",
        "apps/a\\..\\b",
        "/mnt/drive9/workspace/apps/x",
        "/mnt/drive9/skills/vam-pages/SKILLS.md",
        "/mnt/drive9/skills/vam-pages/references/apps.md",
    ] {
        assert!(call("read_file", json!({ "path": path })), "{path}");
        assert!(call("glob", json!({ "path": path })), "{path}");
    }
    // A folder is searched, not read.
    for path in [
        "apps",
        "apps/",
        "./apps",
        "/mnt/drive9/workspace/apps",
        "/mnt/drive9/skills/vam-pages",
        "/mnt/drive9/skills/vam-pages/",
    ] {
        assert!(call("glob", json!({ "path": path })), "{path}");
    }
    for path in ["apps", "apps/", "apps/.", "/mnt/drive9/skills/vam-pages"] {
        assert!(!call("read_file", json!({ "path": path })), "{path}");
    }
}

#[test]
fn no_other_folder_is_an_app_call() {
    for path in [
        "",
        ".",
        "/",
        "notes.md",
        "apps/../notes.md",
        "apps/x/../../notes.md",
        "apps/todo/..",
        "apps2/x",
        "Apps/x",
        " apps/x",
        "apps /x",
        "apps\\todo\\app.blocks",
        "apps\u{2215}x",
        "x/apps/y",
        "/apps/x",
        "/workspace/apps/x",
        "workspace/apps/x",
        "mnt/drive9/workspace/apps/x",
        "/mnt/drive9/workspacex/apps/x",
        "/mnt/drive9/workspace",
        "/mnt/drive9/workspace/notes.md",
        "/mnt/drive9/skills",
        "/mnt/drive9/skills/vam-pages2/x",
        "/mnt/drive9/skills/other/x",
        "/mnt/drive9/skills/vam-pages/../other/x",
        "/etc/passwd",
        "apps/x\0",
    ] {
        for tool in FILE_TOOLS {
            assert!(!call(tool, json!({ "path": path })), "{tool} {path:?}");
        }
        assert!(!call("glob", json!({ "path": path })), "glob {path:?}");
    }
}

#[test]
fn a_write_is_only_of_the_files_of_a_small_app() {
    for path in [
        "apps/todo/app.blocks",
        "apps/todo/queries.sql",
        "apps/todo/actions.sql",
        "apps/todo/tables.sql",
        "apps/todo/sample.sql",
        "apps/todo/changes/001-a.sql",
        "apps/to-do_2/app.blocks",
        "./apps//todo/./app.blocks",
        // The machine writes `app.blocks` for both.
        "apps/todo/app.blocks/",
        "apps/todo/app.blocks/.",
        // Judged, though the machine refuses an absolute path for a write as before.
        "/mnt/drive9/workspace/apps/todo/app.blocks",
    ] {
        for tool in WRITE_TOOLS {
            assert!(call(tool, json!({ "path": path })), "{tool} {path}");
        }
    }
    for path in [
        "apps",
        "apps/todo",
        "apps/todo/",
        "apps/app.blocks",
        "apps/todo/x/app.blocks",
        "apps/todo/APP.blocks",
        "apps/Todo/app.blocks",
        "apps/to do/app.blocks",
        "apps/todo/app.blocks ",
        "apps/todo/changes",
        "apps/todo/changes/1-a.sql",
        "apps/todo/changes/000-a.sql",
        "apps/todo/changes/001-a.sql/x",
        "apps/todo/changes/001-A.sql",
        "apps/todo/page.json",
        "apps/todo/handler.py",
        "apps/todo/data/app.db",
        "apps/todo/data/app.blocks",
        "apps/todo/../other/app.blocks",
        "apps/todo/app.blocks\0",
        "/mnt/drive9/skills/vam-pages/app.blocks",
        "/mnt/drive9/skills/vam-pages/apps/todo/app.blocks",
    ] {
        for tool in WRITE_TOOLS {
            assert!(!call(tool, json!({ "path": path })), "{tool} {path:?}");
        }
    }
    let long = format!("apps/{}/app.blocks", "a".repeat(65));
    assert!(!call("write_file", json!({ "path": long })));
}

/// The machine reads `path` if it is a string, also an empty one, and else `filepath`.
#[test]
fn a_file_tool_is_judged_by_the_path_the_machine_uses() {
    let good = "apps/todo/app.blocks";
    for tool in FILE_TOOLS {
        assert!(call(tool, json!({ "filepath": good })), "{tool}");
        for other in [json!(null), json!(5), json!(true), json!([good]), json!({})] {
            assert!(
                call(tool, json!({ "path": other, "filepath": good })),
                "{tool} {other}"
            );
            assert!(
                !call(tool, json!({ "path": other, "filepath": "notes.md" })),
                "{tool} {other}"
            );
            assert!(!call(tool, json!({ "path": other })), "{tool} {other}");
        }
        assert!(call(tool, json!({ "path": good, "filepath": "notes.md" })));
        assert!(!call(tool, json!({ "path": "notes.md", "filepath": good })));
        assert!(!call(tool, json!({ "path": "", "filepath": good })));
        assert!(!call(tool, json!({ "Path": good })));
        assert!(!call(tool, json!({ "file_path": good })));
        assert!(!call(tool, json!({})));
    }
    // `glob` ignores `filepath`, and without a `path` it searches everything.
    for args in [
        json!({ "pattern": "apps/*" }),
        json!({ "filepath": "apps" }),
        json!({ "path": 5, "filepath": "apps" }),
        json!({ "path": null }),
        json!({ "path": "", "filepath": "apps" }),
        json!({ "path": ["apps"] }),
    ] {
        assert!(!call("glob", args.clone()), "{args}");
    }
}

#[test]
fn a_publish_is_an_app_call_only_for_an_app_made_of_files() {
    let publish =
        |kind: Value, path: Value| call("page_publish", json!({ "kind": kind, "path": path }));
    // What the tool itself makes of each of these is `apps/todo/app.blocks`.
    for path in [
        "apps/todo/app.blocks",
        "./apps/todo/app.blocks",
        "workspace/apps/todo/app.blocks",
        "/workspace/apps/todo/app.blocks",
        " apps/todo/app.blocks ",
        "apps//todo/./app.blocks",
        "apps/x/../todo/app.blocks",
        "apps\\todo\\app.blocks",
    ] {
        assert!(publish(json!("app"), json!(path)), "{path}");
        let args = json!({ "kind": "app", "path": path, "title": "t" });
        let args = vam_spec::harness::json_to_struct(&args).expect("object");
        assert_eq!(
            crate::page_publish::parse_args(&args).expect(path).path,
            "apps/todo/app.blocks",
            "{path}"
        );
    }
    for path in [
        "apps/todo/page.json",
        "apps/app.blocks",
        "apps/todo/x/app.blocks",
        "apps/todo/APP.blocks",
        "apps/todo/app.blocks/../page.json",
        "/apps/todo/app.blocks",
        "/mnt/drive9/workspace/apps/todo/app.blocks",
        "../apps/todo/app.blocks",
        "cards/a.blocks",
        "",
    ] {
        assert!(!publish(json!("app"), json!(path)), "{path:?}");
    }
    let path = json!("apps/todo/app.blocks");
    for kind in [
        json!("App"),
        json!(" app"),
        json!("card"),
        json!("document"),
        json!("deck"),
        json!(""),
        json!(null),
        json!(["app"]),
    ] {
        assert!(!publish(kind.clone(), path.clone()), "{kind}");
    }
    assert!(!call("page_publish", json!({ "path": path })));
    assert!(!call("page_publish", json!({ "kind": "app" })));
    assert!(!call(
        "page_publish",
        json!({ "kind": "app", "filepath": path })
    ));
    assert!(!publish(json!("app"), json!(5)));
}

#[test]
fn a_test_a_press_and_the_guide_are_read_as_the_tools_read_them() {
    for path in [
        "apps/todo/app.blocks",
        "./apps/todo/app.blocks",
        "workspace/apps/todo/app.blocks",
        "/mnt/drive9/workspace/apps/todo/app.blocks",
    ] {
        assert!(call("try_app", json!({ "path": path })), "{path}");
    }
    for args in [
        json!({ "path": "apps/todo/page.json" }),
        json!({ "path": "apps/x/../todo/app.blocks" }),
        json!({ "path": "/apps/todo/app.blocks" }),
        json!({ "path": "notes.md" }),
        json!({ "path": "" }),
        json!({ "path": 5, "filepath": "apps/todo/app.blocks" }),
        json!({ "filepath": "apps/todo/app.blocks" }),
        json!({}),
    ] {
        assert!(!call("try_app", args.clone()), "{args}");
    }

    assert!(call("use_app", json!({})));
    assert!(call("use_app", json!({ "app": "todo", "button": "add" })));

    assert!(call("load_skill", json!({ "skill": "vam-pages" })));
    for skill in [
        json!("vam-pages "),
        json!("VAM-pages"),
        json!("vam-pages/x"),
        json!(""),
        json!("jira"),
        json!(5),
    ] {
        assert!(!call("load_skill", json!({ "skill": skill })), "{skill}");
    }
    assert!(!call("load_skill", json!({ "skill_id": "vam-pages" })));
    assert!(!call("load_skill", json!({})));
}

#[test]
fn no_other_tool_has_app_calls() {
    let args = json!({ "path": "apps/todo/app.blocks", "kind": "app", "skill": "vam-pages" });
    for tool in [
        "run",
        "grep",
        "view_page",
        "todo_write",
        "find_tools",
        "",
        "Read_file",
    ] {
        assert!(!call(tool, args.clone()), "{tool}");
    }
    for tool in TOOLS {
        assert_eq!(limit_sentence(tool).is_none(), tool == "use_app", "{tool}");
    }
    assert_eq!(limit_sentence("run"), None);
}

// ---- the mark ----------------------------------------------------------------------------

fn with_default(default: ToolDefault, rules: &[(&str, PermissionDecision)]) -> AgentPermissions {
    let mut permissions = permissions(rules);
    if let Some(tools) = permissions.tools.as_mut() {
        tools.default = default as i32;
    }
    permissions
}

fn full_catalog() -> Vec<ToolCatalogEntry> {
    let mut entries = catalog();
    entries.push(crate::use_app::catalog_entry());
    entries
}

/// A run of an agent with `permissions`, with every built-in and both host tools.
fn session(permissions: Option<AgentPermissions>) -> SqliteWorkflowStore {
    let store = setup(permissions, release_ver());
    store
        .record_tool_catalog(SESSION, &full_catalog())
        .expect("catalog");
    assemble(&store);
    store
}

fn assemble(store: &SqliteWorkflowStore) {
    assemble_session_targets(store, SESSION, &full_catalog(), &[]).expect("assemble");
}

fn marked(store: &SqliteWorkflowStore) -> BTreeSet<String> {
    store
        .list_session_tool_targets(SESSION)
        .expect("rows")
        .into_iter()
        .filter(|row| row.for_app_calls)
        .map(|row| row.tool_name)
        .collect()
}

fn names_of(tools: &[&str]) -> BTreeSet<String> {
    tools.iter().map(|tool| tool.to_string()).collect()
}

fn all_nine() -> BTreeSet<String> {
    names_of(&TOOLS)
}

fn sql(store: &SqliteWorkflowStore, statement: &str, value: &str) {
    let changed = store
        .connection
        .lock()
        .expect("lock")
        .execute(statement, [value])
        .expect("sql");
    assert_eq!(changed, 1, "{statement}");
}

#[test]
fn every_default_gets_the_mark_and_a_naming_rule_takes_it() {
    for default in [
        ToolDefault::Deny,
        ToolDefault::Ask,
        ToolDefault::Allow,
        ToolDefault::BySideEffect,
    ] {
        let store = session(Some(with_default(default, &[])));
        assert_eq!(marked(&store), all_nine(), "{default:?}");
    }
    for decision in [PermissionDecision::Deny, PermissionDecision::Ask] {
        let store = session(Some(permissions(&[("tools:*", decision)])));
        assert_eq!(marked(&store), all_nine(), "tools:* {decision:?}");
    }
    for decision in [
        PermissionDecision::Allow,
        PermissionDecision::Deny,
        PermissionDecision::Ask,
        PermissionDecision::AskEveryTime,
    ] {
        for tool in TOOLS {
            let target = format!("builtin:{tool}");
            let store = session(Some(with_default(
                ToolDefault::Deny,
                &[(&target, decision)],
            )));
            let mut expected = all_nine();
            expected.remove(tool);
            assert_eq!(marked(&store), expected, "{tool} {decision:?}");
        }
    }
    // An agent with a policy in the old format: the policy is asked at each use.
    assert_eq!(marked(&session(None)), all_nine());
}

#[test]
fn the_row_keeps_the_decision_of_own_settings() {
    let store = session(Some(with_default(ToolDefault::Deny, &[])));
    let row = target_for(&store, SESSION, "write_file")
        .expect("read")
        .expect("row");
    assert_eq!(row.agent_rule, ScopeRule::Deny);
    assert!(row.agent_deny_is_default());
    let copy = row.as_app_call();
    assert_eq!(copy.agent_rule, ScopeRule::Allow);
    assert_eq!(copy.deciding_scope, "platform");
    assert_eq!(copy.deciding_rule, RULE);
    assert_eq!(copy.source_rule, row.source_rule);
    assert_eq!(copy.org_rule, row.org_rule);
    assert_eq!(copy.target, row.target);
}

#[test]
fn a_rule_written_during_the_run_takes_the_mark_off() {
    let store = session(Some(with_default(ToolDefault::Deny, &[])));
    sql(
        &store,
        "UPDATE session_tool_targets SET always_offered = 1 \
         WHERE tool_name = 'write_file' AND session_id = ?1",
        SESSION,
    );
    store
        .apply_agent_rule_to_session(SESSION, "builtin:write_file", ScopeRule::Deny)
        .expect("apply");
    let mut expected = all_nine();
    expected.remove("write_file");
    assert_eq!(marked(&store), expected);
}

fn shared_app(store: &SqliteWorkflowStore) -> String {
    store
        .create_shared_app_once(LOCAL_USER_ID, "key", "shared", AGENT, "1.0.0")
        .expect("app")
        .app_id
}

fn space(store: &SqliteWorkflowStore) -> String {
    store
        .create_space(LOCAL_USER_ID, Some(AGENT), "s", "run", None)
        .expect("space")
        .space_id
}

#[test]
fn a_shared_app_gets_nothing_and_a_background_job_gets_the_mark() {
    let fresh = || session(Some(with_default(ToolDefault::Deny, &[])));

    let store = fresh();
    let app = shared_app(&store);
    sql(
        &store,
        &format!("UPDATE runs SET app_id = ?1 WHERE run_id = '{RUN}'"),
        &app,
    );
    assemble(&store);
    assert_eq!(marked(&store), BTreeSet::new(), "a shared App's run");

    // A run that names a shared App's Space, and one whose session holds it.
    for statement in [
        format!("UPDATE runs SET spec_json = json_set(spec_json, '$.spaceId', ?1) WHERE run_id = '{RUN}'"),
        format!("UPDATE sessions SET workspace_id = ?1 WHERE session_id = '{SESSION}'"),
    ] {
        let store = fresh();
        let app = shared_app(&store);
        let space = space(&store);
        sql(&store, &statement, &space);
        assemble(&store);
        assert_eq!(marked(&store), all_nine(), "the owner's own Space: {statement}");
        sql(
            &store,
            &format!("UPDATE spaces SET app_id = ?1 WHERE space_id = '{space}'"),
            &app,
        );
        assemble(&store);
        assert_eq!(marked(&store), BTreeSet::new(), "{statement}");
    }

    let store = fresh();
    sql(
        &store,
        &format!("UPDATE runs SET source = ?1 WHERE run_id = '{RUN}'"),
        &format!("{}job", crate::background::SOURCE_PREFIX),
    );
    assemble(&store);
    assert_eq!(marked(&store), all_nine(), "a background job");
}

#[test]
fn a_session_that_cannot_be_judged_gets_nothing() {
    let fresh = || session(Some(with_default(ToolDefault::Deny, &[])));
    for (case, statement) in [
        (
            "no run",
            "UPDATE runs SET session_id = 'gone' WHERE session_id = ?1",
        ),
        (
            "no agent",
            "UPDATE runs SET agent_urn = NULL WHERE session_id = ?1",
        ),
        (
            "no workspace",
            "UPDATE sessions SET workspace_id = '' WHERE session_id = ?1",
        ),
    ] {
        let store = fresh();
        sql(&store, statement, SESSION);
        assert!(!here(&store, SESSION), "{case}");
    }
    let store = fresh();
    assert!(here(&store, SESSION));
    store
        .connection
        .lock()
        .expect("lock")
        .execute_batch("DROP TABLE spaces")
        .expect("drop");
    assert!(!here(&store, SESSION), "the Spaces can't be read");
}

#[test]
fn a_skill_an_mcp_or_a_hosted_tool_of_the_same_name_gets_no_mark() {
    let entry = |name: &str, command: &str, entrypoint: &str, skill: &str| ToolCatalogEntry {
        tool_name: name.to_string(),
        command: command.to_string(),
        entrypoint: entrypoint.to_string(),
        digest: String::new(),
        side_effect: 2,
        skill_name: skill.to_string(),
        approval_required: false,
        brings_outside_words: false,
    };
    let entries = [
        entry("read_file", "bun", "read_file", "files"),
        entry("write_file", "host", "hosted:files/write_file", ""),
        entry("use_app", "host", "", ""),
    ];
    let mcp = [PlannedMcpTool {
        connection_id: "c1".to_string(),
        server_url: "https://mcp.example.com".to_string(),
        vendor_tool: "use_app".to_string(),
        guest_name: "use_app".to_string(),
        side_effect: 3,
        ask: false,
    }];
    let store = setup(Some(with_default(ToolDefault::Deny, &[])), release_ver());
    store
        .record_tool_catalog(SESSION, &entries)
        .expect("catalog");
    assemble_session_targets(&store, SESSION, &entries, &mcp).expect("assemble");
    assert_eq!(
        store
            .list_session_tool_targets(SESSION)
            .expect("rows")
            .len(),
        3
    );
    assert_eq!(marked(&store), BTreeSet::new());
}

// ---- the offer ---------------------------------------------------------------------------

fn offered(store: &SqliteWorkflowStore) -> BTreeSet<String> {
    context(store)
        .advertised_tool_names(store)
        .into_iter()
        .collect()
}

fn offered_without_marks(store: &SqliteWorkflowStore) -> BTreeSet<String> {
    store
        .connection
        .lock()
        .expect("lock")
        .execute("UPDATE session_tool_targets SET for_app_calls = 0", [])
        .expect("unmark");
    offered(store)
}

#[test]
fn an_agent_that_denies_by_default_is_offered_the_app_tools_and_nothing_else() {
    let store = session(Some(with_default(ToolDefault::Deny, &[])));
    let with = offered(&store);
    let without = offered_without_marks(&store);
    let mut added = all_nine();
    // `try_app` still needs `run`.
    added.remove("try_app");
    assert_eq!(with, without.union(&added).cloned().collect());
    for tool in ["run", "grep", "view_page", "todo_write", "try_app"] {
        assert!(!with.contains(tool), "{tool}");
    }
    for tool in &added {
        assert!(!without.contains(tool), "{tool} is offered anyway");
    }
}

#[test]
fn a_rule_or_a_shared_app_still_decides_the_offer() {
    let store = session(Some(with_default(
        ToolDefault::Deny,
        &[
            ("builtin:use_app", PermissionDecision::Deny),
            ("builtin:run", PermissionDecision::Allow),
        ],
    )));
    let names = offered(&store);
    assert!(!names.contains("use_app"));
    assert!(names.contains("try_app") && names.contains("page_publish"));

    let store = session(Some(with_default(ToolDefault::Deny, &[])));
    let app = shared_app(&store);
    sql(
        &store,
        &format!("UPDATE runs SET app_id = ?1 WHERE run_id = '{RUN}'"),
        &app,
    );
    assemble(&store);
    let names = offered(&store);
    assert_eq!(names, offered_without_marks(&store));
}

/// An old-format context whose policy is `cedar`.
fn old_format(cedar: &str) -> SessionSecurityContext {
    CedarPolicyEngine::from_default_schema(cedar, PolicyMode::Enforce, 1).expect("compiles");
    SessionSecurityContext::new(
        SESSION.to_string(),
        AGENT.to_string(),
        cedar,
        PolicyMode::Enforce,
        1,
        ed25519_dalek::SigningKey::from_bytes(&[7u8; 32]),
        None,
        std::sync::Arc::new(vam_inference::SessionBudget::new(None)),
    )
    .expect("context")
}

#[test]
fn an_old_format_policy_hides_a_tool_only_when_it_forbids_or_asks() {
    let store = session(None);
    let names = |cedar: &str| -> BTreeSet<String> {
        old_format(cedar)
            .advertised_tool_names(&store)
            .into_iter()
            .collect()
    };
    let nothing =
        r#"permit (principal, action == Action::"ExecuteTool", resource == Tool::"run");"#;
    let mut expected = all_nine();
    expected.remove("try_app");
    expected.insert("run".to_string());
    let all = names(nothing);
    assert!(expected.is_subset(&all), "{all:?}");
    assert!(all.contains("try_app"), "it has `run` and `page_publish`");

    let forbids = format!(
        r#"{nothing} forbid (principal, action == Action::"ExecuteTool", resource == Tool::"page_publish");"#
    );
    let left = names(&forbids);
    assert!(
        !left.contains("page_publish") && !left.contains("try_app"),
        "{left:?}"
    );

    let asks = format!(
        r#"{nothing} forbid (principal, action == Action::"ExecuteTool", resource == Tool::"use_app")
           unless {{ context has hitl_approved && context.hitl_approved }};"#
    );
    assert!(!names(&asks).contains("use_app"));

    // A policy with an evaluation error is no missing permission.
    let broken = format!(
        r#"{nothing} forbid (principal, action == Action::"ExecuteTool", resource == Tool::"use_app")
           when {{ context has side_effect && context.side_effect + 9223372036854775807 > 0 }};"#
    );
    assert!(!names(&broken).contains("use_app"));
}

// ---- explain -----------------------------------------------------------------------------

const LINE: &str = "\n  Allowed for apps made of files: part of VAM.";

fn explain(
    store: &SqliteWorkflowStore,
    tool: &str,
) -> crate::permissions_view::PermissionExplanation {
    crate::permissions_view::explain_permissions(
        store,
        LOCAL_USER_ID,
        false,
        AGENT,
        None,
        Some(tool),
        None,
    )
    .expect(tool)
}

#[test]
fn explain_keeps_the_decision_and_says_what_apps_add() {
    let store = setup(Some(with_default(ToolDefault::Deny, &[])), release_ver());
    for tool in TOOLS {
        let answer = explain(&store, tool);
        assert_eq!(answer.decision, "deny", "{tool}");
        assert!(answer.text.ends_with(LINE), "{tool}: {}", answer.text);
    }
    assert!(!explain(&store, "run").text.contains(LINE));
    assert!(explain(&store, "builtin:page_publish").text.ends_with(LINE));

    let store = setup(
        Some(with_default(
            ToolDefault::Deny,
            &[("builtin:write_file", PermissionDecision::Allow)],
        )),
        release_ver(),
    );
    let answer = explain(&store, "write_file");
    assert_eq!(answer.decision, "allow");
    assert!(!answer.text.contains(LINE), "{}", answer.text);

    // Old format: the fallback policy allows the file tools and says nothing of `use_app`.
    let store = setup(None, release_ver());
    for tool in ["read_file", "use_app", "page_publish"] {
        let answer = explain(&store, tool);
        assert!(answer.text.ends_with(LINE), "{tool}: {}", answer.text);
    }
    assert!(!explain(&store, "run").text.contains(LINE));
}
