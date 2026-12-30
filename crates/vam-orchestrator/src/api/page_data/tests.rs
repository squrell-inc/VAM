use serde_json::json;

use super::*;
use crate::data_sets::moving::NO_LIMITS;
use crate::data_sets::test_node::Node;
use crate::data_sets::tests::{files, SPACE};
use crate::data_sets::{histories, State, HISTORY_WAIT};
use crate::page_calls::{status, Begun, Finish, NewCall};
use crate::page_data::{Changer, Restored};
use vam_storage::{Cause, DataInput, VersionFacts};

/// The answer of the list for its owner, or the status, `errorCode` and `reason`.
fn list_with(node: &Node, page: &str, query: &PageQuery) -> Result<Value, (u16, String, Value)> {
    let row = node.store.get_page_any_owner(page).unwrap().unwrap();
    let (size, before) = (query.size().unwrap(), before(query).unwrap());
    let listing = looking::list(&node.store, &node.layout, &row, size, before);
    listing.map(list_body).map_err(|e| told(node, e))
}

fn list_of(node: &Node, page: &str) -> Result<Value, (u16, String, Value)> {
    list_with(node, page, &PageQuery::default())
}

fn told(node: &Node, refusal: Refusal) -> (u16, String, Value) {
    let reply = refusal.reply(&node.store, "alice");
    let reason = reply.body.get("reason").cloned().unwrap_or_default();
    let code = reply.error_code().unwrap().to_string();
    (reply.http_status, code, reason)
}

fn unavailable<T>(reason: &str) -> Result<T, (u16, String, Value)> {
    Err((503, "app_data_unavailable".into(), json!(reason)))
}

fn page_missing<T>() -> Result<T, (u16, String, Value)> {
    Err((404, "page_not_found".into(), Value::Null))
}

/// Adds a version with these facts.
fn save(node: &Node, page: &str, n: u8, cause: Cause, who: &str, press: Option<&str>) {
    let ws = tempfile::tempdir().unwrap();
    std::fs::create_dir(ws.path().join("d")).unwrap();
    std::fs::write(ws.path().join("d/a"), [n; 10]).unwrap();
    let input = DataInput::Folder {
        workspace: ws.path(),
        folder: "d",
    };
    let facts = VersionFacts {
        at_ms: 1_798_070_400_000 + i64::from(n) * 1000,
        cause,
        who: who.into(),
        press: press.map(str::to_string),
        app_version: Some("1".into()),
    };
    let mut history = histories(&node.layout).open(page, HISTORY_WAIT).unwrap();
    history.save(&input, &NO_LIMITS, &facts).unwrap();
}

/// A press on `page` that ended with `ended`; its id.
fn press(node: &Node, page: &str, action: &str, ended: &str) -> String {
    press_by(node, page, action, ended, None)
}

fn press_by(node: &Node, page: &str, action: &str, ended: &str, agent_run: Option<&str>) -> String {
    let call = NewCall {
        page_id: page,
        version: 1,
        space_id: SPACE,
        user_id: "alice",
        action,
        key: None,
        input_sha256: "",
        input_bytes: 0,
        agent_run,
    };
    let Begun::New { call_id } = node.store.begin_app_call(&call).unwrap() else {
        panic!("a new call");
    };
    let end = Finish {
        status: ended,
        error_code: None,
        exit_code: None,
        stderr_tail: None,
        session_id: None,
        cold_start: false,
        release_key: false,
    };
    let reply = Reply::ok(json!({}));
    node.store.finish_app_call(&call_id, &end, &reply).unwrap();
    call_id
}

#[test]
fn the_list_has_every_field_of_the_contract() {
    let (node, page) = Node::with_bills(&[("a", b"one")]);
    let call = press(&node, &page, "add", status::OK);
    save(&node, &page, 2, Cause::Press, "alice", Some(&call));
    save(&node, &page, 3, Cause::AgentEdit, "run-7", None);
    save(&node, &page, 4, Cause::AgentEdit, "vam", None);
    let row = node.store.get_page_any_owner(&page).unwrap().unwrap();
    let back = Changer::new(&node.store, &node.layout).go_back(&row, 1, "alice");
    assert_eq!(back.unwrap().version, 5);

    let mut body = list_of(&node, &page).unwrap();
    let since = body["stateSince"].as_str().unwrap();
    assert!(since.ends_with('Z') && since.len() == 20, "{since}");
    let versions = body["versions"].take();
    let bytes = std::fs::metadata(node.history_path(&page)).unwrap().len();
    assert_eq!(
        body,
        json!({
            "state": "safe",
            "stateReason": null,
            "stateSince": body["stateSince"],
            "currentVersion": 5,
            "sizeBytes": 3,
            "historyBytes": bytes,
            "versions": null,
            "pagination": { "nextPageToken": "" },
        })
    );
    let user = json!({ "kind": "user", "userId": "alice", "displayName": "" });
    let short = |v: &Value| {
        let of = |key: &str| v[key].clone();
        (of("version"), of("cause"), of("by"), of("action"))
    };
    let have: Vec<_> = versions.as_array().unwrap().iter().map(short).collect();
    let vam = json!({ "kind": "vam" });
    let agent = json!({ "kind": "agent", "runId": "run-7" });
    let want = [
        (json!(5), json!("went_back"), user.clone(), Value::Null),
        (json!(4), json!("agent_edit"), vam.clone(), Value::Null),
        (json!(3), json!("agent_edit"), agent, Value::Null),
        (json!(2), json!("press"), user.clone(), json!("add")),
        (json!(1), json!("moved_in"), vam, Value::Null),
    ];
    assert_eq!(have, want);
    assert_eq!(
        versions[3],
        json!({
            "version": 2,
            "createdAt": "2026-12-24T00:00:02Z",
            "cause": "press",
            "by": user,
            "action": "add",
            "pageVersion": 1,
            "sizeBytes": 10,
        })
    );
    // Not saved: the reason the register has.
    let failed = node.store.set_data_set_state(
        &page,
        State::NotSaved,
        Some(crate::data_sets::Reason::OverBytes),
    );
    failed.unwrap();
    let body = list_of(&node, &page).unwrap();
    assert_eq!(body["state"], "not_saved");
    assert_eq!(body["stateReason"], "over_bytes");
}

/// FA-R76: after a publish the change of the tables is the agent's run, before a press VAM's. It
/// names no action.
#[test]
fn changed_tables_are_by_the_agent_that_published_or_by_vam() {
    let (node, page) = Node::with_bills(&[("a", b"one")]);
    save(&node, &page, 2, Cause::TablesChanged, "run-7", None);
    save(&node, &page, 3, Cause::TablesChanged, "vam", None);

    let body = list_of(&node, &page).unwrap();

    let told = |i: usize| {
        let version = &body["versions"][i];
        let of = |key: &str| version[key].clone();
        (of("cause"), of("by"), of("action"))
    };
    let cause = json!("tables_changed");
    let vam = json!({ "kind": "vam" });
    let agent = json!({ "kind": "agent", "runId": "run-7" });
    assert_eq!(told(0), (cause.clone(), vam, Value::Null));
    assert_eq!(told(1), (cause, agent, Value::Null));
    let row = node.store.get_page_any_owner(&page).unwrap().unwrap();
    let look = looking::look(&node.store, &node.layout, &row, "", 3);
    assert_eq!(look.unwrap().data["cause"], "tables_changed");
}

#[test]
fn paging_is_stable_while_versions_come_and_go() {
    let (node, page) = Node::with_bills(&[("a", b"one")]);
    for n in 2..=7 {
        save(&node, &page, n, Cause::Press, "alice", None);
    }
    let numbers = |body: &Value| -> Vec<u64> {
        let list = body["versions"].as_array().unwrap().iter();
        list.map(|v| v["version"].as_u64().unwrap()).collect()
    };
    let next = |token: &Value| {
        let query = PageQuery {
            page_size: Some("3".into()),
            page_token: token.as_str().map(str::to_string),
        };
        list_with(&node, &page, &query).unwrap()
    };
    let first = next(&Value::Null);
    assert_eq!(numbers(&first), [7, 6, 5]);
    // A new version, and an old one that is thinned, one shown and one not.
    save(&node, &page, 8, Cause::Press, "alice", None);
    let conn = rusqlite::Connection::open(node.history_path(&page)).unwrap();
    conn.execute("DELETE FROM version WHERE n IN (3, 5)", [])
        .unwrap();
    drop(conn);
    let second = next(&first["pagination"]["nextPageToken"]);
    assert_eq!(numbers(&second), [4, 2, 1]);
    assert_eq!(second["currentVersion"], 8);
    assert_eq!(second["pagination"]["nextPageToken"], "");
}

/// The newest version's cause and action in the list.
fn newest(node: &Node, page: &str) -> (String, Value) {
    let body = list_of(node, page).unwrap();
    let first = &body["versions"][0];
    let cause = first["cause"].as_str().unwrap().to_string();
    (cause, first["action"].clone())
}

#[test]
fn a_press_is_named_and_a_failed_one_is_labelled() {
    let (node, page) = Node::with_bills(&[("a", b"one")]);
    for (n, ended, cause) in [
        (2, status::OK, "press"),
        (3, status::APP_ERROR, "failed_press"),
        (4, status::FAILED, "failed_press"),
        (5, status::TIMEOUT, "failed_press"),
    ] {
        let call = press(&node, &page, "add", ended);
        save(&node, &page, n, Cause::Press, "alice", Some(&call));
        let told = (cause.to_string(), json!("add"));
        assert_eq!(newest(&node, &page), told, "{ended}");
        // The row of the press is thrown away after a while.
        let conn = node.store.connection.lock().unwrap();
        conn.execute("DELETE FROM page_app_calls", []).unwrap();
        drop(conn);
        assert_eq!(newest(&node, &page), ("press".to_string(), Value::Null));
    }
}

#[test]
fn a_press_by_an_agent_names_its_run() {
    let (node, page) = Node::with_bills(&[("a", b"one")]);
    for (n, ended) in [(2, status::OK), (3, status::APP_ERROR)] {
        let call = press_by(&node, &page, "add", ended, Some("run-7"));
        save(&node, &page, n, Cause::Press, "alice", Some(&call));
        let body = list_of(&node, &page).unwrap();
        let by = &body["versions"][0]["by"];
        assert_eq!(*by, json!({ "kind": "agent", "runId": "run-7" }), "{ended}");
    }
}

#[test]
fn another_apps_button_is_never_named() {
    let (node, page) = Node::with_bills(&[("a", b"one")]);
    let other = node.publish("other", None);
    let call = press(&node, &other, "secret-button", status::APP_ERROR);
    save(&node, &page, 2, Cause::Press, "alice", Some(&call));
    assert_eq!(newest(&node, &page), ("press".to_string(), Value::Null));
}

#[test]
fn an_emptied_version_is_not_called_a_new_app() {
    let node = Node::new();
    let page = node.publish("bills", Some("data"));
    node.set_head(&files(&[("notes.md", b"n")]));
    node.move_all();
    assert_eq!(newest(&node, &page).0, "new_app");
    save(&node, &page, 2, Cause::Press, "alice", None);
    let root = Asker {
        user_id: "root".into(),
        as_admin: true,
    };
    let changer = Changer::new(&node.store, &node.layout);
    changer.delete(&page, RemovalKind::Data, &root).unwrap();
    let body = list_of(&node, &page).unwrap();
    assert_eq!(body["versions"].as_array().unwrap().len(), 1);
    assert_eq!(body["versions"][0]["cause"], "emptied");
    assert_eq!(body["versions"][0]["by"]["userId"], "root");
    assert_eq!(body["sizeBytes"], 0);
}

#[test]
fn a_damaged_history_lists_what_it_can() {
    let (node, page) = Node::with_bills(&[("a", b"one")]);
    save(&node, &page, 2, Cause::Press, "alice", None);
    // Something found a block that is wrong. The versions can still be listed.
    let damaged = Some(crate::data_sets::Reason::Damaged);
    node.store
        .set_data_set_state(&page, State::Unreadable, damaged)
        .unwrap();
    let body = list_of(&node, &page).unwrap();
    let told = (
        &body["state"],
        &body["stateReason"],
        &body["currentVersion"],
    );
    assert_eq!(told, (&json!("unreadable"), &json!("damaged"), &json!(2)));
    assert_eq!(body["versions"].as_array().unwrap().len(), 2);
    // The file can't be opened, whatever the row says.
    node.store
        .set_data_set_state(&page, State::Safe, None)
        .unwrap();
    node.damage(&page);
    let nothing = |reason: &str| {
        let body = list_of(&node, &page).unwrap();
        assert_eq!(body["state"], "unreadable");
        assert_eq!(body["stateReason"], reason);
        assert_eq!(body["currentVersion"], Value::Null);
        assert_eq!(body["versions"], json!([]));
    };
    nothing("damaged");
    std::fs::remove_file(node.history_path(&page)).unwrap();
    nothing("history_missing");
}

#[test]
fn an_app_that_is_not_moved_yet_is_not_shown_as_empty() {
    let node = Node::new();
    let page = node.publish("bills", Some("data"));
    node.set_head(&files(&[("apps/bills/data/a", b"one")]));
    let all = |page: &str, reason: &str| {
        let row = node.store.get_page_any_owner(page).unwrap().unwrap();
        assert_eq!(list_of(&node, page), unavailable(reason));
        let look = looking::look(&node.store, &node.layout, &row, "", 1);
        assert_eq!(
            look.map(|_| ()).map_err(|e| told(&node, e)),
            unavailable(reason)
        );
        let back = Changer::new(&node.store, &node.layout).can_go_back(&row, 1);
        assert_eq!(back.map_err(|e| told(&node, e)), unavailable(reason));
    };
    all(&page, "not_moved");
    node.store.note_move(&page, true);
    all(&page, "move_failed");
    node.store.note_move(&page, false);
    all(&page, "not_moved");
    let inner = node.publish("bills/data/sub", Some("in"));
    all(&page, "overlap");
    all(&inner, "overlap");
}

#[test]
fn bad_requests_and_apps_without_data_are_refused() {
    for body in [
        "",
        "[]",
        "{}",
        "{\"version\":0}",
        "{\"version\":-1}",
        "{\"version\":1.5}",
        "{\"version\":\"1\"}",
        "{\"version\":null}",
        "{\"version\":1e99}",
    ] {
        assert_eq!(asked_version(body.as_bytes()), None, "{body}");
    }
    assert_eq!(asked_version(b"{\"version\":90}"), Some(90));
    let query = |size: Option<&str>, token: Option<String>| PageQuery {
        page_size: size.map(str::to_string),
        page_token: token,
    };
    assert!(query(Some("-1"), None).size().is_err());
    for token in [
        "x".to_string(),
        paging::token("runs", &["1".into()]),
        paging::token(TOKEN, &["-1".into()]),
        paging::token(TOKEN, &["x".into()]),
    ] {
        assert!(
            before(&query(None, Some(token.clone()))).is_err(),
            "{token}"
        );
    }
    // An app that never had data, and one whose folder is a link.
    let node = Node::new();
    let plain = node.publish("plain", None);
    assert_eq!(list_of(&node, &plain), page_missing());
    let row = node.store.get_page_any_owner(&plain).unwrap().unwrap();
    let changer = Changer::new(&node.store, &node.layout);
    let look = looking::look(&node.store, &node.layout, &row, "", 1);
    assert_eq!(look.map(|_| ()).map_err(|e| told(&node, e)), page_missing());
    let refused =
        |r: Result<(), Refusal>| assert_eq!(r.map_err(|e| told(&node, e)), page_missing());
    refused(changer.can_go_back(&row, 1));
    refused(changer.target(&row, RemovalKind::Data).map(|_| ()));
}

#[test]
fn a_repeated_restore_answers_the_same_version() {
    let (node, page) = Node::with_bills(&[("a", b"one")]);
    save(&node, &page, 2, Cause::Press, "alice", None);
    let row = node.store.get_page_any_owner(&page).unwrap().unwrap();
    let changer = Changer::new(&node.store, &node.layout);
    for changed in [true, false, false] {
        let done = changer.go_back(&row, 1, "alice").unwrap();
        assert_eq!(
            done,
            Restored {
                version: 3,
                changed
            }
        );
    }
}
