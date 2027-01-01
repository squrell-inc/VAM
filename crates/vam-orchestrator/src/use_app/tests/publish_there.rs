//! The publish to a shared app after its yes (team-apps TA-R138, TA-R141): what is asked again
//! at its turn in the app's line, which machine is asked, and the one commit. The guest is not
//! there; the scenarios in `e2e/scenarios/` run the app's logic.

use crate::page_share::Reach;
use crate::pages::Shown;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use tokio::net::UnixListener;

use super::place::node;
use super::publish_card::{allowed_once, args, link, publish, publishing, saved, FOLDER};
use super::shared_apps::{give, MIRA, OMAR};
use super::*;
use crate::app_queue::queues;
use crate::page_publish::PublishError;
use crate::page_share::Level;
use crate::pages::NewVersion;

/// An app of omar's that mira has "change" on, and her saved copy of it, which can be read.
fn with_app(rule: PermissionDecision) -> (World, String) {
    let w = publishing(rule);
    let crm = super::copy::shared_files(&w, "Harbour CRM", Level::Change);
    link(&w, &crm, FOLDER, 1);
    saved(
        &w,
        &[
            (
                "apps/harbour-crm/app.blocks",
                "root = Page(\"CRM\", [Table(data.all, [Col(\"N\", item.n)])])\n",
            ),
            (
                "apps/harbour-crm/queries.sql",
                "-- name: all :many\nselect 1 as n;\n",
            ),
            (
                "apps/harbour-crm/actions.sql",
                "-- name: add (n: integer) :free \"Added\"\ninsert into t values (:n);\n",
            ),
            (
                "apps/harbour-crm/tables.sql",
                "create table t (n INTEGER);\n",
            ),
        ],
    );
    (w, crm)
}

/// The tool, run for the call that the gate let through.
pub(super) async fn run(w: &World) -> Result<String, String> {
    let args = to_args(&args("Harbour CRM"));
    crate::page_publish::run(&w.store, layout(), SESSION, RUN, "c1", &args, false)
        .await
        .map_err(|e| match e {
            PublishError::Typed(text) => text,
            other => other.text().to_string(),
        })
}

/// The card, its yes, and the gate that lets the call through.
pub(super) fn said_yes(w: &World) {
    allowed_once(w);
    assert_allowed(&publish(w, "c1", args("Harbour CRM")));
}

fn versions(w: &World) -> (i64, i64) {
    (
        count(w, "SELECT COUNT(*) FROM page_versions"),
        count(w, "SELECT base_version FROM app_copies"),
    )
}

fn place_of(w: &World, page: &str) -> String {
    w.store.get_page_any_owner(page).unwrap().unwrap().space_id
}

/// Counts who connects to the run's own machine.
fn own_machine(w: &World) -> (Arc<AtomicUsize>, std::path::PathBuf) {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let vm = format!(
        "own-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    );
    sql(w, "UPDATE sessions SET vm_id = ?1", [&vm]);
    let socket = vam_core::jail::vsock_uds_path(&vm);
    let _ = std::fs::remove_file(&socket);
    let listener = UnixListener::bind(&socket).unwrap();
    let asked = Arc::new(AtomicUsize::new(0));
    let count = asked.clone();
    tokio::spawn(async move {
        while listener.accept().await.is_ok() {
            count.fetch_add(1, Ordering::Relaxed);
        }
    });
    (asked, socket)
}

#[tokio::test]
async fn without_a_yes_or_without_its_app_nothing_is_published() {
    let (w, _) = with_app(Allow);
    let told = run(&w).await.unwrap_err();
    assert!(told.contains("was not approved"), "{told}");
    assert_eq!(versions(&w), (1, 1));

    // The yes was for the shared app: a folder that lost its link gets no app of its own.
    said_yes(&w);
    sql(&w, "DELETE FROM app_copies", []);
    let told = run(&w).await.unwrap_err();
    assert!(told.contains("not as it was"), "{told}");
    assert_eq!(count(&w, "SELECT COUNT(*) FROM pages"), 1);
}

/// What happens to the world, and to the app, while a publish waits.
type Change<'a> = &'a dyn Fn(&World, &str);

#[tokio::test]
async fn what_changed_while_the_publish_waited_is_asked_at_its_turn() {
    let cases: [(Change, &str); 5] = [
        (
            &|w, crm| give(w, OMAR, crm, Some(Level::Use)),
            "level_too_low: ",
        ),
        (
            &|w, _| sql(w, "UPDATE pages SET title = 'Renamed'", []),
            "not as it was",
        ),
        (
            &|w, _| {
                sql(
                    w,
                    "UPDATE pages SET audience = 'org', org_level = 'use'",
                    [],
                )
            },
            "not as it was",
        ),
        (
            &|w, _| {
                sql(w, "UPDATE pages SET current_version = 2", []);
            },
            "version 2 was published since you took your copy (version 1)",
        ),
        (
            &|w, _| {
                sql(
                    w,
                    "UPDATE sessions SET observed_state = 'TERMINATED' WHERE session_id = ?1",
                    [SESSION],
                );
            },
            "run_ended: ",
        ),
    ];
    for (change, part) in cases {
        let (w, crm) = with_app(Allow);
        let node = node(&w, Duration::ZERO);
        said_yes(&w);
        // Somebody else is first in the app's line.
        let first = queues()
            .place_turn(&place_of(&w, &crm), Some(OMAR), tokio::time::Instant::now())
            .await
            .unwrap();
        let second = async {
            tokio::time::sleep(Duration::from_millis(100)).await;
            change(&w, &crm);
            drop(first);
        };
        let (told, ()) = tokio::join!(run(&w), second);
        let told = told.unwrap_err();
        assert!(told.contains(part), "{part}: {told}");
        assert_eq!(node.started(), 0, "{part}");
        let stored = count(&w, "SELECT COUNT(*) FROM page_versions");
        assert_eq!(stored, 1, "{part}");
    }
}

#[tokio::test]
async fn only_the_apps_machine_is_asked_and_a_failed_check_stores_nothing() {
    let (w, crm) = with_app(Allow);
    let (asked, socket) = own_machine(&w);
    let node = node(&w, Duration::ZERO);
    said_yes(&w);
    // The stand-in of the app's machine answers no check.
    let told = run(&w).await.unwrap_err();
    assert!(told.contains("page_not_saved"), "{told}");
    assert_eq!(node.started(), 1);
    assert_eq!(asked.load(Ordering::Relaxed), 0);
    assert_eq!(versions(&w), (1, 1));
    // The line is free again.
    let place = place_of(&w, &crm);
    let turn = queues().place_turn(&place, Some(MIRA), tokio::time::Instant::now());
    drop(turn.await.unwrap());
    let _ = std::fs::remove_file(socket);
}

#[test]
fn the_version_and_the_folders_base_are_one_commit() {
    let (w, crm) = with_app(Allow);
    let page = w.store.get_page_any_owner(&crm).unwrap().unwrap();
    let folder_space = space(&w);
    let version = |made_from| NewVersion {
        owner_user_id: MIRA,
        space_id: &page.space_id,
        path: &page.path,
        kind: "app",
        title: "Harbour CRM",
        size: None,
        refresh_note: None,
        agent_urn: "",
        agent_version: "",
        thread_id: "",
        manifest_hash: "h",
        source_manifest: None,
        run_id: RUN,
        call_id: "c1",
        bytes_total: 0,
        asset_count: 0,
        clean_report: "[]",
        published_by: Some(MIRA),
        made_from: Some(made_from),
    };
    let shown = Shown {
        title: &page.title,
        people: w.store.reach_of_app(&crm).unwrap(),
        opens_buttons: false,
    };
    let store = |made_from, folder: &str| {
        w.store
            .publish_to_shared_app(&version(made_from), &crm, &folder_space, folder, &shown)
            .unwrap()
            .map(|published| published.version)
    };
    // Not the version the app is at, and a folder that is not linked: nothing is written.
    assert_eq!(store(2, FOLDER), None);
    assert_eq!(store(1, "apps/other"), None);
    assert_eq!(versions(&w), (1, 1));
    // Another title than the card showed, or more people.
    for (title, people) in [("Another", shown.people), ("Harbour CRM", Reach::People(0))] {
        let other = Shown {
            title,
            people,
            opens_buttons: false,
        };
        let stored =
            w.store
                .publish_to_shared_app(&version(1), &crm, &folder_space, FOLDER, &other);
        assert!(stored.unwrap().is_none());
    }
    // A button that was for approvers would be open, and the publisher is not the owner.
    let opens = Shown {
        opens_buttons: true,
        ..shown
    };
    let stored = w
        .store
        .publish_to_shared_app(&version(1), &crm, &folder_space, FOLDER, &opens);
    assert!(stored.unwrap().is_none());
    assert_eq!(versions(&w), (1, 1));
    assert_eq!(store(1, FOLDER), Some(2));
    assert_eq!(versions(&w), (2, 2));
    // The second of two that were made from version 1.
    assert_eq!(store(1, FOLDER), None);
    assert_eq!(versions(&w), (2, 2));
    // The page stays the owner's.
    let now = w.store.get_page_any_owner(&crm).unwrap().unwrap();
    assert_eq!((now.owner_user_id.as_str(), now.current_version), (OMAR, 2));
}
