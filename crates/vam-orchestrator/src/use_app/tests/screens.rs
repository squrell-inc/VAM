//! `use_app` at a place of an app with screens (full-apps FA-R396, FA-R397): what is checked
//! before the machine is asked. The reading itself is in the scenario
//! `an-agent-reads-one-screen-of-an-app`.

use super::*;

const CLUB: &str = "apps/club";

fn club() -> Value {
    json!({
        "v": 1, "format": "blocks/1", "page": "app.blocks",
        "handler": { "command": ["vam:app"], "timeoutSecs": 3 },
        "actions": { "add": { "askFirst": false, "input": {} } },
        "schema": { "type": "object" },
        "screens": {
            "people": { "title": "People", "menu": true, "values": {} },
            "person": { "title": "Person", "menu": false, "values": {
                "id": { "type": "integer", "required": true }
            } }
        },
        "first": "people"
    })
}

/// Publishes an app made of files, with the routes of `page_json`.
fn publish_club(w: &World, page_json: &Value) -> String {
    let space_id = space(w);
    let files = vec![("page.json".to_string(), page_json.to_string().into_bytes())];
    let stored = crate::page_publish::store_files(&layout(), &space_id, &files, 0).unwrap();
    let path = format!("{CLUB}/app.blocks");
    let published = w
        .store
        .publish_page_version(&crate::pages::NewVersion {
            owner_user_id: LOCAL_USER_ID,
            space_id: &space_id,
            path: &path,
            kind: "app",
            title: "Club",
            size: None,
            refresh_note: None,
            agent_urn: AGENT,
            agent_version: "1.0.0",
            thread_id: "",
            manifest_hash: &stored.manifest_hash,
            source_manifest: None,
            run_id: "run-publish",
            call_id: "call-publish",
            bytes_total: 1,
            published_by: None,
            made_from: None,
            asset_count: 0,
            clean_report: "{}",
        })
        .unwrap();
    published.page_id
}

fn person(id: Value) -> Value {
    json!({ "screen": "person", "values": { "id": id } })
}

fn read_at(at: Value) -> Value {
    json!({ "app": CLUB, "at": at })
}

fn add_at(at: Value) -> Value {
    json!({ "app": CLUB, "button": "add", "at": at })
}

#[test]
fn at_is_a_screen_and_its_values() {
    let parsed = parse(&to_args(&read_at(person(json!(1))))).unwrap();
    let Request::Read { at: Some(at), .. } = parsed else {
        panic!("{parsed:?}")
    };
    assert_eq!(at["screen"], "person");
    for (args, says) in [
        (json!({ "at": { "screen": "people" } }), "`at` needs `app`"),
        (read_at(json!("person")), "`at` must be a map"),
        (
            read_at(json!({ "screen": "people", "back": true })),
            "`at` must be a map",
        ),
        (
            json!({ "app": CLUB, "query": "SELECT 1", "at": { "screen": "people" } }),
            "`query` goes with `app` alone",
        ),
    ] {
        let refused = parse(&to_args(&args)).unwrap_err();
        assert!(refused.contains(says), "{refused}");
    }
}

#[tokio::test]
async fn a_wrong_place_is_refused_before_any_card_and_any_row() {
    let w = desk(&[(RULE, Ask)]);
    publish_club(&w, &club());
    publish_app(&w, CASH, "Petty cash", &manifest(cash_actions()));
    let none = json!({ "screen": "people" });
    for (i, (args, says)) in [
        (
            read_at(json!({ "screen": "nobody" })),
            "at.screen is not a screen of this app",
        ),
        (read_at(person(json!("Ada"))), "at.values.id"),
        (add_at(json!({ "screen": "person" })), "at.values.id"),
        (
            json!({ "app": CASH, "at": none }),
            "this app has no screens",
        ),
        (
            json!({ "app": CASH, "button": "add", "values": { "amount": 1 }, "at": none }),
            "this app has no screens",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let pressing = args.get("button").is_some();
        let (answer, failed) = call(&w, &format!("c{i}"), args).await;
        assert!(failed && answer.starts_with("input_invalid: "), "{answer}");
        assert!(answer.contains(says), "{answer}");
        assert_eq!(
            answer.ends_with("; nothing was pressed"),
            pressing,
            "{answer}"
        );
    }
    assert_eq!(rows(&w), 0);
    assert_eq!(count(&w, "SELECT COUNT(*) FROM hitl_pending"), 0);
}

#[tokio::test]
async fn a_read_without_a_place_names_the_screens_and_needs_no_machine() {
    let w = desk(&[]);
    publish_club(&w, &club());
    sql(&w, "UPDATE sessions SET observed_state = 'PAUSED'", []);
    let (read, failed) = call(&w, "c1", json!({ "app": CLUB })).await;
    assert!(!failed, "{read}");
    assert!(
        read.contains(r#""screens":[{"screen":"people","values":{}},{"screen":"person","values":{"id":{"type":"integer","required":true}}}]"#),
        "{read}"
    );
    assert!(!read.contains(r#""at":"#), "{read}");
    // With a place it is the run's own machine that looks.
    let (read, failed) = call(&w, "c2", read_at(person(json!(1)))).await;
    assert!(failed && read.starts_with("run_ended: "), "{read}");
    assert_eq!(rows(&w), 0);
}

#[tokio::test]
async fn a_place_is_not_read_in_a_version_that_was_not_checked() {
    let w = desk(&[]);
    publish_club(&w, &club());
    let args = read_at(person(json!(1)));
    assert_allowed(&intent(&w, "c1", args.clone()));
    let mut newer = club();
    newer["screens"]["people"]["title"] = json!("Members");
    publish_club(&w, &newer);
    let (answer, failed) = execute(&w, "c1", args).await;
    assert!(failed && answer.starts_with("app_changed: "), "{answer}");
}

#[tokio::test]
async fn reads_of_a_place_count_with_the_agents_presses() {
    let w = desk(&[]);
    publish_club(&w, &club());
    sql(&w, "UPDATE sessions SET observed_state = 'PAUSED'", []);
    for i in 0..10 {
        let (answer, _) = call(&w, &format!("c{i}"), read_at(person(json!(i)))).await;
        assert!(answer.starts_with("run_ended: "), "{i}: {answer}");
    }
    let (read, _) = call(&w, "c10", read_at(person(json!(1)))).await;
    assert!(read.starts_with("rate_limited: "), "{read}");
    assert!(read.contains("; wait "), "{read}");
    let (press, _) = call(&w, "c11", add_at(person(json!(1)))).await;
    assert!(press.starts_with("rate_limited: "), "{press}");
}

#[tokio::test]
async fn the_place_is_part_of_a_press_and_its_answer() {
    let w = desk(&[]);
    publish_club(&w, &club());
    let args = add_at(person(json!(2)));
    let gone = Reply::ok(json!({
        "status": "ok",
        "result": { "message": "Removed" },
        "gone": true
    }));
    ended(&w, "c1", &args, true, status::OK, &gone);
    let (first, failed) = call(&w, "c1", args).await;
    assert!(!failed && first.contains(r#""gone":true"#), "{first}");
    let (other, failed) = call(&w, "c1", add_at(person(json!(3)))).await;
    assert!(failed && other.contains("already used"), "{other}");

    let args = add_at(person(json!(1)));
    let saved = Reply::ok(json!({
        "status": "ok",
        "result": {},
        "state": { "person": { "id": 1 } },
        "at": {
            "screen": "person", "title": "Person", "values": { "id": 1 },
            "menu": null, "back": false
        }
    }));
    ended(&w, "c2", &args, true, status::OK, &saved);
    let (answer, _) = call(&w, "c2", args).await;
    assert!(
        answer.contains(r#""at":{"screen":"person","values":{"id":1},"title":"Person"},"data":{"person":{"id":1}}"#),
        "{answer}"
    );
}
