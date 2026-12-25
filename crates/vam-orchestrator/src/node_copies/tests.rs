use serde_json::{json, Value};

use super::*;
use crate::api::copies_secrets::refuse_recovery_key;
use crate::copies::test_lab::{CopiesLab, DAY, PASSWORD, PASSWORD_NAME};
use crate::data_sets::removals::RemovalKind::App;
use crate::secrets::SecretKind;
use vam_e2e::object_storage::Fault;
use vam_storage::copy_format::RecoveryKey;

/// The settings as a client sends them, with one change.
fn body(lab: &CopiesLab) -> Value {
    let change = lab.change();
    json!({
        "enabled": true, "storage": change.settings.storage,
        "key": { "recipient": change.settings.recipient }, "basedOn": change.based_on,
        "startOver": false, "forgetOlder": [],
    })
}

fn send(lab: &CopiesLab, body: &Value) -> Result<(), Refusal> {
    lab.try_put(&Change::parse(&body.to_string())?)
}

/// Everything VAM keeps about the copies.
fn kept(lab: &CopiesLab) -> String {
    let status = lab.store.copies_status().unwrap();
    format!("{status:?} {:?}", lab.sets())
}

fn field(refusal: Refusal) -> &'static str {
    match refusal {
        Refusal::Invalid { field, .. } => field,
        other => panic!("not a bad field: {other:?}"),
    }
}

#[test]
fn bad_settings_are_refused_and_nothing_changes() {
    let lab = CopiesLab::with_copies();
    let page = lab.app("bills", &[("a", b"1")]);
    lab.good_round();
    let before = (kept(&lab), lab.objects());
    lab.storage.clear_log();
    let long = "a".repeat(201);
    let cases: Vec<(&str, Value, &str)> = vec![
        ("/surprise", json!(1), "body"),
        ("/enabled", json!("yes"), "enabled"),
        ("/enabled", Value::Null, "enabled"),
        ("/basedOn", json!(5), "basedOn"),
        ("/startOver", json!(1), "startOver"),
        ("/forgetOlder", json!("a"), "forgetOlder"),
        ("/forgetOlder", json!(["vam/copies/unknown"]), "forgetOlder"),
        ("/storage", Value::Null, "storage"),
        ("/storage", json!([]), "storage"),
        ("/storage/surprise", json!(1), "storage"),
        (
            "/storage/endpoint",
            json!("http://storage.example"),
            "storage.endpoint",
        ),
        (
            "/storage/endpoint",
            json!("https://storage.example/path"),
            "storage.endpoint",
        ),
        (
            "/storage/endpoint",
            json!("https://storage.example?x=1"),
            "storage.endpoint",
        ),
        (
            "/storage/endpoint",
            json!("https://me:pw@storage.example"),
            "storage.endpoint",
        ),
        (
            "/storage/endpoint",
            json!("https://storage.example#x"),
            "storage.endpoint",
        ),
        (
            "/storage/endpoint",
            json!(" https://storage.example"),
            "storage.endpoint",
        ),
        ("/storage/endpoint", json!("https://"), "storage.endpoint"),
        (
            "/storage/endpoint",
            json!("storage.example"),
            "storage.endpoint",
        ),
        (
            "/storage/endpoint",
            json!("file:///etc/passwd"),
            "storage.endpoint",
        ),
        ("/storage/region", json!(""), "storage.region"),
        ("/storage/region", json!("eu west"), "storage.region"),
        ("/storage/bucket", json!("ab"), "storage.bucket"),
        ("/storage/bucket", json!("Acme"), "storage.bucket"),
        ("/storage/bucket", json!("a..b"), "storage.bucket"),
        ("/storage/bucket", json!("a/b"), "storage.bucket"),
        ("/storage/bucket", json!("-acme"), "storage.bucket"),
        ("/storage/folder", json!(""), "storage.folder"),
        ("/storage/folder", json!("/a"), "storage.folder"),
        ("/storage/folder", json!("a/../b"), "storage.folder"),
        ("/storage/folder", json!("a//b"), "storage.folder"),
        ("/storage/folder", json!("a b"), "storage.folder"),
        ("/storage/folder", json!(long), "storage.folder"),
        ("/storage/accessKeyId", json!("a\nb"), "storage.accessKeyId"),
        ("/storage/accessKeyId", Value::Null, "storage.accessKeyId"),
        (
            "/storage/secretKeyRef",
            json!("storage-password"),
            "storage.secretKeyRef",
        ),
        (
            "/storage/secretKeyRef",
            json!("copies/"),
            "storage.secretKeyRef",
        ),
        (
            "/storage/secretKeyRef",
            json!("copies/not-there"),
            "storage.secretKeyRef",
        ),
        (
            "/storage/secretKeyRef",
            json!(lab.key.lock_key().check_code_name()),
            "storage.secretKeyRef",
        ),
        // The password is for another host.
        (
            "/storage/endpoint",
            json!("https://storage.example"),
            "storage.secretKeyRef",
        ),
        ("/key", json!("age1"), "key"),
        ("/key/recipient", json!("ssh-ed25519 AAAA"), "key.recipient"),
        ("/key/recipient", Value::Null, "key.recipient"),
        ("/key/extra", json!(1), "key"),
        // No check code is stored for it.
        (
            "/key/recipient",
            json!(RecoveryKey::generate().lock_key().to_string()),
            "key.recipient",
        ),
    ];
    for (at, value, wanted) in cases {
        let mut body = body(&lab);
        let (parent, name) = at.rsplit_once('/').unwrap();
        body.pointer_mut(parent).unwrap()[name] = value.clone();
        let refused = send(&lab, &body).expect_err(&format!("{at} {value}"));
        assert_eq!(field(refused), wanted, "{at} {value}");
        assert_eq!((kept(&lab), lab.objects()), before, "{at} {value}");
    }
    for required in ["enabled", "basedOn"] {
        let mut body = body(&lab);
        body.as_object_mut().unwrap().remove(required);
        assert_eq!(field(send(&lab, &body).unwrap_err()), required);
    }
    for text in ["", "[]", "{", "nonsense"] {
        assert_eq!(field(Change::parse(text).unwrap_err()), "body");
    }
    let mut no_key = body(&lab);
    no_key["key"] = Value::Null;
    assert!(matches!(send(&lab, &no_key), Err(Refusal::KeyMissing)));
    assert!(lab.storage.log().is_empty(), "the storage was asked");

    // One that passes every check and fails its test on the storage.
    lab.storage
        .before(|r| (r.method == "DELETE").then(|| Fault::Answer(403, "AccessDenied".into())));
    let mut elsewhere = body(&lab);
    elsewhere["storage"]["folder"] = json!("vam/elsewhere");
    let Err(Refusal::TestFailed(error)) = send(&lab, &elsewhere) else {
        panic!("not a failed test");
    };
    assert_eq!(error.code, Code::CantDelete);
    assert_eq!(kept(&lab), before.0);
    lab.storage.no_hook();
    lab.assert_copied(&page);
}

/// Turning off needs neither password nor check code, and asks nobody.
#[test]
fn copies_can_always_be_turned_off() {
    let lab = CopiesLab::with_copies();
    let page = lab.app("bills", &[("a", b"1")]);
    lab.good_round();
    let set = lab.current().name;
    lab.sql("DELETE FROM host_secrets");
    lab.storage.clear_log();
    let mut off = body(&lab);
    off["enabled"] = json!(false);
    send(&lab, &off).unwrap();
    // Also with nothing else in the form. The set stays.
    let mut bare = json!({ "enabled": false, "storage": null, "key": null });
    bare["basedOn"] = json!(lab.change().based_on);
    send(&lab, &bare).unwrap();
    assert!(lab.storage.log().is_empty());
    assert_eq!(lab.view()["state"], "off");
    lab.save(&page, &[("a", b"2")]);
    lab.round();
    assert!(lab.storage.log().is_empty(), "copies are off");
    lab.put_password();
    lab.put_code(&lab.key);
    lab.turn_on();
    lab.good_round();
    assert_eq!(lab.current().name, set, "the same set goes on");
    lab.assert_copied(&page);
}

#[test]
fn an_old_form_never_brings_back_an_old_key() {
    let mut lab = CopiesLab::with_copies();
    let old_form = body(&lab);
    lab.new_key();
    let now = kept(&lab);
    assert!(matches!(
        send(&lab, &old_form),
        Err(Refusal::SettingsChanged)
    ));
    let mut never_read = old_form.clone();
    never_read["basedOn"] = Value::Null;
    assert!(matches!(
        send(&lab, &never_read),
        Err(Refusal::SettingsChanged)
    ));
    assert_eq!(kept(&lab), now);
    // Two changes in one second still have two times, so of two people one is refused.
    let (first, second) = (lab.change(), lab.change());
    lab.try_put(&first).unwrap();
    assert!(matches!(
        lab.try_put(&second),
        Err(Refusal::SettingsChanged)
    ));
}

#[test]
fn every_change_is_in_the_audit_log_without_secrets() {
    let mut lab = CopiesLab::new();
    let digest = |changed: &[&str], enabled: bool, key: &RecoveryKey| {
        let key = key.lock_key().to_string();
        let facts = json!({ "changed": changed, "enabled": enabled, "recipient": key });
        crate::copies::facts::digest(&facts).unwrap()
    };
    // The log keeps a checksum of what was said, so a secret in it would change it.
    let mut wanted = Vec::new();
    lab.turn_on();
    wanted.push(digest(
        &["turned_on", "place", "access", "key"],
        true,
        &lab.key,
    ));
    lab.turn_on();
    lab.turn_off();
    wanted.push(digest(&["turned_off"], false, &lab.key));
    lab.turn_on();
    wanted.push(digest(&["turned_on"], true, &lab.key));
    lab.new_key();
    wanted.push(digest(&["key"], true, &lab.key));
    let old = lab.current().path();
    lab.put(|change| change.start_over = true);
    wanted.push(digest(&["started_over"], true, &lab.key));
    lab.put(|change| change.forget_older = vec![old]);
    wanted.push(digest(&["forgot_older"], true, &lab.key));
    lab.put(|change| change.settings.storage.as_mut().unwrap().region = "eu-1".into());
    wanted.push(digest(&["access"], true, &lab.key));
    let folder = |change: &mut Change| {
        let storage = change.settings.storage.as_mut().unwrap();
        (storage.region, storage.folder) = ("eu-1".into(), "other".into());
    };
    lab.put(folder);
    wanted.push(digest(&["place"], true, &lab.key));
    assert_eq!(lab.audit(AUDIT_CHANGED), wanted);
    assert_eq!(lab.audit_users(AUDIT_CHANGED), ["operator"]);
}

#[test]
fn a_check_code_of_another_key_is_refused() {
    let lab = CopiesLab::new();
    let other = RecoveryKey::generate();
    let (public, kind) = (other.lock_key(), SecretKind::Egress);
    let name = public.check_code_name();
    let code = other.check_code().to_hex();
    let ours = lab.key.lock_key();
    for value in [
        format!("{ours}:{code}"),
        format!("{public}"),
        format!("{public}:"),
        format!("{public}:{}", &code[1..]),
        format!("{public}:{code}0"),
        format!("{public}:{}", "g".repeat(64)),
        code.clone(),
    ] {
        lab.vault
            .put_copies_secret(&name, &value, kind, &[], None)
            .unwrap();
        let mut change = lab.change();
        change.settings.recipient = Some(public.to_string());
        let refused = lab.try_put(&change).unwrap_err();
        assert_eq!(field(refused), "key.recipient", "{value}");
    }
    assert!(lab.storage.log().is_empty());
    assert!(lab.store.copies_status().unwrap().is_none());
}

/// Making a key stores the check code first and then saves the settings. A cut between the two
/// leaves everything with the old key.
#[test]
fn a_half_made_key_change_changes_nothing() {
    let lab = CopiesLab::with_copies();
    let page = lab.app("bills", &[("a", b"1")]);
    lab.good_round();
    let before = kept(&lab);
    let next = RecoveryKey::generate();
    lab.put_code(&next);
    assert_eq!(kept(&lab), before);
    lab.save(&page, &[("a", b"2")]);
    lab.good_round();
    lab.assert_copied(&page);
    assert_eq!(lab.sets().len(), 1);
    // The test of the storage fails: still the old key.
    lab.storage.before(|_| Some(Fault::Silence));
    let mut change = lab.change();
    change.settings.recipient = Some(next.lock_key().to_string());
    assert!(matches!(lab.try_put(&change), Err(Refusal::TestFailed(_))));
    lab.storage.no_hook();
    lab.good_round();
    lab.assert_copied(&page);
    // Again from the start, with yet another key.
    let mut lab = lab;
    lab.new_key();
    lab.good_round();
    lab.assert_copied(&page);
}

#[test]
fn a_recovery_key_in_any_field_is_refused_and_never_repeated() {
    let lab = CopiesLab::with_copies();
    let key = crate::copies::test_lab::secret(&lab.key);
    for text in [key.clone(), key.to_ascii_lowercase(), format!(" x{key} ")] {
        for at in [
            "/storage/endpoint",
            "/storage/folder",
            "/storage/secretKeyRef",
            "/storage/accessKeyId",
            "/key/recipient",
            "/basedOn",
            "/surprise",
        ] {
            let mut body = body(&lab);
            let (parent, name) = at.rsplit_once('/').unwrap();
            body.pointer_mut(parent).unwrap()[name] = json!(text);
            for body in [
                body.to_string(),
                body.to_string().replacen('-', "\\u002d", 2),
            ] {
                let Err(error) = refuse_recovery_key(&body) else {
                    panic!("{at} took it");
                };
                let said = format!("{error:?}").to_ascii_uppercase();
                assert!(!said.contains(&key[20..40].to_ascii_uppercase()), "{said}");
            }
        }
    }
}

/// A `PUT` that changes the place keeps what was deleted before it in mind (DS-R636).
#[test]
fn old_files_and_waiting_deletes_show_in_the_answer() {
    let lab = CopiesLab::with_copies();
    let page = lab.app("bills", &[("a", b"1")]);
    lab.good_round();
    lab.storage.keep_old_files(true);
    lab.turn_on();
    assert_eq!(lab.view()["storageKeepsOldFiles"], true);
    lab.delete(&page, App);
    assert_eq!(lab.view()["deletionsWaiting"], 1);
    lab.time_passes(DAY);
    lab.good_round();
    assert_eq!(lab.view()["deletionsWaiting"], 0);
    let view = lab.view().to_string();
    assert!(!view.contains(PASSWORD) && view.contains(PASSWORD_NAME));
}
