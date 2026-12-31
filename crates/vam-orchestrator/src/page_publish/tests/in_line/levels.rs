//! Presses, opens and stays of a shared app by a colleague (team-apps TA-R45 to TA-R49): what a
//! level lets in, what belongs to the person who asks, and the checks that are made again after a
//! wait.

use std::time::Duration;

use serde_json::json;
use vam_core::{CidAllocator, MockVmm};
use vam_spec::app_press::PressedBy;

use super::app_place::{move_out, moved_page};
use super::presses::pressing;
use super::*;
use crate::app_call::{self, CallJob};
use crate::app_open::{self, OpenJob};
use crate::manager::SessionManager;
use crate::page_calls::Reply;
use crate::page_share::{Audience, Level, Named};

/// The published app in its own place, and these people, who have no level on it yet.
pub(super) async fn shared(people: &[&str]) -> (World, String, String) {
    let world = pressing().await;
    let id = world.page(SNACKS).page_id;
    let place = move_out(&world);
    let role = crate::users::UserRole::Publisher;
    for who in people {
        let store = &world.chat.node.store;
        store.create_user_with_role(who, who, role).unwrap();
    }
    (world, id, place)
}

pub(super) fn owner(world: &World, id: &str) -> String {
    moved_page(world, id).owner_user_id
}

/// The newest version of the app's data: its number and who made it.
fn newest(world: &World, id: &str) -> (u64, String) {
    let mut history = world.chat.node.history(id);
    let newest = history.newest().unwrap();
    (newest.number, newest.facts.who)
}

/// Names `who` with `level`, or nobody.
pub(super) fn give(world: &World, id: &str, who: &str, level: Option<Level>) {
    let to = match level {
        Some(level) => Audience {
            audience: "users".into(),
            org_level: None,
            people: vec![(who.to_string(), Some(level)).into()],
        },
        None => Audience::without_levels("owner", &[]),
    };
    let store = &world.chat.node.store;
    assert!(store
        .save_page_audience(&owner(world, id), id, &to)
        .unwrap());
}

fn company(world: &World, id: &str, level: Level) {
    let to = Audience {
        audience: "org".into(),
        org_level: Some(level),
        people: vec![],
    };
    let store = &world.chat.node.store;
    assert!(store
        .save_page_audience(&owner(world, id), id, &to)
        .unwrap());
}

/// A press of `who`, with a key or without one.
pub(super) fn press_of(world: &World, id: &str, who: &str, key: Option<&str>) -> CallJob {
    let store = world.chat.node.store.clone();
    let factory: crate::VmmFactory = Arc::new(|_, _| Box::new(MockVmm::new()));
    // The app's machine is there, so no press asks for a new one.
    let (manager, _commands) =
        SessionManager::new(store.clone(), Arc::new(CidAllocator::default()), factory);
    CallJob {
        page: moved_page(world, id),
        store,
        manager,
        caller: who.into(),
        key: key.map(str::to_string),
        action: "add".into(),
        input: json!({"title": "tea"}),
        at: None,
        version: None,
    }
}

pub(super) async fn press(world: &World, id: &str, who: &str, key: Option<&str>) -> Reply {
    app_call::handle(press_of(world, id, who, key)).await
}

fn open_of(world: &World, id: &str, who: &str) -> OpenJob {
    let job = press_of(world, id, who, None);
    OpenJob {
        store: job.store,
        manager: job.manager,
        page: job.page,
        caller: job.caller,
        at: None,
    }
}

fn stay(world: &World, id: &str, who: &str) -> Option<Reply> {
    let page = moved_page(world, id);
    app_open::stay(&world.chat.node.store, &page, who, crate::spaces::now())
}

pub(super) fn said(reply: &Reply) -> (u16, &str) {
    (reply.http_status, reply.error_code().unwrap_or_default())
}

fn rows(world: &World, id: &str) -> usize {
    let store = &world.chat.node.store;
    store.app_calls_for_page(id).unwrap().len()
}

fn key_is_taken(world: &World, id: &str, who: &str, key: &str) -> bool {
    let store = &world.chat.node.store;
    store.app_call_by_key(id, who, key).unwrap().is_some()
}

/// Whether the machine was asked for `what` since [`World::asked`] last took the list.
fn was_asked(world: &World, what: &str) -> bool {
    world.machine.lock().unwrap().asked.contains(&what)
}

pub(super) async fn until(what: impl Fn() -> bool) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while !what() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("it did not happen");
}

/// TA-R49: a person with look opens and stays. Their press is refused before anything of it is
/// looked at, keeps no key and counts for nothing, so the same key works with use.
#[tokio::test]
async fn look_opens_and_cannot_press() {
    let (world, id, _) = shared(&["lou"]).await;
    give(&world, &id, "lou", Some(Level::Look));
    let opened = app_open::open(open_of(&world, &id, "lou")).await;
    assert_eq!(said(&opened), (200, ""), "{}", opened.body);
    assert!(stay(&world, &id, "lou").is_none());
    world.asked();
    for _ in 0..31 {
        let refused = press(&world, &id, "lou", Some("k1")).await;
        assert_eq!(said(&refused), (403, "level_too_low"));
    }
    let no_key = press(&world, &id, "lou", None).await;
    assert_eq!(said(&no_key), (403, "level_too_low"));
    let no_button = CallJob {
        action: "nothing".into(),
        ..press_of(&world, &id, "lou", Some("k2"))
    };
    let no_button = app_call::handle(no_button).await;
    assert_eq!(said(&no_button), (403, "level_too_low"));
    assert!(world.asked().is_empty(), "the machine was asked");
    let store = &world.chat.node.store;
    let kept = store.app_calls_for_page(&id).unwrap();
    // Of the 33 refused presses, 30 a minute are kept (TA-R172).
    assert_eq!(kept.len(), 30);
    for row in kept {
        assert_eq!(
            (row.status.as_str(), row.user_id.as_str()),
            ("refused", "lou")
        );
        assert_eq!(row.idempotency_key, None);
    }
    give(&world, &id, "lou", Some(Level::Use));
    let pressed = press(&world, &id, "lou", Some("k1")).await;
    assert_eq!(said(&pressed), (200, ""), "{}", pressed.body);
    // A lower level again: the old key gives no old answer.
    give(&world, &id, "lou", Some(Level::Look));
    let again = press(&world, &id, "lou", Some("k1")).await;
    assert_eq!(said(&again), (403, "level_too_low"));
    assert!(again.body.get("state").is_none());
}

/// TA-R46: without access there is no row and no stored answer, also for a key that had one.
#[tokio::test]
async fn a_removed_person_gets_no_old_answer_and_no_row() {
    let (world, id, _) = shared(&["rem"]).await;
    give(&world, &id, "rem", Some(Level::Use));
    let pressed = press(&world, &id, "rem", Some("k1")).await;
    assert_eq!(said(&pressed), (200, ""), "{}", pressed.body);
    give(&world, &id, "rem", None);
    let before = rows(&world, &id);
    for key in [Some("k1"), Some("k2"), None] {
        let refused = press(&world, &id, "rem", key).await;
        assert_eq!(said(&refused), (404, "page_not_found"));
        assert!(refused.body.get("state").is_none());
    }
    let opened = app_open::open(open_of(&world, &id, "rem")).await;
    assert_eq!(said(&opened), (404, "page_not_found"));
    let stayed = stay(&world, &id, "rem").expect("refused");
    assert_eq!(said(&stayed), (404, "page_not_found"));
    assert_eq!(rows(&world, &id), before);
}

/// TA-R48: the person who asks is the name, the row and the history; the owner is the machine.
#[tokio::test]
async fn a_colleagues_press_is_theirs() {
    let (world, id, place) = shared(&["col"]).await;
    give(&world, &id, "col", Some(Level::Change));
    let ctx = app_call::gate(&press_of(&world, &id, "col", Some("g")), "pc_g")
        .await
        .unwrap_or_else(|refused| panic!("{}", refused.body));
    assert_eq!(ctx.owner, owner(&world, &id));
    assert_eq!(ctx.caller, "col");
    assert_eq!(ctx.by, PressedBy::Person { name: "col".into() });
    assert_eq!(ctx.space_id, place);
    let pressed = press(&world, &id, "col", Some("k1")).await;
    assert_eq!(said(&pressed), (200, ""), "{}", pressed.body);
    assert_eq!(newest(&world, &id).1, "col");
    let store = &world.chat.node.store;
    let row = store.app_call_by_key(&id, "col", "k1").unwrap().unwrap();
    assert_eq!((row.status.as_str(), &row.space_id), ("ok", &place));
    assert!(!key_is_taken(&world, &id, &owner(&world, &id), "k1"));
}

/// TA-R48: a press counts against the 30 of the person who presses, never the owner's.
#[tokio::test]
async fn each_person_has_their_own_presses_a_minute() {
    let (world, id, _) = shared(&["many"]).await;
    give(&world, &id, "many", Some(Level::Use));
    let mut through = 0;
    for n in 0..31 {
        match app_call::gate(&press_of(&world, &id, "many", Some("g")), "pc_g").await {
            Ok(_) => through += 1,
            Err(refused) => assert_eq!(said(&refused), (429, "rate_limited"), "{n}"),
        }
    }
    assert!((10..31).contains(&through), "{through}");
    let owners = press(&world, &id, &owner(&world, &id), Some("o1")).await;
    assert_eq!(said(&owners), (200, ""), "{}", owners.body);
}

/// TA-R45, the first row: a press that waits is checked at its turn. Nothing runs and its key is
/// free again.
#[tokio::test]
async fn a_press_that_waited_is_checked_again_at_its_turn() {
    let (world, id, place) = shared(&["gone", "low", "off", "shut"]).await;
    let store = world.chat.node.store.clone();
    for (who, status, code) in [
        ("gone", 404, "page_not_found"),
        ("low", 403, "level_too_low"),
        ("off", 404, "page_not_found"),
        ("shut", 404, "page_not_found"),
    ] {
        match who {
            "off" => company(&world, &id, Level::Use),
            _ => give(&world, &id, who, Some(Level::Use)),
        }
        world.asked();
        let data = newest(&world, &id).0;
        let turn = queues().call_turn(&place).await.unwrap();
        let waiting = tokio::spawn(app_call::handle(press_of(&world, &id, who, Some(who))));
        until(|| queues().waiting(&place) > 0).await;
        match who {
            "gone" => give(&world, &id, who, None),
            "low" => give(&world, &id, who, Some(Level::Look)),
            "off" => store.put_node_org_sharing(false).unwrap(),
            _ => {
                store.deactivate_user(who).unwrap();
            }
        }
        drop(turn);
        let refused = waiting.await.unwrap();
        assert_eq!(said(&refused), (status, code), "{who}");
        assert!(!key_is_taken(&world, &id, who, who), "{who}");
        assert!(world.asked().is_empty(), "{who}");
        assert_eq!(newest(&world, &id).0, data, "{who}");
        let kept = store.app_calls_for_page(&id).unwrap();
        let row = kept.iter().find(|row| row.user_id == who).unwrap();
        assert_eq!(row.status, "refused", "{who}");
        assert_eq!(row.error_code.as_deref(), Some(code), "{who}");
    }
}

/// TA-R45, a retry that waits and a press that runs: the running press ends and answers, and
/// the retry is checked right before it would get that answer.
#[tokio::test]
async fn a_retry_that_waited_is_checked_before_the_stored_answer() {
    let (world, id, _) = shared(&["ret", "dim"]).await;
    for (who, status, code) in [
        ("ret", 404, "page_not_found"),
        ("dim", 403, "level_too_low"),
    ] {
        give(&world, &id, who, Some(Level::Use));
        let go = Arc::new(tokio::sync::Notify::new());
        world.set(|m| {
            m.first = [Presses::NeedsChanges].into();
            m.prepares = Prepares::Waits(go.clone());
        });
        world.asked();
        let first = tokio::spawn(app_call::handle(press_of(&world, &id, who, Some(who))));
        until(|| was_asked(&world, "prepare")).await;
        let retry = tokio::spawn(app_call::handle(press_of(&world, &id, who, Some(who))));
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(!retry.is_finished() && !first.is_finished(), "{who}");
        match who {
            "ret" => give(&world, &id, who, None),
            _ => give(&world, &id, who, Some(Level::Look)),
        }
        go.notify_one();
        let first = first.await.unwrap();
        assert_eq!(said(&first), (200, ""), "{}", first.body);
        let retry = retry.await.unwrap();
        assert_eq!(said(&retry), (status, code), "{who}");
        assert!(retry.body.get("state").is_none());
        // It ran: its key stays, and with use again the retry gets its answer, not a new press.
        assert!(key_is_taken(&world, &id, who, who));
        give(&world, &id, who, Some(Level::Use));
        world.asked();
        let again = press(&world, &id, who, Some(who)).await;
        assert_eq!(said(&again), (200, ""), "{}", again.body);
        assert!(world.asked().is_empty());
    }
}

/// TA-R45, the opens: one that waits is checked at its turn, one that runs ends.
#[tokio::test]
async fn an_open_that_waited_is_checked_again_and_a_running_one_ends() {
    let (world, id, place) = shared(&["opn"]).await;
    give(&world, &id, "opn", Some(Level::Look));
    let turn = queues().call_turn(&place).await.unwrap();
    let waiting = tokio::spawn(app_open::open(open_of(&world, &id, "opn")));
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!waiting.is_finished());
    give(&world, &id, "opn", None);
    drop(turn);
    let refused = waiting.await.unwrap();
    assert_eq!(said(&refused), (404, "page_not_found"));
    assert!(world.asked().is_empty());

    give(&world, &id, "opn", Some(Level::Look));
    let go = Arc::new(tokio::sync::Notify::new());
    world.set(|m| m.look_waits = Some(go.clone()));
    let running = tokio::spawn(app_open::open(open_of(&world, &id, "opn")));
    until(|| was_asked(&world, "look")).await;
    give(&world, &id, "opn", None);
    go.notify_one();
    let opened = running.await.unwrap();
    assert_eq!(said(&opened), (200, ""), "{}", opened.body);
    let next = stay(&world, &id, "opn").expect("refused");
    assert_eq!(said(&next), (404, "page_not_found"));
}

/// TA-R179, TA-R180: the core is told who presses, from VAM's records, and a press can't say it.
#[tokio::test]
async fn the_core_is_told_who_presses() {
    let (world, id, _place) = shared(&["col"]).await;
    give(&world, &id, "col", Some(Level::Use));
    let store = &world.chat.node.store;
    // Somebody else's display name stays beside their own login name.
    store.set_display_name("col", Some("Asha Rao")).unwrap();
    let from = world.guest.seen().len();
    let pressed = press(&world, &id, "col", Some("p1")).await;
    assert_eq!(said(&pressed), (200, ""), "{}", pressed.body);
    let seen = world.guest.seen();
    let told = seen[from..].iter().find_map(|sent| match &sent.core.ask {
        vam_spec::app_core::CoreAsk::Press { person, .. } => person.clone(),
        _ => None,
    });
    assert_eq!(told.as_deref(), Some("Asha Rao (col)"));

    let mut job = press_of(&world, &id, "col", Some("p2"));
    job.input = json!({"title": "tea", "person": "Somebody"});
    let refused = app_call::handle(job).await;
    assert_eq!(said(&refused), (400, "input_invalid"), "{}", refused.body);
    assert_eq!(refused.body["field"], "person");
}

/// TA-R177: the owner always reads that they approve, a colleague if the owner picked them.
#[tokio::test]
async fn a_read_of_the_app_says_who_approves() {
    let (world, id, _place) = shared(&["col"]).await;
    let store = &world.chat.node.store;
    let owner = owner(&world, &id);
    let told = |who: String| {
        let (world, id) = (&world, &id);
        async move {
            let (status, body) = super::app_place::read_page(world, &who, id).await;
            assert_eq!(status, 200, "{body}");
            body["page"]["approver"].clone()
        }
    };
    assert_eq!(told(owner.clone()).await, true);
    for approver in [false, true] {
        let to = Audience {
            audience: "users".into(),
            org_level: None,
            people: vec![Named {
                user_id: "col".into(),
                level: Some(Level::Use),
                approver,
            }],
        };
        assert!(store.save_page_audience(&owner, &id, &to).unwrap());
        assert_eq!(told("col".into()).await, approver);
    }
    // By the company alone nobody is one.
    company(&world, &id, Level::Use);
    assert_eq!(told("col".into()).await, false);
}

// ---- the shared answer (team-apps TA-R56, TA-R57) --------------------------------------------

/// TA-R56: 50 opens of different people after one press make one look. Each is checked right
/// before it is answered: one who was removed while all waited gets 404.
#[tokio::test]
async fn fifty_opens_after_a_press_make_one_look() {
    let people: Vec<String> = (0..49).map(|n| format!("m{n}")).collect();
    let (world, id, _) = shared(&people.iter().map(String::as_str).collect::<Vec<_>>()).await;
    let store = world.chat.node.store.clone();
    let name = |left_out: &str| {
        let named = people.iter().filter(|who| *who != left_out);
        let to = Audience {
            audience: "users".into(),
            org_level: None,
            people: named
                .map(|who| (who.clone(), Some(Level::Look)).into())
                .collect(),
        };
        let owner = owner(&world, &id);
        assert!(store.save_page_audience(&owner, &id, &to).unwrap());
    };
    name("");
    let owner = owner(&world, &id);
    let pressed = press(&world, &id, &owner, Some("k1")).await;
    assert_eq!(said(&pressed), (200, ""), "{}", pressed.body);
    world.asked();
    let go = Arc::new(tokio::sync::Notify::new());
    world.set(|m| m.look_waits = Some(go.clone()));
    let everyone = std::iter::once(&owner).chain(&people);
    let opens: Vec<_> = everyone
        .map(|who| tokio::spawn(app_open::open(open_of(&world, &id, who))))
        .collect();
    until(|| was_asked(&world, "look")).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    name("m30");
    go.notify_one();
    for (n, open) in opens.into_iter().enumerate() {
        let opened = open.await.unwrap();
        if n == 31 {
            assert_eq!(said(&opened), (404, "page_not_found"));
            assert!(opened.body.get("page").is_none());
            continue;
        }
        assert_eq!(said(&opened), (200, ""), "{n}: {}", opened.body);
        assert_eq!(opened.body["coldStart"], false);
        let drawn = opened.body["page"]["clean"]["body"].as_str().unwrap();
        assert!(drawn.contains("tea"), "{drawn}");
    }
    assert_eq!(world.asked(), ["look"]);
}

/// The owner's open: what the machine was asked for it.
async fn open_asks(world: &World, id: &str) -> Vec<&'static str> {
    let owner = owner(world, id);
    let opened = app_open::open(open_of(world, id, &owner)).await;
    assert_eq!(said(&opened), (200, ""), "{}", opened.body);
    world.asked()
}

/// A look, and then an open that is answered from it.
async fn looked_and_kept(world: &World, id: &str, why: &str) {
    assert_eq!(open_asks(world, id).await.first(), Some(&"look"), "{why}");
    assert!(open_asks(world, id).await.is_empty(), "after {why}");
}

/// The app's machine is stopped by marking it, and runs again with [`run_again`].
#[derive(Clone)]
struct Marks(Arc<SqliteWorkflowStore>);

impl crate::page_data::turn::EndAppSession for Marks {
    async fn end(&self, _session: String, _space: String) -> Result<(), crate::OrchestratorError> {
        let conn = self.0.connection.lock().unwrap();
        let sql = "UPDATE sessions SET observed_state = 'TERMINATED' WHERE session_id = ?1";
        conn.execute(sql, [SESSION]).unwrap();
        Ok(())
    }
}

fn run_again(world: &World) {
    let conn = world.chat.node.store.connection.lock().unwrap();
    let sql = "UPDATE sessions SET observed_state = 'RUNNING' WHERE session_id = ?1";
    conn.execute(sql, [SESSION]).unwrap();
}

/// TA-R57, each reason alone.
#[tokio::test]
async fn what_ends_a_shared_answer() {
    let (world, id, place) = shared(&[]).await;
    let owner = owner(&world, &id);
    looked_and_kept(&world, &id, "nothing").await;

    let pressed = press(&world, &id, &owner, Some("k1")).await;
    assert_eq!(said(&pressed), (200, ""), "{}", pressed.body);
    world.asked();
    looked_and_kept(&world, &id, "a press").await;

    // A press that did not save: its turn is enough.
    world.set(|m| m.first = [Presses::Fails(1)].into());
    let failed = press(&world, &id, &owner, Some("k2")).await;
    assert_ne!(failed.http_status, 200, "{}", failed.body);
    world.asked();
    looked_and_kept(&world, &id, "a press that failed").await;

    let changes = crate::page_data::turn::Changes {
        store: world.chat.node.store.clone(),
        layout: world.chat.node.wm.layout().clone(),
        queues: queues(),
        machines: Marks(world.chat.node.store.clone()),
    };
    let restored = changes
        .go_back(moved_page(&world, &id), 1, owner.clone())
        .await;
    assert!(restored.is_ok_and(|r| r.changed));
    run_again(&world);
    world.asked();
    looked_and_kept(&world, &id, "going back").await;

    let asker = crate::data_sets::removals::Asker {
        user_id: owner.clone(),
        as_admin: false,
    };
    let data = crate::data_sets::removals::RemovalKind::Data;
    let deleted = changes.delete(id.clone(), place.clone(), data, asker).await;
    assert!(deleted.is_ok());
    run_again(&world);
    world.asked();
    looked_and_kept(&world, &id, "deleting the data").await;

    let store = &world.chat.node.store;
    // An idle machine has no run: the one of these tests ends for the sweep.
    {
        let conn = store.connection.lock().unwrap();
        conn.execute_batch("UPDATE runs SET state = 'SUCCEEDED'")
            .unwrap();
    }
    let later = crate::spaces::now() + 100_000;
    let slept =
        crate::app_idle::sweep_idle_app_sessions_with(store, queues(), later, 60, |_| async {
            Ok(())
        });
    assert_eq!(slept.await.unwrap(), 1);
    looked_and_kept(&world, &id, "the machine put to sleep").await;

    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(11)).await;
    tokio::time::resume();
    looked_and_kept(&world, &id, "11 seconds").await;

    // A look that failed is shared with no one: the next open looks again.
    drop(queues().call_turn(&place).await.unwrap());
    world.set(|m| m.look = Some(says(code::APP_FAULTS, json!({}))));
    for _ in 0..2 {
        let failed = app_open::open(open_of(&world, &id, &owner)).await;
        assert_eq!(failed.http_status, 422, "{}", failed.body);
        assert_eq!(world.asked(), ["look"]);
    }
    world.set(|m| m.look = None);
    looked_and_kept(&world, &id, "a failed look").await;

    // Another version is published than the one that was looked at.
    {
        let conn = store.connection.lock().unwrap();
        conn.execute_batch(&format!(
            "CREATE TEMP TABLE newer AS SELECT * FROM page_versions WHERE page_id = '{id}';
             UPDATE newer SET version = 2;
             INSERT INTO page_versions SELECT * FROM newer;
             DROP TABLE newer;
             UPDATE pages SET current_version = 2 WHERE page_id = '{id}';"
        ))
        .unwrap();
    }
    looked_and_kept(&world, &id, "a new version").await;
}

/// TA-R58: a place's line lets more than four wait and four of one person, the owner too; the
/// owner's work on the data waits there as well. A private app in a workspace keeps four.
#[tokio::test]
async fn who_waits_decides_in_a_place_and_not_in_a_workspace() {
    let (world, id, place) = shared(&["col"]).await;
    give(&world, &id, "col", Some(Level::Use));
    let owner = owner(&world, &id);
    let turn = queues().call_turn(&place).await.unwrap();
    let mut waiting = Vec::new();
    for n in 0..4 {
        let key = format!("o{n}");
        let job = press_of(&world, &id, &owner, Some(&key));
        waiting.push(tokio::spawn(app_call::handle(job)));
    }
    until(|| queues().waiting(&place) == 4).await;
    let fifth = press(&world, &id, &owner, Some("o4")).await;
    assert_eq!(said(&fifth), (429, "app_busy"));
    assert!(fifth.retry_after.is_some());
    let job = press_of(&world, &id, "col", Some("c0"));
    waiting.push(tokio::spawn(app_call::handle(job)));
    until(|| queues().waiting(&place) == 5).await;
    let changes = crate::page_data::turn::Changes {
        store: world.chat.node.store.clone(),
        layout: world.chat.node.wm.layout().clone(),
        queues: queues(),
        machines: Marks(world.chat.node.store.clone()),
    };
    let held = tokio::spawn({
        let place = place.clone();
        async move { changes.hold(&place, None).await.map(drop) }
    });
    until(|| queues().waiting(&place) == 6).await;
    drop(turn);
    for press in waiting {
        let pressed = press.await.unwrap();
        assert_eq!(said(&pressed), (200, ""), "{}", pressed.body);
    }
    assert!(held.await.unwrap().is_ok());
    drop(world);

    let world = pressing().await;
    let turn = queues().call_turn(SPACE).await.unwrap();
    let waiting: Vec<_> = (0..4)
        .map(|n| {
            let job = super::presses::job(&world, &format!("w{n}"), "add", json!({"title": "t"}));
            tokio::spawn(app_call::handle(job))
        })
        .collect();
    until(|| queues().waiting(SPACE) == 4).await;
    let job = super::presses::job(&world, "w4", "add", json!({"title": "t"}));
    assert_eq!(said(&app_call::handle(job).await), (429, "app_busy"));
    drop(turn);
    for press in waiting {
        assert_eq!(press.await.unwrap().http_status, 200);
    }
}
