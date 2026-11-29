//! AS-0.1 contract checks: the `App` message and the `app_id` fields keep their
//! field numbers, and the JSON shape is the one clients read and send.

use prost_reflect::DescriptorPool;
use vam_spec::encoding::{json_to_proto, proto_to_json, DESCRIPTOR_POOL};
use vam_spec::v1::*;

fn pool() -> &'static DescriptorPool {
    &DESCRIPTOR_POOL
}

fn number(message: &str, field: &str) -> u32 {
    pool()
        .get_message_by_name(message)
        .unwrap_or_else(|| panic!("missing message {message}"))
        .get_field_by_name(field)
        .unwrap_or_else(|| panic!("missing field {message}.{field}"))
        .number()
}

#[test]
fn app_id_field_numbers_are_locked() {
    assert_eq!(number("vam.v1.Space", "app_id"), 8);
    assert_eq!(number("vam.v1.RunSpec", "app_id"), 14);
    assert_eq!(number("vam.v1.RunStatus", "app_id"), 24);
    assert_eq!(number("vam.v1.CallerContext", "app_id"), 11);
}

#[test]
fn app_field_numbers_are_locked() {
    let fields = [
        "app_id",
        "name",
        "kind",
        "agent_urn",
        "agent_version",
        "owner_user_id",
        "created_at",
        "deactivated_at",
    ];
    for (i, f) in fields.iter().enumerate() {
        assert_eq!(number("vam.v1.App", f), i as u32 + 1, "App.{f}");
    }
    let count = pool()
        .get_message_by_name("vam.v1.App")
        .unwrap()
        .fields()
        .count();
    assert_eq!(count, 8);
}

#[test]
fn app_json_round_trips_with_kind_shared() {
    let json = r#"{"appId":"app_abc","name":"Team","kind":"shared","agentUrn":"urn:vam:agent:x","agentVersion":"1.0.0","ownerUserId":"alice"}"#;
    let app: App = json_to_proto("vam.v1.App", json).unwrap();
    assert_eq!(app.app_id, "app_abc");
    assert_eq!(app.kind, "shared");
    assert!(app.deactivated_at.is_none());
    let out = proto_to_json("vam.v1.App", &app).unwrap();
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["kind"], "shared");
    assert_eq!(v["appId"], "app_abc");
    assert!(v.get("deactivatedAt").is_none());
    let back: App = json_to_proto("vam.v1.App", &out).unwrap();
    assert_eq!(back, app);
}

#[test]
fn empty_app_id_prints_no_app_id() {
    let space = Space {
        space_id: "sp_1".into(),
        ..Default::default()
    };
    let v: serde_json::Value =
        serde_json::from_str(&proto_to_json("vam.v1.Space", &space).unwrap()).unwrap();
    assert!(v.get("appId").is_none());

    let status = RunStatus::default();
    let v: serde_json::Value =
        serde_json::from_str(&proto_to_json("vam.v1.RunStatus", &status).unwrap()).unwrap();
    assert!(v.get("appId").is_none());
}

#[test]
fn run_spec_json_with_app_id_parses() {
    let req: CreateRunRequest =
        json_to_proto("vam.v1.CreateRunRequest", r#"{"spec":{"appId":"app_x"}}"#).unwrap();
    assert_eq!(req.spec.unwrap().app_id, "app_x");
}

#[test]
fn create_app_request_and_list_response_round_trip() {
    let req: CreateAppRequest = json_to_proto(
        "vam.v1.CreateAppRequest",
        r#"{"name":"billing","agentUrn":"urn:vam:agent:x","agentVersion":"1.2.3"}"#,
    )
    .unwrap();
    assert_eq!(req.name, "billing");
    assert_eq!(req.agent_urn, "urn:vam:agent:x");
    assert_eq!(req.agent_version, "1.2.3");
    let out = proto_to_json("vam.v1.CreateAppRequest", &req).unwrap();
    let back: CreateAppRequest = json_to_proto("vam.v1.CreateAppRequest", &out).unwrap();
    assert_eq!(back, req);

    let list = ListAppsResponse {
        apps: vec![App {
            app_id: "app_1".into(),
            kind: "shared".into(),
            ..Default::default()
        }],
        pagination: Some(PaginationResponse {
            next_page_token: "t".into(),
        }),
    };
    let out = proto_to_json("vam.v1.ListAppsResponse", &list).unwrap();
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["apps"][0]["appId"], "app_1");
    assert_eq!(v["pagination"]["nextPageToken"], "t");
    let back: ListAppsResponse = json_to_proto("vam.v1.ListAppsResponse", &out).unwrap();
    assert_eq!(back, list);
}

#[test]
fn app_key_and_reassign_messages_round_trip() {
    let req: CreateAppKeyRequest = json_to_proto(
        "vam.v1.CreateAppKeyRequest",
        r#"{"name":"backend","expiresAt":"2999-01-01T00:00:00Z"}"#,
    )
    .unwrap();
    assert_eq!(req.name, "backend");
    assert_eq!(req.expires_at.as_ref().unwrap().seconds, 32_472_144_000);
    let out = proto_to_json("vam.v1.CreateAppKeyRequest", &req).unwrap();
    let back: CreateAppKeyRequest = json_to_proto("vam.v1.CreateAppKeyRequest", &out).unwrap();
    assert_eq!(back, req);
    let no_expiry: CreateAppKeyRequest =
        json_to_proto("vam.v1.CreateAppKeyRequest", r#"{"name":"b"}"#).unwrap();
    assert!(no_expiry.expires_at.is_none());

    let reassign: ReassignAppRequest = json_to_proto(
        "vam.v1.ReassignAppRequest",
        r#"{"userId":"bob","revokeKeys":true}"#,
    )
    .unwrap();
    assert_eq!(reassign.user_id, "bob");
    assert!(reassign.revoke_keys);

    let resp = ReassignAppResponse {
        app: Some(App {
            app_id: "app_1".into(),
            owner_user_id: "bob".into(),
            ..Default::default()
        }),
        keys: vec![ApiKeyRecord {
            target_kind: "app".into(),
            target_id: "app_1".into(),
            ..Default::default()
        }],
        spaces_moved: 2,
        grants_revoked: 1,
    };
    let out = proto_to_json("vam.v1.ReassignAppResponse", &resp).unwrap();
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(v["app"]["ownerUserId"], "bob");
    assert_eq!(v["keys"][0]["targetKind"], "app");
    assert_eq!(v["spacesMoved"], 2);
    assert_eq!(v["grantsRevoked"], 1);
    let back: ReassignAppResponse = json_to_proto("vam.v1.ReassignAppResponse", &out).unwrap();
    assert_eq!(back, resp);
}
