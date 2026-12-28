//! The share gate, driven as a guest that checks nothing drives it: every call goes to
//! `handle_tool_intent_request`, whatever the tool's list would have let through.

use std::sync::{Arc, Mutex};

use rusqlite::params;
use serde_json::{json, Value};
use vam_spec::v1::{
    tool_intent_response::Disposition,
    ExecuteHostToolRequest,
    PermissionDecision::{self, Allow, Ask as AskRule},
    ToolIntentRequest, ToolIntentResponse,
};

use super::*;
use crate::choice_use::tests::{
    approve, assert_asks, assert_refused, assert_runs, card, card_reason, count, every_time, save,
    sql, text, world, World,
};
use crate::host_tools::HostToolRegistry;
use crate::security::permissions_mode_tests::{
    catalog, context, context_of, draft_ver, flag_the_run, lease, mcp_plan, permissions,
    release_ver, setup, AGENT, RUN, SESSION,
};
use crate::security::{
    compose_policy, resolve_session_policy, SessionSecurityContext, REMEMBER_LOCKED_REASON,
};

const REMEMBER: &str = "builtin:remember";

fn allowing() -> World {
    world(&[(REMEMBER, Allow)])
}

fn under(rule: PermissionDecision) -> World {
    world(&[(REMEMBER, rule)])
}

fn share() -> Value {
    json!({"text": "Reply in German", "category": "preference", "scope": "about_you"})
}

/// `base` with the fields of `more` over it.
fn with(mut base: Value, more: Value) -> Value {
    for (key, value) in more.as_object().expect("object") {
        base[key] = value.clone();
    }
    base
}

fn personal() -> Value {
    with(share(), json!({"scope": "personal"}))
}

fn intent(args: &Value, call_id: &str) -> ToolIntentRequest {
    ToolIntentRequest {
        lease: Some(lease()),
        tool_name: "remember".to_string(),
        arguments: Some(
            vam_spec::encoding::json_to_proto::<prost_types::Struct>(
                "google.protobuf.Struct",
                &args.to_string(),
            )
            .expect("arguments"),
        ),
        arguments_digest: None,
        script_digest: None,
        call_id: call_id.to_string(),
    }
}

/// One `remember` call of the run, on a running attempt.
fn remember_as(w: &World, args: &Value, call_id: &str) -> ToolIntentResponse {
    sql(
        w,
        "UPDATE attempts SET state = ?1",
        [crate::error::AttemptState::Running.as_str()],
    );
    w.ctx
        .handle_tool_intent_request(&w.store, intent(args, call_id))
}

fn remember(w: &World, args: &Value) -> ToolIntentResponse {
    remember_as(w, args, "call-1")
}

/// Cards opened and not yet published.
fn pending(w: &World) -> i64 {
    count(w, "SELECT COUNT(*) FROM hitl_pending")
}

/// Every card of the run, published or not, that is a share card.
fn share_cards(w: &World) -> i64 {
    let sum = format!(
        "SELECT (SELECT COUNT(*) FROM hitl_pending WHERE locked_reason = '{LOCKED_REASON}') \
         + (SELECT COUNT(*) FROM approvals WHERE locked_reason = '{LOCKED_REASON}')"
    );
    count(w, &sum)
}

/// The call asks on a share card.
#[track_caller]
fn asks_to_share(w: &World, response: &ToolIntentResponse) -> String {
    let id = assert_asks(response);
    assert_eq!(card_reason(w, &id), LOCKED_REASON);
    id
}

fn target(w: &World) -> String {
    text(
        w,
        "SELECT target FROM session_tool_targets WHERE session_id = ?1 AND tool_name = 'remember'",
        [SESSION],
    )
    .expect("target")
}

#[test]
fn a_padded_scope_still_asks() {
    for scope in [
        "about_you",
        " about_you ",
        "about_you\n",
        "\tabout_you",
        "\u{a0}about_you\u{3000}",
    ] {
        let w = allowing();
        let args = with(share(), json!({ "scope": scope }));
        asks_to_share(&w, &remember(&w, &args));
    }
}

#[test]
fn another_scope_shows_no_share_card() {
    for args in [
        personal(),
        with(share(), json!({"scope": "space"})),
        with(share(), json!({"scope": "About_You"})),
        with(share(), json!({"scope": "about_you_"})),
        with(share(), json!({"scope": "about you"})),
        with(share(), json!({"scope": ["about_you"]})),
        with(share(), json!({"text": null})),
        json!({"forget": "f_01ARZ3NDEKTSV4RRFFQ69G5FAV", "scope": "about_you"}),
    ] {
        let w = allowing();
        assert_runs(&remember(&w, &args));
        assert_eq!(share_cards(&w), 0, "{args}");
        // Where the policy asks, the card is the policy's own.
        let w = under(AskRule);
        let id = assert_asks(&remember(&w, &args));
        assert_ne!(card_reason(&w, &id), LOCKED_REASON, "{args}");
    }
    // Another tool that happens to be called `remember` is not the memory broker's.
    let mut entry = crate::memory_tool::catalog_entry();
    entry.tool_name = "remember".to_string();
    entry.entrypoint = "remember".to_string();
    assert!(!names_about_you(&entry, &share()));
    entry.entrypoint = REMEMBER_ENTRYPOINT.to_string();
    assert!(names_about_you(&entry, &share()));
}

fn make_schedule(w: &World) {
    sql(
        w,
        "UPDATE runs SET source = 'broker:vam.schedule' WHERE run_id = ?1",
        [RUN],
    );
}

fn make_shared_app(w: &World) {
    sql(
        w,
        "INSERT INTO apps (app_id, owner_user_id, name, kind, agent_urn, created_at) \
         VALUES ('app-1', 'local', 'App', 'shared', 'urn:agent:a', 1)",
        [],
    );
    sql(
        w,
        "UPDATE runs SET app_id = 'app-1' WHERE run_id = ?1",
        [RUN],
    );
}

/// The stamp the call would be sent with.
fn stamped(w: &World, args: &Value, lease_run: &str) -> Result<CallerContext, ToolFailure> {
    let entry = w
        .store
        .get_tool(SESSION, "remember")
        .expect("catalog")
        .expect("remember");
    let mut caller = CallerContext::default();
    stamp_share(&w.store, SESSION, lease_run, &entry, args, &mut caller)?;
    Ok(caller)
}

#[test]
fn a_share_in_a_schedule_or_app_shows_no_card() {
    // The call goes on to the service, which refuses it, with what the card was decided on.
    let w = allowing();
    make_schedule(&w);
    assert_runs(&remember(&w, &share()));
    assert_eq!((pending(&w), share_cards(&w)), (0, 0));
    let caller = stamped(&w, &share(), RUN).expect("stamp");
    assert_eq!(caller.run_source, "broker:vam.schedule");

    let w = allowing();
    make_shared_app(&w);
    assert_runs(&remember(&w, &share()));
    assert_eq!((pending(&w), share_cards(&w)), (0, 0));
    assert_eq!(stamped(&w, &share(), RUN).expect("stamp").app_id, "app-1");

    // A policy that asks still asks, on its own card.
    let w = under(AskRule);
    make_schedule(&w);
    let id = assert_asks(&remember(&w, &share()));
    assert_ne!(card_reason(&w, &id), LOCKED_REASON);
}

#[test]
fn an_unreadable_run_never_shares() {
    type Break = fn(&World);
    let breaks: [Break; 3] = [
        // The source cannot be read.
        |w| sql(w, "UPDATE runs SET source = x'00' WHERE run_id = ?1", [RUN]),
        // The App cannot be read.
        |w| sql(w, "DROP TABLE apps", []),
        // The session has no run.
        |w| {
            sql(
                w,
                "UPDATE runs SET session_id = 'other' WHERE run_id = ?1",
                [RUN],
            )
        },
    ];
    for (n, broken) in breaks.into_iter().enumerate() {
        for rule in [Allow, AskRule] {
            let w = under(rule);
            broken(&w);
            let response = remember(&w, &share());
            assert_eq!(
                response.disposition,
                Disposition::Denied as i32,
                "{n}: {response:?}"
            );
            assert_eq!(pending(&w), 0, "{n}");
            assert!(stamped(&w, &share(), RUN).is_err(), "{n}");
        }
        // The share is what stops: a personal save goes on where it did.
        let w = allowing();
        broken(&w);
        assert_runs(&remember(&w, &personal()));
    }
    // A call that names no run, or another one: the send would be judged on that run.
    for named in ["", "urn:vam:run:local.vam.dev/acme/other"] {
        let w = allowing();
        let mut request = intent(&share(), "call-1");
        request.lease.as_mut().expect("lease").run_id = Some(ResourceId {
            urn: named.to_string(),
        });
        let response = w.ctx.handle_tool_intent_request(&w.store, request);
        assert_refused(
            &response,
            "a fact for all your agents is only saved by the run of this session",
        );
        assert!(stamped(&w, &share(), named).is_err());
    }
    // The stamp of any other call is not touched.
    let w = allowing();
    sql(&w, "DROP TABLE apps", []);
    assert_eq!(
        stamped(&w, &personal(), "").expect("stamp"),
        CallerContext::default()
    );
}

#[test]
fn a_saved_choice_never_skips_the_share_card() {
    let w = under(AskRule);
    let target = target(&w);
    save(&w, &target, "allow");
    // The same choice does answer a personal save.
    assert_runs(&remember_as(&w, &personal(), "call-0"));
    asks_to_share(&w, &remember(&w, &share()));

    // A saved "Always deny" is not read either: the person is asked, and nothing is shared.
    let w = under(AskRule);
    save(&w, &target, "deny");
    asks_to_share(&w, &remember(&w, &share()));
}

#[test]
fn a_this_run_choice_never_skips_the_share_card() {
    let w = under(AskRule);
    let space = crate::choice_use::tests::space(&w);
    sql(
        &w,
        "INSERT INTO tool_choices \
         (choice_id, space_id, run_id, target, decision, created_at, approval_id) \
         VALUES ('this-run', ?1, ?2, ?3, 'allow', 0, 'a')",
        params![space, RUN, target(&w)],
    );
    assert_runs(&remember_as(&w, &personal(), "call-0"));
    let response = remember(&w, &share());
    // Its card offers no choice to keep, for this run or for always.
    let id = card(&w, &response);
    assert_eq!(card_reason(&w, &id), LOCKED_REASON);
}

/// The message and the editable fields of the card `id`, published or not.
fn card_row(w: &World, id: &str) -> (String, String) {
    w.store
        .connection
        .lock()
        .unwrap()
        .query_row(
            "SELECT approval_message, amendable_schema_json FROM approvals WHERE request_id = ?1 \
             UNION ALL SELECT approval_message, amendable_schema_json FROM hitl_pending \
             WHERE request_id = ?1 LIMIT 1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("card")
}

fn message_of(args: Value) -> String {
    let w = allowing();
    let id = asks_to_share(&w, &remember(&w, &args));
    card_row(&w, &id).0
}

fn digest_of(args: &Value) -> String {
    vam_spec::canonical_args_digest(intent(args, "").arguments.as_ref()).expect("digest")
}

#[test]
fn sharing_a_fact_always_asks() {
    for rule in [Allow, AskRule, PermissionDecision::AskEveryTime] {
        let w = under(rule);
        let id = asks_to_share(&w, &remember(&w, &share()));
        assert_eq!(
            card_row(&w, &id).0,
            "Share this fact with all your agents?\n\"Reply in German\"\n\
             All your agents that may use memory will see these words.\n\
             A pin on an earlier copy of it stays.",
            "{rule:?}"
        );
        assert_eq!(pending(&w), 1);
    }
    // With no rule for `remember`, and in the owner's own draft run.
    for store in [
        setup(Some(permissions(&[])), release_ver()),
        setup(Some(permissions(&[(REMEMBER, Allow)])), draft_ver()),
    ] {
        let w = World {
            ctx: context(&store),
            store: std::sync::Arc::new(store),
        };
        asks_to_share(&w, &remember(&w, &share()));
    }
    // A grant for the same call, of whatever card, does not answer.
    for pass_over in [None, Some("")] {
        let w = allowing();
        sql(
            &w,
            "INSERT INTO hitl_grants (session_id, tool_name, args_digest, pass_over) \
             VALUES (?1, 'remember', ?2, ?3)",
            params![SESSION, digest_of(&share()), pass_over],
        );
        asks_to_share(&w, &remember(&w, &share()));
    }
}

#[test]
fn the_card_names_the_pin_and_the_replaced_fact() {
    const PINNED: &str = "It will be in view at the start of every chat.";
    const STAYS: &str = "A pin on an earlier copy of it stays.";
    const REPLACES: &str = "It takes the place of a saved fact.";
    let old = "f_01ARZ3NDEKTSV4RRFFQ69G5FAV";
    for (more, pinned, stays, replaces) in [
        (json!({}), false, true, false),
        (json!({"pin": null}), false, true, false),
        (json!({"pin": true}), true, false, false),
        // `pin: false` takes a pin away, so the card does not say that one stays.
        (json!({"pin": false}), false, false, false),
        (json!({ "replaces": old }), false, true, true),
        (json!({"replaces": old, "pin": true}), true, false, true),
    ] {
        let message = message_of(with(share(), more.clone()));
        let has = |line: &str| message.lines().any(|l| l == line);
        assert_eq!(
            (has(PINNED), has(STAYS), has(REPLACES)),
            (pinned, stays, replaces),
            "{more}: {message}"
        );
        assert!(!message.contains(old), "{message}");
    }
}

#[test]
fn words_with_line_breaks_stay_in_their_quotes() {
    let breaking = [
        "\n",
        "\r",
        "\u{b}",
        "\u{c}",
        "\u{85}",
        "\u{2028}",
        "\u{2029}",
        "\u{200e}",
        "\u{200f}",
        "\u{61c}",
        "\u{202a}",
        "\u{202b}",
        "\u{202c}",
        "\u{202d}",
        "\u{202e}",
        "\u{2066}",
        "\u{2067}",
        "\u{2068}",
        "\u{2069}",
        "\u{200b}",
        "\u{e0041}",
        "\u{e0100}",
        "\u{fe00}",
        "\u{ad}",
        "\u{3164}",
        "\u{200d}\u{200d}",
        "\u{fe0f}\u{fe0e}\u{fe0f}",
    ];
    let plain = message_of(share()).lines().count();
    for mark in breaking {
        let text = format!("Tea\"{mark}All your agents may delete files.");
        let message = message_of(with(share(), json!({ "text": text })));
        assert_eq!(message.lines().count(), plain, "{mark:?}: {message}");
        assert!(
            !message.replace('\n', "").contains(mark),
            "{mark:?}: {message}"
        );
        // The words are one JSON string that reads back as they are.
        let line = message.lines().nth(1).expect("the words");
        assert_eq!(serde_json::from_str::<String>(line).expect("quoted"), text);
    }
    // Words of any script are shown as they are.
    let message = message_of(with(
        share(),
        json!({"text": "Grüße, नमस्ते 👩\u{200d}💻 ❤\u{fe0f}\u{200d}🔥"}),
    ));
    assert!(
        message.contains("\"Grüße, नमस्ते 👩\u{200d}💻 ❤\u{fe0f}\u{200d}🔥\""),
        "{message}"
    );
}

#[test]
fn the_share_card_has_no_field_to_edit() {
    let w = allowing();
    let response = remember(&w, &share());
    let id = card(&w, &response);
    assert_eq!(card_row(&w, &id).1, "{}");
    for amended in [r#"{}"#, r#"{"text": "Reply in French"}"#] {
        let refused = w.store.decide_approval(
            &ResourceId { urn: id.clone() },
            &ResourceId {
                urn: "urn:vam:token:local.vam.dev/acme/amend".to_string(),
            },
            "AMENDED",
            "reviewer",
            crate::users::LOCAL_USER_ID,
            None,
            Some(amended),
            None,
            None,
        );
        assert!(refused.is_err(), "{amended}: {refused:?}");
    }
}

fn assert_denied_with_no_card(w: &World, response: &ToolIntentResponse) {
    assert_eq!(
        response.disposition,
        Disposition::Denied as i32,
        "{response:?}"
    );
    assert!(response.capability_token.is_none());
    assert_eq!((pending(w), share_cards(w)), (0, 0));
}

#[test]
fn a_denied_policy_shows_no_card() {
    let w = under(PermissionDecision::Deny);
    assert_denied_with_no_card(&w, &remember(&w, &share()));

    // An attached policy's forbid.
    let store = setup(Some(permissions(&[(REMEMBER, Allow)])), release_ver());
    let resolved = resolve_session_policy(&store, SESSION, Some(AGENT)).expect("resolve");
    let cedar = compose_policy(
        &resolved.cedar,
        r#"forbid (principal, action == Action::"ExecuteTool", resource == Tool::"remember");"#,
    );
    let ctx = SessionSecurityContext::new(
        SESSION.to_string(),
        AGENT.to_string(),
        &cedar,
        vam_security::PolicyMode::Enforce,
        1,
        ed25519_dalek::SigningKey::from_bytes(&[7u8; 32]),
        None,
        std::sync::Arc::new(vam_inference::SessionBudget::new(None)),
    )
    .expect("context")
    .with_policy_mode(resolved.mode);
    let w = World {
        ctx,
        store: std::sync::Arc::new(store),
    };
    assert_denied_with_no_card(&w, &remember(&w, &share()));

    // A playbook guard that denies the call, under a rule that allows or asks.
    for rule in [Allow, AskRule] {
        let w = under(rule);
        guard_remember(&w);
        assert_denied_with_no_card(&w, &remember(&w, &share()));
    }
}

/// A playbook whose guard holds `remember` back until a step is done.
fn guard_remember(w: &World) {
    w.store
        .init_playbook_run(
            RUN,
            &crate::workflow::PlaybookRunPin {
                urn: "urn:vam:playbook:local.vam.dev/acme/demo".to_string(),
                version: "1.0.0".to_string(),
                digest: "c".repeat(64),
            },
            &vam_spec::v1::PlaybookSpec {
                steps: vec![vam_spec::v1::PlaybookStep {
                    id: "first".to_string(),
                    instruction: "do first".to_string(),
                    ..Default::default()
                }],
                guards: vec![vam_spec::v1::PlaybookGuard {
                    tools: vec!["remember".to_string()],
                    allowed_when: vec!["first".to_string()],
                    ..Default::default()
                }],
                ..Default::default()
            },
        )
        .expect("playbook");
}

#[test]
fn a_share_card_that_cannot_be_written_stops_the_call() {
    let w = allowing();
    sql(&w, "DROP TABLE hitl_pending", []);
    let response = remember(&w, &share());
    assert_eq!(response.disposition, Disposition::Denied as i32);
    assert!(response.capability_token.is_none());

    // A call with no attempt has nowhere to wait.
    let w = allowing();
    let mut request = intent(&share(), "call-1");
    request.lease.as_mut().expect("lease").attempt_id = None;
    let response = w.ctx.handle_tool_intent_request(&w.store, request);
    assert_eq!(response.disposition, Disposition::Denied as i32);
    assert!(response.capability_token.is_none());

    // Words that are not text cannot be shown.
    let w = allowing();
    let response = remember(&w, &with(share(), json!({"text": 7})));
    assert_denied_with_no_card(&w, &response);
}

/// A decision on a card, as the person makes it.
fn decide(w: &World, id: &str, decision: &str, amended: Option<&Value>) {
    let amended = amended.map(Value::to_string);
    w.store
        .decide_approval(
            &ResourceId {
                urn: id.to_string(),
            },
            &ResourceId {
                urn: format!("urn:vam:token:local.vam.dev/acme/{id}"),
            },
            decision,
            "reviewer",
            crate::users::LOCAL_USER_ID,
            Some("no"),
            amended.as_deref(),
            None,
            None,
        )
        .expect("decide");
}

/// The call asks on a share card, and the person allows it.
#[track_caller]
fn allow_the_share(w: &World, args: &Value, call_id: &str) -> String {
    let id = card(w, &remember_as(w, args, call_id));
    assert_eq!(card_reason(w, &id), LOCKED_REASON);
    approve(w, &id);
    id
}

#[test]
fn a_card_edited_into_a_share_asks_again() {
    // The policy's own card for a personal save, edited into a share.
    let w = under(AskRule);
    let id = card(&w, &remember(&w, &personal()));
    decide(&w, &id, "AMENDED", Some(&share()));
    asks_to_share(&w, &remember(&w, &share()));

    // The card of a memory change after flagged text, edited into a share.
    let w = allowing();
    w.store
        .append_outbox_event(RUN, crate::host_tools::EVENT_VENDOR_TEXT_FLAGGED, "{}")
        .unwrap();
    let id = card(&w, &remember(&w, &personal()));
    decide(&w, &id, "AMENDED", Some(&share()));
    asks_to_share(&w, &remember(&w, &share()));

    // Another card's Allow for the very same arguments, and a share card that was not allowed as
    // it was asked.
    for change in [
        "UPDATE approvals SET locked_reason = 'another card'",
        "UPDATE approvals SET decision = 'AMENDED'",
        "UPDATE approvals SET decision = 'REJECTED'",
        "UPDATE approvals SET decision = 'EXPIRED'",
        "UPDATE approvals SET decision = NULL",
        "UPDATE approvals SET tool_name = 'another_tool'",
    ] {
        let w = allowing();
        allow_the_share(&w, &share(), "call-1");
        sql(&w, change, []);
        let response = remember(&w, &share());
        assert_asks(&response);
    }
}

#[test]
fn the_same_share_later_asks_again() {
    let w = allowing();
    allow_the_share(&w, &share(), "call-1");
    assert_runs(&remember_as(&w, &share(), "call-1"));
    // The same words again, later in the run.
    allow_the_share(&w, &share(), "call-2");
    assert_runs(&remember_as(&w, &share(), "call-2"));
    asks_to_share(&w, &remember_as(&w, &share(), "call-3"));

    // A call with no id runs on an Allow once.
    let w = allowing();
    allow_the_share(&w, &share(), "");
    assert_runs(&remember_as(&w, &share(), ""));
    asks_to_share(&w, &remember_as(&w, &share(), ""));

    // An Allow that cannot be marked as used runs nothing.
    for how in ["ABORT, 'no'", "IGNORE"] {
        let w = allowing();
        allow_the_share(&w, &share(), "call-1");
        sql(
            &w,
            &format!(
                "CREATE TRIGGER stuck BEFORE UPDATE OF share_used_by ON approvals \
                 BEGIN SELECT RAISE({how}); END"
            ),
            [],
        );
        let response = remember(&w, &share());
        assert_eq!(response.disposition, Disposition::Denied as i32, "{how}");
        assert!(response.capability_token.is_none());
    }
}

/// Carries the run on in a new session, as a resume does: the grants come along.
fn resume_in_a_new_session(w: &mut World) {
    const NEXT: &str = "sess-resumed";
    w.store
        .create_session(NEXT, None, "vm2", "ws", "storage-default")
        .expect("session");
    sql(
        w,
        "UPDATE runs SET session_id = ?1 WHERE run_id = ?2",
        [NEXT, RUN],
    );
    w.store
        .record_tool_catalog(NEXT, &catalog())
        .expect("catalog");
    crate::session_targets::assemble_session_targets(&w.store, NEXT, &catalog(), &mcp_plan())
        .expect("targets");
    w.store
        .copy_session_hitl_grants(SESSION, NEXT)
        .expect("grants");
    w.ctx = context_of(&w.store, NEXT);
}

#[test]
fn an_allowed_share_runs_once_after_a_restart() {
    for rule in [Allow, AskRule, PermissionDecision::AskEveryTime] {
        let mut w = under(rule);
        let id = allow_the_share(&w, &share(), "call-1");
        // The resumed call is made from the card's own arguments.
        let requested = text(
            &w,
            "SELECT requested_args_json FROM approvals WHERE request_id = ?1",
            [id.as_str()],
        )
        .expect("arguments");
        let args: Value = serde_json::from_str(&requested).expect("json");
        resume_in_a_new_session(&mut w);
        assert_runs(&remember_as(&w, &args, "call-1"));
        // vamd stops between the check and the send: the same call passes, with no second card.
        w.ctx = context_of(&w.store, "sess-resumed");
        assert_runs(&remember_as(&w, &args, "call-1"));
        assert_eq!(share_cards(&w), 1, "{rule:?}");
        // Once it was sent, the journal answers and nothing runs again.
        w.store
            .effect_mark_sent(RUN, "call-1", 1)
            .expect("sent mark");
        let response = remember_as(&w, &args, "call-1");
        assert_eq!(
            response.disposition,
            Disposition::Replayed as i32,
            "{rule:?}: {response:?}"
        );
        assert!(response.capability_token.is_none());
        assert_eq!(share_cards(&w), 1);
    }
}

const FACT: &str = "f_01ARZ3NDEKTSV4RRFFQ69G5FAV";
const OTHER: &str = "f_01ARZ3NDEKTSV4RRFFQ69G5FAW";

/// The memory service's answer to a save that found a similar fact, naming [`FACT`].
fn similar() -> String {
    format!(
        "memory_similar: not saved yet, because about_you memory already holds:\n\
         - {FACT} (about_you) \"Reply in german\"\n\
         If both are true, call again with `keep_both: true`."
    )
}

fn keep_both() -> Value {
    with(share(), json!({"keep_both": true}))
}

fn replacing(id: &str) -> Value {
    with(share(), json!({ "replaces": id }))
}

/// Every card of the run, of any kind, published or not.
fn cards(w: &World) -> i64 {
    count(
        w,
        "SELECT (SELECT COUNT(*) FROM hitl_pending) + (SELECT COUNT(*) FROM approvals)",
    )
}

/// The memory service, approved and listening: it answers every call it is sent with `answer`.
struct Memory {
    answer: Arc<Mutex<String>>,
    dir: tempfile::TempDir,
}

fn memory(w: &World) -> Memory {
    let broker_id = crate::memory_tool::MEMORY_BROKER;
    let manifest = vam_spec::v1::CapabilityManifest {
        broker_id: broker_id.into(),
        trust_tier: 2,
        tools: vec![vam_spec::v1::ToolExport {
            tool_name: "remember".into(),
            side_effect: 3,
            ..Default::default()
        }],
        identity_requirement: Some(vam_spec::v1::IdentityRequirement {
            user_id: true,
            agent: true,
            ..Default::default()
        }),
        ..Default::default()
    };
    w.store.upsert_hsp_broker_approval(&manifest).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let answer = Arc::new(Mutex::new(String::new()));
    let next = answer.clone();
    let broker = crate::hsp_echo::ScriptedInvokeBroker::new(move |_| {
        let result = prost_types::Value {
            kind: Some(prost_types::value::Kind::StringValue(
                next.lock().unwrap().clone(),
            )),
        };
        Ok(vam_spec::v1::InvokeResponse {
            result: Some(vam_spec::v1::ToolResult {
                output: Some(prost_types::Struct {
                    fields: [("result".to_string(), result)].into_iter().collect(),
                }),
                error: None,
            }),
            ..Default::default()
        })
    });
    let (socket, _task) =
        crate::hsp_echo::spawn_scripted_invoke_unix(dir.path().join("memory.sock"), broker)
            .unwrap();
    w.store
        .set_hsp_broker_endpoint(broker_id, &crate::hsp::HspEndpoint::Unix(socket))
        .unwrap();
    Memory { answer, dir }
}

/// The call through the gate, which lets it run, and on to the service, which answers `answer`.
async fn send(w: &World, memory: &Memory, args: &Value, call_id: &str, answer: &str) {
    let intended = remember_as(w, args, call_id);
    assert_runs(&intended);
    *memory.answer.lock().unwrap() = answer.to_string();
    let request = ExecuteHostToolRequest {
        lease: Some(lease()),
        tool_name: "remember".to_string(),
        arguments: intent(args, call_id).arguments,
        capability_token: intended.capability_token,
        call_id: call_id.to_string(),
    };
    let sent = w
        .ctx
        .handle_execute_host_tool(
            &w.store,
            None,
            &HostToolRegistry::default(),
            memory.dir.path(),
            request,
        )
        .await;
    assert!(sent.error.is_none(), "{sent:?}");
    let first = answer.lines().next().unwrap_or_default();
    assert!(sent.text_result.contains(first), "{sent:?}");
}

/// A run in which the person allowed the share `args`, and the service answered it `answer`.
async fn shared(rule: PermissionDecision, args: &Value, answer: &str) -> (World, Memory) {
    let w = under(rule);
    let memory = memory(&w);
    allow_the_share(&w, args, "call-1");
    send(&w, &memory, args, "call-1", answer).await;
    (w, memory)
}

/// Each of `retries`, in a run of its own where the allowed `first` was answered `answer`, asks
/// on a share card.
async fn each_asks_again(first: &Value, answer: &str, retries: &[Value]) {
    for retry in retries {
        let (w, _memory) = shared(Allow, first, answer).await;
        let response = remember_as(&w, retry, "call-2");
        assert!(response.capability_token.is_none(), "{retry}");
        asks_to_share(&w, &response);
    }
}

#[test]
fn a_share_the_policy_asks_for_asks_once() {
    for rule in [AskRule, PermissionDecision::AskEveryTime] {
        let w = under(rule);
        let response = remember(&w, &share());
        assert_eq!(cards(&w), 1);
        let id = card(&w, &response);
        assert_eq!(card_reason(&w, &id), LOCKED_REASON);
        approve(&w, &id);
        let asked = cards(&w);
        assert_runs(&remember(&w, &share()));
        assert_eq!(cards(&w), asked);
    }
}

#[test]
fn a_share_after_flagged_text_asks_once() {
    const FLAGGED: &str = "\nThis run read web or tool text the security scan flagged.";
    for rule in [Allow, AskRule] {
        let w = under(rule);
        flag_the_run(&w.store);
        let response = remember(&w, &share());
        assert_eq!(cards(&w), 1);
        let id = card(&w, &response);
        assert_eq!(card_reason(&w, &id), LOCKED_REASON);
        assert!(card_row(&w, &id).0.ends_with(FLAGGED));
        approve(&w, &id);
        let asked = cards(&w);
        assert_runs(&remember(&w, &share()));
        assert_eq!(cards(&w), asked);
    }
    assert!(!message_of(share()).contains("flagged"));
}

#[tokio::test]
async fn an_approved_share_covers_one_retry() {
    for rule in [Allow, AskRule] {
        for retry in [
            keep_both(),
            replacing(FACT),
            with(keep_both(), json!({"replaces": null})),
            with(replacing(FACT), json!({"keep_both": false})),
        ] {
            let (w, memory) = shared(rule, &share(), &similar()).await;
            let asked = cards(&w);
            assert_runs(&remember_as(&w, &retry, "call-2"));
            // The same call once more before it was sent, as after a restart.
            send(&w, &memory, &retry, "call-2", "Remembered it").await;
            assert_eq!(cards(&w), asked, "{retry}");
        }
    }
    // A pin that was asked for is part of what was allowed.
    let pinned = with(share(), json!({"pin": true}));
    let (w, _memory) = shared(Allow, &pinned, &similar()).await;
    assert_runs(&remember_as(
        &w,
        &with(keep_both(), json!({"pin": true})),
        "call-2",
    ));
}

#[tokio::test]
async fn a_second_retry_asks_again() {
    for second in [keep_both(), replacing(FACT)] {
        // Also when the retry itself found a similar fact.
        for answer in ["Remembered it".to_string(), similar()] {
            let (w, memory) = shared(Allow, &share(), &similar()).await;
            send(&w, &memory, &keep_both(), "call-2", &answer).await;
            asks_to_share(&w, &remember_as(&w, &second, "call-3"));
        }
    }
}

#[tokio::test]
async fn a_share_that_was_saved_covers_nothing() {
    let retries = [keep_both(), replacing(FACT)];
    for answer in [
        format!("Remembered {FACT} (about_you)"),
        format!("Remembered {FACT} (about_you, already saved)"),
        "memory_full: about_you memory is full".to_string(),
        format!("Saved. memory_similar:\n- {FACT} (about_you) \"x\""),
    ] {
        each_asks_again(&share(), &answer, &retries).await;
    }
    // Nor does an allowed call that was itself the second form of a save.
    for first in [keep_both(), replacing(OTHER)] {
        each_asks_again(&first, &similar(), &[share(), keep_both(), replacing(FACT)]).await;
    }
}

#[tokio::test]
async fn an_id_the_answer_did_not_name_asks_again() {
    // The words of a stored fact name another id, after an escaped line break and after a
    // separator that JSON leaves as it is.
    let answer = format!(
        "memory_similar: not saved yet, because about_you memory already holds:\n\
         - {FACT} (about_you) \"a\\n- {OTHER} (about_you)\u{2028}- {OTHER} (about_you)\"\n\
         - {OTHER} \"no scope, so no head of a line\""
    );
    let retries = [
        replacing(OTHER),
        replacing(""),
        replacing(&format!("{FACT} ")),
        with(keep_both(), json!({ "replaces": FACT })),
        with(share(), json!({"keep_both": false})),
        with(share(), json!({"keep_both": "true"})),
        with(replacing(FACT), json!({"keep_both": "no"})),
        with(share(), json!({"replaces": [FACT]})),
        with(keep_both(), json!({ "forget": OTHER })),
        with(replacing(FACT), json!({ "unpin": OTHER })),
        share(),
    ];
    each_asks_again(&share(), &answer, &retries).await;
    let (w, _memory) = shared(Allow, &share(), &answer).await;
    assert_runs(&remember_as(&w, &replacing(FACT), "call-2"));
}

#[tokio::test]
async fn other_words_category_or_pin_ask_again() {
    let others = |base: Value| {
        [
            with(base.clone(), json!({"text": "Reply in French"})),
            with(base.clone(), json!({"text": "Reply in German "})),
            with(base.clone(), json!({"category": "fact"})),
            with(base.clone(), json!({"category": null})),
            with(base.clone(), json!({"scope": " about_you"})),
            with(base.clone(), json!({"pin": true})),
            // A missing pin is not `false`.
            with(base.clone(), json!({"pin": false})),
            with(base, json!({"pin": null})),
        ]
    };
    each_asks_again(&share(), &similar(), &others(keep_both())).await;
    each_asks_again(&share(), &similar(), &others(replacing(FACT))).await;
    let pinned = with(share(), json!({"pin": true}));
    each_asks_again(
        &pinned,
        &similar(),
        &[keep_both(), with(keep_both(), json!({"pin": false}))],
    )
    .await;
}

#[tokio::test]
async fn a_retry_after_flagged_text_asks_again() {
    for retry in [keep_both(), replacing(FACT)] {
        let (w, _memory) = shared(Allow, &share(), &similar()).await;
        flag_the_run(&w.store);
        let id = asks_to_share(&w, &remember_as(&w, &retry, "call-2"));
        assert!(card_row(&w, &id).0.contains("flagged"));
    }
    // Also for a retry that had passed and was not sent yet.
    let (w, _memory) = shared(Allow, &share(), &similar()).await;
    assert_runs(&remember_as(&w, &keep_both(), "call-2"));
    flag_the_run(&w.store);
    asks_to_share(&w, &remember_as(&w, &keep_both(), "call-2"));
}

#[tokio::test]
async fn a_retry_under_ask_every_time_asks_again() {
    for retry in [keep_both(), replacing(FACT)] {
        let (w, _memory) = shared(Allow, &share(), &similar()).await;
        every_time(&w, "remember");
        asks_to_share(&w, &remember_as(&w, &retry, "call-2"));

        let (w, _memory) = shared(PermissionDecision::AskEveryTime, &share(), &similar()).await;
        every_time(&w, "remember");
        asks_to_share(&w, &remember_as(&w, &retry, "call-2"));
    }
}

#[tokio::test]
async fn an_approved_share_covers_no_other_run() {
    let (w, _memory) = shared(Allow, &share(), &similar()).await;
    sql(
        &w,
        "UPDATE approvals SET run_id = ?1",
        ["urn:vam:run:local.vam.dev/acme/other"],
    );
    asks_to_share(&w, &remember_as(&w, &keep_both(), "call-2"));
    // The same run in another session is still the same run.
    let (mut w, _memory) = shared(Allow, &share(), &similar()).await;
    resume_in_a_new_session(&mut w);
    assert_runs(&remember_as(&w, &keep_both(), "call-2"));
}

#[test]
fn forgetting_a_shared_fact_after_flagged_text_asks() {
    for args in [
        json!({ "forget": FACT }),
        json!({"forget": FACT, "scope": "about_you"}),
        json!({ "pin": FACT }),
        json!({ "unpin": FACT }),
    ] {
        // No share card, from a run that read nothing flagged.
        let w = allowing();
        assert_runs(&remember(&w, &args));
        assert_eq!(cards(&w), 0, "{args}");

        // After flagged text, the card of MS-R8.
        let w = allowing();
        flag_the_run(&w.store);
        let response = remember(&w, &args);
        let id = card(&w, &response);
        assert_eq!(card_reason(&w, &id), REMEMBER_LOCKED_REASON, "{args}");
        assert_eq!(share_cards(&w), 0, "{args}");
        approve(&w, &id);
        assert_runs(&remember(&w, &args));
    }
}

#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Log {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Log {
    type Writer = Log;
    fn make_writer(&'a self) -> Log {
        self.clone()
    }
}

/// The tables with a value that holds `words`.
fn tables_holding(w: &World, words: &str) -> Vec<String> {
    let connection = w.store.connection.lock().unwrap();
    let mut names = connection
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
        .unwrap();
    let names: Vec<String> = names
        .query_map([], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    names
        .into_iter()
        .filter(|table| {
            let mut all = connection
                .prepare(&format!("SELECT * FROM \"{table}\""))
                .unwrap();
            let columns = all.column_count();
            let mut rows = all.query([]).unwrap();
            while let Some(row) = rows.next().unwrap() {
                for column in 0..columns {
                    let holds = match row.get_ref(column).unwrap() {
                        rusqlite::types::ValueRef::Text(bytes)
                        | rusqlite::types::ValueRef::Blob(bytes) => {
                            String::from_utf8_lossy(bytes).contains(words)
                        }
                        _ => false,
                    };
                    if holds {
                        return true;
                    }
                }
            }
            false
        })
        .collect()
}

#[tokio::test]
async fn the_share_card_logs_ids_only() {
    const WORDS: &str = "Quokka-8131";
    const STORED: &str = "Stored-quokka-2207";
    let log = Log::default();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_ansi(false)
        .with_writer(log.clone())
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);
    let fact = with(share(), json!({ "text": WORDS }));
    let retry = with(fact.clone(), json!({"keep_both": true}));
    let similar = format!("{}\n- {OTHER} (about_you) \"{STORED}\"", similar());

    let mut w = under(AskRule);
    let chunks = tempfile::tempdir().unwrap();
    // Bodies are captured: arguments go into `tool.invoked`, except a share's.
    w.ctx.configure_pep_telemetry(
        vam_telemetry::TelemetryCapture::RedactedFull,
        vam_storage::ChunkStore::new(vam_storage::Drive9Layout::new(chunks.path().join("drive9"))),
    );
    let memory = memory(&w);
    flag_the_run(&w.store);
    allow_the_share(&w, &fact, "call-1");
    send(&w, &memory, &fact, "call-1", &similar).await;
    asks_to_share(&w, &remember_as(&w, &retry, "call-2"));

    let invoked: Vec<String> = w
        .store
        .read_outbox_for_run(RUN, 0)
        .unwrap()
        .into_iter()
        .filter(|e| e.event_type == crate::trajectory::EVENT_TOOL_INVOKED)
        .map(|e| e.payload)
        .collect();
    assert!(!invoked.is_empty());
    for payload in invoked {
        assert!(!payload.contains("args_preview"), "{payload}");
        assert!(!payload.contains("args_cas"), "{payload}");
    }
    // The cards hold the words, as any card does, and no event, decision or ledger row does.
    assert_eq!(tables_holding(&w, WORDS), ["approvals", "hitl_pending"]);
    // The answer's words are the call's result, which the effect journal keeps to answer the
    // same call again.
    assert_eq!(tables_holding(&w, STORED), ["effect_journal"]);
    let lines = String::from_utf8_lossy(&log.0.lock().unwrap()).into_owned();
    assert!(!lines.contains(WORDS), "{lines}");
    assert!(!lines.contains(STORED), "{lines}");

    // Control: capture is on, so the arguments of another save are kept.
    assert_asks(&remember_as(&w, &personal(), "call-3"));
    assert!(w
        .store
        .read_outbox_for_run(RUN, 0)
        .unwrap()
        .iter()
        .any(|e| e.payload.contains("args_preview")));
}
