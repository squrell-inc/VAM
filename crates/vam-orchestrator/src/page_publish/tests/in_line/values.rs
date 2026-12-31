//! What the presses of a shared app keep of what was typed (team-apps TA-R182, TA-R184).

use rusqlite::OptionalExtension;
use serde_json::{json, Value};

use super::levels::{give, press, press_of, said, shared, until};
use super::*;
use crate::app_call::{self, CallJob};
use crate::app_queue::queues;
use crate::page_share::Level;

/// The state and the values kept of each press of the app, oldest first.
fn kept(world: &World) -> Vec<(String, Option<String>, String)> {
    let connection = world.chat.node.store.connection.lock().unwrap();
    let mut stmt = connection
        .prepare(
            "SELECT v.state, v.values_json, c.user_id FROM app_values v
             JOIN page_app_calls c ON c.call_id = v.call_id ORDER BY v.rowid",
        )
        .unwrap();
    let rows = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap();
    rows.collect::<Result<_, _>>().unwrap()
}

fn told(world: &World, who: &str) -> bool {
    let connection = world.chat.node.store.connection.lock().unwrap();
    connection
        .query_row("SELECT 1 FROM app_told WHERE user_id = ?1", [who], |_| {
            Ok(())
        })
        .optional()
        .unwrap()
        .is_some()
}

#[tokio::test]
async fn a_press_of_a_shared_app_keeps_its_values_before_the_machine_gets_them() {
    let (world, id, _) = shared(&["bea"]).await;
    // Only its owner has it: nothing is kept.
    let owner = super::levels::owner(&world, &id);
    let pressed = press(&world, &id, &owner, Some("own")).await;
    assert_eq!(said(&pressed), (200, ""), "{}", pressed.body);
    assert!(kept(&world).is_empty() && !told(&world, &owner));

    give(&world, &id, "bea", Some(Level::Use));
    let typed = json!({"title": "tea"}).to_string();
    let pressed = press(&world, &id, "bea", Some("k1")).await;
    assert_eq!(said(&pressed), (200, ""), "{}", pressed.body);
    // The same key again keeps nothing twice.
    press(&world, &id, "bea", Some("k1")).await;
    let row = ("kept".to_string(), Some(typed), "bea".to_string());
    assert_eq!(kept(&world), [row]);
    assert!(told(&world, "bea") && !told(&world, &owner));

    // Refused at the values: nothing is kept.
    let wrong = CallJob {
        input: json!({"title": "tea", "more": "x"}),
        ..press_of(&world, &id, "bea", Some("k2"))
    };
    let refused = app_call::handle(wrong).await;
    assert_eq!(said(&refused), (400, "input_invalid"));
    assert_eq!(kept(&world).len(), 1);

    // No longer shared.
    give(&world, &id, "bea", None);
    press(&world, &id, &owner, Some("after")).await;
    assert_eq!(kept(&world).len(), 1);
}

#[tokio::test]
async fn a_press_whose_values_cannot_be_kept_does_not_run() {
    let (world, id, _) = shared(&["bea"]).await;
    give(&world, &id, "bea", Some(Level::Use));
    let store = &world.chat.node.store;
    store
        .connection
        .lock()
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER no_values BEFORE INSERT ON app_values
             BEGIN SELECT RAISE(ABORT, 'no'); END",
        )
        .unwrap();
    world.asked();
    let refused = press(&world, &id, "bea", Some("k1")).await;
    assert_eq!(
        said(&refused),
        (503, "storage_unavailable"),
        "{}",
        refused.body
    );
    assert!(
        !world.asked().contains(&"press"),
        "the machine got the press"
    );
    assert!(!told(&world, "bea"));
    let row: Value = json!(store.app_calls_for_page(&id).unwrap().len());
    assert_eq!(row, json!(1));
}

#[tokio::test]
async fn a_press_refused_at_its_turn_keeps_nothing_and_a_sent_one_stays_kept() {
    let (world, id, place) = shared(&["bea"]).await;
    give(&world, &id, "bea", Some(Level::Use));
    let turn = queues().call_turn(&place).await.unwrap();
    let waiting = tokio::spawn(app_call::handle(press_of(&world, &id, "bea", Some("w"))));
    until(|| queues().waiting(&place) > 0).await;
    give(&world, &id, "bea", Some(Level::Look));
    drop(turn);
    assert_eq!(said(&waiting.await.unwrap()), (403, "level_too_low"));
    assert!(kept(&world).is_empty() && !told(&world, "bea"));

    // Kept before the machine gets them: a press whose machine gives no answer has them.
    give(&world, &id, "bea", Some(Level::Use));
    world.pressing_does(Presses::Closes);
    let lost = press(&world, &id, "bea", Some("k1")).await;
    assert_eq!(lost.http_status, 503, "{}", lost.body);
    assert_eq!(kept(&world).len(), 1);
}

#[tokio::test]
async fn a_press_that_waited_behind_a_delete_of_the_data_keeps_no_values() {
    let (world, id, place) = shared(&["bea"]).await;
    give(&world, &id, "bea", Some(Level::Use));
    let turn = queues().call_turn(&place).await.unwrap();
    let waiting = tokio::spawn(app_call::handle(press_of(&world, &id, "bea", Some("w"))));
    until(|| queues().waiting(&place) > 0).await;
    // What the delete does to the calls of the app, in its turn.
    {
        let store = &world.chat.node.store;
        let connection = store.connection.lock().unwrap();
        crate::page_calls::forget_calls_in(&connection, &id).unwrap();
    }
    drop(turn);

    let pressed = waiting.await.unwrap();
    assert_eq!(said(&pressed), (200, ""), "{}", pressed.body);
    let row = ("gone".to_string(), None, "bea".to_string());
    assert_eq!(kept(&world), [row]);
    assert!(!told(&world, "bea"));
}
