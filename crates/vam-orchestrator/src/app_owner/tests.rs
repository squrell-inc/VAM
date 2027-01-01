//! Passing a shared app on (team-apps TA-R200 to TA-R206), on the node of the move's tests: the
//! real data history, the line of the app's place and the database.

use std::sync::atomic::Ordering;
use std::time::Duration;

use super::*;
use crate::app_move::tests::{a, alice, arrives, Rig};
use crate::data_sets::removals::{Asker, RemovalKind};
use crate::data_sets::tests::SPACE;
use crate::page_share::{Audience, Level};
use serde_json::json;
use vam_storage::{Cause, Version, VersionFacts};

fn stop_at(at: PassStep) -> Watch {
    Arc::new(move |step| step != at)
}

fn held_at(
    at: PassStep,
) -> (
    Watch,
    std::sync::mpsc::Receiver<()>,
    std::sync::mpsc::Sender<()>,
) {
    let (there, reached) = std::sync::mpsc::channel();
    let (go, wait) = std::sync::mpsc::channel::<()>();
    let (there, wait) = (std::sync::Mutex::new(there), std::sync::Mutex::new(wait));
    let watch: Watch = Arc::new(move |step| {
        if step == at {
            there.lock().unwrap().send(()).unwrap();
            let _ = wait.lock().unwrap().recv_timeout(Duration::from_secs(30));
        }
        true
    });
    (watch, reached, go)
}

fn add_user(rig: &Rig, who: &str) {
    let role = crate::users::UserRole::Publisher;
    let _ = rig.node.store.create_user_with_role(who, who, role);
}

/// The app `bills` of alice in its own place, shared like this.
async fn shared_as(to: Audience) -> Rig {
    let rig = Rig::new();
    for who in ["carol", "dan"] {
        add_user(&rig, who);
    }
    let admin = crate::users::UserRole::OrgAdmin;
    let store = &rig.node.store;
    store.create_user_with_role("root", "root", admin).unwrap();
    assert_eq!(rig.share().await, Ok(()));
    // Only an app made of files is passed on, and the move's tests have the other kind.
    rig.sql("UPDATE pages SET path = 'apps/bills/app.blocks'");
    save(&rig, &to);
    rig
}

/// Shared with bob, who may use it.
async fn shared() -> Rig {
    shared_as(named(&[("bob", Level::Use)])).await
}

fn named(people: &[(&str, Level)]) -> Audience {
    let people = people
        .iter()
        .map(|(who, l)| (who.to_string(), Some(*l)).into());
    Audience {
        audience: "users".into(),
        org_level: None,
        people: people.collect(),
    }
}

fn save(rig: &Rig, to: &Audience) {
    let owner = rig.row().owner_user_id;
    let store = &rig.node.store;
    assert!(store.save_page_audience(&owner, &rig.page, to).unwrap());
}

fn ask(rig: &Rig, by: &str, to: &str) -> PassOn {
    PassOn {
        page_id: rig.page.clone(),
        by: by.into(),
        to: to.into(),
        admin: false,
    }
}

/// The request of root, who holds `users:admin`.
fn admin(rig: &Rig, to: &str) -> PassOn {
    PassOn {
        admin: true,
        ..ask(rig, "root", to)
    }
}

async fn pass(rig: &Rig, by: &str, to: &str) -> Result<PageRow, NotPassed> {
    rig.changes.pass_on(ask(rig, by, to)).await
}

fn close(rig: &Rig, who: &str) {
    rig.node.store.deactivate_user(who).unwrap();
}

/// The owner as the page, the place and the data name them.
fn owners(rig: &Rig) -> Vec<String> {
    let page = &rig.page;
    [
        format!("SELECT owner_user_id FROM pages WHERE page_id = '{page}'"),
        format!("SELECT owner_user_id FROM spaces WHERE app_place_of = '{page}'"),
        format!("SELECT owner_user_id FROM data_sets WHERE page_id = '{page}'"),
    ]
    .iter()
    .flat_map(|sql| rig.text(sql))
    .map(|row| row.replace("[Text(\"", "").replace("\")]", ""))
    .collect()
}

/// The names of the named people, each with their level.
fn people(rig: &Rig) -> Vec<(String, String)> {
    let conn = rig.node.store.connection.lock().unwrap();
    let sql = "SELECT user_id, level FROM page_audience_users WHERE page_id = ?1 ORDER BY user_id";
    let mut stmt = conn.prepare(sql).unwrap();
    let rows = stmt.query_map([&rig.page], |r| Ok((r.get(0)?, r.get(1)?)));
    rows.unwrap().map(Result::unwrap).collect()
}

fn pair(who: &str, level: &str) -> (String, String) {
    (who.into(), level.into())
}

/// Each change of owner: who did it, its kind and its detail.
fn events(rig: &Rig) -> Vec<(String, String, serde_json::Value)> {
    let conn = rig.node.store.connection.lock().unwrap();
    let sql = "SELECT user_id, kind, detail FROM app_events WHERE page_id = ?1 AND kind = 'owner' ORDER BY id";
    let mut stmt = conn.prepare(sql).unwrap();
    let rows = stmt.query_map([&rig.page], |r| {
        Ok((r.get(0)?, r.get(1)?, r.get::<_, String>(2)?))
    });
    let rows = rows.unwrap().map(Result::unwrap);
    rows.map(|(who, kind, detail)| (who, kind, serde_json::from_str(&detail).unwrap()))
        .collect()
}

fn event(by: &str, from: &str, to: &str, as_admin: bool) -> (String, String, serde_json::Value) {
    let detail = json!({ "from": from, "to": to, "asAdmin": as_admin });
    (by.into(), "owner".into(), detail)
}

/// Nothing about who owns or may use the app changed.
fn nothing_changed(rig: &Rig) {
    assert_eq!(owners(rig), ["alice"; 3]);
    assert_eq!(people(rig), [pair("bob", "use")]);
    assert!(events(rig).is_empty());
}

#[tokio::test]
async fn an_app_passed_on_names_its_new_owner_everywhere() {
    let rig = shared_as(named(&[("bob", Level::Use), ("carol", Level::Look)])).await;
    let before = rig.row();
    let place = before.space_id.clone();
    // A machine of the place that sleeps would wake for the old owner.
    let slept = format!(
        "INSERT INTO run_suspend (run_id, state, golden_key, workspace_head, vm_size, dir,
             expires_at, created_at, kind, workspace_id)
         VALUES ('run-slept', 'SUSPENDED', '', '', '', '', 0, 0, 'between_runs', '{place}')"
    );
    rig.sql(&slept);
    rig.sql("UPDATE pages SET audience_updated_at = 1");

    let page = pass(&rig, "alice", "bob").await.unwrap();

    assert_eq!(page.owner_user_id, "bob");
    assert_eq!(owners(&rig), ["bob"; 3]);
    assert_eq!(
        people(&rig),
        [pair("alice", "change"), pair("carol", "look")]
    );
    assert_eq!(events(&rig), [event("alice", "alice", "bob", false)]);
    assert_eq!(page.audience, "users");
    let at = rig.text("SELECT audience_updated_at > 1 FROM pages");
    assert_eq!(at, ["[Integer(1)]"]);
    // The id, the address, the versions, the data and the old folder's link stay.
    assert_eq!(
        (page.space_id, page.path, page.current_version),
        (before.space_id, before.path, before.current_version)
    );
    assert!(rig.node.store.link_of_page(&rig.page).unwrap().is_some());
    assert_eq!(rig.node.newest(&rig.page), a(b"two"));
    assert!(rig.text("SELECT * FROM run_suspend").is_empty());

    // Back to its first owner: nothing is left of the first change.
    let page = pass(&rig, "bob", "alice").await.unwrap();
    assert_eq!(page.owner_user_id, "alice");
    assert_eq!(owners(&rig), ["alice"; 3]);
    assert_eq!(people(&rig), [pair("bob", "change"), pair("carol", "look")]);
}

/// Everyone is told again that what they type is kept: the note names who sees it (TA-R205).
#[tokio::test]
async fn an_app_passed_on_says_the_note_about_typed_values_again() {
    let rig = shared_as(named(&[("bob", Level::Use)])).await;
    let page = &rig.page;
    rig.sql(&format!(
        "INSERT INTO app_told (page_id, user_id, at) VALUES ('{page}', 'bob', 1)"
    ));
    let store = &rig.node.store;
    let due = || store.typed_values_note(page, "bob", Some(Level::Use));
    assert_eq!(due().unwrap(), Some(false));

    pass(&rig, "alice", "carol").await.unwrap();

    assert_eq!(due().unwrap(), Some(true));
}

/// What the old owner's own presses left goes with the change; other people's stays (TA-R184).
#[tokio::test]
async fn an_app_passed_on_keeps_no_values_of_the_old_owner() {
    let rig = shared_as(named(&[("bob", Level::Use)])).await;
    let page = &rig.page;
    for who in ["alice", "carol"] {
        rig.sql(&format!(
            "INSERT INTO page_app_calls (call_id, page_id, space_id, user_id, input_sha256,
                 status, created_at)
             VALUES ('press-of-{who}', '{page}', '{SPACE}', '{who}', 'h', 'ok', 0)"
        ));
        rig.sql(&format!(
            "INSERT INTO app_values (call_id, page_id, state, values_json, created_at)
             VALUES ('press-of-{who}', '{page}', 'kept', '{{}}', 0)"
        ));
    }

    pass(&rig, "alice", "bob").await.unwrap();

    let left = |who: &str| {
        let conn = rig.node.store.connection.lock().unwrap();
        let sql = "SELECT v.state, v.values_json, c.input_sha256 FROM app_values v
             JOIN page_app_calls c ON c.call_id = v.call_id WHERE v.call_id = ?1";
        conn.query_row(sql, [format!("press-of-{who}")], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, Option<String>>(2)?,
            ))
        })
        .unwrap()
    };
    assert_eq!(left("alice"), ("gone".into(), None, None));
    assert_eq!(
        left("carol"),
        ("kept".into(), Some("{}".into()), Some("h".into()))
    );
}

/// The data's history names no run of an earlier owner (TA-R203).
#[tokio::test]
async fn the_history_names_no_run_of_the_owner_before() {
    let rig = shared().await;
    pass(&rig, "alice", "bob").await.unwrap();
    for who in ["alice", "bob"] {
        rig.sql(&format!(
            "INSERT INTO runs (run_id, state, revision, owner_user_id)
             VALUES ('run-of-{who}', 'SUCCEEDED', 1, '{who}')"
        ));
    }
    // A press of an agent from before the app had its own place.
    rig.sql(&format!(
        "INSERT INTO page_app_calls (call_id, page_id, space_id, user_id, status, created_at,
             pressed_by, run_id)
         VALUES ('old-press', '{}', '{SPACE}', 'alice', 'ok', 0, 'agent', 'run-of-alice')",
        rig.page
    ));
    let page = rig.row();
    let by = |cause: Cause, who: &str, press: Option<&str>| {
        let version = Version {
            number: 3,
            facts: VersionFacts {
                at_ms: 0,
                cause,
                who: who.to_string(),
                press: press.map(str::to_string),
                app_version: None,
            },
            total_bytes: 0,
        };
        let entry = crate::page_data::looking::entry(&rig.node.store, &page, &version);
        entry.unwrap()["by"].clone()
    };
    for cause in [Cause::AgentEdit, Cause::TablesChanged] {
        assert_eq!(by(cause, "run-of-alice", None), json!({ "kind": "agent" }));
        assert_eq!(
            by(cause, "run-of-bob", None),
            json!({ "kind": "agent", "runId": "run-of-bob" })
        );
    }
    let old = by(Cause::Press, "alice", Some("old-press"));
    assert_eq!(old, json!({ "kind": "agent" }));
}

/// A page that was read before the change still finds its place (TA-R201): the callers have
/// checked the person, and the place is found by its app.
#[tokio::test]
async fn a_page_read_before_the_change_finds_its_place() {
    let rig = shared().await;
    let stale = rig.row();
    pass(&rig, "alice", "bob").await.unwrap();
    let home = rig.node.store.home_of_page(&stale).unwrap();
    assert!(home.is_place);
    assert_eq!(home.space.space_id, stale.space_id);
}

#[tokio::test]
async fn each_audience_is_kept_and_an_app_only_its_owner_had_is_shared_with_the_old_one() {
    // Sharing was stopped.
    let rig = shared_as(Audience::without_levels("owner", &[])).await;
    let page = pass(&rig, "alice", "bob").await.unwrap();
    assert_eq!(page.audience, "users");
    assert_eq!(people(&rig), [pair("alice", "change")]);

    // The whole company, with and without the new owner by name.
    let company = Audience {
        audience: "org".into(),
        org_level: Some(Level::Look),
        people: vec![("carol".to_string(), Some(Level::Use)).into()],
    };
    let rig = shared_as(company).await;
    let page = pass(&rig, "alice", "bob").await.unwrap();
    assert_eq!(page.audience, "org");
    let level = rig.node.store.page_org_level(&rig.page).unwrap();
    assert_eq!(level, Some(Level::Look));
    assert_eq!(
        people(&rig),
        [pair("alice", "change"), pair("carol", "use")]
    );

    // Fifty people by name, and the new owner is none of them: 51 for once.
    let many: Vec<String> = (0..50).map(|n| format!("p{n:02}")).collect();
    let rig = shared().await;
    for who in &many {
        add_user(&rig, who);
    }
    let fifty: Vec<(&str, Level)> = many.iter().map(|w| (w.as_str(), Level::Look)).collect();
    save(&rig, &named(&fifty));
    pass(&rig, "alice", "bob").await.unwrap();
    assert_eq!(people(&rig).len(), 51);
}

/// VAM's own accounts have no level, so one that owned an app keeps none (tracker question 3).
#[tokio::test]
async fn an_old_owner_that_is_one_of_vams_own_accounts_keeps_no_level() {
    let rig = shared_as(Audience::without_levels("owner", &[])).await;
    for table in ["pages", "spaces", "data_sets"] {
        rig.sql(&format!("UPDATE {table} SET owner_user_id = 'operator'"));
    }
    let page = pass(&rig, "operator", "bob").await.unwrap();
    assert_eq!(owners(&rig), ["bob"; 3]);
    assert_eq!(page.audience, "owner");
    assert!(people(&rig).is_empty());
}

/// TA-R200: an admin passes on the app of a closed account, and that account keeps no level.
#[tokio::test]
async fn an_admin_passes_on_only_while_the_owners_account_is_closed() {
    let rig = shared().await;
    let asked = rig.changes.pass_on(admin(&rig, "carol")).await;
    assert_eq!(asked, Err(NotPassed::NotFound));
    nothing_changed(&rig);

    close(&rig, "alice");
    // Without `users:admin` the same person finds no page.
    let asked = pass(&rig, "root", "carol").await;
    assert_eq!(asked, Err(NotPassed::NotFound));
    let page = rig.changes.pass_on(admin(&rig, "carol")).await.unwrap();
    assert_eq!(page.owner_user_id, "carol");
    assert_eq!(people(&rig), [pair("bob", "use")]);
    assert_eq!(events(&rig), [event("root", "alice", "carol", true)]);

    // An admin who names themselves for a closed account may, and the event says it was one.
    let rig = shared().await;
    close(&rig, "alice");
    let page = rig.changes.pass_on(admin(&rig, "root")).await.unwrap();
    assert_eq!(page.owner_user_id, "root");
    assert_eq!(events(&rig), [event("root", "alice", "root", true)]);

    // Nobody but the closed owner has it.
    let rig = shared_as(Audience::without_levels("owner", &[])).await;
    close(&rig, "alice");
    let asked = rig.changes.pass_on(admin(&rig, "carol")).await;
    assert_eq!(asked, Err(NotPassed::NotShared));
    assert_eq!(owners(&rig), ["alice"; 3]);
}

/// The table of `PUT /v1/pages/{id}/owner`, in its order.
#[tokio::test]
async fn each_refusal_comes_in_its_order_and_changes_nothing() {
    let rig = shared().await;
    add_user(&rig, "gone");
    close(&rig, "gone");
    let no_page = PassOn {
        page_id: "pg_none".into(),
        ..ask(&rig, "alice", "bob")
    };
    assert_eq!(rig.changes.pass_on(no_page).await, Err(NotPassed::NotFound));
    // The person comes before access, so it is the same for a stranger and no page.
    for by in ["alice", "carol"] {
        for to in ["gone", "nobody", "", "operator", "local", "marketplace:x"] {
            let refused = pass(&rig, by, to).await;
            assert_eq!(refused, Err(NotPassed::PersonNotActive), "{by} {to}");
        }
    }
    // A stranger learns nothing, also not that the person named is the owner already.
    for to in ["alice", "bob"] {
        assert_eq!(pass(&rig, "carol", to).await, Err(NotPassed::NotFound));
    }
    for to in ["alice", "carol"] {
        assert_eq!(pass(&rig, "bob", to).await, Err(NotPassed::OwnerOnly));
    }
    let refused = pass(&rig, "alice", "alice").await;
    assert_eq!(refused, Err(NotPassed::OwnerAlready));
    nothing_changed(&rig);

    // An admin with a level while the owner is there is a person with a level.
    let asked = PassOn {
        by: "bob".into(),
        ..admin(&rig, "carol")
    };
    assert_eq!(rig.changes.pass_on(asked).await, Err(NotPassed::OwnerOnly));
    // An admin whose own account is closed is nobody.
    add_user(&rig, "left");
    close(&rig, "left");
    close(&rig, "alice");
    let asked = PassOn {
        by: "left".into(),
        ..admin(&rig, "carol")
    };
    assert_eq!(rig.changes.pass_on(asked).await, Err(NotPassed::NotFound));
    // The closed owner's own request finds nothing.
    let refused = pass(&rig, "alice", "carol").await;
    assert_eq!(refused, Err(NotPassed::NotFound));
    nothing_changed(&rig);

    // No small app, then not shared.
    let rig = Rig::new();
    rig.sql("UPDATE pages SET path = 'apps/bills/app.blocks'");
    let refused = pass(&rig, "alice", "bob").await;
    assert_eq!(refused, Err(NotPassed::NotShared));
    rig.sql("UPDATE pages SET path = 'apps/bills/page.json'");
    let refused = pass(&rig, "alice", "bob").await;
    assert_eq!(refused, Err(NotPassed::NotAnApp));
    // Somebody who may read a shared page that is no app.
    rig.sql("UPDATE pages SET kind = 'document', audience = 'org'");
    add_user(&rig, "carol");
    let refused = pass(&rig, "carol", "bob").await;
    assert_eq!(refused, Err(NotPassed::OwnerOnly));
    let refused = pass(&rig, "alice", "bob").await;
    assert_eq!(refused, Err(NotPassed::NotAnApp));
}

#[tokio::test]
async fn a_delete_that_has_begun_refuses_it() {
    let rig = shared().await;
    let mark = |kind: &str| {
        let page = rig.row();
        rig.sql(&format!(
            "DELETE FROM data_removals;
             INSERT INTO data_removals (space_id, page_id, owner_user_id, folder, older_folders,
                 kind, state, who, as_admin, created_at)
             VALUES ('{}', '{}', 'alice', 'apps/bills/data', '[]', '{kind}', 'started', 'alice',
                 0, 1)",
            page.space_id, page.page_id
        ));
    };
    for kind in ["data", "app", "workspace"] {
        mark(kind);
        let refused = pass(&rig, "alice", "bob").await;
        assert_eq!(refused, Err(NotPassed::Unavailable(DELETING)), "{kind}");
    }
    nothing_changed(&rig);
}

/// The person who is named is closed, or the owner is, while the request waits.
#[tokio::test]
async fn what_changed_while_it_waited_is_asked_again() {
    for (closed, want) in [
        ("bob", NotPassed::PersonNotActive),
        ("alice", NotPassed::NotFound),
    ] {
        let rig = shared().await;
        let (watch, reached, go) = held_at(PassStep::Held);
        let changes = rig.changes.clone();
        let asked = ask(&rig, "alice", "bob");
        let passing = tokio::spawn(async move { changes.pass_on_watched(asked, watch).await });
        arrives(reached).await;
        close(&rig, closed);
        go.send(()).unwrap();
        assert_eq!(passing.await.unwrap(), Err(want), "{closed}");
        assert_eq!(owners(&rig), ["alice"; 3]);
        assert!(events(&rig).is_empty());
    }
}

/// TA-R200: the admin's `users:admin` is asked again at the turn, not only the flag that came with
/// the request.
#[tokio::test]
async fn an_admin_who_is_none_any_more_at_their_turn_passes_nothing_on() {
    for lost in ["role", "account"] {
        let rig = shared().await;
        close(&rig, "alice");
        let (watch, reached, go) = held_at(PassStep::Held);
        let changes = rig.changes.clone();
        let asked = admin(&rig, "carol");
        let passing = tokio::spawn(async move { changes.pass_on_watched(asked, watch).await });
        arrives(reached).await;
        match lost {
            "role" => {
                let member = crate::users::UserRole::Member;
                rig.node.store.set_user_role("root", member).unwrap();
            }
            _ => close(&rig, "root"),
        }
        go.send(()).unwrap();
        assert_eq!(passing.await.unwrap(), Err(NotPassed::NotFound), "{lost}");
        assert_eq!(owners(&rig), ["alice"; 3], "{lost}");
        assert!(events(&rig).is_empty(), "{lost}");
    }
}

/// TA-R207: the old owner and an admin ask again, as after a lost answer.
#[tokio::test]
async fn the_same_request_again_gives_the_page_and_writes_nothing() {
    let rig = shared_as(named(&[("bob", Level::Use), ("dan", Level::Use)])).await;
    pass(&rig, "alice", "bob").await.unwrap();
    let before = rig.tables();
    let again = pass(&rig, "alice", "bob").await.unwrap();
    assert_eq!(again.owner_user_id, "bob");
    assert_eq!(rig.tables(), before);
    // Another person named, or another person asking, is a new request.
    assert_eq!(
        pass(&rig, "alice", "carol").await,
        Err(NotPassed::OwnerOnly)
    );
    assert_eq!(pass(&rig, "dan", "bob").await, Err(NotPassed::OwnerOnly));
    assert_eq!(pass(&rig, "carol", "bob").await, Err(NotPassed::NotFound));

    // Passed on once more in between, and then back to the person it was passed to.
    pass(&rig, "bob", "carol").await.unwrap();
    assert_eq!(pass(&rig, "alice", "bob").await, Err(NotPassed::OwnerOnly));
    pass(&rig, "carol", "bob").await.unwrap();
    assert_eq!(pass(&rig, "alice", "bob").await, Err(NotPassed::OwnerOnly));
    assert_eq!(events(&rig).len(), 3);

    // An admin, also one who named themselves.
    for to in ["carol", "root"] {
        let rig = shared().await;
        close(&rig, "alice");
        rig.changes.pass_on(admin(&rig, to)).await.unwrap();
        let again = rig.changes.pass_on(admin(&rig, to)).await.unwrap();
        assert_eq!(again.owner_user_id, to);
        assert_eq!(events(&rig).len(), 1, "{to}");
    }
}

/// TA-R207: a second copy of a request that is still at work waits, and hears the same.
#[tokio::test]
async fn a_copy_that_waited_behind_the_first_hears_the_same() {
    let rig = shared().await;
    let (watch, reached, go) = held_at(PassStep::Held);
    let changes = rig.changes.clone();
    let asked = ask(&rig, "alice", "bob");
    let first = tokio::spawn(async move { changes.pass_on_watched(asked, watch).await });
    arrives(reached).await;
    let changes = rig.changes.clone();
    let asked = ask(&rig, "alice", "bob");
    let second = tokio::spawn(async move { changes.pass_on(asked).await });
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!second.is_finished());
    go.send(()).unwrap();
    for done in [first, second] {
        assert_eq!(done.await.unwrap().unwrap().owner_user_id, "bob");
    }
    assert_eq!(events(&rig).len(), 1);
}

/// TA-R204: what the old owner asked for before the change, and waited with, does nothing to the
/// new owner's app.
#[tokio::test]
async fn what_the_old_owner_waited_with_does_nothing_to_the_app() {
    for waiting in ["share", "go back", "delete data", "delete app", "pass on"] {
        let rig = shared().await;
        let (watch, reached, go) = held_at(PassStep::Held);
        let stale = rig.row();
        let place = stale.space_id.clone();
        let changes = rig.changes.clone();
        let asked = ask(&rig, "alice", "bob");
        let passing = tokio::spawn(async move { changes.pass_on_watched(asked, watch).await });
        arrives(reached).await;

        let changes = rig.changes.clone();
        let (page, again) = (rig.page.clone(), ask(&rig, "alice", "carol"));
        let old = tokio::spawn(async move {
            let said = match waiting {
                "share" => {
                    let to = Audience::without_levels("org", &[]);
                    changes.share(stale, to).await.err()
                }
                "go back" => changes.go_back(stale, 1, "alice".into()).await.err(),
                "delete data" => {
                    let done = changes.delete(page, stale.space_id, RemovalKind::Data, alice());
                    done.await.err()
                }
                "delete app" => {
                    let done = changes.delete(page, stale.space_id, RemovalKind::App, alice());
                    done.await.err()
                }
                _ => {
                    return changes
                        .pass_on(again)
                        .await
                        .err()
                        .map(|no| format!("{no:?}"))
                }
            };
            said.map(|no| format!("{no:?}"))
        });
        // A share and a pass-on wait for the page's turn, the others in the line of the place.
        match waiting {
            "share" | "pass on" => tokio::time::sleep(Duration::from_millis(300)).await,
            _ => {
                while rig.changes.queues.waiting(&place) == 0 {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            }
        }
        assert!(!old.is_finished(), "{waiting}");
        go.send(()).unwrap();
        assert!(passing.await.unwrap().is_ok(), "{waiting}");
        // A second pass-on is checked as a new one: its person has "change" now.
        let want = match waiting {
            "pass on" => "OwnerOnly",
            _ => "NotFound",
        };
        assert_eq!(old.await.unwrap().as_deref(), Some(want), "{waiting}");
        assert_eq!(owners(&rig), ["bob"; 3], "{waiting}");
        assert_eq!(people(&rig), [pair("alice", "change")], "{waiting}");
        assert_eq!(rig.row().audience, "users", "{waiting}");
        assert_eq!(rig.node.newest(&rig.page), a(b"two"), "{waiting}");
        assert_eq!(events(&rig).len(), 1, "{waiting}");
    }
}

/// An admin's delete of an app's data is not the owner's, and goes on.
#[tokio::test]
async fn an_admins_delete_of_data_goes_on_after_a_change() {
    let rig = shared().await;
    let (watch, reached, go) = held_at(PassStep::Held);
    let place = rig.row().space_id;
    let changes = rig.changes.clone();
    let asked = ask(&rig, "alice", "bob");
    let passing = tokio::spawn(async move { changes.pass_on_watched(asked, watch).await });
    arrives(reached).await;
    let changes = rig.changes.clone();
    let (page, space) = (rig.page.clone(), place.clone());
    let root = Asker {
        user_id: "root".into(),
        as_admin: true,
    };
    let delete =
        tokio::spawn(async move { changes.delete(page, space, RemovalKind::Data, root).await });
    while rig.changes.queues.waiting(&place) == 0 {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    go.send(()).unwrap();
    assert!(passing.await.unwrap().is_ok());
    assert_eq!(delete.await.unwrap(), Ok(()));
    assert!(rig.node.newest(&rig.page).is_empty());

    // The new owner deletes the app, and its events go with it.
    let bob = Asker {
        user_id: "bob".into(),
        as_admin: false,
    };
    let page = rig.page.clone();
    let deleted = rig.changes.delete(page, place, RemovalKind::App, bob).await;
    assert_eq!(deleted, Ok(()));
    assert!(events(&rig).is_empty());
}

/// The open notices, oldest first: person, kind and title.
fn notices(rig: &Rig) -> Vec<(String, String, String)> {
    let conn = rig.node.store.connection.lock().unwrap();
    let sql = "SELECT user_id, kind, title FROM notifications WHERE resolved_at IS NULL
               ORDER BY kind, user_id";
    let mut stmt = conn.prepare(sql).unwrap();
    let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)));
    rows.unwrap().map(Result::unwrap).collect()
}

fn notice(who: &str, kind: &str, title: &str) -> (String, String, String) {
    (who.into(), kind.into(), title.into())
}

/// TA-R205: the new owner is told once, no longer that it was shared, and the "not saved" notice
/// moves with the app, also back to an earlier owner.
#[tokio::test]
async fn the_new_owner_is_told_and_the_notices_move_with_the_app() {
    let rig = shared().await;
    let store = &rig.node.store;
    let unreadable = "alice: the data of an app can't be read";
    {
        let conn = store.connection.lock().unwrap();
        crate::notifications::record_app_shared(&conn, &rig.page, "bob").unwrap();
        crate::notifications::record_app_data_not_saved(&conn, &rig.page, true).unwrap();
    }
    assert_eq!(notices(&rig).len(), 2);

    pass(&rig, "alice", "bob").await.unwrap();

    let told = notices(&rig);
    assert_eq!(told.len(), 2, "{told:?}");
    assert_eq!(told[0].0, "bob");
    assert_eq!(told[0].1, "app.passed_on");
    assert!(told[0].2.starts_with("alice passed "), "{told:?}");
    assert_eq!(
        (told[1].0.as_str(), told[1].1.as_str()),
        ("bob", "app_data.not_saved")
    );
    assert!(
        told[1].2.ends_with("can't be read"),
        "{unreadable} {told:?}"
    );

    pass(&rig, "bob", "alice").await.unwrap();
    let told = notices(&rig);
    let who: Vec<_> = told.iter().map(|n| (n.0.as_str(), n.1.as_str())).collect();
    assert_eq!(
        who,
        [("alice", "app.passed_on"), ("alice", "app_data.not_saved")]
    );

    assert!(store.delete_page("alice", &rig.page).is_ok());
    assert!(!notices(&rig).iter().any(|n| n.1 == "app.passed_on"));
}

/// TA-R205: an admin who passes an app to themselves is not told.
#[tokio::test]
async fn an_admin_who_takes_an_app_gets_no_notice() {
    let rig = shared().await;
    close(&rig, "alice");
    rig.changes.pass_on(admin(&rig, "root")).await.unwrap();
    assert!(!notices(&rig).contains(&notice("root", "app.passed_on", "")));
    assert!(!notices(&rig).iter().any(|n| n.1 == "app.passed_on"));
}

#[tokio::test]
async fn a_stop_before_the_commit_changes_nothing_and_after_it_everything_did() {
    for at in [PassStep::Held, PassStep::Commit] {
        let rig = shared().await;
        let stopped = rig
            .changes
            .pass_on_watched(ask(&rig, "alice", "bob"), stop_at(at))
            .await;
        assert_eq!(stopped, Err(NotPassed::Storage), "{at:?}");
        nothing_changed(&rig);
        // The place is free again, and the same request works.
        assert!(pass(&rig, "alice", "bob").await.is_ok(), "{at:?}");
    }
    // The commit is on disk and its answer is not sure: where the owner is says it was written.
    let rig = shared().await;
    let done = rig
        .changes
        .pass_on_watched(ask(&rig, "alice", "bob"), stop_at(PassStep::Committed))
        .await;
    assert_eq!(done.unwrap().owner_user_id, "bob");
    assert_eq!(owners(&rig), ["bob"; 3]);
    assert_eq!(events(&rig).len(), 1);
}

/// A save that fails while the machine is put away refuses. An old mark with no machine there
/// does not: a closed owner's app would stay stuck.
#[tokio::test]
async fn a_machine_that_cant_save_refuses_it() {
    let rig = shared().await;
    let place = rig.row().space_id;
    rig.node.start("sess-mv", None);
    rig.sql(&format!(
        "UPDATE sessions SET workspace_id = '{place}' WHERE session_id = 'sess-mv'"
    ));
    assert_ne!(place, SPACE);
    rig.changes.machines.unsaved.store(true, Ordering::SeqCst);
    let refused = pass(&rig, "alice", "bob").await;
    assert_eq!(refused, Err(NotPassed::Unavailable("disk_full")));
    nothing_changed(&rig);

    // The mark is still there, and no machine is.
    let marked = rig.text("SELECT state FROM data_sets");
    assert_eq!(marked, ["[Text(\"not_saved\")]"]);
    let done = pass(&rig, "alice", "bob").await;
    assert_eq!(done.unwrap().owner_user_id, "bob");
}

#[tokio::test]
async fn an_app_in_use_for_too_long_is_busy() {
    let rig = shared().await;
    let place = rig.row().space_id;
    let turn = rig.changes.queues.try_idle_turn(&place).unwrap();
    let began = Instant::now();
    let refused = pass(&rig, "alice", "bob").await;
    assert_eq!(refused, Err(NotPassed::Busy));
    assert!(began.elapsed() >= LET_GO);
    drop(turn);
    nothing_changed(&rig);
}

#[tokio::test]
async fn the_change_goes_on_when_its_caller_hangs_up() {
    let rig = shared().await;
    let (watch, reached, go) = held_at(PassStep::Held);
    let changes = rig.changes.clone();
    let asked = ask(&rig, "alice", "bob");
    let passing = tokio::spawn(async move { changes.pass_on_watched(asked, watch).await });
    arrives(reached).await;
    passing.abort();
    assert!(passing.await.unwrap_err().is_cancelled());
    go.send(()).unwrap();
    for _ in 0..1000 {
        if rig.row().owner_user_id == "bob" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(owners(&rig), ["bob"; 3]);
}

/// TA-R201: every column of the database that names an owner is either changed with an app's
/// owner or is on this list with the reason why not. A new one fails here until someone decides.
#[test]
fn every_column_that_names_an_owner_is_decided() {
    const CHANGED: &[&str] = &[
        "data_sets.owner_user_id",
        "pages.owner_user_id",
        "spaces.owner_user_id",
    ];
    const THEN: &str = "a row of what happened, or of a request: it names who it was then";
    const OWN: &str = "a person's own thing, which no app's place holds";
    const RUN: &str = "of a run or its chat: a place has no agent, and its rows stay as they are";
    const KEPT: &[(&str, &str)] = &[
        ("data_removals.owner_user_id", THEN),
        ("sessions.owner_user_id", THEN),
        ("approvals.owner_user_id", RUN),
        ("background_jobs.owner_user_id", RUN),
        ("delegations.owner_user_id", RUN),
        ("prepared_threads.owner_user_id", RUN),
        ("run_inbox.owner_user_id", RUN),
        ("runs.owner_principal", RUN),
        ("runs.owner_user_id", RUN),
        (
            "app_create_keys.owner_user_id",
            "of a shared App: a place has none",
        ),
        ("apps.owner_user_id", "a shared App: a place has none"),
        (
            "space_create_keys.owner_user_id",
            "a place is made by the move, with no key",
        ),
        (
            "space_version_keys.owner_user_id",
            "a place has no agent to upgrade",
        ),
        ("agent_access_replays.owner_user_id", OWN),
        ("agents.owner_user_id", OWN),
        ("api_keys.owner_user_id", OWN),
        ("connector_code_exchanges.owner_user_id", OWN),
        ("connector_connections.owner_user_id", OWN),
        ("connector_releases.owner_user_id", OWN),
        ("host_secrets.owner_user_id", OWN),
        ("image_releases.owner_user_id", OWN),
        ("mcp_connections.owner_user_id", OWN),
        ("playbooks.owner_user_id", OWN),
        ("policies.owner_user_id", OWN),
        ("skill_packages.owner_user_id", OWN),
        ("skills.owner_user_id", OWN),
    ];
    let store = SqliteWorkflowStore::in_memory().unwrap();
    let conn = store.pages_conn().unwrap();
    let sql = "SELECT m.name || '.' || c.name FROM sqlite_master m
               JOIN pragma_table_info(m.name) c
               WHERE m.type = 'table' AND c.name LIKE '%owner%'";
    let mut stmt = conn.prepare(sql).unwrap();
    let rows = stmt.query_map([], |r| r.get::<_, String>(0)).unwrap();
    let found: std::collections::BTreeSet<String> = rows.map(Result::unwrap).collect();
    let decided: std::collections::BTreeSet<String> = CHANGED
        .iter()
        .chain(KEPT.iter().map(|(column, _)| column))
        .map(|column| column.to_string())
        .collect();
    assert_eq!(found, decided);
}
