//! Who may change who presses a button for approvers on a shared app (team-apps TA-R137): the
//! card and its refusals through the real gate, and the publish after the yes.

use super::place::node;
use super::publish_card::{args, denied, link, publish, publishing, saved, FOLDER, SCREEN};
use super::publish_there::run;
use super::shared_apps::{crm_actions, give, yes, MIRA, OMAR};
use super::*;
use crate::choice_use::tests::card as card_of;
use crate::page_share::Level;

const WORDS: &str = "only the owner can change who may press this: approve";
const ADD: &str = "-- name: add (n: integer) :free \"Added\"\ninsert into t values (:n);\n";

/// An app of `owner` in its own place with an approvers-only button `approve`, which mira may
/// change, and her linked copy of it with `approve` marked `mark`, or without it.
fn copied(owner: &str, mark: Option<&str>) -> (World, String) {
    let w = publishing(Allow);
    let place = crate::app_place::new_place_id();
    let mut actions = crm_actions();
    actions["approve"] = json!({ "askFirst": true, "approversOnly": true, "input": {} });
    let files = [
        ("page.json", manifest(actions).to_string()),
        ("app.blocks", SCREEN.to_string()),
    ];
    let files = files.map(|(name, text)| (name.to_string(), text.into_bytes()));
    let files = files.to_vec();
    let app = publish_files(&w, &place, owner, "apps/crm", "Harbour CRM", files);
    let conn = w.store.connection.lock().unwrap();
    crate::app_place::make_place_in(&conn, &place, owner, &app).unwrap();
    drop(conn);
    if owner != MIRA {
        give(&w, owner, &app, Some(Level::Change));
    }
    link(&w, &app, FOLDER, 1);
    let approve = mark.map_or(String::new(), |mark| {
        format!("\n-- name: approve (n: integer) {mark} \"Approved\"\nupdate t set n = :n;\n")
    });
    saved(
        &w,
        &[
            ("apps/harbour-crm/app.blocks", SCREEN),
            (
                "apps/harbour-crm/queries.sql",
                "-- name: all :many\nselect 1 as n;\n",
            ),
            ("apps/harbour-crm/actions.sql", &format!("{ADD}{approve}")),
            (
                "apps/harbour-crm/tables.sql",
                "create table t (n integer);\n",
            ),
        ],
    );
    (w, app)
}

/// Loosened to `:free` or `:ask`, or gone.
const OPENED: [Option<&str>; 3] = [Some(":free"), Some(":ask"), None];

fn message(w: &World, id: &str) -> String {
    let sql = "SELECT approval_message FROM approvals WHERE request_id = ?1";
    text(w, sql, [id]).unwrap()
}

#[tokio::test]
async fn who_is_not_the_owner_is_refused_before_any_card() {
    for mark in OPENED {
        let (w, _) = copied(OMAR, mark);
        denied(&publish(&w, "c1", args("Harbour CRM")), WORDS);
        let cards = "SELECT (SELECT COUNT(*) FROM approvals) + (SELECT COUNT(*) FROM hitl_pending)";
        assert_eq!(count(&w, cards), 0, "{mark:?}");
        assert_eq!(count(&w, "SELECT COUNT(*) FROM page_versions"), 1);
    }
    // The mark stays: the card is the usual one.
    let (w, _) = copied(OMAR, Some(":approvers"));
    let id = card_of(&w, &publish(&w, "c1", args("Harbour CRM")));
    assert!(!message(&w, &id).contains("Anyone who may press"));
}

#[tokio::test]
async fn the_owners_card_says_which_button_anyone_may_now_press() {
    for mark in OPENED {
        let (w, _) = copied(MIRA, mark);
        let id = card_of(&w, &publish(&w, "c1", args("Harbour CRM")));
        // A button that is gone can't be pressed by anyone.
        let says = message(&w, &id).contains("\nAnyone who may press can now press: approve");
        assert_eq!(says, mark.is_some(), "{mark:?}");
        yes(&w, &id);
        assert_allowed(&publish(&w, "c1", args("Harbour CRM")));
        let plan = w.store.publish_cleared.take(SESSION, "c1").unwrap();
        assert_eq!(plan.opens, ["approve"], "{mark:?}");
    }
}

#[tokio::test]
async fn an_app_passed_on_after_the_card_is_not_opened_by_its_old_owner() {
    // Before the call that runs on the yes, and between that and the publish itself.
    for let_through in [false, true] {
        let (w, app) = copied(MIRA, Some(":free"));
        sql(&w, "UPDATE pages SET audience = 'users'", []);
        sql(
            &w,
            "INSERT INTO page_audience_users (page_id, user_id, level, added_at) \
             VALUES (?1, ?2, 'change', 0)",
            [&app, OMAR],
        );
        let id = card_of(&w, &publish(&w, "c1", args("Harbour CRM")));
        yes(&w, &id);
        if let_through {
            assert_allowed(&publish(&w, "c1", args("Harbour CRM")));
        }
        sql(&w, "UPDATE pages SET owner_user_id = ?1", [OMAR]);
        // As many people as before: omar's place among them is mira's now.
        sql(&w, "UPDATE page_audience_users SET user_id = ?1", [MIRA]);
        if let_through {
            let node = node(&w, std::time::Duration::ZERO);
            let told = run(&w).await.unwrap_err();
            assert!(told.contains(WORDS), "{told}");
            assert_eq!(node.started(), 0);
        } else {
            denied(&publish(&w, "c1", args("Harbour CRM")), WORDS);
        }
        assert_eq!(count(&w, "SELECT COUNT(*) FROM page_versions"), 1);
    }
}
