use serde_json::{json, Value};
use vam_e2e::object_storage::{Fault, ObjectStorage};
use vam_storage::copy_format::RecoveryKey;

use crate::api::tests::{Api, ADMIN, MEMBER, NARROW, OPERATOR};
use crate::copies::test_lab::{secret, BUCKET, FOLDER, PASSWORD, PASSWORD_NAME};
use crate::secrets::SecretKind;

const ROUTE: &str = "/v1/node/copies";

struct Ready {
    api: Api,
    storage: ObjectStorage,
    body: Value,
}

fn ready() -> Ready {
    let api = Api::new();
    let storage = ObjectStorage::start().unwrap();
    let key = RecoveryKey::generate();
    let public = key.lock_key();
    let there = ["127.0.0.1".to_string()];
    let put = |name: &str, value: &str| {
        let kind = SecretKind::Egress;
        let put = api.vault.put_copies_secret(name, value, kind, &there, None);
        put.unwrap();
    };
    put(PASSWORD_NAME, PASSWORD);
    let code = format!("{public}:{}", key.check_code().to_hex());
    put(&public.check_code_name(), &code);
    let body = json!({
        "enabled": true,
        "storage": {
            "endpoint": format!("https://127.0.0.1:{}", storage.port), "region": "auto",
            "bucket": BUCKET, "folder": FOLDER, "accessKeyId": "AK123",
            "secretKeyRef": PASSWORD_NAME,
        },
        "key": { "recipient": public.to_string() },
        "basedOn": null,
    });
    Ready { api, storage, body }
}

#[tokio::test]
async fn an_org_admin_never_sees_address_bucket_key_or_storage_code() {
    let Ready { api, storage, body } = ready();
    let (status, before) = api.call(OPERATOR, "GET", ROUTE, &Value::Null).await;
    assert_eq!(status, 200);
    let nothing = json!({
        "enabled": false, "state": "off", "stateSince": null, "lastCopyAt": null, "appsCopied": 0,
        "appsWaiting": 0, "deletionsWaiting": 0, "lastError": null, "problems": [],
        "storageKeepsOldFiles": false, "storage": null, "key": null, "olderCopies": [],
        "updatedAt": null,
    });
    assert_eq!(before, nothing);
    for key in [NARROW, ADMIN, MEMBER] {
        assert_eq!(api.call(key, "PUT", ROUTE, &body).await.0, 403);
    }
    assert!(storage.log().is_empty());
    let (status, full) = api.call(OPERATOR, "PUT", ROUTE, &body).await;
    assert_eq!(status, 200, "{full}");
    assert_eq!(full["state"], "working");
    assert_eq!(full["storage"], body["storage"]);
    assert_eq!(full["key"], body["key"]);
    // A failed round, with a word of the storage's own.
    let error = json!({ "code": "refused", "at": 1000, "storageCode": "AccessDenied" });
    {
        let conn = api.store.connection.lock().unwrap();
        let set = "UPDATE node_copies_settings SET last_error = ?1";
        conn.execute(set, [error.to_string()]).unwrap();
    }
    let (_, full) = api.call(OPERATOR, "GET", ROUTE, &Value::Null).await;
    assert_eq!(full["lastError"]["storageCode"], "AccessDenied");

    for key in [ADMIN, NARROW] {
        let (status, part) = api.call(key, "GET", ROUTE, &Value::Null).await;
        assert_eq!(status, 200);
        let mut wanted = full.clone();
        let fields = wanted.as_object_mut().unwrap();
        for name in ["storage", "key", "olderCopies"] {
            fields.remove(name).unwrap();
        }
        wanted["lastError"]
            .as_object_mut()
            .unwrap()
            .remove("storageCode");
        assert_eq!(part, wanted);
        let text = part.to_string();
        for word in [
            "127.0.0.1",
            BUCKET,
            FOLDER,
            "AK123",
            "age1",
            "copies/",
            "AccessDenied",
        ] {
            assert!(!text.contains(word), "{word} in {text}");
        }
    }
    assert_eq!(api.call(MEMBER, "GET", ROUTE, &Value::Null).await.0, 403);
}

/// The table of statuses.
#[tokio::test]
async fn every_refusal_has_its_status_and_code() {
    let Ready { api, storage, body } = ready();
    let put = |change: Value| {
        let mut body = body.clone();
        for (name, value) in change.as_object().unwrap() {
            body[name] = value.clone();
        }
        body
    };
    let bad = put(json!({ "surprise": 1 }));
    let (status, answer) = api.call(OPERATOR, "PUT", ROUTE, &bad).await;
    let code = |answer: &Value| answer["errorCode"].clone();
    assert_eq!(
        (status, code(&answer)),
        (400, json!("input_invalid")),
        "{answer}"
    );
    assert!(answer.to_string().contains("\"field\""), "{answer}");
    // The recovery key itself is refused before anything else looks at the body.
    let secret = secret(&RecoveryKey::generate());
    let with_key = put(json!({ "surprise": secret }));
    let (status, answer) = api.call(OPERATOR, "PUT", ROUTE, &with_key).await;
    assert_eq!(status, 400);
    assert!(
        answer["errorCode"].is_null() && answer["field"].is_null(),
        "{answer}"
    );
    assert!(answer.to_string().contains("recovery key"), "{answer}");
    assert!(!answer.to_string().contains(&secret));
    let no_key = put(json!({ "key": null }));
    let (status, answer) = api.call(OPERATOR, "PUT", ROUTE, &no_key).await;
    assert_eq!(
        (status, code(&answer)),
        (409, json!("copies_key_missing")),
        "{answer}"
    );
    let old = put(json!({ "basedOn": "2026-12-24T17:00:00Z" }));
    let (status, answer) = api.call(OPERATOR, "PUT", ROUTE, &old).await;
    assert_eq!(
        (status, code(&answer)),
        (409, json!("copies_settings_changed")),
        "{answer}"
    );
    assert!(storage.log().is_empty());
    storage.before(|_| Some(Fault::Answer(403, "AccessDenied".into())));
    let (status, answer) = api.call(OPERATOR, "PUT", ROUTE, &body).await;
    assert_eq!(
        (status, code(&answer)),
        (422, json!("copies_test_failed")),
        "{answer}"
    );
    let text = answer.to_string();
    assert!(text.contains("\"reason\":\"refused\""), "{text}");
    assert!(text.contains("\"storageCode\":\"AccessDenied\""), "{text}");
    assert!(!text.contains("127.0.0.1") && !text.contains(PASSWORD));
    let (_, now) = api.call(OPERATOR, "GET", ROUTE, &Value::Null).await;
    assert_eq!(now["state"], "off");
}
