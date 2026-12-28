//! The share gate, driven as a guest that checks nothing drives it: every call goes to
//! `handle_tool_intent_request`, whatever the tool's list would have let through.

use rusqlite::params;
use serde_json::{json, Value};
use vam_spec::v1::{
    tool_intent_response::Disposition,
    PermissionDecision::{self, Allow, Ask as AskRule},
    ToolIntentRequest, ToolIntentResponse,
};

use super::*;
use crate::choice_use::tests::{
    assert_asks, assert_refused, assert_runs, card, card_reason, count, save, sql, text, world,
    World,
};
use crate::security::permissions_mode_tests::{lease, RUN, SESSION};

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
