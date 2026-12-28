use super::*;
use crate::error::AttemptKey;
use crate::session::builtin_tool_catalog;
use crate::session_targets::assemble_session_targets;
use crate::users::LOCAL_USER_ID;
use serde_json::json;
use vam_inference::SessionBudget;
use vam_security::PolicyMode;
use vam_spec::v1::tool_intent_response::Disposition;
use vam_spec::v1::{
    agent_spec::InstructionSource, AgentPermissions, AgentSpec, ExecutionLease, PermissionDecision,
    PermissionRule, ResourceId, ResourceRef, RunSpec, ToolDefault, ToolIntentRequest,
    ToolIntentResponse, ToolPermissions, Version,
};

pub(crate) const AGENT: &str = "urn:vam:agent:local.vam.dev/acme/outbox-agent";
pub(crate) const SESSION: &str = "sess-outbox";

/// Each fixture has its own run: the rate window is keyed by run id and the tests
/// run in one process.
fn fresh_run() -> String {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static N: AtomicUsize = AtomicUsize::new(0);
    format!(
        "urn:vam:run:local.vam.dev/acme/outbox-run-{}",
        N.fetch_add(1, Ordering::SeqCst)
    )
}

fn rid(urn: &str) -> ResourceId {
    ResourceId {
        urn: urn.to_string(),
    }
}

fn lease_for(run: &str, lease_id: &str) -> ExecutionLease {
    ExecutionLease {
        run_id: Some(rid(run)),
        step_id: "step-1".to_string(),
        attempt_id: Some(rid("urn:vam:attempt:local.vam.dev/acme/outbox")),
        lease_id: Some(rid(lease_id)),
        lifecycle_generation: 1,
        fencing_token: vec![1],
        expires_at: Some(prost_types::Timestamp {
            seconds: 4_102_444_800,
            nanos: 0,
        }),
        idempotency_key: "idem-outbox".to_string(),
    }
}

fn lease(run: &str) -> ExecutionLease {
    lease_for(run, "urn:vam:lease:local.vam.dev/acme/outbox")
}

/// How the agent's permissions are written.
pub(crate) enum Perms {
    /// No `permissions`: the legacy policy path.
    Legacy,
    Rules(ToolDefault, Vec<(&'static str, PermissionDecision)>),
    /// Tools denied by default but for these, and the internet denied by default (an agent with
    /// no site).
    NoInternet(Vec<(&'static str, PermissionDecision)>),
}

pub(crate) struct Fx {
    pub(crate) store: Arc<SqliteWorkflowStore>,
    ctx: SessionSecurityContext,
    pub(crate) run: String,
}

impl Fx {
    fn lease(&self) -> ExecutionLease {
        lease(&self.run)
    }
}

fn fixture(perms: Perms, jig: bool) -> Fx {
    let overrides = if jig {
        json!({"human": {"jig": true}})
    } else {
        json!({})
    };
    fixture_with(perms, overrides)
}

fn fixture_with(perms: Perms, overrides: serde_json::Value) -> Fx {
    fixture_for(LOCAL_USER_ID, perms, overrides)
}

fn rules_of(rules: Vec<(&'static str, PermissionDecision)>) -> Vec<PermissionRule> {
    rules
        .into_iter()
        .map(|(target, decision)| PermissionRule {
            target: target.to_string(),
            decision: decision as i32,
        })
        .collect()
}

/// The same for a run of `owner`.
pub(crate) fn fixture_for(owner: &str, perms: Perms, overrides: serde_json::Value) -> Fx {
    let run = fresh_run();
    #[allow(non_snake_case)]
    let RUN = run.as_str();
    let store = Arc::new(SqliteWorkflowStore::in_memory().expect("store"));
    store
        .create_session(SESSION, None, "vm", "ws", "storage-default")
        .expect("session");
    if owner != LOCAL_USER_ID {
        store.create_user(owner, owner).expect("owner");
    }
    let (permissions, capability_policy) = match perms {
        Perms::Legacy => (
            None,
            Some(vam_spec::v1::CapabilityPolicyRef {
                security_profile_name: "restricted-egress".to_string(),
                ..Default::default()
            }),
        ),
        Perms::NoInternet(rules) => (
            Some(AgentPermissions {
                tools: Some(ToolPermissions {
                    default: ToolDefault::Deny as i32,
                    rules: rules_of(rules),
                }),
                internet: Some(vam_spec::v1::InternetPermissions {
                    default: vam_spec::v1::HostDefault::Deny as i32,
                    rules: vec![],
                }),
                ..Default::default()
            }),
            None,
        ),
        Perms::Rules(default, rules) => (
            Some(AgentPermissions {
                tools: Some(ToolPermissions {
                    default: default as i32,
                    rules: rules_of(rules),
                }),
                ..Default::default()
            }),
            None,
        ),
    };
    let agent = AgentSpec {
        resource_id: Some(rid(AGENT)),
        display_name: "Outbox agent".to_string(),
        description: "test".to_string(),
        role: "assistant".to_string(),
        instruction_source: Some(InstructionSource::SystemInstructions("x".to_string())),
        permissions,
        capability_policy,
        ..Default::default()
    };
    store
        .publish_agent_draft_with_owner(&agent, LOCAL_USER_ID)
        .expect("draft");
    let pinned = Version {
        major: 1,
        minor: 1,
        ..Default::default()
    };
    store.release_agent(AGENT, &pinned).expect("release");
    let resolved = vam_spec::harness::Harness::resolve(&overrides).expect("harness");
    let record = vam_spec::harness::Harness::record(&resolved).expect("record");
    let mut inputs = prost_types::Struct::default();
    inputs.fields.insert(
        vam_spec::harness::INPUT_KEY.to_string(),
        prost_types::Value {
            kind: Some(prost_types::value::Kind::StructValue(
                vam_spec::harness::json_to_struct(&record).expect("record struct"),
            )),
        },
    );
    let spec = RunSpec {
        run_id: Some(rid(RUN)),
        agent_ref: Some(ResourceRef {
            resource_id: Some(rid(AGENT)),
            version: Some(pinned),
            ..Default::default()
        }),
        inputs: Some(inputs),
        ..Default::default()
    };
    let spec_json = vam_spec::encoding::proto_to_json("vam.v1.RunSpec", &spec).expect("json");
    store
        .persist_run_spec_with_owner(
            RUN,
            &spec_json,
            Some(SESSION),
            AGENT,
            None,
            "User::\"local\"",
            owner,
        )
        .expect("run");
    store.issue_lease(&lease(RUN)).expect("lease");
    let mut catalog = builtin_tool_catalog();
    catalog.extend(catalog_entries());
    crate::session::gate_triage(&mut catalog, &store, SESSION);
    store
        .record_tool_catalog(SESSION, &catalog)
        .expect("catalog");
    assemble_session_targets(&store, SESSION, &catalog, &[]).expect("assemble");
    let resolved =
        crate::security::resolve_session_policy(&store, SESSION, Some(AGENT)).expect("policy");
    let ctx = SessionSecurityContext::new(
        SESSION.to_string(),
        AGENT.to_string(),
        &resolved.cedar,
        PolicyMode::Enforce,
        1,
        ed25519_dalek::SigningKey::from_bytes(&[3u8; 32]),
        None,
        Arc::new(SessionBudget::new(None)),
    )
    .expect("ctx")
    .with_policy_mode(resolved.mode);
    Fx { store, ctx, run }
}

fn default_deny() -> Fx {
    fixture(
        Perms::Rules(
            ToolDefault::Deny,
            vec![("builtin:read_file", PermissionDecision::Allow)],
        ),
        true,
    )
}

pub(crate) fn intent(fx: &Fx, tool: &str, args: &prost_types::Struct) -> ToolIntentResponse {
    intent_signed(fx, tool, args, vam_spec::outbox::tool_digest(tool))
}

/// [`intent`] for a tool whose catalog digest the guest signs.
pub(crate) fn intent_signed(
    fx: &Fx,
    tool: &str,
    args: &prost_types::Struct,
    digest: String,
) -> ToolIntentResponse {
    fx.ctx.handle_tool_intent_request(
        &fx.store,
        ToolIntentRequest {
            lease: Some(fx.lease()),
            tool_name: tool.to_string(),
            arguments: Some(args.clone()),
            arguments_digest: None,
            script_digest: Some(vam_spec::v1::Digest {
                algorithm: 1,
                hex_hash: digest,
            }),
            call_id: String::new(),
        },
    )
}

fn token_for(fx: &Fx, tool: &str, args: &prost_types::Struct) -> vam_spec::v1::SignedEnvelope {
    let resp = intent(fx, tool, args);
    assert_eq!(
        resp.disposition,
        Disposition::Authorized as i32,
        "{:?}",
        resp.error
    );
    resp.capability_token.expect("token")
}

fn message_request(
    fx: &Fx,
    text: &str,
    token: Option<vam_spec::v1::SignedEnvelope>,
) -> PostOutboxRequest {
    PostOutboxRequest {
        lease: Some(fx.lease()),
        kind: OutboxKind::Message as i32,
        text: text.to_string(),
        capability_token: token,
        ..Default::default()
    }
}

/// What the guest does: authorize the model's arguments, then send the data as JSON.
fn card_request(fx: &Fx, jig: &str, data: serde_json::Value) -> PostOutboxRequest {
    let guest_args =
        vam_spec::harness::json_to_struct(&json!({"jig": jig, "data": data})).expect("object");
    let token = token_for(fx, "show", &guest_args);
    let Some(prost_types::value::Kind::StructValue(d)) = guest_args.fields["data"].kind.clone()
    else {
        panic!("data struct")
    };
    PostOutboxRequest {
        lease: Some(fx.lease()),
        kind: OutboxKind::Card as i32,
        jig: jig.to_string(),
        data_json: vam_spec::harness::struct_to_json(&d).to_string(),
        capability_token: Some(token),
        ..Default::default()
    }
}

fn post(fx: &Fx, request: &PostOutboxRequest) -> PostOutboxResponse {
    handle_post_outbox(&fx.ctx, &fx.store, SESSION, request)
}

fn message_ok(fx: &Fx, text: &str) -> PostOutboxResponse {
    let token = token_for(fx, "post_message", &message_args(text));
    post(fx, &message_request(fx, text, Some(token)))
}

fn outbox_events(fx: &Fx) -> Vec<(String, serde_json::Value)> {
    fx.store
        .read_outbox_for_run(&fx.run, 0)
        .expect("events")
        .into_iter()
        .filter(|e| e.event_type == TYPE_OUTBOX_MESSAGE || e.event_type == TYPE_OUTBOX_CARD)
        .map(|e| {
            let event: serde_json::Value = serde_json::from_str(&e.payload).expect("json");
            assert_eq!(event["specVersion"], "1.0", "{event}");
            assert_eq!(event["type"], e.event_type, "{event}");
            assert_eq!(event["runId"]["urn"], fx.run.as_str(), "{event}");
            (e.event_type, event["data"].clone())
        })
        .collect()
}

fn code(resp: &PostOutboxResponse) -> i32 {
    resp.error.as_ref().map(|e| e.code).unwrap_or(0)
}

fn message(resp: &PostOutboxResponse) -> String {
    resp.error
        .as_ref()
        .map(|e| e.message.clone())
        .unwrap_or_default()
}

// ---- success ---------------------------------------------------------------

#[test]
fn a_message_is_recorded_as_an_event_with_its_text() {
    let fx = default_deny();
    let resp = message_ok(&fx, "Starting: 1 of 2");
    assert!(resp.error.is_none(), "{resp:?}");
    let events = outbox_events(&fx);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].0, TYPE_OUTBOX_MESSAGE);
    assert_eq!(events[0].1, json!({"text": "Starting: 1 of 2"}));
}

#[test]
fn a_progress_card_is_recorded_with_its_checked_data_and_card_id() {
    let fx = default_deny();
    let data = json!({"label": "Checking", "done": 1, "total": 2, "card_id": "c1"});
    let resp = post(&fx, &card_request(&fx, "vam.progress", data.clone()));
    assert!(resp.error.is_none(), "{resp:?}");
    let events = outbox_events(&fx);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].0, TYPE_OUTBOX_CARD);
    assert_eq!(events[0].1["jig"], "vam.progress");
    assert_eq!(events[0].1["data"], data);
    assert_eq!(events[0].1["data"]["done"], json!(1));
    assert_eq!(events[0].1["card_id"], "c1");
}

#[test]
fn two_cards_with_one_card_id_are_two_events_naming_it() {
    let fx = default_deny();
    for done in [1, 2] {
        let data = json!({"label": "Work", "done": done, "total": 3, "card_id": "work"});
        assert!(post(&fx, &card_request(&fx, "vam.progress", data))
            .error
            .is_none());
    }
    let events = outbox_events(&fx);
    assert_eq!(events.len(), 2);
    assert!(events.iter().all(|(_, p)| p["card_id"] == "work"));
    assert_eq!(events[1].1["data"]["done"], json!(2));
}

// ---- refusals emit nothing -------------------------------------------------

#[test]
fn bad_card_data_is_a_typed_error_and_emits_nothing() {
    let fx = default_deny();
    let resp = post(
        &fx,
        &card_request(
            &fx,
            "vam.progress",
            json!({"label": "Checking", "done": "one", "total": 2}),
        ),
    );
    assert_eq!(code(&resp), INVALID_ARGUMENT);
    let text = message(&resp);
    assert!(
        text.starts_with("invalid data for vam.progress: /done"),
        "{text}"
    );
    assert!(outbox_events(&fx).is_empty());
    // An extra field and a missing one are named too.
    let resp = post(
        &fx,
        &card_request(
            &fx,
            "vam.progress",
            json!({"label": "x", "total": 2, "extra": 1}),
        ),
    );
    assert!(message(&resp).starts_with("invalid data for vam.progress"));
    assert!(outbox_events(&fx).is_empty());
}

#[test]
fn only_built_in_show_jigs_can_be_shown() {
    let fx = default_deny();
    for jig in ["vam.question", "vam.approve", "nope.nothing"] {
        let resp = post(&fx, &card_request(&fx, jig, json!({"label": "x"})));
        assert_eq!(code(&resp), INVALID_ARGUMENT, "{jig}");
        assert!(
            message(&resp).contains("vam.progress"),
            "{}",
            message(&resp)
        );
    }
    assert!(outbox_events(&fx).is_empty());
}

#[test]
fn card_data_must_be_one_json_object() {
    let fx = default_deny();
    let token = token_for(&fx, "show", &card_args("vam.progress", &json!({})).unwrap());
    for bad in ["[1,2]", "not json", "", "3"] {
        let resp = post(
            &fx,
            &PostOutboxRequest {
                lease: Some(fx.lease()),
                kind: OutboxKind::Card as i32,
                jig: "vam.progress".into(),
                data_json: bad.into(),
                capability_token: Some(token.clone()),
                ..Default::default()
            },
        );
        assert_eq!(code(&resp), INVALID_ARGUMENT, "{bad:?}");
    }
    assert!(outbox_events(&fx).is_empty());
}

#[test]
fn caps_on_text_and_card_data() {
    let fx = default_deny();
    let ok = "a".repeat(MAX_TEXT_BYTES);
    assert!(message_ok(&fx, &ok).error.is_none());
    let long = "a".repeat(MAX_TEXT_BYTES + 1);
    let resp = message_ok(&fx, &long);
    assert_eq!(code(&resp), INVALID_ARGUMENT);
    assert!(message(&resp).contains("4096"));
    assert_eq!(code(&message_ok(&fx, "   ")), INVALID_ARGUMENT);
    let big = json!({"label": "x".repeat(MAX_CARD_DATA_BYTES), "done": 1, "total": 2});
    let resp = post(&fx, &card_request(&fx, "vam.progress", big));
    assert_eq!(code(&resp), INVALID_ARGUMENT);
    assert!(message(&resp).contains("16384"), "{}", message(&resp));
    assert_eq!(outbox_events(&fx).len(), 1, "only the message at the cap");
}

// ---- authorization ---------------------------------------------------------

#[test]
fn a_guest_without_an_authorized_intent_is_refused() {
    let fx = default_deny();
    // No token at all.
    let resp = post(&fx, &message_request(&fx, "hi", None));
    assert_eq!(code(&resp), PERMISSION_DENIED);
    // A token minted for other arguments.
    let token = token_for(&fx, "post_message", &message_args("authorized text"));
    let resp = post(&fx, &message_request(&fx, "different text", Some(token)));
    assert_eq!(code(&resp), PERMISSION_DENIED);
    // A token minted for another tool.
    let other = card_args(
        "vam.progress",
        &json!({"label": "x", "done": 1, "total": 2}),
    )
    .unwrap();
    let token = token_for(&fx, "show", &other);
    let resp = post(&fx, &message_request(&fx, "hi", Some(token)));
    assert_eq!(code(&resp), PERMISSION_DENIED);
    // A malformed token.
    let junk = vam_spec::v1::SignedEnvelope {
        domain: "x".into(),
        claims: b"{}".to_vec(),
        ..Default::default()
    };
    assert_eq!(
        code(&post(&fx, &message_request(&fx, "hi", Some(junk)))),
        PERMISSION_DENIED
    );
    assert!(outbox_events(&fx).is_empty());
}

#[test]
fn a_token_works_once() {
    let fx = default_deny();
    let token = token_for(&fx, "post_message", &message_args("once"));
    assert!(
        post(&fx, &message_request(&fx, "once", Some(token.clone())))
            .error
            .is_none()
    );
    assert_eq!(
        code(&post(&fx, &message_request(&fx, "once", Some(token)))),
        PERMISSION_DENIED
    );
    assert_eq!(outbox_events(&fx).len(), 1);
}

#[test]
fn card_data_changed_after_the_intent_is_refused() {
    let fx = default_deny();
    let mut req = card_request(
        &fx,
        "vam.progress",
        json!({"label": "x", "done": 1, "total": 2}),
    );
    req.data_json = json!({"label": "x", "done": 2, "total": 2}).to_string();
    assert_eq!(code(&post(&fx, &req)), PERMISSION_DENIED);
    assert!(outbox_events(&fx).is_empty());
}

#[test]
fn a_lease_of_another_run_is_refused() {
    let fx = default_deny();
    let token = token_for(&fx, "post_message", &message_args("hi"));
    let mut req = message_request(&fx, "hi", Some(token));
    req.lease = Some(lease_for(
        "urn:vam:run:local.vam.dev/acme/other",
        "urn:vam:lease:local.vam.dev/acme/outbox",
    ));
    assert_eq!(code(&post(&fx, &req)), 7);
    let mut none = message_request(&fx, "hi", None);
    none.lease = None;
    assert_eq!(code(&post(&fx, &none)), 3);
    assert!(outbox_events(&fx).is_empty());
}

#[test]
fn show_needs_the_run_to_have_human_jig_on() {
    let off = fixture(Perms::Rules(ToolDefault::Deny, vec![]), false);
    let resp = post(
        &off,
        &card_request(
            &off,
            "vam.progress",
            json!({"label": "x", "done": 1, "total": 2}),
        ),
    );
    assert_eq!(code(&resp), PERMISSION_DENIED);
    assert!(message(&resp).contains("human.jig"), "{}", message(&resp));
    assert!(outbox_events(&off).is_empty());
    // post_message does not need it.
    assert!(message_ok(&off, "still fine").error.is_none());
}

/// TU-R333: a switch that can't be read is VAM's fault, not a refusal.
#[test]
fn show_with_an_unreadable_run_spec_is_a_fault() {
    let fx = fixture(Perms::Rules(ToolDefault::Deny, vec![]), true);
    let request = card_request(
        &fx,
        "vam.progress",
        json!({"label": "x", "done": 1, "total": 2}),
    );
    fx.store
        .connection
        .lock()
        .unwrap()
        .execute_batch("UPDATE runs SET spec_json = '{'")
        .unwrap();
    let resp = post(&fx, &request);
    assert_eq!(code(&resp), 13, "{}", message(&resp));
    assert!(outbox_events(&fx).is_empty());
}

// ---- rate ------------------------------------------------------------------

#[test]
fn the_sixty_first_post_in_a_minute_is_rate_limited_and_the_window_slides() {
    let run = "urn:vam:run:rate-test-a";
    let start = Instant::now();
    for i in 0..MAX_POSTS_PER_MINUTE {
        assert!(
            admit_at(run, start + Duration::from_millis(i as u64)),
            "{i}"
        );
    }
    assert!(!admit_at(run, start + Duration::from_secs(30)));
    // Another run is not affected.
    assert!(admit_at(
        "urn:vam:run:rate-test-b",
        start + Duration::from_secs(30)
    ));
    // After the minute, room again.
    assert!(admit_at(run, start + Duration::from_secs(61)));
}

#[test]
fn a_rate_limited_post_says_so_and_emits_nothing_more() {
    let fx = default_deny();
    let t0 = Instant::now();
    // Fill the run's window directly, then post once more.
    for _ in 0..MAX_POSTS_PER_MINUTE {
        assert!(admit_at(&fx.run, t0));
    }
    let token = token_for(&fx, "post_message", &message_args("one too many"));
    let resp = post_outbox_at(
        &fx.ctx,
        &fx.store,
        SESSION,
        &message_request(&fx, "one too many", Some(token)),
        t0,
    );
    assert_eq!(code(&resp), RESOURCE_EXHAUSTED);
    assert!(
        message(&resp).starts_with("rate limited"),
        "{}",
        message(&resp)
    );
    assert!(outbox_events(&fx).is_empty());
}

// ---- the overlay and policy.decided ---------------------------------------

fn decisions(fx: &Fx, tool: &str) -> Vec<String> {
    fx.store
        .read_outbox_for_run(&fx.run, 0)
        .unwrap()
        .into_iter()
        .filter(|e| e.event_type.ends_with("policy.decided"))
        .filter_map(|e| serde_json::from_str::<serde_json::Value>(&e.payload).ok())
        .filter(|p| p["tool_name"] == tool)
        .map(|p| p["disposition"].as_str().unwrap_or_default().to_string())
        .collect()
}

#[test]
fn an_agent_with_default_deny_keeps_both_tools_and_every_call_is_decided() {
    let fx = default_deny();
    let advertised = fx.ctx.advertised_tool_names(&fx.store);
    assert!(
        advertised.contains(&"post_message".to_string()),
        "{advertised:?}"
    );
    assert!(advertised.contains(&"show".to_string()), "{advertised:?}");
    // Other tools stay denied by the default.
    assert!(!advertised.contains(&"run".to_string()));
    assert!(!advertised.contains(&"write_file".to_string()));
    assert!(message_ok(&fx, "hi").error.is_none());
    assert_eq!(decisions(&fx, "post_message"), ["ALLOW"]);
    let denied = intent(&fx, "run", &message_args("x"));
    assert_eq!(denied.disposition, Disposition::Denied as i32);
}

#[test]
fn an_explicit_deny_removes_the_tool_and_is_still_decided() {
    let fx = fixture(
        Perms::Rules(
            ToolDefault::Deny,
            vec![("builtin:post_message", PermissionDecision::Deny)],
        ),
        true,
    );
    let advertised = fx.ctx.advertised_tool_names(&fx.store);
    assert!(
        !advertised.contains(&"post_message".to_string()),
        "{advertised:?}"
    );
    assert!(advertised.contains(&"show".to_string()), "{advertised:?}");
    let resp = intent(&fx, "post_message", &message_args("hi"));
    assert_eq!(resp.disposition, Disposition::Denied as i32);
    assert_eq!(decisions(&fx, "post_message"), ["DENY"]);
    // Denied at the intent, so no token exists to post with.
    assert_eq!(
        code(&post(&fx, &message_request(&fx, "hi", None))),
        PERMISSION_DENIED
    );
    assert!(outbox_events(&fx).is_empty());
}

#[test]
fn an_explicit_deny_of_show_removes_show_only() {
    let fx = fixture(
        Perms::Rules(
            ToolDefault::Allow,
            vec![("builtin:show", PermissionDecision::Deny)],
        ),
        true,
    );
    let advertised = fx.ctx.advertised_tool_names(&fx.store);
    assert!(advertised.contains(&"post_message".to_string()));
    assert!(!advertised.contains(&"show".to_string()));
}

#[test]
fn a_wildcard_default_deny_rule_does_not_remove_the_tools() {
    // `tools:*` is the default, not a rule that names the tool.
    let fx = fixture(
        Perms::Rules(
            ToolDefault::Allow,
            vec![("tools:*", PermissionDecision::Deny)],
        ),
        true,
    );
    let advertised = fx.ctx.advertised_tool_names(&fx.store);
    assert!(
        advertised.contains(&"post_message".to_string()),
        "{advertised:?}"
    );
    assert!(advertised.contains(&"show".to_string()), "{advertised:?}");
}

#[test]
fn an_explicit_ask_rule_still_asks() {
    let fx = fixture(
        Perms::Rules(
            ToolDefault::Deny,
            vec![("builtin:post_message", PermissionDecision::Ask)],
        ),
        true,
    );
    let resp = intent(&fx, "post_message", &message_args("hi"));
    assert_eq!(
        resp.disposition,
        Disposition::Suspended as i32,
        "{:?}",
        resp.error
    );
    assert_eq!(decisions(&fx, "post_message"), ["SUSPEND"]);
}

#[test]
fn legacy_agents_get_the_overlay() {
    let fx = fixture(Perms::Legacy, true);
    let cedar = crate::security::resolve_session_policy(&fx.store, SESSION, Some(AGENT))
        .unwrap()
        .cedar;
    assert!(cedar.contains("Tool::\"post_message\"") && cedar.contains("Tool::\"show\""));
    assert!(message_ok(&fx, "hi").error.is_none());
    assert_eq!(decisions(&fx, "post_message"), ["ALLOW"]);
}

#[test]
fn the_overlay_is_in_the_permissions_policy_and_a_forbid_beats_it() {
    let fx = default_deny();
    let cedar = crate::security::resolve_session_policy(&fx.store, SESSION, Some(AGENT))
        .unwrap()
        .cedar;
    assert!(cedar.contains(crate::security::OUTBOX_OVERLAY.trim()));
    // The platform forbid on an org deny is not touched by the overlay.
    assert!(cedar.contains("resource.org_rule == \"deny\""));
}

#[test]
fn the_catalog_entries_are_builtins_with_the_shared_digest() {
    let entries = catalog_entries();
    let names: Vec<_> = entries.iter().map(|e| e.tool_name.as_str()).collect();
    assert_eq!(
        names,
        ["post_message", "show", "ask_user", "propose_change"]
    );
    for e in &entries {
        assert_eq!(e.command, "builtin");
        assert_eq!(e.digest, vam_spec::outbox::tool_digest(&e.tool_name));
    }
    // A skill tool of the same name fails closed in the merge.
    let clash = ToolCatalogEntry {
        tool_name: "show".into(),
        command: "bun".into(),
        entrypoint: "show".into(),
        digest: String::new(),
        side_effect: 1,
        skill_name: "demo".into(),
        approval_required: false,
        brings_outside_words: false,
    };
    let mut builtins = builtin_tool_catalog();
    builtins.extend(entries);
    assert!(crate::session::merge_tool_catalog(builtins, vec![clash], vec![]).is_err());
}

// ---- ask_user (AR-3.10) ----------------------------------------------------

fn ask_args(jig: &str, data: serde_json::Value) -> prost_types::Struct {
    vam_spec::outbox::card_args(jig, &data).expect("object data")
}

pub(crate) fn rid_of(resp: &ToolIntentResponse) -> String {
    resp.approval_request_id.clone().expect("approval id").urn
}

/// What the guest's suspend does after the intent: record the outcome and
/// publish the approval.
pub(crate) fn publish_question(fx: &Fx, request_id: &str) {
    use vam_spec::v1::{ArtifactRef, Digest, TaskOutcome, TaskOutcomeState};
    let key = AttemptKey {
        run_id: fx.run.clone(),
        step_id: "step-1".to_string(),
        attempt_id: "urn:vam:attempt:local.vam.dev/acme/outbox".to_string(),
    };
    let artifact = ArtifactRef {
        artifact_id: Some(rid("urn:vam:artifact:local.vam.dev/acme/ask-checkpoint")),
        digest: Some(Digest {
            algorithm: 1,
            hex_hash: "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
                .to_string(),
        }),
        media_type: "application/octet-stream".to_string(),
        size_bytes: 1,
        uri: "memory://checkpoint".to_string(),
    };
    fx.store
        .record_outcome(&TaskOutcome {
            lease: Some(fx.lease()),
            state: TaskOutcomeState::Suspended as i32,
            output: None,
            output_artifacts: Vec::new(),
            continuation: Some(artifact.clone()),
            evidence: None,
            observed_usage: None,
            error: None,
        })
        .expect("outcome");
    fx.store
        .create_approval(&key, &rid(request_id), &artifact, 1)
        .expect("publish");
    fx.store
        .update_run_state(&fx.run, "PAUSED")
        .expect("paused");
}

fn decide(
    fx: &Fx,
    request_id: &str,
    decision: &str,
    reason: Option<&str>,
    amended: Option<&str>,
    response: Option<&str>,
    caller: &str,
) -> Result<crate::error::ApprovalRecord, crate::error::OrchestratorError> {
    fx.store.decide_approval(
        &rid(request_id),
        &rid("urn:vam:token:local.vam.dev/acme/ask"),
        decision,
        "User::\"local\"",
        caller,
        reason,
        amended,
        None,
        response,
    )
}

fn ask_fx(jig: bool) -> Fx {
    fixture(Perms::Legacy, jig)
}

#[test]
fn ask_user_with_bad_data_is_a_typed_error_and_creates_no_approval() {
    let fx = ask_fx(false);
    for data in [
        json!({}),
        json!({"question": ""}),
        json!({"question": "q", "choices": []}),
        json!({"question": "q", "extra": 1}),
    ] {
        let resp = intent(&fx, "ask_user", &ask_args("vam.question", data));
        assert_eq!(resp.disposition, Disposition::Denied as i32, "{resp:?}");
        let msg = resp.error.expect("error").message;
        assert!(msg.starts_with("invalid data for vam.question"), "{msg}");
        assert!(msg.contains("ask_user again"), "{msg}");
    }
    assert!(fx.store.pending_approval_kind(&fx.run).is_none());
    // Not an object, and too big.
    let big = json!({"question": "x".repeat(20_000)});
    let resp = intent(&fx, "ask_user", &ask_args("vam.question", big));
    assert_eq!(resp.disposition, Disposition::Denied as i32);
    assert!(fx.store.get_approval("none").is_err());
}

#[test]
fn ask_user_parks_a_question_approval_that_waits_for_input() {
    let fx = ask_fx(false);
    let data = json!({"question": "Which name should I use?", "choices": ["Ada", "Grace"]});
    let resp = intent(&fx, "ask_user", &ask_args("vam.question", data.clone()));
    assert_eq!(resp.disposition, Disposition::Suspended as i32, "{resp:?}");
    let id = rid_of(&resp);
    publish_question(&fx, &id);
    let stored = fx.store.get_approval(&id).unwrap();
    assert_eq!(stored.kind, crate::hitl::APPROVAL_KIND_QUESTION);
    assert_eq!(stored.tool_name, "ask_user");
    assert_eq!(stored.approval_message, "Which name should I use?");
    let requested: serde_json::Value = serde_json::from_str(&stored.requested_args_json).unwrap();
    assert_eq!(requested, json!({"jig": "vam.question", "data": data}));
    let schema: serde_json::Value = serde_json::from_str(&stored.amendable_schema_json).unwrap();
    assert_eq!(schema["required"], json!(["answer"]));
    assert!(!stored.always_offered);
    assert_eq!(
        fx.store.pending_approval_kind(&fx.run).as_deref(),
        Some("question")
    );
}

#[test]
fn a_question_with_nobody_there_still_opens() {
    // AA-R513: a schedule's question is not refused; it waits and expires as any other.
    let fx = ask_fx(false);
    fx.store
        .connection
        .lock()
        .unwrap()
        .execute(
            "UPDATE runs SET source = 'broker:vam.schedule' WHERE run_id = ?1",
            [&fx.run],
        )
        .unwrap();
    assert_eq!(
        fx.store.run_source(&fx.run).unwrap().as_deref(),
        Some("broker:vam.schedule")
    );
    let data = json!({"question": "Delete the folder?"});
    let resp = intent(&fx, "ask_user", &ask_args("vam.question", data));
    assert_eq!(resp.disposition, Disposition::Suspended as i32, "{resp:?}");
}

#[test]
fn other_ask_jigs_need_human_jig_but_question_never_does() {
    let off = ask_fx(false);
    let approve = json!({"tool": "run", "args_summary": "ls"});
    let resp = intent(&off, "ask_user", &ask_args("vam.approve", approve.clone()));
    assert_eq!(resp.disposition, Disposition::Denied as i32);
    assert!(resp.error.unwrap().message.contains("human.jig"));
    let ok = intent(
        &off,
        "ask_user",
        &ask_args("vam.question", json!({"question": "q"})),
    );
    assert_eq!(ok.disposition, Disposition::Suspended as i32);
    let on = ask_fx(true);
    let resp = intent(&on, "ask_user", &ask_args("vam.approve", approve));
    assert_eq!(resp.disposition, Disposition::Suspended as i32, "{resp:?}");
    // Not an Ask jig at all.
    let resp = intent(
        &on,
        "ask_user",
        &ask_args("vam.progress", json!({"label": "x", "done": 0, "total": 1})),
    );
    assert_eq!(resp.disposition, Disposition::Denied as i32);
}

fn parked_question(choices: bool) -> (Fx, String) {
    let fx = ask_fx(false);
    let data = if choices {
        json!({"question": "Pick", "choices": ["blue", "red"]})
    } else {
        json!({"question": "Name?"})
    };
    let resp = intent(&fx, "ask_user", &ask_args("vam.question", data));
    let id = rid_of(&resp);
    publish_question(&fx, &id);
    (fx, id)
}

#[test]
fn an_answer_off_the_choices_or_off_the_schema_is_refused_and_the_question_stays_pending() {
    let (fx, id) = parked_question(true);
    for bad in [
        r#"{"answer":"green"}"#,
        r#"{"answer":42}"#,
        r#"{}"#,
        r#"{"answer":"blue","extra":1}"#,
        r#"[1]"#,
        "not json",
    ] {
        let err =
            decide(&fx, &id, "SUBMITTED", None, None, Some(bad), LOCAL_USER_ID).expect_err(bad);
        assert!(
            matches!(err, crate::error::OrchestratorError::InvalidContract(_)),
            "{bad}: {err:?}"
        );
    }
    let stored = fx.store.get_approval(&id).unwrap();
    assert!(stored.decision.is_none(), "still pending");
    assert_eq!(fx.store.get_run_state(&fx.run).unwrap(), "PAUSED");
    // A valid one lands.
    let record = decide(
        &fx,
        &id,
        "SUBMITTED",
        None,
        None,
        Some(r#"{"answer":"red"}"#),
        LOCAL_USER_ID,
    )
    .expect("valid answer");
    assert_eq!(record.tool_name, "ask_user");
    let stored = fx.store.get_approval(&id).unwrap();
    assert_eq!(stored.decision.as_deref(), Some("SUBMITTED"));
    assert_eq!(
        stored.amended_args_json.as_deref(),
        Some(r#"{"answer":"red"}"#)
    );
}

#[test]
fn an_answer_over_16_kib_is_refused_before_it_is_checked_or_stored() {
    let (fx, id) = parked_question(false);
    let huge = format!(
        r#"{{"answer":"{}"}}"#,
        "x".repeat(vam_spec::outbox::MAX_ANSWER_BYTES)
    );
    assert!(huge.len() > vam_spec::outbox::MAX_ANSWER_BYTES);
    let err = decide(
        &fx,
        &id,
        "SUBMITTED",
        None,
        None,
        Some(&huge),
        LOCAL_USER_ID,
    )
    .unwrap_err();
    let text = err.to_string();
    assert!(text.contains("the limit is 16384"), "{text}");
    let stored = fx.store.get_approval(&id).unwrap();
    assert!(stored.decision.is_none());
    assert!(stored.amended_args_json.is_none(), "nothing was stored");
    assert!(fx.store.pending_approval_kind(&fx.run).is_some());
    // Just under the cap passes the size check (answer itself is still valid: <= 4000 chars is
    // the schema's own limit, so a 4000 character answer is accepted).
    let ok = format!(r#"{{"answer":"{}"}}"#, "y".repeat(4000));
    decide(&fx, &id, "SUBMITTED", None, None, Some(&ok), LOCAL_USER_ID).expect("4000 chars");
}

#[test]
fn only_the_runs_owner_answers() {
    let (fx, id) = parked_question(false);
    let err = decide(
        &fx,
        &id,
        "SUBMITTED",
        None,
        None,
        Some(r#"{"answer":"Ada"}"#),
        "someone-else",
    )
    .unwrap_err();
    assert!(
        !matches!(err, crate::error::OrchestratorError::InvalidContract(_)),
        "{err:?}"
    );
    assert!(fx.store.get_approval(&id).unwrap().decision.is_none());
}

#[test]
fn declining_answers_the_user_declined_to_answer() {
    let (fx, id) = parked_question(false);
    decide(&fx, &id, "REJECTED", None, None, None, LOCAL_USER_ID).expect("decline");
    let stored = fx.store.get_approval(&id).unwrap();
    assert_eq!(stored.decision.as_deref(), Some("REJECTED"));
    assert_eq!(
        stored.rejection_reason.as_deref(),
        Some("the user declined to answer")
    );
    assert!(!fx
        .store
        .has_hitl_grant(SESSION, "ask_user", &stored.args_digest));
}

/// The inputs the resume after this decision starts the task with.
fn resume_inputs(fx: &Fx, record: &crate::error::ApprovalRecord) -> serde_json::Value {
    let stored = fx.store.get_approval(&record.request_id).expect("row");
    let inputs = crate::api::resume_inputs_for(&fx.store, &stored, record).expect("inputs");
    vam_spec::harness::struct_to_json(&inputs)
}

const SKIP_NOTE: &str = "The person skipped this question and gave no answer. Do not ask it \
again. Carry on with the parts that do not need it. If a step can't be undone or needed their OK, \
do not do it. For a small detail, use a sensible default. In your final answer, say what you left \
out or assumed.";

#[test]
fn a_skip_resumes_like_an_answer() {
    for (jig, data) in [
        ("vam.question", json!({"question": "Name?"})),
        ("vam.approve", json!({"tool": "run", "args_summary": "ls"})),
    ] {
        let fx = ask_fx(true);
        let resp = intent(&fx, "ask_user", &ask_args(jig, data));
        let id = rid_of(&resp);
        publish_question(&fx, &id);
        let record = decide(&fx, &id, "REJECTED", None, None, None, LOCAL_USER_ID).expect("skip");
        let inputs = resume_inputs(&fx, &record);
        assert_eq!(
            inputs["hitl_answer"],
            json!({"skipped": true, "note": SKIP_NOTE}),
            "{jig}"
        );
        assert_eq!(inputs["approved_tool"], "ask_user", "{jig}");
        assert!(
            !inputs.to_string().contains("denied your tool request"),
            "{jig}: {inputs}"
        );
    }
}

#[test]
fn every_client_skips_the_same_way() {
    // What the app and an older app, `vam run answer --decline` and the SDK send as the reason.
    let mut told: Vec<serde_json::Value> = Vec::new();
    for reason in [
        Some("Denied by user"),
        Some("declined by user"),
        Some("rejected by the App"),
        None,
    ] {
        let (fx, id) = parked_question(false);
        let record = decide(&fx, &id, "REJECTED", reason, None, None, LOCAL_USER_ID).expect("skip");
        let stored = fx.store.get_approval(&id).unwrap();
        assert_eq!(stored.decision.as_deref(), Some("REJECTED"));
        let inputs = resume_inputs(&fx, &record);
        for text in reason.into_iter().chain(["the user declined to answer"]) {
            assert!(!inputs.to_string().contains(text), "{text}: {inputs}");
        }
        told.push(inputs["hitl_answer"].clone());
    }
    assert!(told.iter().all(|t| t == &told[0] && t["skipped"] == true));
}

#[test]
fn only_a_press_is_a_skip() {
    // Nobody answered in time: the question expires and the run fails.
    let (fx, id) = parked_question(false);
    fx.store
        .connection
        .lock()
        .expect("connection")
        .execute("UPDATE approvals SET expires_at = 1", [])
        .expect("past the deadline");
    assert_eq!(fx.store.expire_stale_approvals().expect("sweep").len(), 1);
    let stored = fx.store.get_approval(&id).unwrap();
    assert_eq!(stored.decision.as_deref(), Some("EXPIRED"));
    assert_eq!(fx.store.get_run_state(&fx.run).unwrap(), "FAILED");
    decide(&fx, &id, "REJECTED", None, None, None, LOCAL_USER_ID).expect_err("too late");
    assert!(!crate::question_skips::any_skipped(&fx.store, &fx.run));
    assert_no_resume(&fx, &id);

    // The person stopped the run.
    let (fx, id) = parked_question(false);
    let stop = fx
        .store
        .reject_pending_for_stop(&fx.run, LOCAL_USER_ID, "User::\"local\"", "app")
        .expect("stop");
    assert_eq!(stop.stopped[0].decision, "CANCELLED");
    decide(&fx, &id, "REJECTED", None, None, None, LOCAL_USER_ID).expect_err("stopped");
    let stored = fx.store.get_approval(&id).unwrap();
    assert_eq!(stored.decision.as_deref(), Some("CANCELLED"));
    assert!(!crate::question_skips::any_skipped(&fx.store, &fx.run));
    assert!(fx.store.has_stop_rejection(&fx.run));
    assert_no_resume(&fx, &id);
}

/// Neither an expiry nor a stop gives the task anything to resume with.
fn assert_no_resume(fx: &Fx, id: &str) {
    let stored = fx.store.get_approval(id).expect("row");
    let record = crate::api::resume_decisions::record_of(&stored);
    crate::api::resume_inputs_for(&fx.store, &stored, &record).expect_err("no resume");
}

#[test]
fn a_skip_needs_nothing_new_in_the_guest() {
    let (fx, id) = parked_question(false);
    let record = decide(&fx, &id, "REJECTED", None, None, None, LOCAL_USER_ID).expect("skip");
    let inputs = resume_inputs(&fx, &record);
    assert_eq!(inputs["hitl_resume"], true);
    assert!(inputs["hitl_answer"].is_object());
    let keys: Vec<&String> = inputs.as_object().expect("object").keys().collect();
    assert!(
        keys.iter().all(|k| !k.starts_with("hitl_denied")
            && !k.starts_with("denied_")
            && *k != "denial_reason"),
        "{keys:?}"
    );
}

#[test]
fn a_skipped_question_asked_again_is_refused_before_a_card_opens() {
    let (fx, id) = parked_question(false);
    decide(&fx, &id, "REJECTED", None, None, None, LOCAL_USER_ID).expect("skip");
    let again = ask_args("vam.question", json!({"question": "  NAME?  "}));
    let resp = intent(&fx, "ask_user", &again);
    assert_eq!(resp.disposition, Disposition::Denied as i32, "{resp:?}");
    assert_eq!(
        resp.error.expect("error").message,
        "question_skipped: The person skipped this. Do not ask again in this run; carry on without it."
    );
    assert!(fx.store.pending_approval_kind(&fx.run).is_none());
}

#[test]
fn a_question_takes_no_grant_no_remember_no_amend_and_a_second_ask_asks_again() {
    let (fx, id) = parked_question(false);
    let digest = fx.store.get_approval(&id).unwrap().args_digest;
    // Approving or amending a question is refused; the question stays open.
    for decision in ["APPROVED", "AMENDED"] {
        let err = decide(
            &fx,
            &id,
            decision,
            None,
            Some(r#"{"jig":"vam.question","data":{"question":"other"}}"#),
            None,
            LOCAL_USER_ID,
        )
        .unwrap_err();
        assert!(
            matches!(err, crate::error::OrchestratorError::InvalidContract(_)),
            "{err:?}"
        );
    }
    assert!(fx.store.get_approval(&id).unwrap().decision.is_none());
    // Always allow / always deny (remember) are refused by the planner.
    let pending = fx.store.get_approval_for_owner(&id, LOCAL_USER_ID).unwrap();
    for rule in [
        vam_security::ScopeRule::Allow,
        vam_security::ScopeRule::Deny,
    ] {
        assert!(fx
            .store
            .plan_remember(&pending, LOCAL_USER_ID, rule)
            .is_err());
    }
    decide(
        &fx,
        &id,
        "SUBMITTED",
        None,
        None,
        Some(r#"{"answer":"Ada"}"#),
        LOCAL_USER_ID,
    )
    .expect("answer");
    // The answer stored no grant, in any session of the run.
    assert!(!fx.store.has_hitl_grant(SESSION, "ask_user", &digest));
    let grants: i64 = fx
        .store
        .connection
        .lock()
        .unwrap()
        .query_row("SELECT COUNT(*) FROM hitl_grants", [], |r| r.get(0))
        .unwrap();
    assert_eq!(grants, 0);
    // The same question, asked again in the same run (a new attempt after the
    // resume), asks again with a new approval.
    fx.store
        .connection
        .lock()
        .unwrap()
        .execute("UPDATE attempts SET state = 'RUNNING'", [])
        .unwrap();
    let again = intent(
        &fx,
        "ask_user",
        &ask_args("vam.question", json!({"question": "Name?"})),
    );
    assert_eq!(
        again.disposition,
        Disposition::Suspended as i32,
        "{again:?}"
    );
    assert_ne!(rid_of(&again), id);
}

#[test]
fn the_receipt_lists_the_answer_as_a_human_decision_of_kind_question() {
    let (fx, id) = parked_question(false);
    decide(
        &fx,
        &id,
        "SUBMITTED",
        None,
        None,
        Some(r#"{"answer":"Ada"}"#),
        LOCAL_USER_ID,
    )
    .expect("answer");
    let rows = fx.store.approval_provenance(&fx.run).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].kind, "question");
    assert_eq!(rows[0].decision.as_deref(), Some("SUBMITTED"));
    assert_eq!(rows[0].decided_by_user_id.as_deref(), Some(LOCAL_USER_ID));
    let asked = rows[0].requested_args_json.as_deref().unwrap();
    assert!(asked.contains("Name?"));
}

// ---- tool cards (CN-3.4) ----------------------------------------------------------------------

mod tool_cards {
    use super::*;
    use crate::skill_cards::tests_support::seeded;

    fn events(store: &SqliteWorkflowStore, run: &str, kind: &str) -> Vec<serde_json::Value> {
        store
            .read_outbox_for_run(run, 0)
            .unwrap()
            .into_iter()
            .filter(|e| e.event_type == kind)
            .map(|e| serde_json::from_str(&e.payload).unwrap())
            .collect()
    }

    const FIT: &str = r#"{"messages":[{"from":"a","subject":"Plan"}]}"#;

    #[test]
    fn a_fitting_result_emits_one_card_with_the_checked_ir() {
        let (session, _dir) = seeded("tc-fit", true);
        let store = SqliteWorkflowStore::in_memory().unwrap();
        let run = fresh_run();
        attach_show_card(&store, &session, &run, "mail_list", "c1", FIT);
        let cards = events(&store, &run, TYPE_OUTBOX_CARD);
        assert_eq!(cards.len(), 1);
        let d = &cards[0]["data"];
        assert_eq!(d["jig"], "mail.mail_list");
        assert_eq!(d["tool"], "mail_list");
        assert_eq!(d["callId"], "c1");
        assert_eq!(d["source"], "tool");
        assert_eq!(d["data"]["messages"][0]["subject"], "Plan");
        assert_eq!(d["ir"]["jig"], "mail.mail_list");
        // The same call again adds nothing; another call adds a card.
        attach_show_card(&store, &session, &run, "mail_list", "c1", FIT);
        attach_show_card(&store, &session, &run, "mail_list", "c2", FIT);
        assert_eq!(events(&store, &run, TYPE_OUTBOX_CARD).len(), 2);
    }

    #[test]
    fn a_misfit_or_oversize_result_emits_card_skipped_only() {
        let (session, _dir) = seeded("tc-misfit", true);
        let store = SqliteWorkflowStore::in_memory().unwrap();
        let run = fresh_run();
        attach_show_card(
            &store,
            &session,
            &run,
            "mail_list",
            "c1",
            r#"{"messages":[{"from":5}]}"#,
        );
        let big = format!(r#"{{"messages":[{{"subject":"{}"}}]}}"#, "x".repeat(20_000));
        attach_show_card(&store, &session, &run, "mail_list", "c2", &big);
        attach_show_card(&store, &session, &run, "mail_list", "c3", "not json");
        assert!(events(&store, &run, TYPE_OUTBOX_CARD).is_empty());
        let skipped = events(&store, &run, TYPE_CARD_SKIPPED);
        let reasons: Vec<_> = skipped
            .iter()
            .map(|e| e["data"]["reason"].as_str().unwrap())
            .collect();
        assert_eq!(
            reasons,
            [
                "result_does_not_fit",
                "result_too_large",
                "result_not_an_object"
            ]
        );
        assert_eq!(skipped[0]["data"]["tool"], "mail_list");
        assert!(skipped[0]["data"].get("data").is_none());
    }

    #[test]
    fn an_oversize_list_result_is_a_trimmed_card_and_the_count_is_recorded() {
        let (session, _dir) = seeded("tc-trim", true);
        let store = SqliteWorkflowStore::in_memory().unwrap();
        let run = fresh_run();
        let rows: Vec<serde_json::Value> = (1..=60)
            .map(|i| serde_json::json!({ "from": format!("s{i}@e2e.example"), "subject": format!("Message {i} {}", "x".repeat(400)) }))
            .collect();
        let big = serde_json::json!({ "messages": rows }).to_string();
        assert!(big.len() > vam_spec::outbox::MAX_CARD_DATA_BYTES);
        attach_show_card(&store, &session, &run, "mail_list", "c1", &big);
        assert!(events(&store, &run, TYPE_CARD_SKIPPED).is_empty());
        let cards = events(&store, &run, TYPE_OUTBOX_CARD);
        assert_eq!(cards.len(), 1);
        let d = &cards[0]["data"];
        let kept = d["trimmed"]["kept"].as_u64().unwrap() as usize;
        assert_eq!(d["trimmed"]["total"], 60);
        assert_eq!(d["trimmed"]["path"], "/messages");
        assert_eq!(d["data"]["messages"].as_array().unwrap().len(), kept);
        assert_eq!(
            d["ir"]["nodes"]["more"]["props"]["text"],
            format!("and {} more", 60 - kept)
        );
        assert!(d["data"].to_string().len() <= vam_spec::outbox::MAX_CARD_DATA_BYTES);
    }

    #[test]
    fn whitespace_in_the_tool_output_does_not_count_toward_the_card_limit() {
        let (session, _dir) = seeded("tc-padded", true);
        let store = SqliteWorkflowStore::in_memory().unwrap();
        let run = fresh_run();
        let padded = format!(
            "{}{{\"messages\":[{{\"from\":\"a\",\"subject\":\"One\"}},{{\"from\":\"b\",\"subject\":\"Two\"}}]}}{}",
            " ".repeat(9_000),
            "\n".repeat(9_000)
        );
        assert!(padded.len() > vam_spec::outbox::MAX_CARD_DATA_BYTES);
        attach_show_card(&store, &session, &run, "mail_list", "c1", &padded);
        let cards = events(&store, &run, TYPE_OUTBOX_CARD);
        assert_eq!(cards.len(), 1);
        assert_eq!(
            cards[0]["data"]["data"]["messages"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        assert!(cards[0]["data"].get("trimmed").is_none());
    }

    #[test]
    fn a_cut_that_breaks_the_cards_schema_is_skipped() {
        // The tool's output schema wants at least 60 messages; any cut keeps fewer.
        let session = "tc-min-items".to_string();
        let schema = serde_json::json!({
            "type": "object", "required": ["messages"],
            "properties": { "messages": { "type": "array", "minItems": 60,
                "items": { "type": "object", "properties": { "subject": { "type": "string" } } } } }
        });
        let ir = serde_json::json!({
            "version": 1, "catalog": "vam/1", "root": "root", "state": {},
            "nodes": {
                "root": { "type": "List", "props": { "items": { "$data": "/messages" } }, "children": ["t"] },
                "t": { "type": "Text", "props": { "text": { "$item": "/subject" } } }
            },
            "inputSchema": schema.clone(),
        });
        let card = crate::skill_cards::ToolCard {
            skill: "mail".into(),
            jig: "mail.mail_list".into(),
            ir,
            schema,
        };
        let mut cards = std::collections::HashMap::new();
        cards.insert(
            "mail_list".to_string(),
            crate::skill_cards::ToolCards {
                declares_show: true,
                show: Some(card),
                ..Default::default()
            },
        );
        crate::skill_cards::seed_for_test(&session, cards);
        let store = SqliteWorkflowStore::in_memory().unwrap();
        let run = fresh_run();
        let rows: Vec<serde_json::Value> = (1..=60)
            .map(|i| serde_json::json!({ "subject": format!("Message {i} {}", "x".repeat(400)) }))
            .collect();
        let big = serde_json::json!({ "messages": rows }).to_string();
        attach_show_card(&store, &session, &run, "mail_list", "c1", &big);
        assert!(events(&store, &run, TYPE_OUTBOX_CARD).is_empty());
        let skipped = events(&store, &run, TYPE_CARD_SKIPPED);
        assert_eq!(skipped.len(), 1);
        assert_eq!(skipped[0]["data"]["reason"], "result_too_large");
        crate::skill_cards::forget_session(&session);
    }

    #[test]
    fn a_card_that_failed_at_seed_is_card_unavailable_and_a_tool_without_ui_is_silent() {
        let (session, _dir) = seeded("tc-bad", false);
        let store = SqliteWorkflowStore::in_memory().unwrap();
        let run = fresh_run();
        attach_show_card(&store, &session, &run, "mail_list", "c1", FIT);
        attach_show_card(&store, &session, &run, "other_tool", "c2", FIT);
        let skipped = events(&store, &run, TYPE_CARD_SKIPPED);
        assert_eq!(skipped.len(), 1);
        assert_eq!(skipped[0]["data"]["reason"], "card_unavailable");
        assert!(events(&store, &run, TYPE_OUTBOX_CARD).is_empty());
    }

    #[test]
    fn changing_the_file_after_seed_does_not_change_the_card() {
        let (session, dir) = seeded("tc-fixed", true);
        std::fs::write(dir.path().join("mail/jigs/mail_list.json"), "{}").unwrap();
        let store = SqliteWorkflowStore::in_memory().unwrap();
        let run = fresh_run();
        attach_show_card(&store, &session, &run, "mail_list", "c1", FIT);
        let cards = events(&store, &run, TYPE_OUTBOX_CARD);
        assert_eq!(cards.len(), 1);
        assert_eq!(cards[0]["data"]["ir"]["root"], "root");
        assert_eq!(cards[0]["data"]["ir"]["nodes"]["root"]["type"], "List");
    }
}

// ---- typed denials on tool intents ------------------------------------------------------------

fn denial_of(resp: &ToolIntentResponse) -> Option<vam_spec::v1::Denial> {
    use prost::Message as _;
    let any = resp
        .error
        .as_ref()?
        .details
        .iter()
        .find(|a| a.type_url == crate::denials::DENIAL_TYPE_URL)?;
    vam_spec::v1::Denial::decode(any.value.as_slice()).ok()
}

fn policy_decided(fx: &Fx, tool: &str) -> Vec<serde_json::Value> {
    fx.store
        .read_outbox_for_run(&fx.run, 0)
        .unwrap()
        .into_iter()
        .filter(|e| e.event_type.ends_with("policy.decided"))
        .filter_map(|e| serde_json::from_str::<serde_json::Value>(&e.payload).ok())
        .filter(|p| p["tool_name"] == tool)
        .collect()
}

/// The agent belongs to someone other than the session's owner (the member running it).
fn owned_by_someone_else(fx: &Fx) {
    fx.store
        .create_user_with_role(
            "someone-else",
            "someone-else",
            crate::users::UserRole::Member,
        )
        .unwrap();
    fx.store
        .connection
        .lock()
        .unwrap()
        .execute("UPDATE agents SET owner_user_id = 'someone-else'", [])
        .unwrap();
}

fn denied_run(fx: &Fx) -> ToolIntentResponse {
    let resp = intent(fx, "run", &prost_types::Struct::default());
    assert_eq!(resp.disposition, Disposition::Denied as i32);
    resp
}

#[test]
fn a_default_deny_names_the_agents_owner_and_the_event_carries_the_same_denial() {
    use vam_spec::v1::{DenialReason, FixChange, FixWho};
    let fx = default_deny();
    let resp = denied_run(&fx);
    let message = resp.error.as_ref().unwrap().message.clone();
    assert!(!message.contains("Suggested fix"), "{message}");
    let d = denial_of(&resp).expect("a denial");
    assert_eq!(d.reason, DenialReason::PolicyRule as i32);
    assert_eq!(d.subject, "run");
    let fix = d.fix.as_ref().expect("a fix");
    assert_eq!(fix.change, FixChange::AllowTool as i32);
    assert_eq!(fix.who, FixWho::AgentOwner as i32);
    assert_eq!(fix.target, format!("{AGENT}#builtin:run"));
    assert_eq!(
        fix.route.as_ref().unwrap().path,
        format!("/v1/agents/{AGENT}/permissions")
    );
    // The caller owns the agent: the fix is theirs to apply, and the card's click answers the
    // stored row.
    assert!(fix.caller_can_apply);
    assert!(d.decision_ref.starts_with("dnl_"), "{}", d.decision_ref);
    assert_eq!(d.text, "The agent's owner can allow run for this agent.");
    let event = &policy_decided(&fx, "run")[0];
    assert_eq!(event["disposition"], "DENY");
    assert_eq!(event["denial"]["reason"], "POLICY_RULE");
    assert_eq!(event["denial"]["fix"]["who"], "AGENT_OWNER");
    assert_eq!(event["denial"]["subject"], "run");
}

#[test]
fn a_member_who_cannot_change_the_agent_gets_a_stored_reference() {
    let fx = default_deny();
    owned_by_someone_else(&fx);
    let d = denial_of(&denied_run(&fx)).expect("a denial");
    let fix = d.fix.as_ref().expect("a fix");
    assert!(!fix.caller_can_apply);
    assert!(d.decision_ref.starts_with("dnl_"), "{d:?}");
    let event = &policy_decided(&fx, "run")[0];
    assert_eq!(event["denial"]["decisionRef"], d.decision_ref.as_str());
    let c = fx.store.connection.lock().unwrap();
    let row: (
        Option<String>,
        String,
        String,
        String,
        String,
        String,
        String,
    ) = c
        .query_row(
            "SELECT run_id, session_id, caller_user_id, agent_urn, agent_version, target, change
             FROM denials WHERE id = ?1",
            [&d.decision_ref],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                ))
            },
        )
        .unwrap();
    assert_eq!(row.0.as_deref(), Some(fx.run.as_str()), "the bound run");
    assert_eq!(
        (row.1.as_str(), row.2.as_str(), row.3.as_str()),
        (SESSION, LOCAL_USER_ID, AGENT)
    );
    assert_eq!(
        (row.4.as_str(), row.5.as_str(), row.6.as_str()),
        ("1.1.0", "builtin:run", "ALLOW_TOOL")
    );
}

#[test]
fn a_failed_row_write_never_changes_the_refusal() {
    let fx = default_deny();
    owned_by_someone_else(&fx);
    let with_row = denied_run(&fx);
    fx.store
        .connection
        .lock()
        .unwrap()
        .execute_batch("DROP TABLE denials;")
        .unwrap();
    let without = denied_run(&fx);
    assert_eq!(
        with_row.error.as_ref().unwrap().message,
        without.error.as_ref().unwrap().message
    );
    assert_eq!(without.disposition, Disposition::Denied as i32);
    let d = denial_of(&without).expect("a denial");
    assert!(d.fix.is_some(), "the fix stays");
    assert!(d.decision_ref.is_empty(), "no reference without a row");
}

#[test]
fn an_explicit_agent_deny_is_text_only_so_no_request_can_be_made() {
    let fx = fixture(
        Perms::Rules(
            ToolDefault::Deny,
            vec![("builtin:run", PermissionDecision::Deny)],
        ),
        true,
    );
    owned_by_someone_else(&fx);
    let d = denial_of(&denied_run(&fx)).expect("a denial");
    assert!(d.fix.is_none());
    assert!(d.decision_ref.is_empty());
    assert_eq!(d.text, "The agent's owner has blocked run for this agent.");
    let event = &policy_decided(&fx, "run")[0];
    assert!(event["denial"].get("fix").is_none(), "{event}");
}

#[test]
fn an_installed_agent_has_no_fix_and_the_text_names_its_publisher() {
    let fx = default_deny();
    owned_by_someone_else(&fx);
    fx.store
        .connection
        .lock()
        .unwrap()
        .execute("UPDATE agents SET catalog_tier = 'marketplace'", [])
        .unwrap();
    let d = denial_of(&denied_run(&fx)).expect("a denial");
    assert!(d.fix.is_none());
    assert_eq!(
        d.text,
        "This agent was installed from acme. Its publisher sets which tools it may use."
    );
}

#[test]
fn a_tool_the_catalog_does_not_have_is_not_called_a_refusal() {
    let fx = default_deny();
    let resp = intent(&fx, "made_up_tool", &prost_types::Struct::default());
    assert_eq!(resp.disposition, Disposition::Denied as i32);
    let error = resp.error.as_ref().unwrap();
    assert_eq!(error.code, crate::tool_failure::NOT_FOUND);
    assert_eq!(error.message, "Tool 'made_up_tool' isn't available here.");
    assert!(denial_of(&resp).is_none(), "it is not a refusal: no fix");
}

#[test]
fn the_event_carries_the_denial_only_for_the_run_the_session_is_bound_to() {
    let fx = default_deny();
    let d = crate::denials::plain_denial("run", crate::denials::Text::BuiltIn);
    assert!(crate::denials::event_denial(&fx.store, SESSION, &fx.run, &d).is_some());
    assert!(crate::denials::event_denial(
        &fx.store,
        SESSION,
        "urn:vam:run:local.vam.dev/acme/another-run",
        &d
    )
    .is_none());
}

#[test]
fn an_allowed_call_has_no_denial() {
    let fx = default_deny();
    let ok = message_ok(&fx, "hi");
    assert!(ok.error.is_none());
    let events = policy_decided(&fx, "post_message");
    assert_eq!(events.len(), 1);
    assert!(events[0].get("denial").is_none());
}

fn gated(fx: &Fx, gate: crate::connector_park::ConnectorGate) -> ToolIntentResponse {
    fx.ctx.handle_tool_intent_request_gated(
        &fx.store,
        ToolIntentRequest {
            lease: Some(fx.lease()),
            tool_name: "run".to_string(),
            arguments: Some(prost_types::Struct::default()),
            arguments_digest: None,
            script_digest: Some(vam_spec::v1::Digest {
                algorithm: 1,
                hex_hash: vam_spec::outbox::tool_digest("run"),
            }),
            call_id: "call-gated".to_string(),
        },
        gate,
    )
}

#[test]
fn a_connector_that_is_not_enabled_names_the_org_admin_and_is_a_decision_on_the_run() {
    use crate::connector_park::{ConnectorGate, RefuseKind};
    let text = "Microsoft 365 is not enabled for this organization; ask your admin to enable \
                Microsoft 365.";
    let fx = default_deny();
    let resp = gated(
        &fx,
        ConnectorGate::Refuse(
            text.to_string(),
            RefuseKind::NotEnabled {
                id: "microsoft-365".into(),
            },
        ),
    );
    assert_eq!(resp.disposition, Disposition::Denied as i32);
    assert_eq!(resp.error.as_ref().unwrap().message, text, "text unchanged");
    let d = denial_of(&resp).expect("a denial");
    assert_eq!(
        d.reason,
        vam_spec::v1::DenialReason::ConnectorDisabled as i32
    );
    assert_eq!(d.subject, "microsoft-365");
    let fix = d.fix.as_ref().expect("a fix");
    assert_eq!(fix.change, vam_spec::v1::FixChange::EnableConnector as i32);
    assert_eq!(fix.who, vam_spec::v1::FixWho::OrgAdmin as i32);
    assert_eq!(fix.target, "microsoft-365");
    assert!(!fix.caller_can_apply, "the session owner is a member");
    assert!(d.decision_ref.starts_with("dnl_"));
    let event = &policy_decided(&fx, "run")[0];
    assert_eq!(event["disposition"], "DENY");
    assert_eq!(event["denial"]["fix"]["who"], "ORG_ADMIN");
    assert_eq!(event["denial"]["decisionRef"], d.decision_ref.as_str());
}

#[test]
fn a_connector_the_node_does_not_have_has_no_fix_and_no_subject() {
    use crate::connector_park::{ConnectorGate, RefuseKind};
    let fx = default_deny();
    let text = "This tool needs a connector this server does not know; ask your admin.";
    let resp = gated(
        &fx,
        ConnectorGate::Refuse(text.to_string(), RefuseKind::Unknown),
    );
    assert_eq!(resp.error.as_ref().unwrap().message, text);
    let d = denial_of(&resp).expect("a denial");
    assert_eq!(
        d.reason,
        vam_spec::v1::DenialReason::ConnectorDisabled as i32
    );
    assert!(d.fix.is_none());
    assert_eq!(d.subject, "");
    assert!(d.decision_ref.is_empty());
    assert_eq!(
        d.text,
        "This tool needs a connector this server does not have. Ask an org admin to add it."
    );
    let event = &policy_decided(&fx, "run")[0];
    assert!(event["denial"].get("fix").is_none());
}

#[test]
fn a_connector_park_keeps_its_text_and_carries_a_connect_denial_with_a_row() {
    use crate::connector_park::ConnectorGate;
    let fx = default_deny();
    let resp = gated(
        &fx,
        ConnectorGate::Park {
            connector_id: "microsoft-365".into(),
            name: "Microsoft 365".into(),
            reconnect: false,
        },
    );
    assert_eq!(resp.disposition, Disposition::Suspended as i32, "{resp:?}");
    assert_eq!(
        resp.error.as_ref().unwrap().message,
        "Connect Microsoft 365 to continue"
    );
    let d = denial_of(&resp).expect("a denial");
    assert_eq!(
        d.reason,
        vam_spec::v1::DenialReason::ConnectorNotConnected as i32
    );
    let fix = d.fix.as_ref().expect("a fix");
    assert_eq!(fix.change, vam_spec::v1::FixChange::ConnectConnector as i32);
    assert_eq!(fix.who, vam_spec::v1::FixWho::Self_ as i32);
    assert!(fix.caller_can_apply);
    // The member connects from the card: the row is what the card's click answers.
    assert!(d.decision_ref.starts_with("dnl_"), "{}", d.decision_ref);
    let rows: i64 = fx
        .store
        .connection
        .lock()
        .unwrap()
        .query_row("SELECT COUNT(*) FROM denials", [], |r| r.get(0))
        .unwrap();
    assert_eq!(rows, 1);
    // A park is not a decision: no `policy.decided` for it.
    assert!(policy_decided(&fx, "run").is_empty());
}

pub(crate) fn propose_args(change: &str, target: &str, reason: &str) -> prost_types::Struct {
    vam_spec::harness::json_to_struct(
        &json!({"change": change, "target": target, "reason": reason}),
    )
    .expect("object")
}

#[test]
fn propose_change_is_refused_unless_the_run_turned_its_switch_on() {
    let off = fixture_with(Perms::Rules(ToolDefault::Deny, vec![]), json!({}));
    let resp = intent(
        &off,
        "propose_change",
        &propose_args("ALLOW_HOST", "api.example.com", "x"),
    );
    assert_eq!(resp.disposition, Disposition::Denied as i32);
    assert!(
        format!("{resp:?}").contains("human.proposeChange"),
        "{resp:?}"
    );
}

#[test]
fn propose_change_parks_a_change_proposal_with_a_host_written_card() {
    let fx = fixture_with(
        Perms::Rules(ToolDefault::Deny, vec![]),
        json!({"human": {"proposeChange": true}}),
    );
    let resp = intent(
        &fx,
        "propose_change",
        &propose_args("ALLOW_TOOL", "read_file", "needs the price list"),
    );
    assert_eq!(resp.disposition, Disposition::Suspended as i32, "{resp:?}");
    let id = rid_of(&resp);
    publish_question(&fx, &id);
    assert_eq!(
        fx.store.pending_approval_kind(&fx.run).as_deref(),
        Some("change_proposal")
    );
    let stored = fx.store.get_approval(&id).expect("approval");
    assert_eq!(
        stored.approval_message,
        "Allow this agent to use the tool read_file"
    );
    assert_eq!(
        fx.store.change_proposal_state(&id).unwrap().as_deref(),
        Some("pending")
    );
    let requested: serde_json::Value = serde_json::from_str(&stored.requested_args_json).unwrap();
    assert_eq!(requested["jig"], "vam.change_proposal");
    assert_eq!(requested["data"]["reason"], "needs the price list");
    // A person answers with the jig's result; anything else is refused.
    let bad = decide(
        &fx,
        &id,
        "SUBMITTED",
        None,
        None,
        Some(r#"{"decision":"always"}"#),
        LOCAL_USER_ID,
    );
    assert!(bad.is_err());
    let ok = decide(
        &fx,
        &id,
        "SUBMITTED",
        None,
        None,
        Some(r#"{"decision":"approve"}"#),
        LOCAL_USER_ID,
    );
    assert!(ok.is_ok(), "{ok:?}");
}

#[test]
fn propose_change_refuses_a_target_the_agent_does_not_declare() {
    let fx = fixture_with(
        Perms::Rules(ToolDefault::Deny, vec![]),
        json!({"human": {"proposeChange": true}}),
    );
    for (change, target) in [
        ("ALLOW_HOST", "printer.local"),
        ("ALLOW_TOOL", "no_such_tool"),
        ("ALLOW_TOOL", "propose_change"),
        ("SET_SECRET", "ANY_SECRET"),
        ("CONNECT_CONNECTOR", "microsoft-365"),
        ("ENABLE_CONNECTOR", "microsoft-365"),
    ] {
        let resp = intent(&fx, "propose_change", &propose_args(change, target, ""));
        assert_eq!(
            resp.disposition,
            Disposition::Denied as i32,
            "{change} {target}"
        );
        assert!(
            format!("{resp:?}").contains("cannot be proposed"),
            "{resp:?}"
        );
    }
    assert_eq!(fx.store.pending_approval_kind(&fx.run), None);
}

#[test]
fn a_second_proposal_for_the_same_target_waits_for_the_first() {
    let fx = fixture_with(
        Perms::Rules(ToolDefault::Deny, vec![]),
        json!({"human": {"proposeChange": true}}),
    );
    let first = intent(
        &fx,
        "propose_change",
        &propose_args("ALLOW_TOOL", "read_file", ""),
    );
    assert_eq!(
        first.disposition,
        Disposition::Suspended as i32,
        "{first:?}"
    );
    let again = intent(
        &fx,
        "propose_change",
        &propose_args("ALLOW_TOOL", "read_file", ""),
    );
    assert_eq!(again.disposition, Disposition::Denied as i32);
    assert!(
        format!("{again:?}").contains("already waiting"),
        "{again:?}"
    );
}

#[test]
fn propose_change_refuses_a_change_off_the_closed_list() {
    let fx = fixture_with(
        Perms::Rules(ToolDefault::Deny, vec![]),
        json!({"human": {"proposeChange": true}}),
    );
    let resp = intent(&fx, "propose_change", &propose_args("RAISE_LIMIT", "x", ""));
    assert_eq!(resp.disposition, Disposition::Denied as i32);
    assert!(
        format!("{resp:?}").contains("CONNECT_CONNECTOR"),
        "{resp:?}"
    );
}

#[test]
fn the_run_cap_and_the_refusal_cooldown_are_enforced_from_stored_rows() {
    use crate::change_proposal::{Planned, RunFacts};
    let fx = fixture_with(Perms::Legacy, json!({}));
    let facts = RunFacts {
        requester: "u1".into(),
        thread_id: "t1".into(),
    };
    let planned = |target: &str| Planned {
        change: "ALLOW_HOST".into(),
        target: target.into(),
        reason: String::new(),
        scope: "lasting".into(),
        card: json!({}),
        chore: None,
    };
    let now = 1_000_000;
    for (i, host) in ["a.example", "b.example", "c.example"].iter().enumerate() {
        assert!(fx
            .store
            .check_proposal_limits("run-x", &facts, "ALLOW_HOST", host, "", now)
            .is_ok());
        fx.store
            .insert_change_proposal(
                &format!("p{i}"),
                "run-x",
                &facts,
                "urn:a",
                &planned(host),
                now,
            )
            .unwrap();
    }
    let err = fx
        .store
        .check_proposal_limits("run-x", &facts, "ALLOW_HOST", "d.example", "", now)
        .unwrap_err();
    assert!(err.contains("rate limited"), "{err}");
    // Another run of the same thread: a refused target waits 24 hours, others do not.
    fx.store
        .connection
        .lock()
        .unwrap()
        .execute(
            "UPDATE change_proposals SET state = 'refused', decided_at = ?1 WHERE proposal_id = 'p0'",
            [now],
        )
        .unwrap();
    let cool = fx
        .store
        .check_proposal_limits("run-y", &facts, "ALLOW_HOST", "a.example", "", now + 60)
        .unwrap_err();
    assert!(cool.contains("refused"), "{cool}");
    assert!(fx
        .store
        .check_proposal_limits(
            "run-y",
            &facts,
            "ALLOW_HOST",
            "a.example",
            "",
            now + 25 * 3600
        )
        .is_ok());
    assert!(fx
        .store
        .check_proposal_limits("run-y", &facts, "ALLOW_HOST", "z.example", "", now + 60)
        .is_ok());
    let other_thread = RunFacts {
        requester: "u1".into(),
        thread_id: "t2".into(),
    };
    assert!(fx
        .store
        .check_proposal_limits(
            "run-y",
            &other_thread,
            "ALLOW_HOST",
            "a.example",
            "",
            now + 60
        )
        .is_ok());
}

/// Parks an `ALLOW_TOOL read_file` proposal and records the person's answer, as the route does.
fn decided_proposal(answer: &str) -> (Fx, String, crate::error::StoredApproval) {
    let fx = fixture_with(
        Perms::Rules(ToolDefault::Deny, vec![]),
        json!({"human": {"proposeChange": true}}),
    );
    let resp = intent(
        &fx,
        "propose_change",
        &propose_args("ALLOW_TOOL", "read_file", ""),
    );
    assert_eq!(resp.disposition, Disposition::Suspended as i32, "{resp:?}");
    let id = rid_of(&resp);
    publish_question(&fx, &id);
    decide(
        &fx,
        &id,
        "SUBMITTED",
        None,
        None,
        Some(answer),
        LOCAL_USER_ID,
    )
    .expect("decided");
    let stored = fx.store.get_approval(&id).expect("approval");
    (fx, id, stored)
}

fn settled(
    fx: &Fx,
    stored: &crate::error::StoredApproval,
    user: &str,
    admin: bool,
) -> serde_json::Value {
    let approver = crate::change_proposal::Approver {
        user_id: user,
        users_admin: admin,
        can_write_drafts: true,
    };
    let outcome = crate::change_proposal::settle(
        &fx.store,
        &approver,
        &stored.request_id,
        &stored.session_id,
        stored.amended_args_json.as_deref(),
        "SUBMITTED",
    );
    fx.store
        .replace_stored_answer(&stored.request_id, &outcome.to_string())
        .unwrap();
    outcome
}

#[test]
fn the_owner_approving_an_allow_writes_the_draft_and_the_agent_hears_it() {
    let (fx, id, stored) = decided_proposal(r#"{"decision":"approve"}"#);
    let out = settled(&fx, &stored, LOCAL_USER_ID, false);
    assert_eq!(out["outcome"], "applied", "{out}");
    assert_eq!(
        fx.store.change_proposal_state(&id).unwrap().as_deref(),
        Some("approved")
    );
    let draft = crate::catalog_publish::load_agent_draft(&fx.store, AGENT, LOCAL_USER_ID, false)
        .expect("draft");
    let rules = draft.permissions.unwrap().tools.unwrap().rules;
    assert!(
        rules.iter().any(|r| r.target.ends_with("read_file")
            && r.decision == vam_spec::v1::PermissionDecision::Allow as i32),
        "{rules:?}"
    );
    // What the guest reads is the host's outcome, not the click.
    let after = fx.store.get_approval(&id).unwrap();
    let said: serde_json::Value =
        serde_json::from_str(after.amended_args_json.as_deref().unwrap()).unwrap();
    assert_eq!(said["outcome"], "applied");
}

#[test]
fn someone_who_does_not_own_the_draft_sends_the_allow_on() {
    let (fx, id, stored) = decided_proposal(r#"{"decision":"approve"}"#);
    let out = settled(&fx, &stored, "someone-else", false);
    assert_eq!(out["outcome"], "sent", "{out}");
    assert_eq!(
        fx.store.change_proposal_state(&id).unwrap().as_deref(),
        Some("pending")
    );
    let draft = crate::catalog_publish::load_agent_draft(&fx.store, AGENT, LOCAL_USER_ID, false)
        .expect("draft");
    let rules = draft.permissions.unwrap().tools.unwrap().rules;
    assert!(
        rules.iter().all(|r| !r.target.ends_with("read_file")),
        "{rules:?}"
    );
}

#[test]
fn a_refusal_changes_nothing_and_starts_the_cooldown() {
    let (fx, id, stored) = decided_proposal(r#"{"decision":"deny"}"#);
    let out = settled(&fx, &stored, LOCAL_USER_ID, false);
    assert_eq!(out["outcome"], "refused", "{out}");
    assert_eq!(
        fx.store.change_proposal_state(&id).unwrap().as_deref(),
        Some("refused")
    );
    let again = intent(
        &fx,
        "propose_change",
        &propose_args("ALLOW_TOOL", "read_file", ""),
    );
    assert_eq!(again.disposition, Disposition::Denied as i32);
}

#[test]
fn guided_changes_are_approved_without_a_write_and_enabling_needs_an_admin() {
    use crate::change_proposal::{Approver, Planned, RunFacts};
    let fx = fixture_with(Perms::Legacy, json!({}));
    let facts = RunFacts {
        requester: LOCAL_USER_ID.into(),
        thread_id: "t".into(),
    };
    let settle = |id: &str, change: &str, admin: bool| {
        let planned = Planned {
            change: change.into(),
            target: "x".into(),
            reason: String::new(),
            scope: "lasting".into(),
            card: json!({}),
            chore: None,
        };
        fx.store
            .insert_change_proposal(id, "run-g", &facts, AGENT, &planned, 1)
            .unwrap();
        let approver = Approver {
            user_id: LOCAL_USER_ID,
            users_admin: admin,
            can_write_drafts: true,
        };
        crate::change_proposal::settle(
            &fx.store,
            &approver,
            id,
            SESSION,
            Some(r#"{"decision":"approve"}"#),
            "SUBMITTED",
        )
    };
    assert_eq!(
        settle("g1", "CONNECT_CONNECTOR", false)["outcome"],
        "approved"
    );
    assert_eq!(settle("g2", "ENABLE_CONNECTOR", false)["outcome"], "sent");
    assert_eq!(
        settle("g3", "ENABLE_CONNECTOR", true)["outcome"],
        "approved"
    );
}

// ---- the built-in data card (SR-R43 to SR-R46) -------------------------------------------------

mod data_cards {
    use super::*;
    use crate::session::ToolCatalogEntry;

    const READ: i32 = 1;
    const WRITE: i32 = 3;

    fn entry(name: &str, command: &str, entrypoint: &str, side_effect: i32) -> ToolCatalogEntry {
        ToolCatalogEntry {
            tool_name: name.into(),
            command: command.into(),
            entrypoint: entrypoint.into(),
            digest: "d".into(),
            side_effect,
            skill_name: String::new(),
            approval_required: false,
            brings_outside_words: false,
        }
    }

    fn setup(session: &str) -> (SqliteWorkflowStore, String) {
        let store = SqliteWorkflowStore::in_memory().unwrap();
        store
            .create_session(
                session,
                None,
                &format!("vm-{session}"),
                "ws",
                "storage-default",
            )
            .unwrap();
        store
            .record_tool_catalog(
                session,
                &[
                    entry(
                        "linear__list_issues",
                        "host",
                        "mcp:linear:list_issues",
                        READ,
                    ),
                    entry("linear__save_issue", "host", "mcp:linear:save_issue", WRITE),
                    entry("echo_find", "host", "hosted:echo:find_ticket", READ),
                    entry("mail_list", "skill", "run.sh", READ),
                    entry("write_file", "builtin", "write_file", READ),
                ],
            )
            .unwrap();
        (store, fresh_run())
    }

    fn call<'a>(tool: &'a str, id: &'a str) -> Call<'a> {
        Call {
            tool,
            id,
            occurrence: "",
        }
    }

    fn cards(store: &SqliteWorkflowStore, run: &str, kind: &str) -> Vec<serde_json::Value> {
        store
            .read_outbox_for_run(run, 0)
            .unwrap()
            .into_iter()
            .filter(|e| e.event_type == kind)
            .map(|e| serde_json::from_str(&e.payload).unwrap())
            .collect()
    }

    const RESULT: &str = r#"{"issues":[{"id":"A-1","title":"Plan"}]}"#;

    #[test]
    fn a_read_mcp_tool_gets_one_data_card_with_a_page_and_no_jig() {
        let (store, run) = setup("dc-mcp");
        attach_data_card(
            &store,
            "dc-mcp",
            &run,
            call("linear__list_issues", "c1"),
            RESULT,
        );
        let c = cards(&store, &run, TYPE_OUTBOX_CARD);
        assert_eq!(c.len(), 1);
        let d = &c[0]["data"];
        assert_eq!(d["template"], "vam.data");
        assert_eq!(d["source"], "tool");
        assert_eq!(d["tool"], "linear__list_issues");
        assert_eq!(d["callId"], "c1");
        assert_eq!(d["data"]["title"], "list_issues");
        assert!(d["page"]["body"].as_str().unwrap().contains("Plan"));
        assert!(d.get("jig").is_none() && d.get("ir").is_none());
        // The same call again adds a skip, not a card.
        attach_data_card(
            &store,
            "dc-mcp",
            &run,
            call("linear__list_issues", "c1"),
            RESULT,
        );
        assert_eq!(cards(&store, &run, TYPE_OUTBOX_CARD).len(), 1);
        assert_eq!(
            cards(&store, &run, TYPE_CARD_SKIPPED)[0]["data"]["reason"],
            "duplicate_call"
        );
    }

    #[test]
    fn a_read_broker_export_gets_a_card_and_the_fence_is_not_part_of_the_data() {
        let (store, run) = setup("dc-broker");
        let nonce = crate::host_tools::new_fence_nonce();
        let fenced = vam_security::vendor_text::fence(
            "hosted:echo",
            vam_security::vendor_text::VendorTextKind::ToolResult,
            &nonce,
            RESULT,
        )
        .text;
        attach_data_card(&store, "dc-broker", &run, call("echo_find", "c1"), &fenced);
        let c = cards(&store, &run, TYPE_OUTBOX_CARD);
        assert_eq!(c[0]["data"]["data"]["title"], "find_ticket");
        assert_eq!(c[0]["data"]["data"]["total"], 1);
        assert_eq!(c[0]["data"]["data"]["has_text"], false);
    }

    #[test]
    fn no_data_card_for_a_write_tool_a_guest_tool_a_builtin_or_an_unknown_tool() {
        let (store, run) = setup("dc-none");
        for (i, tool) in ["linear__save_issue", "mail_list", "write_file", "nope"]
            .iter()
            .enumerate()
        {
            attach_data_card(
                &store,
                "dc-none",
                &run,
                call(tool, &format!("c{i}")),
                RESULT,
            );
        }
        assert!(store.read_outbox_for_run(&run, 0).unwrap().is_empty());
    }

    #[test]
    fn a_tool_with_a_show_card_keeps_its_skill_card_and_gets_no_data_card() {
        let (session, _dir) = crate::skill_cards::tests_support::seeded("dc-show", true);
        let (store, run) = setup(&session);
        // `mail_list` declares show (the seeded skill); make it a read host tool of that name.
        store
            .record_tool_catalog(
                &session,
                &[entry("mail_list", "host", "mcp:mail:mail_list", READ)],
            )
            .unwrap();
        let fit = r#"{"messages":[{"from":"a","subject":"Plan"}]}"#;
        attach_show_card(&store, &session, &run, "mail_list", "c1", fit);
        attach_data_card(&store, &session, &run, call("mail_list", "c1"), fit);
        let c = cards(&store, &run, TYPE_OUTBOX_CARD);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0]["data"]["jig"], "mail.mail_list");
        assert!(c[0]["data"].get("template").is_none());
    }

    #[test]
    fn a_result_over_the_source_cap_is_skipped_as_too_large() {
        let (store, run) = setup("dc-big");
        let big = "x".repeat(trim::MAX_TRIM_SOURCE_BYTES + 1);
        attach_data_card(
            &store,
            "dc-big",
            &run,
            call("linear__list_issues", "c1"),
            &big,
        );
        assert!(cards(&store, &run, TYPE_OUTBOX_CARD).is_empty());
        assert_eq!(
            cards(&store, &run, TYPE_CARD_SKIPPED)[0]["data"]["reason"],
            "result_too_large"
        );
    }

    #[test]
    fn plain_text_becomes_a_text_card() {
        let (store, run) = setup("dc-text");
        attach_data_card(
            &store,
            "dc-text",
            &run,
            call("linear__list_issues", "c1"),
            "all quiet",
        );
        let c = cards(&store, &run, TYPE_OUTBOX_CARD);
        assert_eq!(c[0]["data"]["data"]["text"], "all quiet");
        assert!(c[0]["data"]["page"]["body"]
            .as_str()
            .unwrap()
            .contains("all quiet"));
    }
}

fn pick_args() -> prost_types::Struct {
    vam_spec::harness::json_to_struct(&json!({"route": "do", "why": "plain"})).expect("object")
}

#[test]
fn choose_route_is_allowed_under_a_default_deny() {
    let on = fixture_with(
        Perms::Rules(ToolDefault::Deny, vec![]),
        json!({"loop": {"triage": true}}),
    );
    let advertised = on.ctx.advertised_tool_names(&on.store);
    assert!(
        advertised.contains(&"choose_route".to_string()),
        "{advertised:?}"
    );
    let resp = intent(&on, "choose_route", &pick_args());
    assert_eq!(
        resp.disposition,
        Disposition::Authorized as i32,
        "{:?}",
        resp.error
    );
    assert_eq!(decisions(&on, "choose_route"), ["ALLOW"]);
    // With the lever off the tool is not in the catalog: not advertised, and a call is denied.
    let off = fixture_with(Perms::Rules(ToolDefault::Deny, vec![]), json!({}));
    assert!(!off
        .ctx
        .advertised_tool_names(&off.store)
        .contains(&"choose_route".to_string()));
    let resp = intent(&off, "choose_route", &pick_args());
    assert_eq!(resp.disposition, Disposition::Denied as i32);
}

#[test]
fn an_agent_forbid_on_choose_route_wins() {
    let fx = fixture_with(
        Perms::Rules(
            ToolDefault::Allow,
            vec![("builtin:choose_route", PermissionDecision::Deny)],
        ),
        json!({"loop": {"triage": true}}),
    );
    assert!(!fx
        .ctx
        .advertised_tool_names(&fx.store)
        .contains(&"choose_route".to_string()));
    let resp = intent(&fx, "choose_route", &pick_args());
    assert_eq!(resp.disposition, Disposition::Denied as i32);
    assert_eq!(decisions(&fx, "choose_route"), ["DENY"]);

    // Under a default deny the host keeps `choose_route` unless the agent forbids it by name;
    // an explicit deny still wins over that default permit (TR-R8).
    let fx = fixture_with(
        Perms::Rules(
            ToolDefault::Deny,
            vec![("builtin:choose_route", PermissionDecision::Deny)],
        ),
        json!({"loop": {"triage": true}}),
    );
    assert!(!fx
        .ctx
        .advertised_tool_names(&fx.store)
        .contains(&"choose_route".to_string()));
    let resp = intent(&fx, "choose_route", &pick_args());
    assert_eq!(resp.disposition, Disposition::Denied as i32);
    assert_eq!(decisions(&fx, "choose_route"), ["DENY"]);
    assert_eq!(
        route_rows(&fx),
        0,
        "a call Cedar refused keeps no route row"
    );
}

/// `run_routes` rows of the fixture's run.
fn route_rows(fx: &Fx) -> usize {
    fx.store.run_routes(&fx.run).expect("rows").len()
}

// ---- GN5: any public site, for this task only ----

const TASK_HOST: &str = "portal.vendor.com";

fn task_fx(perms: Perms) -> Fx {
    fixture_with(perms, json!({"human": {"proposeChange": true}}))
}

fn plan_task_host(
    fx: &Fx,
    permissions_mode: bool,
) -> Result<crate::change_proposal::Checked, crate::tool_failure::ToolFailure> {
    crate::change_proposal::plan(
        &fx.store,
        SESSION,
        &fx.run,
        &propose_args("ALLOW_HOST", TASK_HOST, ""),
        1_000_000,
        permissions_mode,
    )
}

fn proposal_rows(fx: &Fx) -> i64 {
    fx.store
        .proposals_conn()
        .unwrap()
        .query_row("SELECT COUNT(*) FROM change_proposals", [], |r| r.get(0))
        .unwrap()
}

#[test]
fn a_task_only_ask_is_refused_for_app_legacy_and_permissionless_sessions() {
    const TEXT: &str =
        "propose_change: a site for this task can only be asked in an agent's own chat.";
    // The ask is fine in an agent's own permissions-mode chat (the control).
    let own = task_fx(Perms::NoInternet(vec![]));
    let checked = plan_task_host(&own, true).expect("own chat is asked");
    assert_eq!(checked.planned.scope, crate::change_proposal::SCOPE_TASK);

    // An App session (`origin = 'app'`), even under permissions.
    let app = task_fx(Perms::NoInternet(vec![]));
    app.store
        .proposals_conn()
        .unwrap()
        .execute(
            "UPDATE sessions SET origin = 'app' WHERE session_id = ?1",
            [SESSION],
        )
        .unwrap();
    assert_eq!(plan_task_host(&app, true).unwrap_err().to_string(), TEXT);
    assert_eq!(proposal_rows(&app), 0);

    // A legacy session (no permissions on the agent; the gate is not in permissions mode).
    let legacy = task_fx(Perms::Legacy);
    assert_eq!(
        plan_task_host(&legacy, false).unwrap_err().to_string(),
        TEXT
    );
    assert_eq!(proposal_rows(&legacy), 0);

    // A session that does not run under permissions, whatever its agent says.
    let none = task_fx(Perms::NoInternet(vec![]));
    assert_eq!(plan_task_host(&none, false).unwrap_err().to_string(), TEXT);
    assert_eq!(proposal_rows(&none), 0);

    // Through the gate: a denial with the text and no approval parked.
    let resp = intent(
        &legacy,
        "propose_change",
        &propose_args("ALLOW_HOST", TASK_HOST, ""),
    );
    assert_eq!(resp.disposition, Disposition::Denied as i32, "{resp:?}");
    assert_eq!(proposal_rows(&legacy), 0);
}

#[test]
fn a_task_only_ask_for_a_host_an_app_limit_forbids_says_a_rule_refuses() {
    const APP_ID_NOTE: &str = "alice";
    let fx = task_fx(Perms::NoInternet(vec![]));
    let app = fx
        .store
        .create_shared_app_once(APP_ID_NOTE, "k", "n", AGENT, "1.0.0")
        .unwrap();
    let id = app.app_id.clone();
    let limit = format!(
        "forbid (principal in App::\"{id}\", action == Action::\"EgressRequest\", resource) when {{ context.host == \"{TASK_HOST}\" }};"
    );
    fx.store
        .set_app_limit(APP_ID_NOTE, &id, false, Some(&limit))
        .unwrap();
    fx.store
        .stamp_run_place(&fx.run, Some(&id), "space")
        .unwrap();
    let err = plan_task_host(&fx, true).unwrap_err().to_string();
    assert_eq!(
        err,
        format!("propose_change: a rule refuses '{TASK_HOST}' for this agent, and a task-only allow cannot override it.")
    );
    assert_eq!(proposal_rows(&fx), 0);
    // The limit forbids only its host.
    let other = crate::change_proposal::plan(
        &fx.store,
        SESSION,
        &fx.run,
        &propose_args("ALLOW_HOST", "ok.vendor.com", ""),
        1_000_000,
        true,
    );
    assert!(other.is_ok(), "{other:?}");
}

type Asked = (
    Arc<SqliteWorkflowStore>,
    SessionSecurityContext,
    ToolIntentRequest,
);

fn asked(fx: Fx, tool: &str, args: prost_types::Struct) -> Asked {
    let request = ToolIntentRequest {
        lease: Some(fx.lease()),
        tool_name: tool.to_string(),
        arguments: Some(args),
        arguments_digest: None,
        script_digest: Some(vam_spec::v1::Digest {
            algorithm: 1,
            hex_hash: vam_spec::outbox::tool_digest(tool),
        }),
        call_id: String::new(),
    };
    (fx.store, fx.ctx, request)
}

/// An `ask_user` call that waits for a person.
pub(crate) fn question_that_asks() -> Asked {
    let data = json!({"question": "Which name should I use?"});
    asked(ask_fx(false), "ask_user", ask_args("vam.question", data))
}

/// A `propose_change` call that waits for a person.
pub(crate) fn proposal_that_asks() -> Asked {
    let fx = task_fx(Perms::Rules(ToolDefault::Deny, vec![]));
    let args = propose_args("ALLOW_TOOL", "read_file", "needs the price list");
    asked(fx, "propose_change", args)
}
