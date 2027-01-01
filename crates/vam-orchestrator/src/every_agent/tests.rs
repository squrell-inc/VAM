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
    // `glob` counts only with `path`, and without one it searches everything.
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
        "apps\\todo\\app.blocks",
        "/mnt/drive9/workspace/apps/todo/app.blocks",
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
    // The tool resolves `..`; an app call takes none (FA-R125).
    for path in [
        "apps/x/../todo/app.blocks",
        "apps\\x\\..\\todo\\app.blocks",
        "apps/x/ .. /app.blocks",
        "apps/todo/page.json",
        "apps/app.blocks",
        "apps/todo/x/app.blocks",
        "apps/todo/APP.blocks",
        "apps/todo/app.blocks/../page.json",
        "/apps/todo/app.blocks",
        "/mnt/drive9/workspacefoo/apps/todo/app.blocks",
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
    let added = all_nine();
    assert_eq!(with, without.union(&added).cloned().collect());
    // The whole offer. `post_message` and `show` are every agent's anyway.
    assert_eq!(
        with,
        names_of(&[
            "delete_file",
            "edit_file",
            "glob",
            "load_skill",
            "page_publish",
            "read_file",
            "try_app",
            "use_app",
            "write_file",
        ])
    );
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

/// The line is left out where an app call would be refused with or without an approval.
#[test]
fn explain_says_nothing_of_apps_where_a_deny_or_a_forbid_refuses() {
    const POLICY: &str = "urn:vam:policy:local.vam.dev/acme/advanced";
    let advanced = |cedar: &str| {
        let mut own = with_default(ToolDefault::Deny, &[]);
        own.advanced = vec![vam_spec::v1::ResourceRef {
            resource_id: Some(vam_spec::v1::ResourceId {
                urn: POLICY.to_string(),
            }),
            ..Default::default()
        }];
        let store = setup(Some(own), release_ver());
        store.put_policy(POLICY, cedar).expect("policy");
        explain(&store, "write_file").text
    };
    let forbid = "forbid (principal, action == Action::\"ExecuteTool\", \
         resource == Tool::\"write_file\")";
    let refused = advanced(&format!("{forbid};"));
    assert!(!refused.contains(LINE), "{refused}");
    // One that an approval lifts, one of a path and one of another tool refuse nothing outright.
    for cedar in [
        format!("{forbid} unless {{ context has hitl_approved && context.hitl_approved }};"),
        format!("{forbid} when {{ context has path && context.path like \"x*\" }};"),
        forbid.replace("write_file", "run") + ";",
    ] {
        let text = advanced(&cedar);
        assert!(text.ends_with(LINE), "{cedar}: {text}");
    }

    let w = denying(&[]);
    let row = crate::session_targets::target_for(&w.store, SESSION, "write_file")
        .expect("read")
        .expect("row");
    assert!(!refused_outright("", AGENT, &row));
    for rule in [ScopeRule::Deny, ScopeRule::Ask] {
        let org = crate::session_targets::SessionToolTarget {
            org_rule: rule,
            ..row.clone()
        };
        let source = crate::session_targets::SessionToolTarget {
            source_rule: rule,
            ..row.clone()
        };
        for row in [org, source] {
            assert_eq!(
                refused_outright("", AGENT, &row),
                rule == ScopeRule::Deny,
                "{rule:?}"
            );
        }
    }
}

// ---- the check of a call -------------------------------------------------------------------

use crate::permissions_view::refused_outright;

use std::sync::Arc;

use prost::Message;
use vam_spec::v1::tool_intent_response::Disposition;
use vam_spec::v1::{Denial, ToolIntentRequest, ToolIntentResponse};

use crate::choice_use::tests::{
    approve, assert_asks, assert_refused, assert_runs, count, flag, publish, save, sql as run_sql,
    World, DENIED_BY_CHOICE,
};
use crate::security::permissions_mode_tests::{
    agent, draft_ver, lease, rows, screen_in_own_chat, setup_agent,
};

/// The run is in the owner's own chat and was screened, so saved choices count.
fn world_of(store: SqliteWorkflowStore) -> World {
    store
        .record_tool_catalog(SESSION, &full_catalog())
        .expect("catalog");
    assemble(&store);
    screen_in_own_chat(&store);
    let ctx = context(&store);
    World {
        store: Arc::new(store),
        ctx,
    }
}

fn defaulting(default: ToolDefault, rules: &[(&str, PermissionDecision)]) -> World {
    world_of(setup(Some(with_default(default, rules)), release_ver()))
}

fn denying(rules: &[(&str, PermissionDecision)]) -> World {
    defaulting(ToolDefault::Deny, rules)
}

fn send(w: &World, tool: &str, args: Value) -> ToolIntentResponse {
    let entry = w.store.get_tool(SESSION, tool).expect("read").expect(tool);
    w.ctx.handle_tool_intent_request(
        &w.store,
        ToolIntentRequest {
            lease: Some(lease()),
            tool_name: tool.to_string(),
            arguments: Some(vam_spec::harness::json_to_struct(&args).expect("an object")),
            arguments_digest: None,
            script_digest: (!entry.digest.is_empty()).then_some(vam_spec::v1::Digest {
                algorithm: 1,
                hex_hash: entry.digest,
            }),
            call_id: String::new(),
        },
    )
}

const BLOCKS: &str = "apps/todo/app.blocks";

fn write_of(path: &str) -> Value {
    json!({ "path": path, "content": "x" })
}

fn write_app(w: &World) -> ToolIntentResponse {
    send(w, "write_file", write_of(BLOCKS))
}

/// Each tool with a call that is an app call and one that is not. `use_app` has only the first
/// and its gate is tested in `use_app`.
fn calls() -> Vec<(&'static str, Value, Value)> {
    vec![
        (
            "read_file",
            json!({ "path": BLOCKS }),
            json!({ "path": "notes.md" }),
        ),
        (
            "glob",
            json!({ "path": "apps", "pattern": "*" }),
            json!({ "pattern": "*" }),
        ),
        ("write_file", write_of(BLOCKS), write_of("notes.md")),
        (
            "edit_file",
            json!({ "path": "apps/todo/queries.sql", "old_string": "a", "new_string": "b" }),
            json!({ "path": "apps/todo/handler.py", "old_string": "a", "new_string": "b" }),
        ),
        (
            "delete_file",
            json!({ "path": "apps/todo/actions.sql" }),
            json!({ "path": "apps/todo/data/app.db" }),
        ),
        (
            "page_publish",
            json!({ "kind": "app", "path": BLOCKS, "title": "t" }),
            json!({ "kind": "app", "path": "apps/x/../todo/app.blocks", "title": "t" }),
        ),
        (
            "try_app",
            json!({ "path": BLOCKS }),
            json!({ "path": "apps/todo/page.json" }),
        ),
        (
            "load_skill",
            json!({ "skill": "vam-pages" }),
            json!({ "skill": "jira" }),
        ),
    ]
}

fn denial(response: &ToolIntentResponse) -> Denial {
    assert_eq!(
        response.disposition,
        Disposition::Denied as i32,
        "{response:?}"
    );
    let error = response.error.as_ref().expect("error");
    Denial::decode(error.details[0].value.as_slice()).expect("denial")
}

/// The record of the last call: who decided, and the scope and rule it rested on.
fn last(w: &World) -> (String, String, String, String) {
    let row = rows(&w.store).pop().expect("a decision row");
    (
        row.disposition,
        row.decided_by,
        row.deciding_scope,
        row.deciding_rule,
    )
}

#[track_caller]
fn assert_recorded_as_apps(w: &World) {
    let (disposition, _, scope, rule) = last(w);
    assert_eq!(
        (disposition.as_str(), scope.as_str(), rule.as_str()),
        ("allowed", "platform", RULE)
    );
}

#[test]
fn a_default_deny_runs_app_calls_and_refuses_the_rest_with_the_limit() {
    let w = denying(&[]);
    // The same calls with no mark say what a refusal was before FA5.
    let before = denying(&[]);
    before
        .store
        .connection
        .lock()
        .expect("lock")
        .execute("UPDATE session_tool_targets SET for_app_calls = 0", [])
        .expect("unmark");
    for (tool, inside, outside) in calls() {
        assert_runs(&send(&w, tool, inside.clone()));
        assert_recorded_as_apps(&w);
        // An old app's test needs `run`, and says so instead of the limit (FA-R126).
        if tool == "try_app" {
            assert_refused(&send(&w, tool, outside), NEEDS_RUN);
            continue;
        }

        let today = denial(&send(&before, tool, outside.clone()));
        let now = denial(&send(&w, tool, outside.clone()));
        let limit = limit_sentence(tool).expect(tool);
        assert_eq!(now.text, format!("{} {limit}", today.text), "{tool}");
        assert_eq!(now.fix, today.fix, "{tool}");
        assert!(now.fix.is_some(), "{tool}: the offer to allow stays");
        // The model reads the status message, not the denial's text.
        let said = send(&w, tool, outside.clone())
            .error
            .expect("error")
            .message;
        assert!(said.ends_with(limit), "{tool}: {said}");
        assert_ne!(last(&w).3, RULE, "{tool}");
        denial(&send(&before, tool, inside));
    }
    assert_runs(&send(
        &w,
        "read_file",
        json!({ "path": "/mnt/drive9/skills/vam-pages/SKILLS.md" }),
    ));
}

const NEEDS_RUN: &str =
    "testing an app with page.json runs its program, and this agent may not use run";

/// FA-R126, FA-R123: a test of a small app starts only the core; an old app's needs `run`.
#[test]
fn a_test_of_an_app_made_of_files_needs_no_run() {
    let small = json!({ "path": BLOCKS });
    let old = json!({ "path": "apps/todo/page.json" });
    let by_rule = [("builtin:run", PermissionDecision::Deny)];
    for w in [
        denying(&[]),
        defaulting(ToolDefault::Allow, &by_rule),
        defaulting(ToolDefault::Ask, &by_rule),
    ] {
        assert!(w
            .ctx
            .advertised_tool_names(&w.store)
            .contains(&"try_app".to_string()));
        assert_runs(&send(&w, "try_app", small.clone()));
        assert_refused(&send(&w, "try_app", old.clone()), NEEDS_RUN);
        assert_eq!(last(&w).1, "gate");
        let limit = limit_sentence("try_app").expect("sentence");
        for unread in [json!({ "path": "notes.md" }), json!({})] {
            assert_refused(&send(&w, "try_app", unread), limit);
            assert_eq!(last(&w).1, "gate");
        }
    }
    // With `run` and no default, an old app's test is beyond apps.
    let w = denying(&[("builtin:run", PermissionDecision::Allow)]);
    let refused = denial(&send(&w, "try_app", old));
    let limit = limit_sentence("try_app").expect("sentence");
    assert!(refused.text.ends_with(limit), "{}", refused.text);
}

#[test]
fn a_default_ask_shows_a_card_only_beyond_apps() {
    for (tool, inside, outside) in calls() {
        let w = defaulting(ToolDefault::Ask, &[]);
        assert_runs(&send(&w, tool, inside));
        assert_recorded_as_apps(&w);
        assert_asks(&send(&w, tool, outside));
        assert_eq!(last(&w).0, "asked", "{tool}");
        assert_ne!(last(&w).3, RULE, "{tool}");
    }
}

#[test]
fn a_tool_that_own_settings_allow_is_recorded_as_before() {
    let w = defaulting(ToolDefault::Allow, &[]);
    for (tool, inside, outside) in calls() {
        assert_runs(&send(&w, tool, inside));
        assert_ne!(last(&w).3, RULE, "{tool}");
        assert_runs(&send(&w, tool, outside));
    }
    let w = denying(&[(WRITE_RULE, PermissionDecision::Allow)]);
    assert_runs(&write_app(&w));
    assert_eq!(last(&w).2, "agent");
    assert_ne!(last(&w).3, RULE);
}

const WRITE_RULE: &str = "builtin:write_file";

/// A call of each kind of app call: a read, a write, a publish, a press and the guide.
fn kinds() -> Vec<(&'static str, Value)> {
    let mut kinds: Vec<_> = calls()
        .into_iter()
        .filter(|(tool, ..)| {
            [
                "read_file",
                "write_file",
                "page_publish",
                "try_app",
                "load_skill",
            ]
            .contains(tool)
        })
        .map(|(tool, inside, _)| (tool, inside))
        .collect();
    kinds.push(("use_app", json!({})));
    kinds
}

fn with_policy(w: World, cedar: &str) -> World {
    let resolved =
        crate::security::resolve_session_policy(&w.store, SESSION, Some(AGENT)).expect("resolve");
    let mut ctx = old_format(&crate::security::compose_policy(&resolved.cedar, cedar));
    ctx = ctx.with_policy_mode(resolved.mode);
    World {
        store: w.store,
        ctx,
    }
}

#[test]
fn a_rule_and_a_forbid_still_win() {
    for (tool, args) in kinds() {
        let target = format!("builtin:{tool}");
        let w = denying(&[(&target, PermissionDecision::Deny)]);
        let refused = denial(&send(&w, tool, args.clone()));
        if let Some(limit) = limit_sentence(tool) {
            assert!(!refused.text.contains(limit), "{tool}: {}", refused.text);
        }
        // `use_app` asks on its own card, from its gate.
        if tool != "use_app" {
            for ask in [PermissionDecision::Ask, PermissionDecision::AskEveryTime] {
                let w = denying(&[(&target, ask)]);
                assert_asks(&send(&w, tool, args.clone()));
            }
        }
        let forbid = format!(
            "forbid (principal, action == Action::\"ExecuteTool\", resource == Tool::\"{tool}\");"
        );
        let w = with_policy(denying(&[]), &forbid);
        let refused = denial(&send(&w, tool, args));
        if let Some(limit) = limit_sentence(tool) {
            assert!(!refused.text.contains(limit), "{tool}: {}", refused.text);
        }
    }
}

#[test]
fn a_path_limit_still_wins() {
    let w = denying(&[]);
    let big = "x".repeat(10 * 1024 * 1024 + 1);
    let edit = json!({ "path": "apps/todo/queries.sql", "old_string": "a", "new_string": big });
    for (tool, args) in [
        ("write_file", json!({ "path": BLOCKS, "content": big })),
        ("edit_file", edit),
    ] {
        denial(&send(&w, tool, args));
        assert_eq!(last(&w).1, "path_limb", "{tool}");
    }
    // An absolute path in another mount is no app call, and the limb would refuse it too.
    denial(&send(&w, "write_file", write_of("/etc/passwd")));

    // A path that a policy forbids, for each tool that the path limit reads.
    let forbid = |action: &str| {
        format!(
            "forbid (principal, action == Action::\"{action}\", resource) \
             when {{ context has path && context.path like \"*/apps/*\" }};"
        )
    };
    let both = format!("{} {}", forbid("ReadFile"), forbid("WriteFile"));
    let w = with_policy(denying(&[]), &both);
    for (tool, inside, _) in calls() {
        if ![
            "read_file",
            "glob",
            "write_file",
            "edit_file",
            "delete_file",
            "try_app",
        ]
        .contains(&tool)
        {
            continue;
        }
        // `glob` of `apps` itself: what is in it is forbidden.
        denial(&send(&w, tool, inside));
        assert_eq!(last(&w).1, "path_limb", "{tool}");
    }
}

#[test]
fn a_guard_still_wins() {
    let mut every: Vec<_> = calls()
        .into_iter()
        .map(|(tool, inside, _)| (tool, inside))
        .collect();
    every.push(("use_app", json!({})));
    let store = setup(Some(with_default(ToolDefault::Deny, &[])), release_ver());
    store
        .init_playbook_run(
            RUN,
            &crate::workflow::PlaybookRunPin {
                urn: "urn:vam:playbook:local.vam.dev/acme/guards".to_string(),
                version: "1.0.0".to_string(),
                digest: "d".repeat(64),
            },
            &vam_spec::v1::PlaybookSpec {
                steps: vec![vam_spec::v1::PlaybookStep {
                    id: "query".to_string(),
                    instruction: "query".to_string(),
                    ..Default::default()
                }],
                guards: vec![vam_spec::v1::PlaybookGuard {
                    tools: every.iter().map(|(tool, _)| tool.to_string()).collect(),
                    allowed_when: vec!["query:done".to_string()],
                    ..Default::default()
                }],
                ..Default::default()
            },
        )
        .expect("playbook");
    let w = world_of(store);
    for (tool, args) in every {
        assert_refused(
            &send(&w, tool, args),
            "blocked until step `query` is `done`",
        );
        assert_eq!(last(&w).1, "playbook_guard", "{tool}");
    }
}

#[test]
fn a_saved_always_deny_is_read_for_every_app_call() {
    for default in [ToolDefault::Deny, ToolDefault::Ask, ToolDefault::Allow] {
        for (tool, args) in kinds() {
            let w = defaulting(default, &[]);
            save(&w, &format!("builtin:{tool}"), "deny");
            assert_refused(&send(&w, tool, args), DENIED_BY_CHOICE);
            assert_eq!(last(&w).1, "saved_choice", "{tool} {default:?}");
            assert_ne!(last(&w).3, RULE);
        }
    }
    // A saved allow is not what let an app call through.
    let w = denying(&[]);
    save(&w, WRITE_RULE, "allow");
    assert_runs(&write_app(&w));
    assert_recorded_as_apps(&w);
    // A deny of another tool, or in another workspace, is not this one's.
    let w = denying(&[]);
    save(&w, "builtin:edit_file", "deny");
    run_sql(
        &w,
        "INSERT INTO tool_choices (choice_id, space_id, run_id, target, decision, created_at, \
         approval_id) VALUES ('c-other', 'another', '', ?1, 'deny', 0, 'a')",
        [WRITE_RULE],
    );
    assert_runs(&write_app(&w));
}

/// Each way a choice can't be used now.
#[allow(clippy::type_complexity)]
fn unusable() -> [(&'static str, fn(&World)); 3] {
    [
        ("paused", flag),
        ("not checked", |w| {
            run_sql(w, "UPDATE runs SET source = 'who knows'", [])
        }),
        ("not readable", |w| {
            run_sql(w, "ALTER TABLE tool_choices RENAME TO gone", [])
        }),
    ]
}

#[test]
fn a_deny_that_cannot_be_used_leaves_the_call_to_own_settings() {
    for (case, break_it) in unusable() {
        let w = denying(&[]);
        save(&w, WRITE_RULE, "deny");
        break_it(&w);
        let refused = denial(&write_app(&w));
        // It is an app call, so no sentence about the limit.
        let limit = limit_sentence("write_file").expect("sentence");
        assert!(!refused.text.contains(limit), "{case}: {}", refused.text);

        let w = defaulting(ToolDefault::Ask, &[]);
        save(&w, WRITE_RULE, "deny");
        break_it(&w);
        assert_asks(&write_app(&w));
    }
    // A draft run reads no saved choice, and one that denies still stops the app call.
    for (default, saved) in [(ToolDefault::Deny, false), (ToolDefault::Ask, false)]
        .into_iter()
        .chain([(ToolDefault::Deny, true), (ToolDefault::Ask, true)])
    {
        let w = world_of(setup(Some(with_default(default, &[])), draft_ver()));
        if !saved {
            assert_runs(&write_app(&w));
            continue;
        }
        save(&w, WRITE_RULE, "deny");
        match default {
            ToolDefault::Deny => {
                denial(&write_app(&w));
            }
            _ => {
                assert_asks(&write_app(&w));
            }
        }
    }
}

#[test]
fn an_always_deny_written_into_the_run_stops_the_next_app_call() {
    let w = denying(&[]);
    assert_runs(&write_app(&w));
    run_sql(
        &w,
        "UPDATE session_tool_targets SET always_offered = 1 WHERE tool_name = 'write_file'",
        [],
    );
    w.store
        .apply_agent_rule_to_session(SESSION, WRITE_RULE, ScopeRule::Deny)
        .expect("apply");
    denial(&write_app(&w));
}

#[test]
fn what_cannot_be_judged_at_the_call_is_no_app_call() {
    // The run became a shared App's, and the Spaces became unreadable, after the start.
    let w = denying(&[]);
    assert_runs(&write_app(&w));
    let app = shared_app(&w.store);
    run_sql(&w, "UPDATE runs SET app_id = ?1", [app]);
    denial(&write_app(&w));

    let w = denying(&[]);
    w.store
        .connection
        .lock()
        .expect("lock")
        .execute_batch("ALTER TABLE spaces RENAME TO gone")
        .expect("rename");
    denial(&write_app(&w));

    // A background job writes its app's files like any run.
    let w = denying(&[]);
    run_sql(
        &w,
        "UPDATE runs SET source = ?1",
        [format!("{}job", crate::background::SOURCE_PREFIX)],
    );
    assert_runs(&write_app(&w));
}

fn publish_in(store: &SqliteWorkflowStore, space_id: &str, path: &str) {
    store
        .publish_page_version(&crate::pages::NewVersion {
            owner_user_id: LOCAL_USER_ID,
            space_id,
            path,
            kind: "app",
            title: "Old",
            size: None,
            refresh_note: None,
            agent_urn: AGENT,
            agent_version: "1.0.0",
            thread_id: "",
            manifest_hash: "h",
            source_manifest: None,
            run_id: "run-publish",
            call_id: "call-publish",
            bytes_total: 1,
            asset_count: 0,
            clean_report: "{}",
            published_by: None,
            made_from: None,
        })
        .expect("published");
}

#[test]
fn nothing_is_written_into_the_folder_of_a_published_old_app() {
    let held = |w: &World| w.store.session_workspace_id(SESSION).expect("workspace");
    let limit = |tool: &str| limit_sentence(tool).expect(tool);

    let w = denying(&[]);
    publish_in(&w.store, &held(&w), "apps/todo/page.json");
    for (tool, inside, _) in calls() {
        if !tool.ends_with("_file") || tool == "read_file" {
            continue;
        }
        let refused = denial(&send(&w, tool, inside));
        assert!(refused.text.ends_with(IN_OLD_APP), "{}", refused.text);
        assert!(!refused.text.contains(limit(tool)), "{}", refused.text);
    }
    assert_runs(&send(&w, "read_file", json!({ "path": BLOCKS })));
    assert_runs(&send(&w, "write_file", write_of("apps/todo2/app.blocks")));

    // The folder above holds every app's.
    let w = denying(&[]);
    publish_in(&w.store, &held(&w), "apps/page.json");
    denial(&write_app(&w));
    denial(&send(&w, "write_file", write_of("apps/other/app.blocks")));

    // An app made of files and an old app of another workspace hold nothing back.
    let w = denying(&[]);
    publish_in(&w.store, &held(&w), BLOCKS);
    publish_in(&w.store, "another", "apps/todo/page.json");
    assert_runs(&write_app(&w));

    // A background job's copy also answers for the job's main workspace.
    let w = denying(&[]);
    let main = space(&w.store);
    publish_in(&w.store, &main, "apps/todo/page.json");
    assert_runs(&write_app(&w));
    run_sql(
        &w,
        "INSERT INTO background_jobs (job_id, owner_user_id, agent_urn, main_space_id, \
         main_thread_id, parent_run_id, copy_space_id, copy_thread_id, run_id, title, state, \
         created_at) VALUES ('j', '', '', ?1, '', '', ?2, '', '', '', 'running', 0)",
        [main, held(&w)],
    );
    denial(&write_app(&w));

    let w = denying(&[]);
    w.store
        .connection
        .lock()
        .expect("lock")
        .execute_batch("ALTER TABLE pages RENAME TO gone")
        .expect("rename");
    denial(&write_app(&w));
    assert_eq!(count(&w, "SELECT COUNT(*) FROM session_tool_targets WHERE for_app_calls = 0 AND tool_name = 'write_file'"), 0);
}

// ---- the old format --------------------------------------------------------------------------

const POLICY: &str = "urn:vam:policy:local.vam.dev/acme/old";

/// A draft run of an agent whose policy in the old format is `cedar`, which floats until a
/// release pins it; `None` is a declared policy that the catalog lacks.
fn old_store(cedar: Option<&str>) -> SqliteWorkflowStore {
    let mut spec = agent(None);
    spec.capability_policy = Some(vam_spec::v1::CapabilityPolicyRef {
        policy_ref: Some(vam_spec::v1::ResourceRef {
            resource_id: Some(vam_spec::v1::ResourceId {
                urn: POLICY.to_string(),
            }),
            ..Default::default()
        }),
        ..Default::default()
    });
    // The agent is published with its policy, so a missing one goes after that.
    let text = cedar.map_or_else(|| permit("run"), str::to_string);
    let store = setup_agent(spec, draft_ver(), Some((POLICY, &text)));
    if cedar.is_none() {
        drop_policy(&store);
    }
    store
}

fn drop_policy(store: &SqliteWorkflowStore) {
    let changed = store
        .connection
        .lock()
        .expect("lock")
        .execute("UPDATE policies SET urn = 'urn:gone'", [])
        .expect("sql");
    assert!(changed > 0);
}

fn old_world(cedar: &str) -> World {
    world_of(old_store(Some(cedar)))
}

fn permit(tool: &str) -> String {
    format!("permit (principal, action == Action::\"ExecuteTool\", resource == Tool::\"{tool}\");")
}

#[test]
fn an_old_policy_without_the_tools_leaves_app_calls() {
    let w = old_world(&permit("run"));
    for (tool, inside, outside) in calls() {
        assert_runs(&send(&w, tool, inside));
        assert_recorded_as_apps(&w);
        let refused = denial(&send(&w, tool, outside));
        let limit = limit_sentence(tool).expect(tool);
        assert!(refused.text.ends_with(limit), "{tool}: {}", refused.text);
    }
    assert_runs(&send(&w, "use_app", json!({ "list": true })));
}

/// The policy permits the tool and says nothing of paths.
#[test]
fn an_old_policy_that_says_nothing_of_the_path_leaves_the_files_of_apps() {
    let w = old_world(&permit("write_file"));
    assert_runs(&write_app(&w));
    assert_recorded_as_apps(&w);
    // The tool is permitted, so the sentence about the limit would not be true.
    let refused = denial(&send(&w, "write_file", write_of("notes.md")));
    assert_eq!(last(&w).1, "path_limb");
    let limit = limit_sentence("write_file").expect("sentence");
    assert!(!refused.text.contains(limit), "{}", refused.text);

    let big = "x".repeat(10 * 1024 * 1024 + 1);
    denial(&send(
        &w,
        "write_file",
        json!({ "path": BLOCKS, "content": big }),
    ));
    assert_eq!(last(&w).1, "path_limb");

    // Its own permit of the path is own settings.
    let own = format!(
        "{} permit (principal, action == Action::\"WriteFile\", resource);",
        permit("write_file")
    );
    let w = old_world(&own);
    assert_runs(&write_app(&w));
    assert_ne!(last(&w).3, RULE);
}

#[test]
fn an_old_policy_that_forbids_or_asks_decides_by_itself() {
    let forbid_tool =
        "forbid (principal, action == Action::\"ExecuteTool\", resource == Tool::\"write_file\");";
    let forbid_path = "forbid (principal, action == Action::\"WriteFile\", resource) \
        when { context has path && context.path like \"*apps/*\" };";
    let error =
        "forbid (principal, action == Action::\"ExecuteTool\", resource == Tool::\"write_file\") \
        when { context has side_effect && context.side_effect + 9223372036854775807 > 0 };";
    let path_error = "forbid (principal, action == Action::\"WriteFile\", resource) \
        when { context has file_size_bytes && context.file_size_bytes + 9223372036854775807 > 0 };";
    for (case, cedar) in [
        ("tool", forbid_tool.to_string()),
        ("path", forbid_path.to_string()),
        (
            "tool permitted, path forbidden",
            format!("{} {forbid_path}", permit("write_file")),
        ),
        ("evaluation error", error.to_string()),
        ("path evaluation error", path_error.to_string()),
    ] {
        let w = old_world(&format!("{} {cedar}", permit("run")));
        let response = write_app(&w);
        assert_eq!(
            response.disposition,
            Disposition::Denied as i32,
            "{case}: {response:?}"
        );
    }
    let asks = format!(
        "{} permit (principal, action == Action::\"ExecuteTool\", resource == Tool::\"write_file\") \
         when {{ context has hitl_approved && context.hitl_approved }};",
        permit("run")
    );
    let w = old_world(&asks);
    assert_asks(&write_app(&w));

    // A saved deny that stands leaves the call to the policy, which says nothing.
    let w = old_world(&permit("run"));
    save(&w, WRITE_RULE, "deny");
    denial(&write_app(&w));
}

#[test]
fn an_old_format_agent_whose_policy_is_missing_gets_nothing() {
    let store = old_store(None);
    let w = world_of(store);
    assert_eq!(marked(&w.store), BTreeSet::new());
    assert!(!here(&w.store, SESSION));
    let offered: BTreeSet<String> = w.ctx.advertised_tool_names(&w.store).into_iter().collect();
    assert_eq!(offered, offered_without_marks(&w.store));
    for tool in ["read_file", "write_file", "page_publish"] {
        assert!(!explain(&w.store, tool).text.contains(LINE), "{tool}");
    }
    let publish = json!({ "kind": "app", "path": BLOCKS, "title": "t" });
    denial(&send(&w, "page_publish", publish.clone()));

    // Also if the mark is there and the policy has gone since.
    let w = old_world(&permit("run"));
    assert_runs(&send(&w, "page_publish", publish.clone()));
    assert!(explain(&w.store, "page_publish").text.ends_with(LINE));
    drop_policy(&w.store);
    denial(&send(&w, "page_publish", publish));
}

/// An App's limit also covers what an app call gets past an old policy that says nothing.
#[test]
fn an_app_limit_still_covers_an_old_format_app_call() {
    const APP: &str = "app_aaaaaaaaaaaaaaaaaaaaaaaaaa";
    for (cedar, action) in [
        (permit("run"), "action == Action::\"ExecuteTool\""),
        (permit("write_file"), "action == Action::\"WriteFile\""),
    ] {
        let w = old_world(&cedar);
        assert_runs(&write_app(&w));
        let limit = format!("forbid (principal in App::\"{APP}\", {action}, resource);");
        let gate = vam_security::app_limit::AppLimitGate::new(APP, &limit).expect("limit");
        let w = World {
            ctx: context(&w.store).with_app_limit(Arc::new(gate)),
            store: w.store,
        };
        denial(&write_app(&w));
        assert_eq!(last(&w).1, "app_limit", "{action}");
    }
}

/// A forbid on a path holds however the path is spelled, also under an old policy.
#[test]
fn a_path_forbid_holds_for_every_spelling() {
    let forbid = |action: &str, test: &str| {
        format!(
            "forbid (principal, action == Action::\"{action}\", resource) \
             when {{ context has path && {test} }};"
        )
    };
    let file = forbid(
        "WriteFile",
        "context.path == \"/mnt/drive9/workspace/apps/todo/app.blocks\"",
    );
    let read = forbid(
        "ReadFile",
        "context.path like \"/mnt/drive9/workspace/apps/todo/*\"",
    );
    let both = format!("{file} {read}");
    let old = format!("{} {both}", permit("run"));
    for (format, w) in [
        ("permissions", with_policy(denying(&[]), &both)),
        ("old", old_world(&old)),
    ] {
        for path in [
            BLOCKS,
            "./apps/todo/app.blocks",
            "apps/./todo/app.blocks",
            "apps//todo/app.blocks",
            ".//apps/todo/app.blocks",
            "apps/todo/app.blocks/",
            "apps/todo/app.blocks/.",
            "/mnt/drive9/workspace//apps/./todo/app.blocks",
        ] {
            denial(&send(&w, "write_file", write_of(path)));
            assert_eq!(last(&w).1, "path_limb", "{format} {path}");
            denial(&send(&w, "read_file", json!({ "path": path })));
            assert_eq!(last(&w).1, "path_limb", "{format} {path}");
        }
        for folder in FOLDER_SPELLINGS {
            denial(&send(&w, "glob", json!({ "path": folder, "pattern": "*" })));
            assert_eq!(last(&w).1, "path_limb", "{format} {folder}");
        }
        assert_runs(&send(&w, "write_file", write_of("apps/todo2/app.blocks")));
        // The folder above holds what is forbidden, so it is not searched (BA-R150).
        denial(&send(&w, "glob", json!({ "path": "apps", "pattern": "*" })));
        assert_eq!(last(&w).1, "path_limb", "{format}");
        assert_runs(&send(
            &w,
            "glob",
            json!({ "path": "apps/todo2", "pattern": "*" }),
        ));
    }
}

const FOLDER_SPELLINGS: [&str; 7] = [
    "apps/todo",
    "apps/todo/",
    "apps/todo//",
    "apps/todo/.",
    "./apps//todo",
    "/mnt/drive9/workspace/apps/todo",
    "/mnt/drive9/workspace/apps/todo/",
];

const SEARCH_PERMITS: &str = "permit (principal, action == Action::\"ReadFile\", resource) \
    when { context has path && context.path like \"/mnt/drive9/workspace/docs/*\" };";

/// A permit on what a folder holds takes a search of it that names it with a trailing slash.
#[test]
fn a_search_keeps_the_trailing_slash_it_is_given() {
    let w = old_world(&format!(
        "{} {} {SEARCH_PERMITS}",
        permit("glob"),
        permit("grep")
    ));
    for tool in ["glob", "grep"] {
        for folder in ["docs/", "./docs/", "docs//", "/mnt/drive9/workspace/docs/"] {
            assert_runs(&send(&w, tool, json!({ "path": folder, "pattern": "a" })));
        }
        denial(&send(&w, tool, json!({ "path": "docs", "pattern": "a" })));
    }
}

/// A forbid on a folder's contents, or on the folder by its name, holds for a search of it.
#[test]
fn a_search_forbid_holds_for_every_spelling_of_the_folder() {
    for test in [
        "context.path like \"/mnt/drive9/workspace/apps/todo/*\"",
        "context.path == \"/mnt/drive9/workspace/apps/todo\"",
    ] {
        let forbid = format!(
            "forbid (principal, action == Action::\"ReadFile\", resource) \
             when {{ context has path && {test} }};"
        );
        let w = with_policy(defaulting(ToolDefault::Allow, &[]), &forbid);
        for tool in ["glob", "grep"] {
            for folder in FOLDER_SPELLINGS {
                denial(&send(&w, tool, json!({ "path": folder, "pattern": "a" })));
                assert_eq!(last(&w).1, "path_limb", "{test} {tool} {folder}");
            }
        }
    }
}

/// The `ExecuteTool` request has one form of a path too: a file tool's full address, and
/// `page_publish`'s as the tool reads it.
#[test]
fn a_forbid_on_the_tool_reads_the_cleaned_path() {
    let forbid = |path: &str| {
        format!(
            "forbid (principal, action == Action::\"ExecuteTool\", resource) \
             when {{ context has path && context.path == \"{path}\" }};"
        )
    };
    let both = format!(
        "{} {}",
        forbid("/mnt/drive9/workspace/apps/todo/app.blocks"),
        forbid(BLOCKS)
    );
    let w = with_policy(denying(&[]), &both);
    for path in [
        BLOCKS,
        "apps/./todo/app.blocks",
        "./apps//todo/app.blocks",
        "apps/todo/app.blocks/.",
    ] {
        for (tool, args) in [
            ("read_file", json!({ "path": path })),
            ("write_file", write_of(path)),
        ] {
            denial(&send(&w, tool, args));
            assert_eq!(last(&w).1, "cedar_rule", "{tool} {path}");
        }
    }
    for path in [
        "apps/./todo/app.blocks",
        "workspace/apps/todo/app.blocks",
        "/mnt/drive9/workspace/apps/todo/app.blocks",
    ] {
        let publish = json!({ "kind": "app", "path": path, "title": "t" });
        denial(&send(&w, "page_publish", publish));
        assert_eq!(last(&w).1, "cedar_rule", "{path}");
    }
    assert_runs(&send(&w, "write_file", write_of("apps/todo2/app.blocks")));
}

#[test]
fn an_approved_app_call_is_recorded_as_passed_on_the_approval() {
    let gated = "forbid (principal, action == Action::\"ExecuteTool\", \
         resource == Tool::\"write_file\") \
         unless { context has hitl_approved && context.hitl_approved };";
    let org = denying(&[]);
    run_sql(
        &org,
        "UPDATE session_tool_targets SET org_rule = 'ask' WHERE tool_name = ?1",
        ["write_file"],
    );
    for (case, w) in [("org", org), ("forbid", with_policy(denying(&[]), gated))] {
        let asked = assert_asks(&write_app(&w));
        let (disposition, _, scope, rule) = last(&w);
        assert_eq!(disposition, "asked", "{case}");
        if case == "org" {
            assert_eq!((scope.as_str(), rule.as_str()), ("org", "ask"));
        } else {
            assert_eq!(scope, "policy", "{case}");
            assert!(!rule.is_empty() && rule != RULE, "{rule}");
        }
        publish(&w, &asked);
        approve(&w, &asked);
        assert_runs(&write_app(&w));
        assert_recorded_as_apps(&w);
        assert!(rows(&w.store).pop().expect("a row").via_grant, "{case}");
    }
}

#[test]
fn a_refused_app_call_names_what_refused_it() {
    let forbid =
        "forbid (principal, action == Action::\"ExecuteTool\", resource == Tool::\"write_file\");";
    let w = with_policy(denying(&[]), forbid);
    let refused = denial(&write_app(&w));
    assert_eq!(refused.fix, None, "{}", refused.text);
    assert!(!refused.text.contains("default"), "{}", refused.text);
    let (disposition, by, scope, rule) = last(&w);
    assert_eq!(
        (disposition.as_str(), by.as_str(), scope.as_str()),
        ("denied", "cedar_rule", "policy")
    );
    assert!(!rule.is_empty() && rule != RULE, "{rule}");

    let w = denying(&[]);
    run_sql(
        &w,
        "UPDATE session_tool_targets SET org_rule = 'deny', deciding_scope = 'org', \
         deciding_rule = 'no writes' WHERE tool_name = ?1",
        ["write_file"],
    );
    let refused = denial(&write_app(&w));
    assert_eq!(refused.fix, None, "{}", refused.text);
    assert_eq!((last(&w).2, last(&w).3), ("org".into(), "no writes".into()));

    // A gate: `try_app` needs `page_publish`, which a rule denies.
    let w = denying(&[("builtin:page_publish", PermissionDecision::Deny)]);
    denial(&send(&w, "try_app", json!({ "path": BLOCKS })));
    let (disposition, by, scope, rule) = last(&w);
    assert_eq!(
        (
            disposition.as_str(),
            by.as_str(),
            scope.as_str(),
            rule.as_str()
        ),
        ("denied", "gate", "platform", RULE)
    );
}

// ---- what a run is told (FA-R131) --------------------------------------------------------

fn told(permissions: Option<AgentPermissions>, shared: bool) -> ForRun {
    let store = SqliteWorkflowStore::in_memory().expect("store");
    store.initialize_catalog_schema().expect("catalog");
    let agent = vam_spec::v1::AgentSpec {
        permissions,
        ..Default::default()
    };
    for_run(
        &store,
        &vam_spec::v1::RunSpec::default(),
        &agent,
        LOCAL_USER_ID,
        shared,
    )
}

#[test]
fn a_run_is_told_which_tools_are_only_for_apps() {
    use PermissionDecision::{Allow, Ask, Deny};
    let seven = [
        "page_publish",
        "load_skill",
        "read_file",
        "write_file",
        "edit_file",
        "delete_file",
        "glob",
    ];
    let denied = told(Some(with_default(ToolDefault::Deny, &[])), false);
    assert_eq!(denied.only, seven);
    assert_eq!(denied.make, Make::Apps);
    for default in [
        ToolDefault::Allow,
        ToolDefault::Ask,
        ToolDefault::BySideEffect,
    ] {
        let open = told(Some(with_default(default, &[])), false);
        assert_eq!((open.only.len(), open.make), (0, Make::All), "{default:?}");
    }
    // A tool that a rule names is never on the list.
    for (rule, make) in [(Allow, Make::All), (Ask, Make::All), (Deny, Make::No)] {
        let rules = [("builtin:page_publish", rule), (WRITE_RULE, Deny)];
        let named = told(Some(with_default(ToolDefault::Deny, &rules)), false);
        assert_eq!(named.make, make, "{rule:?}");
        assert_eq!(
            named.only,
            [
                "load_skill",
                "read_file",
                "edit_file",
                "delete_file",
                "glob"
            ]
        );
    }
    // A shared App gets nothing, and its map says what it said before.
    for (default, rule, make) in [
        (ToolDefault::Deny, None, Make::No),
        (ToolDefault::Allow, None, Make::No),
        (ToolDefault::Deny, Some(Allow), Make::All),
    ] {
        let rules: Vec<_> = rule
            .map(|r| ("builtin:page_publish", r))
            .into_iter()
            .collect();
        let shared = told(Some(with_default(default, &rules)), true);
        assert_eq!((shared.only.len(), shared.make), (0, make));
    }
}

#[test]
fn an_old_format_run_is_told_by_its_policy() {
    // No policy of its own: the built-in one permits the file tools and not `page_publish`.
    let plain = told(None, false);
    assert_eq!(plain.only, ["page_publish"]);
    assert_eq!(plain.make, Make::Apps);
    // A declared policy that the catalog lacks gives nothing.
    let store = SqliteWorkflowStore::in_memory().expect("store");
    store.initialize_catalog_schema().expect("catalog");
    let agent = vam_spec::v1::AgentSpec {
        capability_policy: Some(vam_spec::v1::CapabilityPolicyRef {
            policy_ref: Some(vam_spec::v1::ResourceRef {
                resource_id: Some(vam_spec::v1::ResourceId {
                    urn: "urn:vam:policy:local.vam.dev/acme/gone".to_string(),
                }),
                ..Default::default()
            }),
            ..Default::default()
        }),
        ..Default::default()
    };
    let spec = vam_spec::v1::RunSpec::default();
    let gone = for_run(&store, &spec, &agent, LOCAL_USER_ID, false);
    assert_eq!((gone.only.len(), gone.make), (0, Make::No));

    let by = |cedar: &str| {
        let pdp = CedarPolicyEngine::from_default_schema(cedar, PolicyMode::Enforce, 1)
            .expect("compiles");
        by_policy(&pdp, AGENT, "page_publish")
    };
    let tool = "resource == Tool::\"page_publish\"";
    let any = "permit (principal, action, resource);";
    assert_eq!(by(&permit("read_file")), Own::Nothing);
    assert_eq!(by(any), Own::Gives);
    let asks = format!(
        "permit (principal, action, {tool}) \
         when {{ context has hitl_approved && context.hitl_approved }};"
    );
    assert_eq!(by(&asks), Own::Gives);
    assert_eq!(
        by(&format!("{any} forbid (principal, action, {tool});")),
        Own::Other
    );
}

#[test]
fn the_names_in_a_run_are_the_hosts_alone() {
    let caller = vam_spec::harness::json_to_struct(&json!({
        "prompt": "go",
        "app_tools_only": "[\"run\"]",
    }));
    let mut inputs = caller.clone();
    remove_caller_value(&mut inputs);
    assert!(!inputs
        .expect("inputs")
        .fields
        .contains_key("app_tools_only"));
    let written = insert_app_only(caller.clone(), &[]).expect("inputs");
    assert!(!written.fields.contains_key("app_tools_only"));
    // The names are in the stored spec, so a resumed run says the same.
    let written = insert_app_only(caller, &["glob".to_string()]).expect("inputs");
    let spec = json!({ "inputs": vam_spec::harness::struct_to_json(&written) });
    let run = "urn:vam:run:local.vam.dev/acme/run-a";
    let store = SqliteWorkflowStore::in_memory().expect("store");
    store
        .persist_run_spec(
            run,
            &spec.to_string(),
            None,
            "urn:vam:agent:test",
            None,
            "User::\"tester\"",
        )
        .expect("persist");
    let resumed = crate::api::stored_resume_inputs(&store, run);
    assert_eq!(
        resumed.fields.get("app_tools_only"),
        written.fields.get("app_tools_only")
    );
}
