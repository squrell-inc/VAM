//! The gateway client and the broker process pieces against an in-process fake gateway on a UDS.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use tokio::net::UnixListener;
use vam_schedule::broker::NO_IDENTITY;
use vam_schedule::gateway::{FireKind, FireOutcome, GatewayClient, GatewayError, GrantCheck};
use vam_schedule::grant::GrantToken;
use vam_schedule::idempotency::{idempotency_key, KeyKind};
use vam_schedule::serve::{bind_unix_listener, serve_unix};
use vam_schedule::state::StateLock;
use vam_schedule::store::Store;
use vam_schedule::ScheduleBroker;
use vam_spec::v1::hosted_broker_client::HostedBrokerClient;
use vam_spec::v1::{
    BusyReason, CallerContext, CheckRunGrantsResponse, DenyReason, ErrorStatus, InvokeRequest,
    ListToolsRequest, ResourceId, RunGrantCheck, RunTriggerOutcome, VamErrorCode,
};

mod common;
use common::*;

#[tokio::test]
async fn every_outcome_is_typed_and_the_request_arrives_whole() {
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("gw.sock");
    let gw = FakeGateway::default();
    let _server = serve_gateway(gw.clone(), &sock);
    let run = Some(ResourceId {
        urn: "urn:vam:run:local/x/r1".into(),
    });
    {
        let mut s = gw.script.lock().unwrap();
        for (outcome, extra) in [
            (RunTriggerOutcome::Accepted, 0),
            (RunTriggerOutcome::Queued, 0),
            (RunTriggerOutcome::Duplicate, 0),
            (RunTriggerOutcome::Busy, 0),
            (RunTriggerOutcome::Busy, 1500),
            (RunTriggerOutcome::RateLimited, 2000),
            (RunTriggerOutcome::Unavailable, 3000),
            (RunTriggerOutcome::Denied, 0),
        ] {
            let mut r = resp(outcome);
            r.run_id = run.clone();
            r.retry_after_ms = extra;
            if outcome == RunTriggerOutcome::Busy {
                r.busy_reason = if extra == 0 {
                    BusyReason::Skipped as i32
                } else {
                    BusyReason::ActiveRun as i32
                };
            }
            if outcome == RunTriggerOutcome::Denied {
                r.deny_reason = DenyReason::Revoked as i32;
            }
            s.push_back(Ok(r));
        }
    }
    let client = GatewayClient::new(Some(sock));
    let run_id = "urn:vam:run:local/x/r1".to_string();
    let key = idempotency_key("sch_ABC", 1_000, KeyKind::Scheduled);
    let mut got = Vec::new();
    for _ in 0..8 {
        got.push(client.fire(&request(&key)).await.unwrap());
    }
    assert_eq!(
        got,
        vec![
            FireOutcome::Accepted {
                run_id: run_id.clone(),
                agent_version: String::new(),
                thread_id: String::new(),
            },
            FireOutcome::Queued {
                run_id: run_id.clone(),
                agent_version: String::new(),
                thread_id: String::new(),
            },
            FireOutcome::Duplicate {
                run_id,
                agent_version: String::new(),
                thread_id: String::new(),
            },
            FireOutcome::Busy {
                reason: BusyReason::Skipped,
                retry_after_ms: 0
            },
            FireOutcome::Busy {
                reason: BusyReason::ActiveRun,
                retry_after_ms: 1500
            },
            FireOutcome::RateLimited {
                retry_after_ms: 2000
            },
            FireOutcome::Unavailable {
                retry_after_ms: 3000
            },
            FireOutcome::Denied {
                reason: DenyReason::Revoked
            },
        ]
    );

    let fires = gw.fires.lock().unwrap();
    assert_eq!(fires.len(), 8);
    let f = &fires[0];
    assert_eq!(f.run_grant, TOKEN);
    assert_eq!(f.idempotency_key, key);
    assert_eq!(f.trigger_ref, "sch_ABC");
    assert_eq!(f.kind, FireKind::Scheduled as i32);
    assert_eq!(f.fire_at.as_ref().unwrap().seconds, 1_000);
    assert_eq!(f.not_after.as_ref().unwrap().seconds, 1_000 + 86_400);
    // A retry of one fire carries the same key.
    assert!(fires.iter().all(|r| r.idempotency_key == key));
}

#[tokio::test]
async fn run_now_kind_and_missing_not_after_are_sent_as_given() {
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("gw.sock");
    let gw = FakeGateway::default();
    let _server = serve_gateway(gw.clone(), &sock);
    gw.script
        .lock()
        .unwrap()
        .push_back(Ok(resp(RunTriggerOutcome::Accepted)));
    let mut r = request("k");
    r.kind = FireKind::RunNow;
    r.not_after = None;
    GatewayClient::new(Some(sock)).fire(&r).await.unwrap();
    let fires = gw.fires.lock().unwrap();
    assert_eq!(fires[0].kind, FireKind::RunNow as i32);
    assert!(fires[0].not_after.is_none());
}

#[tokio::test]
async fn status_errors_unspecified_outcomes_and_timeouts_are_typed_errors() {
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("gw.sock");
    let gw = FakeGateway::default();
    let _server = serve_gateway(gw.clone(), &sock);
    {
        let mut s = gw.script.lock().unwrap();
        s.push_back(Err(tonic::Status::unavailable("gateway closed")));
        s.push_back(Ok(resp(RunTriggerOutcome::Unspecified)));
    }
    let client = GatewayClient::new(Some(sock.clone())).with_timeout(Duration::from_millis(300));
    let err = client.fire(&request("k")).await.unwrap_err();
    assert!(matches!(err, GatewayError::Status { .. }), "{err}");
    let err = client.fire(&request("k")).await.unwrap_err();
    assert!(matches!(err, GatewayError::BadResponse(_)), "{err}");
    *gw.hang.lock().unwrap() = true;
    let err = client.fire(&request("k")).await.unwrap_err();
    assert!(matches!(err, GatewayError::Timeout(_)), "{err}");
}

#[tokio::test]
async fn revoke_sends_the_token_and_reports_a_gateway_error() {
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("gw.sock");
    let gw = FakeGateway::default();
    let _server = serve_gateway(gw.clone(), &sock);
    let client = GatewayClient::new(Some(sock));
    client.revoke(&GrantToken::new(TOKEN)).await.unwrap();
    // Idempotent: a second revoke answers the same.
    client.revoke(&GrantToken::new(TOKEN)).await.unwrap();
    assert_eq!(*gw.revokes.lock().unwrap(), vec![TOKEN.to_string(); 2]);
    *gw.revoke_error.lock().unwrap() = true;
    let err = client.revoke(&GrantToken::new(TOKEN)).await.unwrap_err();
    assert!(matches!(err, GatewayError::Status { .. }), "{err}");
}

#[tokio::test]
async fn connects_per_call_across_a_gateway_restart() {
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("gw.sock");
    let client = GatewayClient::new(Some(sock.clone()));
    // Nothing listening yet.
    let err = client.fire(&request("k")).await.unwrap_err();
    assert!(matches!(err, GatewayError::Connect { .. }), "{err}");

    let gw = FakeGateway::default();
    gw.script
        .lock()
        .unwrap()
        .push_back(Ok(resp(RunTriggerOutcome::Accepted)));
    let server = serve_gateway(gw.clone(), &sock);
    assert!(matches!(
        client.fire(&request("k")).await.unwrap(),
        FireOutcome::Accepted { .. }
    ));

    // The gateway goes away and a new one comes up on the same path: the same client works.
    server.abort();
    let _ = server.await;
    let gw2 = FakeGateway::default();
    gw2.script
        .lock()
        .unwrap()
        .push_back(Ok(resp(RunTriggerOutcome::Duplicate)));
    let _server2 = serve_gateway(gw2, &sock);
    assert!(matches!(
        client.fire(&request("k")).await.unwrap(),
        FireOutcome::Duplicate { .. }
    ));
}

async fn broker_client(sock: &Path) -> HostedBrokerClient<tonic::transport::Channel> {
    let p = sock.to_path_buf();
    let ch = tonic::transport::Endpoint::try_from("http://127.0.0.1")
        .unwrap()
        .connect_with_connector(tower::service_fn(move |_u: http::Uri| {
            let p = p.clone();
            async move {
                tokio::net::UnixStream::connect(p)
                    .await
                    .map(hyper_util::rt::TokioIo::new)
            }
        }))
        .await
        .unwrap();
    HostedBrokerClient::new(ch)
}

#[tokio::test]
async fn the_broker_serves_over_uds_with_a_locked_store() {
    let dir = tempfile::tempdir().unwrap();
    let state = StateLock::open(&dir.path().join("state")).unwrap();
    let store = Arc::new(Store::open(&state.db_path()).unwrap());
    let broker = ScheduleBroker::new(store, GatewayClient::new(None));
    let sock = dir.path().join("b.sock");
    let listener: UnixListener = bind_unix_listener(&sock).unwrap();
    tokio::spawn(serve_unix(listener, broker));

    // A second process on the same state dir is refused while this one holds it.
    assert!(StateLock::open(state.dir()).is_err());

    let mut c = broker_client(&sock).await;
    let tools = c
        .list_tools(ListToolsRequest::default())
        .await
        .unwrap()
        .into_inner();
    assert_eq!(tools.tools.len(), 6);

    let out = c
        .invoke(InvokeRequest {
            tool_name: "schedule_list".into(),
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner();
    let err = out.result.and_then(|r| r.error).unwrap();
    assert_eq!(err.code, VamErrorCode::InvalidArgument as i32);
    assert_eq!(err.message, NO_IDENTITY);
}

fn deny(r: DenyReason) -> RunGrantCheck {
    RunGrantCheck {
        deny_reason: r as i32,
        error: None,
    }
}

#[tokio::test]
async fn check_grants_sends_the_tokens_in_order_and_types_each_answer() {
    let dir = tempfile::tempdir().unwrap();
    let sock = dir.path().join("gw.sock");
    let gw = FakeGateway::default();
    let _server = serve_gateway(gw.clone(), &sock);
    let client = GatewayClient::new(Some(sock.clone()));
    let tokens = [
        GrantToken::new("t1"),
        GrantToken::new("t2"),
        GrantToken::new("t3"),
    ];

    // No answer scripted: the fake says UNIMPLEMENTED, as an older vamd does.
    let err = client.check_grants(&tokens).await.unwrap_err();
    assert!(err.is_unimplemented(), "{err}");

    *gw.checks.lock().unwrap() = Some(Ok(CheckRunGrantsResponse {
        checks: vec![
            RunGrantCheck::default(),
            deny(DenyReason::Revoked),
            RunGrantCheck {
                deny_reason: 0,
                error: Some(ErrorStatus::default()),
            },
        ],
    }));
    let got = client.check_grants(&tokens).await.unwrap();
    assert_eq!(
        got,
        vec![
            GrantCheck::Live,
            GrantCheck::Denied(DenyReason::Revoked),
            GrantCheck::Unknown
        ]
    );
    assert_eq!(
        gw.checked.lock().unwrap().last().unwrap(),
        &vec!["t1".to_string(), "t2".into(), "t3".into()]
    );

    // A count that does not match is a bad answer, never applied.
    *gw.checks.lock().unwrap() = Some(Ok(CheckRunGrantsResponse { checks: vec![] }));
    let err = client.check_grants(&tokens).await.unwrap_err();
    assert!(matches!(err, GatewayError::BadResponse(_)), "{err}");
}

fn row(id: &str) -> vam_schedule::store::NewSchedule {
    vam_schedule::store::NewSchedule {
        schedule_id: id.into(),
        grant_id: format!("rg_{id}"),
        token: GrantToken::new(TOKEN),
        grant_expires_at: 4_000_000_000,
        target_json: "{}".into(),
        message_preview: String::new(),
        owner_user_id: "u".into(),
        creator_agent_urn: "urn:vam:agent:local/a".into(),
        title: "t".into(),
        kind: "cron".into(),
        expression: "0 * * * *".into(),
        timezone: "UTC".into(),
        catch_up: "latest".into(),
        next_fire_at: Some(4_000_000_000),
        now: 0,
    }
}

async fn call(
    c: &mut HostedBrokerClient<tonic::transport::Channel>,
    tool: &str,
    args: serde_json::Value,
) -> serde_json::Value {
    let out = c
        .invoke(InvokeRequest {
            tool_name: tool.into(),
            args: Some(vam_schedule::ops::json_to_struct(&args)),
            caller_context: Some(CallerContext {
                user_id: "u".into(),
                agent_urn: "urn:vam:agent:local/a".into(),
                ..Default::default()
            }),
            ..Default::default()
        })
        .await
        .unwrap()
        .into_inner();
    let r = out.result.unwrap();
    assert!(r.error.is_none(), "{:?}", r.error);
    vam_schedule::ops::struct_to_json(&r.output.unwrap())
}

#[tokio::test]
async fn get_and_list_end_a_revoked_row_on_read_and_stay_quiet_on_an_old_vamd() {
    let dir = tempfile::tempdir().unwrap();
    let gsock = dir.path().join("gw.sock");
    let gw = FakeGateway::default();
    let _server = serve_gateway(gw.clone(), &gsock);
    let store = Arc::new(Store::open_in_memory().unwrap());
    store.insert_schedule(&row("sch_a")).unwrap();
    store.insert_schedule(&row("sch_b")).unwrap();
    let broker = ScheduleBroker::new(store.clone(), GatewayClient::new(Some(gsock)));
    let sock = dir.path().join("b.sock");
    tokio::spawn(serve_unix(bind_unix_listener(&sock).unwrap(), broker));
    let mut c = broker_client(&sock).await;

    // An old vamd: the read answers from the store, and stops asking.
    let got = call(
        &mut c,
        "schedule_get",
        serde_json::json!({"scheduleId": "sch_a"}),
    )
    .await;
    assert_eq!(got["state"], "active");
    assert_eq!(gw.checked.lock().unwrap().len(), 1);
    let again = call(&mut c, "schedule_list", serde_json::json!({})).await;
    assert_eq!(again["schedules"].as_array().unwrap().len(), 2);
    assert_eq!(gw.checked.lock().unwrap().len(), 1, "off until restart");
}

#[tokio::test]
async fn a_read_ends_a_revoked_row_at_once_and_keeps_its_history() {
    let dir = tempfile::tempdir().unwrap();
    let gsock = dir.path().join("gw.sock");
    let gw = FakeGateway::default();
    let _server = serve_gateway(gw.clone(), &gsock);
    let store = Arc::new(Store::open_in_memory().unwrap());
    store.insert_schedule(&row("sch_a")).unwrap();
    store.insert_schedule(&row("sch_b")).unwrap();
    store
        .begin_fire("sch_a", 100, "scheduled", "k", None, 100)
        .unwrap();
    let broker = ScheduleBroker::new(store.clone(), GatewayClient::new(Some(gsock)));
    let sock = dir.path().join("b.sock");
    tokio::spawn(serve_unix(bind_unix_listener(&sock).unwrap(), broker));
    let mut c = broker_client(&sock).await;
    *gw.checks.lock().unwrap() = Some(Ok(CheckRunGrantsResponse {
        checks: vec![deny(DenyReason::Revoked)],
    }));
    let got = call(
        &mut c,
        "schedule_get",
        serde_json::json!({"scheduleId": "sch_a"}),
    )
    .await;
    assert_eq!(got["state"], "revoked");
    assert_eq!(got["enabled"], false);
    assert_eq!(got["nextFireAt"], serde_json::Value::Null);
    assert_eq!(got["fires"].as_array().unwrap().len(), 1, "history kept");
    // List: only the row still active is asked about, and it is live.
    *gw.checks.lock().unwrap() = Some(Ok(CheckRunGrantsResponse {
        checks: vec![RunGrantCheck::default()],
    }));
    let list = call(&mut c, "schedule_list", serde_json::json!({})).await;
    let states: Vec<_> = list["schedules"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| {
            (
                s["scheduleId"].as_str().unwrap().to_string(),
                s["state"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    assert!(states.contains(&("sch_a".into(), "revoked".into())));
    assert!(states.contains(&("sch_b".into(), "active".into())));
    assert_eq!(gw.checked.lock().unwrap().last().unwrap().len(), 1);
}

#[tokio::test]
async fn a_slow_gateway_costs_a_read_at_most_the_budget() {
    use async_trait::async_trait;
    use vam_schedule::fire::Gateway;
    struct Slow;
    #[async_trait]
    impl Gateway for Slow {
        async fn fire(
            &self,
            _r: &vam_schedule::gateway::FireRequest,
        ) -> Result<FireOutcome, GatewayError> {
            unreachable!()
        }
        async fn revoke(&self, _t: &GrantToken) -> Result<(), GatewayError> {
            unreachable!()
        }
        async fn check_grants(&self, _t: &[GrantToken]) -> Result<Vec<GrantCheck>, GatewayError> {
            tokio::time::sleep(Duration::from_secs(30)).await;
            Ok(vec![GrantCheck::Denied(DenyReason::Revoked)])
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open_in_memory().unwrap());
    store.insert_schedule(&row("sch_a")).unwrap();
    let broker = ScheduleBroker::new(store, GatewayClient::new(None)).with_gateway(Arc::new(Slow));
    let sock = dir.path().join("b.sock");
    tokio::spawn(serve_unix(bind_unix_listener(&sock).unwrap(), broker));
    let mut c = broker_client(&sock).await;
    let t = std::time::Instant::now();
    let got = call(
        &mut c,
        "schedule_get",
        serde_json::json!({"scheduleId": "sch_a"}),
    )
    .await;
    assert_eq!(got["state"], "active", "answered from the store as it is");
    assert!(t.elapsed() < Duration::from_secs(5), "{:?}", t.elapsed());
}
