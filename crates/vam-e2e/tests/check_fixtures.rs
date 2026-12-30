//! One failing fixture per `vam-e2e check` rule, built from a small valid catalog.

use std::fs;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

const SCENARIO: &str = "id: chat-replies
title: A chat gets a reply
tags: [chat]
needs: process
given: [org-admin, agent-plain]
when:
  - chat: \"e2e-step:hello Hi\"
then:
  - expect: { run: succeeded }
mock:
  - when: { step: hello }
    reply: { text: Hi }
status: active
";
const ORG: &str = "piece: org-admin\nkind: org\n";
const AGENT: &str = "piece: agent-plain\nkind: agent\nbody:\n  spec:\n    resourceId: { urn: \"urn:vam:agent:x/e2e/{{name}}\" }\n";

struct Fx {
    dir: TempDir,
}

impl Fx {
    fn new() -> Fx {
        let fx = Fx {
            dir: TempDir::new().unwrap(),
        };
        fs::create_dir_all(fx.root().join("scenarios")).unwrap();
        fs::create_dir_all(fx.root().join("world")).unwrap();
        fx.write("scenarios/chat-replies.yaml", SCENARIO);
        fx.write("world/org-admin.yaml", ORG);
        fx.write("world/agent-plain.yaml", AGENT);
        fx
    }
    fn root(&self) -> &Path {
        self.dir.path()
    }
    fn write(&self, rel: &str, text: &str) -> PathBuf {
        let p = self.root().join(rel);
        fs::write(&p, text).unwrap();
        p
    }
    /// Replaces `from` with `to` in the base scenario.
    fn edit(&self, from: &str, to: &str) {
        assert!(SCENARIO.contains(from), "{from} not in base");
        self.write("scenarios/chat-replies.yaml", &SCENARIO.replace(from, to));
    }
    fn errors(&self) -> Vec<String> {
        vam_e2e::check::check(self.root())
            .iter()
            .map(|e| e.to_string())
            .collect()
    }
    fn expect_error(&self, rule: &str, needle: &str) {
        let errs = self.errors();
        assert!(
            errs.iter()
                .any(|e| e.contains(&format!(": {rule}: ")) && e.contains(needle)),
            "want {rule}/{needle}, got {errs:#?}"
        );
    }
}

#[test]
fn base_catalog_is_clean() {
    assert_eq!(Fx::new().errors(), Vec::<String>::new());
}

#[test]
fn repo_catalog_is_clean() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../e2e");
    let errs = vam_e2e::check::check(&root);
    assert!(errs.is_empty(), "{errs:#?}");
    let cat = vam_e2e::catalog::Catalog::load(&root);
    // The catalog grows with each phase: at least the Phase 1 set must load.
    assert!(cat.scenarios.len() >= 5 && cat.pieces.len() >= 6);
}

#[test]
fn unknown_field_is_a_schema_error() {
    let f = Fx::new();
    f.edit("status: active", "status: active\nbogus: 1");
    f.expect_error("schema", "bogus");
}

#[test]
fn bad_status_is_a_schema_error() {
    let f = Fx::new();
    f.edit("status: active", "status: someday");
    f.expect_error("schema", "someday");
}

#[test]
fn plan_numbered_id_and_file() {
    let f = Fx::new();
    fs::remove_file(f.root().join("scenarios/chat-replies.yaml")).unwrap();
    f.write(
        "scenarios/p4-check7.yaml",
        &SCENARIO.replace("chat-replies", "p4-check7"),
    );
    f.expect_error("plan-number", "id `p4-check7`");
    f.expect_error("plan-number", "file `p4-check7`");
}

#[test]
fn plan_numbered_piece() {
    let f = Fx::new();
    f.write(
        "world/agent-wave3.yaml",
        &AGENT.replace("agent-plain", "agent-wave3"),
    );
    f.expect_error("plan-number", "piece `agent-wave3`");
}

#[test]
fn plan_numbered_label() {
    let f = Fx::new();
    f.edit("e2e-step:hello", "e2e-step:h1-hello");
    f.edit("step: hello", "step: h1-hello");
    f.expect_error("plan-number", "label `h1-hello`");
}

#[test]
fn id_must_equal_file_stem() {
    let f = Fx::new();
    f.edit("id: chat-replies", "id: other-name");
    f.expect_error("id-file", "other-name");
}

#[test]
fn duplicate_ids() {
    let f = Fx::new();
    f.write("scenarios/copy.yaml", SCENARIO);
    f.expect_error("duplicate", "chat-replies");
}

#[test]
fn unknown_tag() {
    let f = Fx::new();
    f.edit("tags: [chat]", "tags: [chat, phase2]");
    f.expect_error("tags", "unknown tag `phase2`");
}

#[test]
fn apps_tag_is_known() {
    let f = Fx::new();
    f.edit("tags: [chat]", "tags: [chat, apps]");
    assert_eq!(f.errors(), Vec::<String>::new());
}

const APP: &str = "piece: shared-app\nkind: app\nrequires: [org-admin, agent-plain]\nagent: agent-plain\nbody:\n  name: \"{{name}}\"\n";

#[test]
fn app_piece_and_app_key_credential_are_clean() {
    let f = Fx::new();
    f.write("world/shared-app.yaml", APP);
    f.write(
        "scenarios/chat-replies.yaml",
        &SCENARIO
            .replace(
                "given: [org-admin, agent-plain]",
                "given: [org-admin, agent-plain, shared-app]",
            )
            .replace(
                "- chat: \"e2e-step:hello Hi\"",
                "- identity-request: { as: shared-app, credential: app-key, path: \"/v1/apps/{{app:shared-app}}\", status: 200 }\n  - chat: \"e2e-step:hello Hi\"",
            ),
    );
    assert_eq!(f.errors(), Vec::<String>::new());
}

#[test]
fn app_piece_needs_its_agent_and_an_owner() {
    let f = Fx::new();
    f.write(
        "world/shared-app.yaml",
        "piece: shared-app\nkind: app\nrequires: [agent-plain]\n",
    );
    f.expect_error("piece-body", "an app piece needs `agent`");
}

#[test]
fn app_key_credential_names_an_app_piece() {
    let f = Fx::new();
    f.edit(
        "- chat: \"e2e-step:hello Hi\"",
        "- identity-request: { as: org-admin, credential: app-key, path: /v1/apps, status: 200 }\n  - chat: \"e2e-step:hello Hi\"",
    );
    f.expect_error("step-alias", "is not an app piece");
}

#[test]
fn pending_needs_expect_fail() {
    let f = Fx::new();
    f.edit("status: active", "status: pending");
    f.expect_error("expect-fail", "pending scenario needs");
}

#[test]
fn expect_fail_step_must_exist() {
    let f = Fx::new();
    f.edit(
        "status: active",
        "status: pending\nexpectFail: { step: when.5, class: env }",
    );
    f.expect_error("expect-fail", "when.5");
}

#[test]
fn active_must_not_have_expect_fail() {
    let f = Fx::new();
    f.edit(
        "status: active",
        "status: active\nexpectFail: { step: when.0, class: env }",
    );
    f.expect_error("expect-fail", "only a pending");
}

#[test]
fn given_piece_must_exist() {
    let f = Fx::new();
    f.edit("agent-plain]", "agent-plain, ghost-piece]");
    f.expect_error("given", "ghost-piece");
}

#[test]
fn step_alias_must_be_given() {
    let f = Fx::new();
    f.edit(
        "- chat: \"e2e-step:hello Hi\"",
        "- chat: { agent: nobody, text: \"e2e-step:hello Hi\" }",
    );
    f.expect_error("step-alias", "nobody");
}

#[test]
fn expect_needs_one_family() {
    let f = Fx::new();
    f.edit("{ run: succeeded }", "{ run: succeeded, event: x }");
    f.expect_error("expect", "exactly one");
}

#[test]
fn mock_with_user_turn_is_rejected() {
    let f = Fx::new();
    f.edit("when: { step: hello }", "when: { userTurn: 1 }");
    f.expect_error("mock", "userTurn");
}

#[test]
fn mock_unknown_condition_is_rejected() {
    let f = Fx::new();
    f.edit(
        "when: { step: hello }",
        "when: { step: hello, whenever: 1 }",
    );
    f.expect_error("mock", "whenever");
}

#[test]
fn process_scenario_needs_mock() {
    let f = Fx::new();
    f.edit(
        "mock:\n  - when: { step: hello }\n    reply: { text: Hi }\n",
        "",
    );
    f.expect_error("mock", "needs a `mock:` block");
}

#[test]
fn chat_label_needs_a_rule() {
    let f = Fx::new();
    f.edit("when: { step: hello }", "when: { step: other }");
    f.expect_error("mock-label", "step label `hello` has no mock rule");
    f.expect_error("mock-label", "`other` is never sent");
}

#[test]
fn chat_needs_a_label() {
    let f = Fx::new();
    f.edit("e2e-step:hello Hi", "Hi");
    f.expect_error("label", "needs an `e2e-step");
}

#[test]
fn piece_urn_needs_placeholder() {
    let f = Fx::new();
    f.write(
        "world/agent-plain.yaml",
        &AGENT.replace("{{name}}", "fixed"),
    );
    f.expect_error("piece-body", "{{name}}");
}

#[test]
fn a_fixed_agent_urn_needs_the_fixed_urn_flag_and_must_be_unique() {
    let f = Fx::new();
    let fixed = AGENT.replace("{{name}}", "fixed");
    f.write(
        "world/agent-plain.yaml",
        &format!("{fixed}fixedUrn: true\n"),
    );
    assert_eq!(f.errors(), Vec::<String>::new());
    f.write(
        "world/agent-other.yaml",
        &format!(
            "{}fixedUrn: true\n",
            fixed.replace("piece: agent-plain", "piece: agent-other")
        ),
    );
    f.expect_error("piece-body", "used by another piece");
}

#[test]
fn a_workspace_seed_names_its_fixture_workspace_and_thread() {
    let f = Fx::new();
    f.write(
        "world/seed-plain.yaml",
        "piece: seed-plain\nkind: workspace-seed\nfixture: x\n",
    );
    f.expect_error("piece-body", "workspaceId");
}

#[test]
fn piece_file_stem_must_match() {
    let f = Fx::new();
    f.write(
        "world/agent-plain.yaml",
        &AGENT.replace("piece: agent-plain", "piece: agent-other"),
    );
    f.expect_error("id-file", "agent-other");
}

#[test]
fn piece_requires_must_exist() {
    let f = Fx::new();
    f.write(
        "world/org-admin.yaml",
        "piece: org-admin\nkind: org\nrequires: [nowhere]\n",
    );
    f.expect_error("piece-requires", "nowhere");
}

#[test]
fn event_name_must_be_a_vamd_event() {
    let f = Fx::new();
    f.edit("{ run: succeeded }", "{ event: assistant.message }");
    f.expect_error("event", "assistant.message");
    // Both spellings of a real event pass.
    f.edit("{ run: succeeded }", "{ event: vam.v1.tool.completed }");
    assert!(
        f.errors().iter().all(|e| !e.contains(": event: ")),
        "{:?}",
        f.errors()
    );
}

#[test]
fn as_must_name_an_org_piece() {
    let f = Fx::new();
    f.edit(
        "- chat: \"e2e-step:hello Hi\"",
        "- chat: { text: \"e2e-step:hello Hi\", as: agent-plain }",
    );
    f.expect_error("step-alias", "as: agent-plain");
    let f = Fx::new();
    f.edit(
        "- chat: \"e2e-step:hello Hi\"",
        "- chat: \"e2e-step:hello Hi\"\n  - approve: { always: true, as: nobody }",
    );
    f.expect_error("step-alias", "as: nobody");
    let f = Fx::new();
    f.edit(
        "- chat: \"e2e-step:hello Hi\"",
        "- chat: \"e2e-step:hello Hi\"\n  - decide-gate: { option: go, as: nobody }",
    );
    f.expect_error("step-alias", "as: nobody");
}

#[test]
fn draft_as_refused_and_gate_forms_are_clean() {
    let f = Fx::new();
    f.edit(
        "- chat: \"e2e-step:hello Hi\"",
        "- chat: { text: \"e2e-step:hello Hi\", draft: true, as: org-admin }\n  - expect: { approval: pending, tool: write_file, fields: { alwaysOffered: true } }\n  - approve: { always: true, refused: true, as: org-admin }\n  - expect: { gate: pending, step: confirm, fields: { approvalMessage: \"Go on?\" } }\n  - decide-gate: { option: later, refused: true }",
    );
    assert_eq!(f.errors(), Vec::<String>::new());
}

#[test]
fn fields_belong_to_event_approval_and_gate_only() {
    let f = Fx::new();
    f.edit("{ run: succeeded }", "{ run: succeeded, fields: { a: 1 } }");
    f.expect_error("expect", "`fields`");
}

#[test]
fn tool_and_state_are_not_read_by_a_gate() {
    let f = Fx::new();
    f.edit("{ run: succeeded }", "{ gate: pending, tool: write_file }");
    f.expect_error("expect", "`tool`");
    let f = Fx::new();
    f.edit(
        "{ run: succeeded }",
        "{ gate: pending, step: s, state: waiting }",
    );
    f.expect_error("expect", "`state`");
}

#[test]
fn gate_is_a_family_of_its_own() {
    let f = Fx::new();
    f.edit("{ run: succeeded }", "{ gate: pending, approval: pending }");
    f.expect_error("expect", "exactly one");
    let f = Fx::new();
    f.edit("{ run: succeeded }", "{ gate: done }");
    f.expect_error("expect", "supports only `pending`");
}

const NO_MODEL: &str = "id: chat-replies
title: t
tags: [chat]
needs: process
given: [org-admin]
when:
  - expect: { node: { fields: { status.guestMode: process } } }
then:
  - expect: { plain-http: refused }
status: active
";

#[test]
fn process_scenario_without_a_model_message_needs_no_mock() {
    let f = Fx::new();
    f.write("scenarios/chat-replies.yaml", NO_MODEL);
    assert_eq!(f.errors(), Vec::<String>::new());
}

#[test]
fn node_needs_a_field() {
    let f = Fx::new();
    f.write(
        "scenarios/chat-replies.yaml",
        &NO_MODEL.replace(
            "{ fields: { status.guestMode: process } }",
            "{ fields: {} }",
        ),
    );
    f.expect_error("expect", "at least one field");
}

#[test]
fn plain_http_and_vmm_take_one_word() {
    let f = Fx::new();
    f.write(
        "scenarios/chat-replies.yaml",
        &NO_MODEL.replace("plain-http: refused", "plain-http: open"),
    );
    f.expect_error("expect", "supports only `refused`");
    f.write(
        "scenarios/chat-replies.yaml",
        &NO_MODEL.replace("plain-http: refused", "vmm: confined"),
    );
    f.expect_error("expect", "supports only `jailed`");
}

#[test]
fn new_expect_families_do_not_mix() {
    let f = Fx::new();
    f.write(
        "scenarios/chat-replies.yaml",
        &NO_MODEL.replace("plain-http: refused", "plain-http: refused, vmm: jailed"),
    );
    f.expect_error("expect", "exactly one of");
}

const SETS: &str = "sets:\n  - version: 0.1.0\n    tasks: [reply-task]\n";

fn with_model(f: &Fx, block: &str) {
    f.write("task-sets.yaml", SETS);
    f.edit("status: active", &format!("{block}status: active"));
}

#[test]
fn a_model_block_in_a_pinned_set_is_clean_and_k_defaults_to_five() {
    let f = Fx::new();
    with_model(&f, "model: { task: reply-task, version: 0.1.0 }\n");
    assert!(f.errors().is_empty(), "{:#?}", f.errors());
    let cat = vam_e2e::catalog::Catalog::load(f.root());
    let m = cat.scenarios[0].1.model.clone().unwrap();
    assert_eq!((m.k, m.modes.as_slice()), (5, &["on".to_string()][..]));
}

#[test]
fn a_model_block_names_a_pinned_version_and_task() {
    let f = Fx::new();
    with_model(&f, "model: { task: reply-task, version: 9.9.9 }\n");
    f.expect_error("task-set", "9.9.9");
    let f = Fx::new();
    with_model(&f, "model: { task: other-task, version: 0.1.0 }\n");
    f.expect_error("task-set", "other-task");
    let f = Fx::new();
    f.edit(
        "status: active",
        "model: { task: reply-task, version: 0.1.0 }\nstatus: active",
    );
    f.expect_error("task-set", "task-sets.yaml");
}

#[test]
fn a_model_block_rejects_a_zero_k_another_mode_and_an_unknown_endpoint() {
    let f = Fx::new();
    with_model(
        &f,
        "model: { task: reply-task, version: 0.1.0, k: 0, modes: [off], endpoint: nope }\n",
    );
    f.expect_error("model", "`k` must be at least 1");
    f.expect_error("model", "may only hold `on`");
    f.expect_error("model", "endpoint `nope`");
}

const FLOOD: &str = "id: chat-replies
title: A flood
tags: [members]
needs: process
given: [org-admin, { piece: org-member, as: flooder }]
when:
  - flood: { as: flooder, path: /v1/node, count: 300 }
then:
  - expect: { flood: { rateLimited: { atLeast: 20 } } }
status: active
";
const MEMBER: &str = "piece: org-member\nkind: org\nrole: Member\n";

fn flood_fx(scenario: &str) -> Fx {
    let f = Fx::new();
    f.write("world/org-member.yaml", MEMBER);
    f.write("scenarios/chat-replies.yaml", scenario);
    f
}

#[test]
fn flood_catalog_is_clean() {
    let f = flood_fx(FLOOD);
    assert!(f.errors().is_empty(), "{:#?}", f.errors());
}

#[test]
fn flood_needs_an_org_alias_a_count_and_a_path() {
    let f = flood_fx(&FLOOD.replace("flood: { as: flooder", "flood: { as: nobody"));
    f.expect_error("step-alias", "`as: nobody` is not an org piece");
    let f = flood_fx(&FLOOD.replace("count: 300", "count: 0"));
    f.expect_error("flood", "count of at least 1");
    let f = flood_fx(&FLOOD.replace("path: /v1/node", "path: v1/node"));
    f.expect_error("flood", "path starting with `/`");
}

#[test]
fn a_flood_expect_needs_an_earlier_flood_step_and_a_check() {
    let f = flood_fx(&FLOOD.replace(
        "  - flood: { as: flooder, path: /v1/node, count: 300 }\n",
        "  - expect: { run: succeeded }\n",
    ));
    f.expect_error("expect", "expects an earlier `flood` step");
    let f = flood_fx(&FLOOD.replace("rateLimited: { atLeast: 20 }", "retryAfter: later"));
    f.expect_error("expect", "supports only `present`");
    let f = flood_fx(&FLOOD.replace("flood: { rateLimited: { atLeast: 20 } }", "flood: {}"));
    f.expect_error(
        "expect",
        "needs rateLimited, retryAfter, recovers or answers",
    );
}

#[test]
fn secret_absent_names_a_secret_piece_of_given() {
    let f = flood_fx(&FLOOD.replace(
        "flood: { rateLimited: { atLeast: 20 } }",
        "secret-absent: { secret: org-admin }",
    ));
    f.expect_error("step-alias", "is not a secret piece in `given`");
}

#[test]
fn the_new_expect_families_do_not_mix_with_another_family() {
    let f = flood_fx(&FLOOD.replace(
        "flood: { rateLimited: { atLeast: 20 } }",
        "flood: { recovers: true }, run: succeeded",
    ));
    f.expect_error("expect", "exactly one of");
}

#[test]
fn thread_max_bytes_must_be_positive() {
    let f = Fx::new();
    f.edit(
        "expect: { run: succeeded }",
        "expect: { thread: { role: tool, contains: x, maxBytes: 0 } }",
    );
    f.expect_error("expect", "`maxBytes` must be at least 1");
}

#[test]
fn a_skill_piece_names_only_pieces_it_requires() {
    let f = Fx::new();
    f.write(
        "world/skill-x.yaml",
        "piece: skill-x\nkind: skill\nbody:\n  spec:\n    resourceId: { urn: \"urn:vam:skill:x/e2e/{{name}}\" }\n    d: \"{{name:api-token}}\"\n",
    );
    f.expect_error(
        "piece-requires",
        "`{{name:api-token}}` names a piece that is not in `requires`",
    );
    f.write(
        "world/skill-y.yaml",
        "piece: skill-y\nkind: skill\nbody:\n  spec:\n    resourceId: { urn: \"urn:vam:skill:x/e2e/no-name-placeholder\" }\n",
    );
    f.expect_error("piece-body", "must contain `{{name}}`");
}

const IDENTITY: &str = "id: chat-replies
title: A password change
tags: [members]
needs: process
given: [org-admin, { piece: org-member, as: person }]
when:
  - login: { as: person }
  - change-password: { as: person, status: 200, contains: reloginRequired }
then:
  - login: { as: person, password: previous, refused: true }
  - identity-request: { as: person, credential: previous-session, path: /v1/me, status: 401 }
status: active
";

#[test]
fn identity_steps_catalog_is_clean() {
    let f = flood_fx(IDENTITY);
    assert!(f.errors().is_empty(), "{:#?}", f.errors());
}

#[test]
fn identity_steps_need_org_aliases_and_sane_arguments() {
    let f = flood_fx(&IDENTITY.replace("login: { as: person }", "login: { as: nobody }"));
    f.expect_error("step-alias", "`as: nobody` is not an org piece");
    let f = flood_fx(&IDENTITY.replace(
        "change-password: { as: person,",
        "change-password: { as: nobody,",
    ));
    f.expect_error("step-alias", "`as: nobody` is not an org piece");
    let f = flood_fx(&IDENTITY.replace(
        "change-password: { as: person, status: 200",
        "change-password: { status: 200",
    ));
    f.expect_error("change-password", "needs `via: key`");
    let f = flood_fx(&IDENTITY.replace("status: 200,", "status: 20,"));
    f.expect_error("change-password", "HTTP status");
    let f = flood_fx(&IDENTITY.replace("path: /v1/me", "path: v1/me"));
    f.expect_error("identity-request", "path starting with `/`");
    let f = flood_fx(&IDENTITY.replace("credential: previous-session", "credential: cookie"));
    assert!(
        f.errors().iter().any(|e| e.contains("cookie")),
        "{:#?}",
        f.errors()
    );
}

const IDENTITY_FORMS: &str = "id: chat-replies
title: A mixed-case login
tags: [members]
needs: process
given: [org-admin, { piece: org-member, as: person }]
when:
  - create-user: { as: person, username: \"fresh-{tag}\", userId: usr_x, status: 400 }
  - login: { as: person, case: upper }
then:
  - identity-request: { as: person, credential: key, path: \"/v1/users/{person.USERNAME}/keys\", status: 200, fields: { userId: \"{person.userId}\" } }
status: active
";

const DRAFT_AGENT: &str = "piece: agent-draft\nkind: agent\ndeferred: true\nbody:\n  spec:\n    resourceId: { urn: \"urn:vam:agent:x/{{ns}}/{{name}}\" }\n";
const SKILL_DRAFT: &str = "piece: skill-draft\nkind: skill\ndeferred: true\nbody:\n  spec:\n    resourceId: { urn: \"urn:vam:skill:x/e2e/{{name}}\" }\n";
const MEMBER_DRAFTS: &str = "id: chat-replies
title: Members save drafts
tags: [members]
needs: process
given:
  - org-admin
  - { piece: org-member, as: m1 }
  - { piece: org-member, as: m2 }
  - agent-draft
  - skill-draft
when:
  - put-draft: { piece: agent-draft, as: m1, status: 200 }
  - put-draft: { piece: agent-draft, as: m2, urnOf: m1, status: 400, contains: namespace }
  - publish-skill: { piece: skill-draft, as: m1, release: false }
status: active
";

fn drafts_fx(scenario: &str) -> Fx {
    let f = flood_fx(scenario);
    f.write("world/agent-draft.yaml", DRAFT_AGENT);
    f.write("world/skill-draft.yaml", SKILL_DRAFT);
    f
}

#[test]
fn member_draft_steps_catalog_is_clean() {
    let f = drafts_fx(MEMBER_DRAFTS);
    assert!(f.errors().is_empty(), "{:#?}", f.errors());
}

#[test]
fn identity_forms_catalog_is_clean() {
    let f = flood_fx(IDENTITY_FORMS);
    assert!(f.errors().is_empty(), "{:#?}", f.errors());
}

#[test]
fn ns_belongs_only_to_a_piece_a_step_writes() {
    let f = drafts_fx(MEMBER_DRAFTS);
    // A released agent is written at `given`, before any identity could name a namespace.
    f.write(
        "world/agent-draft.yaml",
        &DRAFT_AGENT.replace("deferred: true", "release: true"),
    );
    f.expect_error(
        "piece-body",
        "`{{ns}}` belongs only to a piece a step writes",
    );
    // A deferred agent that is released at `given` is written there as well.
    f.write(
        "world/agent-draft.yaml",
        &DRAFT_AGENT.replace("deferred: true", "deferred: true\nrelease: true"),
    );
    f.expect_error(
        "piece-body",
        "`{{ns}}` belongs only to a piece a step writes",
    );
    // A skill is published as a package, never through a namespace.
    f.write("world/agent-draft.yaml", DRAFT_AGENT);
    f.write(
        "world/skill-draft.yaml",
        &SKILL_DRAFT.replace("e2e/{{name}}", "{{ns}}/{{name}}"),
    );
    f.expect_error(
        "piece-body",
        "`{{ns}}` belongs only to a piece a step writes",
    );
}

#[test]
fn urn_of_needs_another_org_identity_that_wrote_the_piece_first() {
    let f = drafts_fx(&MEMBER_DRAFTS.replace("urnOf: m1", "urnOf: nobody"));
    f.expect_error("step-alias", "`as: nobody` is not an org piece");
    let f = drafts_fx(&MEMBER_DRAFTS.replace("urnOf: m1", "urnOf: m2"));
    f.expect_error("put-draft", "`urnOf` names another identity than `as`");
    // No `put-draft` of the piece as `m1` before this step.
    let f = drafts_fx(&MEMBER_DRAFTS.replace("as: m1, status: 200", "as: m2, status: 200"));
    f.expect_error(
        "put-draft",
        "`urnOf: m1` needs an earlier `put-draft` of `agent-draft` as `m1`",
    );
}

#[test]
fn publish_skill_as_needs_an_org_alias_and_release_false_is_not_a_refusal() {
    let f =
        drafts_fx(&MEMBER_DRAFTS.replace("as: m1, release: false", "as: nobody, release: false"));
    f.expect_error("step-alias", "`as: nobody` is not an org piece");
    let f = drafts_fx(&MEMBER_DRAFTS.replace("release: false", "release: false, refused: true"));
    f.expect_error(
        "publish-skill",
        "`release: false` and `refused: true` do not combine",
    );
}

#[test]
fn identity_forms_are_linted() {
    let f = flood_fx(&IDENTITY_FORMS.replace("case: upper", "case: title"));
    assert!(
        f.errors().iter().any(|e| e.contains("title")),
        "{:#?}",
        f.errors()
    );
    let f = flood_fx(&IDENTITY_FORMS.replace("as: person, username", "as: nobody, username"));
    f.expect_error("step-alias", "`as: nobody` is not an org piece");
    let f = flood_fx(&IDENTITY_FORMS.replace("{person.USERNAME}", "{nobody.USERNAME}"));
    f.expect_error("step-alias", "`{nobody.USERNAME}` names `nobody`");
    let f = flood_fx(&IDENTITY_FORMS.replace("{person.userId}", "{person.userid}"));
    f.expect_error("step-placeholder", "`{person.userid}` is not a placeholder");
    let f = flood_fx(&IDENTITY_FORMS.replace("username: \"fresh-{tag}\"", "username: \" \""));
    f.expect_error("create-user", "needs a `username`");
}

#[test]
fn org_piece_username_is_linted() {
    let f = flood_fx(IDENTITY_FORMS);
    f.write(
        "world/org-email.yaml",
        "piece: org-email\nkind: org\nrole: Member\nusername: \"Ada+x-{tag}@Example.Test\"\n",
    );
    assert!(f.errors().is_empty(), "{:#?}", f.errors());
    f.write(
        "world/org-email.yaml",
        "piece: org-email\nkind: org\nrole: Member\nusername: \"a@b@c-{tag}\"\n",
    );
    f.expect_error("piece-body", "`username` belongs to an `org` piece");
    f.write(
        "world/org-email.yaml",
        "piece: org-email\nkind: org\nrole: Member\nusername: \"sp ace\"\n",
    );
    f.expect_error("piece-body", "`username` belongs to an `org` piece");
    f.write(
        "world/org-email.yaml",
        "piece: org-email\nkind: secret\nusername: \"fine\"\n",
    );
    f.expect_error("piece-body", "`username` belongs to an `org` piece");
}

#[test]
fn a_second_filebox_piece_and_a_non_filebox_alias_for_a_filebox_secret_are_refused() {
    let fx = Fx::new();
    for (piece, provider) in [
        ("mock-filebox-server", "filebox"),
        ("mock-filebox-two", "filebox"),
        ("mock-linear-server", "linear-server"),
        ("mock-graph-server", "microsoft-graph"),
    ] {
        fx.write(
            &format!("world/{piece}.yaml"),
            &format!("piece: {piece}\nkind: mock-provider\nprovider: {provider}\n"),
        );
    }
    let scenario = SCENARIO
        .replace(
            "given: [org-admin, agent-plain]",
            "given: [org-admin, agent-plain, mock-filebox-server, mock-filebox-two, mock-linear-server, mock-graph-server]",
        )
        .replace(
            "when:\n  - chat: \"e2e-step:hello Hi\"\n",
            "when:\n  - chat: \"e2e-step:hello Hi\"\n  - connector-node: { id: filebox, enabled: true, as: org-admin, client: { clientId: c, clientSecret: { piece: mock-linear-server, which: current } } }\n  - api-call: { path: /v1/connectors, as: org-admin, absent: mock-graph-server }\n",
        );
    fx.write("scenarios/chat-replies.yaml", &scenario);
    // One listener holds one filebox state: a second piece would reset it.
    fx.expect_error("given", "second filebox");
    // The secret and the tokens are kept under a filebox alias only.
    fx.expect_error("refs", "clientSecret.piece");
    fx.expect_error("refs", "api-call.absent");
}

const TEST_FILE: &str =
    r#"{"hosts":["api.example"],"routes":[{"method":"GET","prefix":"/v1","status":200}]}"#;

/// A catalog with a declared mock-provider piece (a listing directory with a test file) and the given
/// steps in `when`.
fn declared_fx(test_file: Option<&str>, when: &str) -> Fx {
    let fx = Fx::new();
    fs::create_dir_all(fx.root().join("world/fixtures/listing/tests")).unwrap();
    if let Some(t) = test_file {
        fx.write("world/fixtures/listing/tests/connector-test.json", t);
    }
    fx.write(
        "world/mock-declared.yaml",
        "piece: mock-declared\nkind: mock-provider\nprovider: declared\nfixture: listing\n",
    );
    fx.write(
        "world/mock-declared-two.yaml",
        "piece: mock-declared-two\nkind: mock-provider\nprovider: declared\nfixture: listing\n",
    );
    fx.write(
        "world/mock-linear-server.yaml",
        "piece: mock-linear-server\nkind: mock-provider\nprovider: linear-server\n",
    );
    fx.write(
        "world/mock-login.yaml",
        "piece: mock-login\nkind: mock-provider\nprovider: microsoft-login\n",
    );
    fx.write(
        "world/marketplace-x.yaml",
        "piece: marketplace-x\nkind: git-marketplace\nfixture: listing\nurl: https://x.example/m\npublisherDomain: x.example\n",
    );
    fx.write(
        "scenarios/chat-replies.yaml",
        &SCENARIO
            .replace(
                "given: [org-admin, agent-plain]",
                "given: [org-admin, agent-plain, mock-declared, mock-linear-server, mock-login, marketplace-x]",
            )
            .replace(
                "when:\n  - chat: \"e2e-step:hello Hi\"\n",
                &format!("when:\n  - chat: \"e2e-step:hello Hi\"\n{when}"),
            ),
    );
    fx
}

#[test]
fn a_declared_piece_needs_a_valid_test_file() {
    let f = declared_fx(Some(TEST_FILE), "");
    assert_eq!(f.errors(), Vec::<String>::new());
    let f = declared_fx(None, "");
    f.expect_error("piece-body", "connector-test.json");
    let f = declared_fx(Some(r#"{"hosts":[]}"#), "");
    f.expect_error("piece-body", "hosts");
    // One listener set holds one declared state.
    let f = declared_fx(Some(TEST_FILE), "");
    f.write(
        "scenarios/chat-replies.yaml",
        &SCENARIO.replace(
            "given: [org-admin, agent-plain]",
            "given: [org-admin, agent-plain, mock-declared, mock-declared-two]",
        ),
    );
    f.expect_error("given", "second declared");
}

#[test]
fn an_api_key_comes_from_a_declared_or_linear_piece_and_stands_alone() {
    let ok = "  - connector-connect: { id: notesdesk, apiKey: { piece: mock-declared, which: other }, as: org-admin }\n  - connector-connect: { id: keyed-bugwatch, apiKey: { piece: mock-linear-server }, as: org-admin }\n  - api-call: { path: /v1/connectors, as: org-admin, absent: mock-declared }\n  - api-call: { path: /v1/connectors, as: org-admin, absent: mock-linear-server }\n";
    let f = declared_fx(Some(TEST_FILE), ok);
    assert_eq!(f.errors(), Vec::<String>::new());
    let f = declared_fx(
        Some(TEST_FILE),
        "  - connector-connect: { id: notesdesk, apiKey: { piece: mock-login }, as: org-admin }\n",
    );
    f.expect_error("refs", "apiKey.piece");
    let f = declared_fx(
        Some(TEST_FILE),
        "  - connector-connect: { id: notesdesk, apiKey: { piece: mock-declared }, piece: mock-declared, as: org-admin }\n",
    );
    f.expect_error("connector-connect", "`apiKey` stands alone");
    let f = declared_fx(
        Some(TEST_FILE),
        "  - connector-connect: { id: notesdesk, apiKey: { piece: mock-declared, which: older }, as: org-admin }\n",
    );
    f.expect_error("schema", "older");
    // A piece that keeps no secret under its alias cannot be judged by `api-call.absent`.
    let f = declared_fx(
        Some(TEST_FILE),
        "  - api-call: { path: /v1/connectors, as: org-admin, absent: mock-login }\n",
    );
    f.expect_error("refs", "api-call.absent");
}

#[test]
fn git_tag_root_needs_an_earlier_cli_step_and_is_not_an_overlay() {
    let tag = "  - git-tag: { piece: marketplace-x, tag: x-v1, root: { same: true } }\n";
    let f = declared_fx(Some(TEST_FILE), tag);
    f.expect_error("git-tag", "needs an earlier `cli` step");
    let cli = "  - cli: { args: [--version], root: { from: listing }, exit: ok }\n";
    let f = declared_fx(Some(TEST_FILE), &format!("{cli}{tag}"));
    assert_eq!(f.errors(), Vec::<String>::new());
    let f = declared_fx(
        Some(TEST_FILE),
        &format!("{cli}  - git-tag: {{ piece: marketplace-x, tag: x-v1, root: {{ same: true }}, overlay: listing }}\n"),
    );
    f.expect_error("git-tag", "two sources");
    let f = declared_fx(
        Some(TEST_FILE),
        &format!(
            "{cli}  - git-tag: {{ piece: marketplace-x, tag: x-v1, root: {{ same: false }} }}\n"
        ),
    );
    f.expect_error("git-tag", "`root` is `{ same: true }`");
}

#[test]
fn cli_exit_code_and_placeholders_are_checked() {
    let mk = |args: &str, tail: &str| {
        format!("  - cli: {{ args: [{args}], root: {{ from: listing }}, {tail} }}\n")
    };
    // exit or exitCode is required; ok with a non-zero code is refused.
    let f = declared_fx(Some(TEST_FILE), &mk("--version", "contains: [x]"));
    f.expect_error("cli", "needs `exit` or `exitCode`");
    let f = declared_fx(Some(TEST_FILE), &mk("--version", "exit: ok, exitCode: 4"));
    f.expect_error("cli", "does not combine with `exitCode: 4`");
    let f = declared_fx(Some(TEST_FILE), &mk("--version", "exitCode: 4"));
    assert_eq!(f.errors(), Vec::<String>::new());
    // A placeholder names a piece or alias that is in `given`.
    let f = declared_fx(
        Some(TEST_FILE),
        &mk("\"{{urn:no-such-piece}}\"", "exit: ok"),
    );
    f.expect_error("step-alias", "no-such-piece");
    let f = declared_fx(Some(TEST_FILE), &mk("\"{nobody.userId}\"", "exit: ok"));
    f.expect_error("step-alias", "nobody");
}

#[test]
fn stored_scopes_are_for_an_accepted_microsoft_sign_in() {
    let step = |extra: &str| {
        format!("  - connector-connect: {{ {extra}, storedScopes: [openid], as: org-admin }}\n")
    };
    let f = declared_fx(Some(TEST_FILE), &step("id: microsoft-365"));
    assert_eq!(f.errors(), Vec::<String>::new());
    let f = declared_fx(Some(TEST_FILE), &step("id: notesdesk"));
    f.expect_error("connector-connect", "`storedScopes`");
    let f = declared_fx(Some(TEST_FILE), &step("id: microsoft-365, refused: true"));
    f.expect_error("connector-connect", "`storedScopes`");
}

#[test]
fn together_needs_two_to_eight_known_requests() {
    let with = |requests: &str| {
        flood_fx(
            &FLOOD
                .replace(
                    "flood: { as: flooder, path: /v1/node, count: 300 }",
                    &format!("together: {{ as: flooder, requests: [{requests}] }}"),
                )
                .replace("flood: { rateLimited: { atLeast: 20 } }", "run: succeeded"),
        )
    };
    let one = "{ path: /v1/a, status: 200 }";
    let f = with(&[one; 2].join(", "));
    assert!(f.errors().is_empty(), "{:#?}", f.errors());
    with(one).expect_error("together", "2 to 8 requests");
    with(&[one; 9].join(", ")).expect_error("together", "2 to 8 requests");
    let unknown = format!("{one}, {{ path: /v1/b, status: 200, twice: true }}");
    with(&unknown).expect_error("schema", "unknown field `twice`");
}
