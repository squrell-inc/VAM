//! Who may press a button for approvers only (team-apps TA-R171, TA-R172, TA-R173): at the door,
//! with an old key, after a wait and where the press goes to the machine.

use std::sync::Arc;
use std::time::Duration;

use serde_json::json;

use super::app_place::move_out;
use super::levels::{owner, press, press_of, said, until};
use super::presses::{agent_press, pressing, runs_changes};
use super::*;
use crate::app_call::{self, CallJob};
use crate::page_calls::CallRow;
use crate::page_share::{Audience, Level, Named};

/// The app of [`pressing`] published again with `add` for approvers only (version 2), in its own
/// place, and these people, who have no level on it yet.
pub(super) async fn guarded(people: &[&str]) -> (World, String, String) {
    let mut world = pressing().await;
    world.write_small(SNACKS, TABLES);
    let actions = ACTIONS.replace(":free", ":approvers");
    world
        .chat
        .write("apps/snacks/actions.sql", actions.as_bytes());
    assert_eq!(world.publish(SNACKS).await.unwrap()["version"], 2);
    let id = world.page(SNACKS).page_id;
    let place = move_out(&world);
    let store = &world.chat.node.store;
    for who in people {
        let role = crate::users::UserRole::Publisher;
        store.create_user_with_role(who, who, role).unwrap();
    }
    world.asked();
    (world, id, place)
}

pub(super) fn named(who: &str, level: Level, approver: bool) -> Named {
    Named {
        user_id: who.to_string(),
        level: Some(level),
        approver,
    }
}

/// Saves the audience: the named people and, with a level, the whole company.
pub(super) fn share(world: &World, id: &str, company: Option<Level>, people: Vec<Named>) {
    let audience = match (company, people.is_empty()) {
        (Some(_), _) => "org",
        (None, false) => "users",
        (None, true) => "owner",
    };
    let to = Audience {
        audience: audience.into(),
        org_level: company,
        people,
    };
    let store = &world.chat.node.store;
    assert!(store
        .save_page_audience(&owner(world, id), id, &to)
        .unwrap());
}

/// Ways for one approver to stop being one, and what they are told then.
const LOSSES: [&str; 6] = [
    "unpicked",
    "look",
    "company",
    "company-look",
    "gone",
    "closed",
];

fn lose(world: &World, id: &str, who: &str, how: &str) {
    match how {
        "unpicked" => share(world, id, None, vec![named(who, Level::Use, false)]),
        "look" => share(world, id, None, vec![named(who, Level::Look, false)]),
        "company" => share(world, id, Some(Level::Use), vec![]),
        // A stored pick next to "look" counts for nothing, also with the company's "use".
        "company-look" => share(
            world,
            id,
            Some(Level::Use),
            vec![named(who, Level::Look, true)],
        ),
        "gone" => share(world, id, None, vec![]),
        "closed" => {
            world.chat.node.store.deactivate_user(who).unwrap();
        }
        other => panic!("{other}"),
    }
}

fn told(how: &str) -> (u16, &'static str) {
    match how {
        "look" => (403, "level_too_low"),
        "gone" | "closed" => (404, "page_not_found"),
        _ => (403, "approvers_only"),
    }
}

pub(super) fn row_of(world: &World, id: &str, who: &str, key: &str) -> Option<CallRow> {
    let store = &world.chat.node.store;
    store.app_call_by_key(id, who, key).unwrap()
}

fn refused_rows(world: &World, id: &str, who: &str) -> usize {
    let store = &world.chat.node.store;
    let rows = store.app_calls_for_page(id).unwrap();
    rows.iter()
        .filter(|r| r.user_id == who && r.status == "refused")
        .count()
}

#[tokio::test]
async fn only_the_owner_and_an_approver_with_use_or_change_press() {
    let (world, id, _) = guarded(&["ann", "cha", "use", "com", "odd"]).await;
    share(
        &world,
        &id,
        Some(Level::Use),
        vec![
            named("ann", Level::Use, true),
            named("cha", Level::Change, true),
            named("use", Level::Use, false),
            named("odd", Level::Use, true),
        ],
    );
    // A stored pick next to a word that is no level.
    world
        .chat
        .node
        .store
        .connection
        .lock()
        .unwrap()
        .execute(
            "UPDATE page_audience_users SET level = 'approver' WHERE user_id = 'odd'",
            [],
        )
        .unwrap();
    for who in [owner(&world, &id).as_str(), "ann", "cha"] {
        let pressed = press(&world, &id, who, Some("k")).await;
        assert_eq!(said(&pressed), (200, ""), "{who}: {}", pressed.body);
    }
    world.asked();
    for who in ["use", "com", "odd"] {
        let refused = press(&world, &id, who, Some("k")).await;
        assert_eq!(said(&refused), (403, "approvers_only"), "{who}");
        // Kept as refused, without the key.
        assert!(row_of(&world, &id, who, "k").is_none(), "{who}");
        assert_eq!(refused_rows(&world, &id, who), 1, "{who}");
        // Bad values and no key are told the same, and a button that isn't there is for no one.
        let bad = CallJob {
            input: json!({"nope": 1}),
            ..press_of(&world, &id, who, None)
        };
        let bad = app_call::handle(bad).await;
        assert_eq!(said(&bad), (403, "approvers_only"), "{who}");
        let gone = CallJob {
            action: "nothing".into(),
            ..press_of(&world, &id, who, Some("k2"))
        };
        let gone = app_call::handle(gone).await;
        assert_eq!(said(&gone), (404, "action_not_found"), "{who}");
    }
    assert!(world.asked().is_empty(), "the machine was asked");
}

/// TA-R171: whoever stops being an approver is refused with a new key and with an old one.
#[tokio::test]
async fn a_lost_right_is_told_at_the_door_and_no_old_answer_is_given() {
    let people = ["p0", "p1", "p2", "p3", "p4", "p5"];
    let (world, id, _) = guarded(&people).await;
    for (who, how) in people.into_iter().zip(LOSSES) {
        share(&world, &id, None, vec![named(who, Level::Use, true)]);
        let pressed = press(&world, &id, who, Some("old")).await;
        assert_eq!(said(&pressed), (200, ""), "{how}: {}", pressed.body);
        lose(&world, &id, who, how);
        world.asked();
        for key in ["new", "old"] {
            let refused = press(&world, &id, who, Some(key)).await;
            assert_eq!(said(&refused), told(how), "{how} {key}");
            assert!(refused.body.get("state").is_none(), "{how} {key}");
        }
        // Another button or value with the old key tells nothing about the key.
        let other = CallJob {
            input: json!({"title": "other"}),
            ..press_of(&world, &id, who, Some("old"))
        };
        assert_eq!(said(&app_call::handle(other).await), told(how), "{how}");
        assert!(world.asked().is_empty(), "{how}: the machine was asked");
    }
}

/// Presses with `key` while the line is held, changes something, and lets the press go on.
async fn while_waiting(
    world: &World,
    id: &str,
    place: &str,
    who: &str,
    key: &str,
    change: impl FnOnce(),
) -> crate::page_calls::Reply {
    let turn = queues().call_turn(place).await.unwrap();
    let meanwhile = async {
        until(|| row_of(world, id, who, key).is_some()).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        change();
        drop(turn);
    };
    tokio::join!(press(world, id, who, Some(key)), meanwhile).0
}

/// TA-R171: a press that waits is checked at its turn, and its key is free again.
#[tokio::test]
async fn a_lost_right_is_told_to_a_press_that_waited() {
    let people = ["p0", "p1", "p2", "p3", "p4", "p5"];
    let (world, id, place) = guarded(&people).await;
    for (who, how) in people.into_iter().zip(LOSSES) {
        share(&world, &id, None, vec![named(who, Level::Use, true)]);
        world.asked();
        let change = || lose(&world, &id, who, how);
        let refused = while_waiting(&world, &id, &place, who, "k", change).await;
        assert_eq!(said(&refused), told(how), "{how}: {}", refused.body);
        assert!(row_of(&world, &id, who, "k").is_none(), "{how}: key kept");
        assert!(world.asked().is_empty(), "{how}: the machine was asked");
    }
}

pub(super) fn publish_back_to(world: &World, id: &str, version: i64) {
    let sql = "UPDATE pages SET current_version = ?2 WHERE page_id = ?1";
    let store = &world.chat.node.store;
    let conn = store.connection.lock().unwrap();
    conn.execute(sql, rusqlite::params![id, version]).unwrap();
}

/// TA-R171: the version that runs says who may press. Version 1 has a free button, version 2
/// marks it.
#[tokio::test]
async fn the_mark_of_the_version_that_runs_counts() {
    let (world, id, place) = guarded(&["use", "ann"]).await;
    share(
        &world,
        &id,
        None,
        vec![
            named("use", Level::Use, false),
            named("ann", Level::Use, true),
        ],
    );
    // The mark appears while the press waits.
    publish_back_to(&world, &id, 1);
    let change = || publish_back_to(&world, &id, 2);
    let refused = while_waiting(&world, &id, &place, "use", "k", change).await;
    assert_eq!(said(&refused), (403, "approvers_only"), "{}", refused.body);
    assert!(row_of(&world, &id, "use", "k").is_none());
    assert!(world.asked().is_empty(), "the machine was asked");
    // An approver's press runs: the button did not "begin to ask".
    publish_back_to(&world, &id, 1);
    let change = || publish_back_to(&world, &id, 2);
    let pressed = while_waiting(&world, &id, &place, "ann", "k", change).await;
    assert_eq!(said(&pressed), (200, ""), "{}", pressed.body);
    // A free press, and the mark that came after it: its answer is not given again.
    publish_back_to(&world, &id, 1);
    let free = press(&world, &id, "use", Some("free")).await;
    assert_eq!(said(&free), (200, ""), "{}", free.body);
    publish_back_to(&world, &id, 2);
    let again = press(&world, &id, "use", Some("free")).await;
    assert_eq!(said(&again), (403, "approvers_only"));
    // And the mark goes while a press of an approver who is none any more waits.
    let change = || {
        lose(&world, &id, "ann", "unpicked");
        publish_back_to(&world, &id, 1);
    };
    let pressed = while_waiting(&world, &id, &place, "ann", "k2", change).await;
    assert_eq!(said(&pressed), (200, ""), "{}", pressed.body);
}

/// TA-R171: what can't be read lets nobody through, but the owner.
#[tokio::test]
async fn a_manifest_that_cant_be_read_refuses_a_colleague() {
    let (world, id, _) = guarded(&["ann"]).await;
    share(&world, &id, None, vec![named("ann", Level::Use, true)]);
    world
        .chat
        .node
        .store
        .connection
        .lock()
        .unwrap()
        .execute("UPDATE page_versions SET manifest_hash = 'gone'", [])
        .unwrap();
    let refused = press(&world, &id, "ann", Some("k")).await;
    assert_eq!(said(&refused), (503, "storage_unavailable"));
    assert!(world.asked().is_empty(), "the machine was asked");
}

/// TA-R171: change files can run for long before the press is sent again.
#[tokio::test]
async fn a_pick_taken_away_while_change_files_run_stops_the_press() {
    let (world, id, _) = guarded(&["ann"]).await;
    share(&world, &id, None, vec![named("ann", Level::Use, true)]);
    let go = Arc::new(tokio::sync::Notify::new());
    world.needs_changes(
        Presses::NeedsChanges,
        Prepares::Waits(go.clone()),
        Presses::Saves,
    );
    let meanwhile = async {
        world.until_prepared().await;
        lose(&world, &id, "ann", "unpicked");
        go.notify_one();
    };
    let refused = tokio::join!(press(&world, &id, "ann", Some("k")), meanwhile).0;
    assert_eq!(said(&refused), (403, "approvers_only"), "{}", refused.body);
    assert_eq!(world.asked(), ["press", "prepare"]);
    assert!(row_of(&world, &id, "ann", "k").is_none());
    // With the pick again, the same key presses.
    share(&world, &id, None, vec![named("ann", Level::Use, true)]);
    world.needs_changes(Presses::NeedsChanges, runs_changes(), Presses::Saves);
    let pressed = press(&world, &id, "ann", Some("k")).await;
    assert_eq!(said(&pressed), (200, ""), "{}", pressed.body);
}

/// TA-R172: 31 refused presses leave 30 rows, and the key works once the person may press.
#[tokio::test]
async fn at_most_30_refused_presses_a_minute_are_kept() {
    let (world, id, _) = guarded(&["use", "two"]).await;
    share(
        &world,
        &id,
        None,
        vec![
            named("use", Level::Use, false),
            named("two", Level::Use, false),
        ],
    );
    let owner = owner(&world, &id);
    let real = press(&world, &id, &owner, Some("real")).await;
    assert_eq!(said(&real), (200, ""), "{}", real.body);
    for n in 0..45 {
        let refused = press(&world, &id, "use", Some("k")).await;
        assert_eq!(said(&refused), (403, "approvers_only"), "{n}");
    }
    assert_eq!(refused_rows(&world, &id, "use"), 30);
    // Each person has their own, and a row of a press that ran stays.
    press(&world, &id, "two", Some("k")).await;
    assert_eq!(refused_rows(&world, &id, "two"), 1);
    assert_eq!(row_of(&world, &id, &owner, "real").unwrap().status, "ok");
    share(&world, &id, None, vec![named("use", Level::Use, true)]);
    let pressed = press(&world, &id, "use", Some("k")).await;
    assert_eq!(said(&pressed), (200, ""), "{}", pressed.body);
}

/// TA-R172: a retry that waits on a press whose row is taken out starts over.
#[tokio::test]
async fn a_retry_of_a_refused_press_over_the_limit_is_told_why() {
    let (world, id, place) = guarded(&["ann", "use"]).await;
    share(&world, &id, None, vec![named("use", Level::Use, false)]);
    for _ in 0..30 {
        press(&world, &id, "use", None).await;
    }
    share(&world, &id, None, vec![named("use", Level::Use, true)]);
    let turn = queues().call_turn(&place).await.unwrap();
    let meanwhile = async {
        until(|| row_of(&world, &id, "use", "k").is_some()).await;
        let retry = async {
            tokio::time::sleep(Duration::from_millis(150)).await;
            share(&world, &id, None, vec![named("use", Level::Use, false)]);
            drop(turn);
        };
        tokio::join!(press(&world, &id, "use", Some("k")), retry).0
    };
    let (first, second) = tokio::join!(press(&world, &id, "use", Some("k")), meanwhile);
    assert_eq!(said(&first), (403, "approvers_only"), "{}", first.body);
    assert_eq!(said(&second), (403, "approvers_only"), "{}", second.body);
    assert_eq!(refused_rows(&world, &id, "use"), 30);
}

/// TA-R173: whatever hands it over, an agent's press of such a button does not go to the machine.
#[tokio::test]
async fn an_agents_press_never_reaches_the_machine() {
    let mut world = pressing().await;
    world.write_small(SNACKS, TABLES);
    let actions = ACTIONS.replace(":free", ":approvers");
    world
        .chat
        .write("apps/snacks/actions.sql", actions.as_bytes());
    assert_eq!(world.publish(SNACKS).await.unwrap()["version"], 2);
    world.asked();
    let (answer, row) = agent_press(&world, "a1").await;
    assert_eq!(said(&answer), (403, "approvers_only"), "{}", answer.body);
    assert_eq!(answer.body["message"], app_call::PERSON_MUST_PRESS);
    assert_eq!(row.status, "refused");
    assert_eq!(row.session_id, None);
    assert!(world.asked().is_empty(), "the machine was asked");
}
