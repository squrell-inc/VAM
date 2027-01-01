//! Opens of an app made of files (full-apps FA-R150 to FA-R169), from the job to its answer: on
//! the node of the press tests, with real data histories and the stand-in machine. The machine
//! there is a run's; a test that needs the app's own makes it one.

use std::time::Duration;

use tokio::sync::Notify;
use vam_core::{CidAllocator, MockVmm};
use vam_spec::v1::RunAppHandlerResponse;

use super::presses::{job, owner, pressing};
use super::*;
use crate::app_call;
use crate::app_data::Permit;
use crate::app_open::{self, OpenJob};
use crate::data_sets::saving::Why;
use crate::manager::{ManagerCommand, SessionManager};
use crate::page_calls::Reply as Answer;

const GO_NEWER: &str = "Go to newer data in the history, or delete the data.";

fn open_job(world: &World) -> OpenJob {
    let press = job(world, "unused", "add", json!({}));
    OpenJob {
        store: press.store,
        manager: press.manager,
        page: press.page,
        caller: press.caller,
        at: None,
    }
}

async fn open(world: &World) -> Answer {
    app_open::open(open_job(world)).await
}

fn stay(world: &World, page: &PageRow, caller: &str) -> Option<Answer> {
    app_open::stay(&world.chat.node.store, page, caller, crate::spaces::now())
}

fn code(answer: &Answer) -> (u16, &str) {
    (answer.http_status, answer.error_code().unwrap_or_default())
}

fn body(answer: &Answer) -> &str {
    answer.body["page"]["clean"]["body"]
        .as_str()
        .unwrap_or_default()
}

fn sql(world: &World, sql: &str) {
    let conn = world.chat.node.store.connection.lock().unwrap();
    conn.execute_batch(sql).unwrap();
}

async fn until_asked(world: &World, what: &str) {
    let asked = async {
        while !world.machine.lock().unwrap().asked.contains(&what) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(30), asked)
        .await
        .expect("the machine was not asked");
}

async fn pause() {
    tokio::time::sleep(Duration::from_millis(150)).await;
}

fn needs(needs: Needs) -> Value {
    says(code::NEEDS_PREPARE, json!({ "needs": needs }))
}

/// No press row and no line on a receipt (FA-R158).
fn leaves_no_trace(world: &World) {
    let store = &world.chat.node.store;
    let page = world.page(SNACKS).page_id;
    assert!(store.app_calls_for_page(&page).unwrap().is_empty());
    assert!(app_call::receipt_lines(store, &world.chat.run).is_empty());
}

// ---- the look and the answer (FA-R152, FA-R154, FA-R157, FA-R158) ----------------------------

#[tokio::test]
async fn an_open_looks_once_with_the_published_files_and_draws_the_page() {
    let world = pressing().await;
    // Edits that are not published don't count.
    world.chat.write("apps/snacks/actions.sql", b"broken");
    // What an earlier request left open, and a look that asks for a save (FA-R41).
    let permit = Permit {
        page_id: world.page(SNACKS).page_id,
        why: Why {
            cause: Cause::Press,
            who: owner(&world),
            press: None,
        },
    };
    world.chat.node.store.app_data.allow_save(SESSION, permit);
    world.set(|m| m.saves_after_a_look = true);
    let from = world.guest.seen().len();
    let answer = open(&world).await;
    assert_eq!(answer.http_status, 200, "{}", answer.body);
    let mut fields: Vec<&String> = answer.body.as_object().unwrap().keys().collect();
    fields.sort();
    assert_eq!(fields, ["coldStart", "durationMs", "page", "status"]);
    assert_eq!(answer.body["status"], "ok");
    // The run's machine was there (FA-R162).
    assert_eq!(answer.body["coldStart"], false);
    assert_eq!(answer.body["page"]["version"], 1);
    assert!(body(&answer).contains("tea"), "{}", answer.body);

    assert_eq!(world.asked(), ["look"]);
    let seen = world.guest.seen();
    let sent = &seen[from];
    assert!(sent.request.only_look && sent.request.has_data);
    assert_eq!(sent.request.snapshot_path, "");
    assert_eq!(sent.core.limit_ms, 5_000);
    assert_eq!(sent.core.files["actions.sql"], ACTIONS);
    assert!(!sent.core.files.contains_key("page.json"));

    let saves = world.saves();
    assert_eq!(saves.len(), 1);
    assert_eq!(saves[0].error.as_ref().map(|e| e.code), Some(9));
    assert_eq!(world.newest_data(SNACKS).0, 2);
    assert!(world.line_is_free());
    leaves_no_trace(&world);
}

#[tokio::test]
async fn a_page_that_cant_be_drawn_is_left_out_of_an_ok_answer() {
    let mut world = pressing().await;
    // Ten tables of one long row are over 1 MiB of a page (PL-R6).
    let table = "Table(data.items, [Col(\"What\", item.title)])";
    let screen = format!("root = Page(\"A\", [{}])\n", [table; 10].join(", "));
    world
        .chat
        .write("apps/snacks/app.blocks", screen.as_bytes());
    world.publish(SNACKS).await.unwrap();
    world.asked();
    let items = json!([{"id": 1, "title": "x".repeat(150_000), "cost": 1}]);
    world.set(|m| {
        m.look = Some(json!({"ok": true, "state": {"items": items, "total": {"line": "1"}}}));
    });
    let answer = open(&world).await;
    assert_eq!(answer.http_status, 200, "{}", answer.body);
    assert_eq!(answer.body["status"], "ok");
    assert!(answer.body.get("page").is_none());
}

// ---- what a look asks for (FA-R153) ----------------------------------------------------------

#[tokio::test]
async fn a_look_that_asks_for_tables_changes_or_a_repair_gets_one_prepare() {
    let world = pressing().await;
    let ran = || Prepares::Runs(json!({"ok": true, "state": state()}));
    for (needed, prepares, cause, version) in [
        (Needs::Changes, ran(), Cause::TablesChanged, 3),
        (Needs::Tables, ran(), Cause::TablesChanged, 4),
        // A repair, and one that runs a missing change too.
        (Needs::Repair, ran(), Cause::AgentEdit, 5),
        // A repair without a change adds no version.
        (Needs::Repair, Prepares::Saves, Cause::AgentEdit, 5),
    ] {
        world.set(|m| {
            m.look = Some(needs(needed));
            m.prepares = prepares;
        });
        let from = world.guest.seen().len();
        let answer = open(&world).await;
        assert_eq!(answer.http_status, 200, "{needed:?}: {}", answer.body);
        assert!(body(&answer).contains("tea"), "{}", answer.body);
        // Its answer is the screen: no second look.
        assert_eq!(world.asked(), ["look", "prepare"], "{needed:?}");
        let sent = &world.guest.seen()[from + 1];
        assert!(!sent.request.only_look && sent.request.has_data);
        assert_eq!(sent.core.limit_ms, 10_000);
        let newest = (version, cause, "vam".to_string());
        assert_eq!(world.newest_data(SNACKS), newest, "{needed:?}");
        assert!(world.save_is_refused().await);
    }
    let mut history = world.chat.node.history(&world.page(SNACKS).page_id);
    assert!(history
        .versions()
        .unwrap()
        .iter()
        .all(|v| v.facts.press.is_none()));
    leaves_no_trace(&world);
}

#[tokio::test]
async fn an_open_whose_save_fails_is_still_answered() {
    let world = pressing().await;
    for prepares in [Prepares::CantBeSaved, Prepares::LosesTheFolder] {
        world.set(|m| {
            m.look = Some(needs(Needs::Repair));
            m.prepares = prepares;
        });
        let answer = open(&world).await;
        assert_eq!(answer.http_status, 200, "{}", answer.body);
        assert!(body(&answer).contains("tea"), "{}", answer.body);
        assert_eq!(world.newest_data(SNACKS).0, 2);
        assert!(world.save_is_refused().await);
    }
}

// ---- what can fail (FA-R155) -----------------------------------------------------------------

/// Opens, and looks at what every failed open holds to: no page, no word of a press's save, no
/// permit left and the line free.
async fn fails(world: &World, case: &str, status: u16, error: &str) -> Answer {
    let answer = open(world).await;
    assert_eq!(code(&answer), (status, error), "{case}: {}", answer.body);
    assert!(answer.body.get("page").is_none(), "{case}");
    let words = answer.body["message"].as_str().unwrap_or_default();
    assert!(!words.contains(app_call::MAY_BE_SAVED), "{case}: {words}");
    assert!(world.line_is_free(), "{case}");
    assert!(world.save_is_refused().await, "{case}");
    answer
}

#[tokio::test]
async fn each_answer_of_a_look_that_fails_has_its_code() {
    let world = pressing().await;
    for app_code in ["refused", "app_faults", "damaged", "too_much_data"] {
        world.set(|m| m.look = Some(says(app_code, json!({}))));
        let answer = fails(&world, app_code, 422, "app_error").await;
        assert_eq!(answer.body["appCode"], app_code);
        assert_eq!(answer.body["appMessage"], "the core's words");
    }
    for (look, status, error) in [
        (says("too_slow", json!({})), 504, "handler_timeout"),
        (says("busy", json!({})), 429, "app_busy"),
        (
            says(code::NEEDS_PREPARE, json!({})),
            422,
            "handler_bad_output",
        ),
        (json!({"ok": true}), 422, "handler_bad_output"),
    ] {
        world.set(|m| m.look = Some(look.clone()));
        let answer = fails(&world, error, status, error).await;
        assert_eq!(
            answer.retry_after.is_some(),
            status == 429,
            "{}",
            answer.body
        );
    }
    world.set(|m| m.silent_look = true);
    let answer = fails(&world, "lost", 503, "machine_unavailable").await;
    assert!(answer.retry_after.is_some());
    world.set(|m| {
        m.silent_look = false;
        m.lost = true;
    });
    let answer = fails(&world, "no data", 503, "app_data_unavailable").await;
    assert_eq!(answer.body["reason"], "missing");
    assert_eq!(world.newest_data(SNACKS).0, 2);
    leaves_no_trace(&world);
}

#[tokio::test]
async fn each_answer_of_a_prepare_that_fails_has_its_code() {
    let world = pressing().await;
    world.set(|m| m.look = Some(needs(Needs::Changes)));
    let response = |exit_code, stdout: &str, timed_out| {
        Prepares::Responds(RunAppHandlerResponse {
            exit_code,
            stdout: stdout.into(),
            timed_out,
            ..Default::default()
        })
    };
    let failed = "changes/001-a.sql: NOT NULL constraint failed: snack.shop. Nothing was changed.";
    let change_failed = json!({"ok": false,
        "error": {"code": code::CHANGE_FAILED, "message": failed}});
    world.set(|m| m.prepares = Prepares::Says(change_failed));
    let answer = fails(&world, "change", 422, "app_change_failed").await;
    assert_eq!(answer.body["appCode"], "change_failed");
    assert_eq!(answer.body["appMessage"], format!("{failed} {GO_NEWER}"));
    for (case, prepares, status, error) in [
        (
            "faults",
            Prepares::Says(says("app_faults", json!({}))),
            422,
            "app_error",
        ),
        (
            "asks again",
            Prepares::Says(needs(Needs::Changes)),
            422,
            "handler_bad_output",
        ),
        ("exit", response(2, "", false), 422, "handler_exit"),
        (
            "unread",
            response(0, "not json", false),
            422,
            "handler_bad_output",
        ),
        ("killed", response(124, "", true), 504, "handler_timeout"),
        ("lost", Prepares::Closes, 503, "machine_unavailable"),
        (
            "gone",
            Prepares::Fails(crate::small_app::NO_DATA),
            503,
            "app_data_unavailable",
        ),
        ("old", Prepares::Fails(12), 503, "machine_unavailable"),
    ] {
        world.set(|m| m.prepares = prepares);
        fails(&world, case, status, error).await;
        assert_eq!(world.newest_data(SNACKS).0, 2, "{case}");
    }
    // The changes are saved, and a question failed after them.
    world.set(|m| m.prepares = Prepares::Runs(json!({"ok": true})));
    let answer = fails(&world, "unseen", 422, "app_error").await;
    assert_eq!(answer.body["appCode"], "app_faults");
    assert_eq!(
        answer.body["appMessage"],
        "Saved, but the screen could not be updated"
    );
    assert_eq!(world.newest_data(SNACKS).0, 3);
    leaves_no_trace(&world);
}

// ---- who may open, stays and the rate (FA-R150, FA-R165, FA-R168) ----------------------------

#[tokio::test]
async fn only_whom_a_press_lets_in_may_open_or_stay() {
    let world = pressing().await;
    let page = world.page(SNACKS);
    let both = |page: PageRow, caller: String| {
        let world = &world;
        async move {
            let job = OpenJob {
                page: page.clone(),
                caller: caller.clone(),
                ..open_job(world)
            };
            let opened = app_open::open(job).await;
            let stayed = stay(world, &page, &caller).expect("refused");
            assert_eq!(code(&opened), code(&stayed));
            let (status, error) = code(&opened);
            (status, error.to_string())
        }
    };
    let refused = |status, error: &str| (status, error.to_string());
    let got = both(page.clone(), "mallory".into()).await;
    assert_eq!(got, refused(404, "page_not_found"));
    // An app with a program of its own has no look, and a card is no app.
    let mut old = page.clone();
    old.path = "apps/snacks/page.json".into();
    let mut card = page.clone();
    card.kind = "card".into();
    for other in [old, card] {
        let got = both(other, owner(&world)).await;
        assert_eq!(got, refused(404, "not_an_app"));
    }
    sql(&world, "UPDATE spaces SET agent_urn = 'urn:vam:agent:gone'");
    let got = both(page.clone(), owner(&world)).await;
    assert_eq!(got, refused(403, "agent_not_runnable"));
    sql(&world, "DELETE FROM spaces");
    let got = both(page.clone(), owner(&world)).await;
    assert_eq!(got, refused(404, "page_not_found"));
    assert_eq!(world.asked(), Vec::<&str>::new());
}

#[tokio::test]
async fn a_stay_keeps_the_apps_own_machine_and_asks_it_nothing() {
    let world = pressing().await;
    let store = &world.chat.node.store;
    let page = world.page(SNACKS);
    // A run's machine: 204, and nothing is noted.
    assert_eq!(stay(&world, &page, &owner(&world)), None);
    assert_eq!(store.app_use.last(SESSION), None);
    sql(&world, "UPDATE sessions SET origin = 'app'");
    let answer = open(&world).await;
    assert_eq!(answer.http_status, 200, "{}", answer.body);
    let opened = store.app_use.last(SESSION).expect("the open counts as use");
    let from = world.guest.seen().len();
    assert_eq!(stay(&world, &page, &owner(&world)), None);
    assert!(store.app_use.last(SESSION).unwrap() >= opened);
    assert_eq!(world.guest.seen().len(), from);
    assert!(world.line_is_free());
    leaves_no_trace(&world);
}

#[tokio::test]
async fn an_open_whose_look_fails_counts_as_use_like_a_good_one() {
    let world = pressing().await;
    let store = &world.chat.node.store;
    let page = world.page(SNACKS);
    // The app's machine, started more than the 30 minutes of the stays ago.
    sql(&world, "UPDATE sessions SET origin = 'app', created_at = 1");
    assert_eq!(stay(&world, &page, &owner(&world)), None);
    assert_eq!(store.app_use.last(SESSION), None);
    world.set(|m| m.look = Some(says("refused", json!({}))));
    fails(&world, "refused", 422, "app_error").await;
    let opened = store.app_use.last(SESSION).expect("the open counts as use");
    let now = crate::spaces::now();
    assert!(store.idle_app_sessions(now, 300, None).unwrap().is_empty());
    assert!(store.note_stay(&page.space_id, opened + 30 * 60).unwrap());
}

#[tokio::test]
async fn opens_and_stays_share_a_rate_that_a_press_does_not() {
    let world = pressing().await;
    let page = world.page(SNACKS);
    let user = owner(&world);
    // The presses of the minute are used up: an open is not touched by that.
    let presses = app_call::rate_limiter();
    let now = std::time::Instant::now();
    while app_call::check_rate(presses, &user, &page.page_id, now).is_ok() {}
    assert_eq!(open(&world).await.http_status, 200);
    let mut stays = 0;
    let refused = loop {
        match stay(&world, &page, &user) {
            None => stays += 1,
            Some(reply) => break reply,
        }
    };
    // 19 after the open, and at most the few that came back meanwhile.
    assert!((19..30).contains(&stays), "{stays}");
    assert_eq!(code(&refused), (429, "rate_limited"));
    assert!(refused.retry_after.is_some());
    assert_eq!(code(&open(&world).await), (429, "rate_limited"));
    // And a stay counts for no press.
    let later = now + Duration::from_secs(2);
    assert!(app_call::peek_rate(presses, &user, &page.page_id, later).is_ok());
}

// ---- the line (FA-R159, FA-R160, FA-R163) ----------------------------------------------------

#[tokio::test]
async fn an_open_that_gets_no_place_in_15_seconds_is_busy() {
    let world = pressing().await;
    let turn = queues().call_turn(SPACE).await.unwrap();
    tokio::time::pause();
    let started = tokio::time::Instant::now();
    let answer = open(&world).await;
    assert_eq!(code(&answer), (429, "app_busy"));
    assert!(answer.retry_after.is_some());
    assert_eq!(started.elapsed().as_secs(), 15);
    assert_eq!(world.asked(), Vec::<&str>::new());
    drop(turn);
}

#[tokio::test]
async fn an_open_waits_for_a_runs_machine_and_lets_a_press_go_meanwhile() {
    let world = pressing().await;
    sql(&world, "UPDATE sessions SET observed_state = 'BOOTING'");
    let press = async {
        pause().await;
        // The open has given its place back, so the press gets it.
        app_call::handle(job(&world, "p1", "add", json!({"title": "tea"}))).await
    };
    let up = async {
        pause().await;
        pause().await;
        pause().await;
        assert!(world.asked().is_empty());
        sql(&world, "UPDATE sessions SET observed_state = 'RUNNING'");
    };
    let (opened, pressed, ()) = tokio::join!(open(&world), press, up);
    assert_eq!(opened.http_status, 200, "{}", opened.body);
    assert_eq!(pressed.http_status, 200, "{}", pressed.body);
    assert_eq!(opened.body["coldStart"], false);

    // A machine that does not come up: busy, after 15 s in all.
    sql(&world, "UPDATE sessions SET observed_state = 'BOOTING'");
    tokio::time::pause();
    let started = tokio::time::Instant::now();
    assert_eq!(code(&open(&world).await), (429, "app_busy"));
    assert_eq!(started.elapsed().as_secs(), 15);
}

#[tokio::test]
async fn an_open_with_no_machine_there_starts_one_and_says_cold_start() {
    let world = pressing().await;
    sql(&world, "UPDATE sessions SET observed_state = 'TERMINATED'");
    world.set(|m| m.look = Some(json!({"ok": true, "state": state()})));
    let mut job = open_job(&world);
    let factory: crate::VmmFactory = Arc::new(|_, _| Box::new(MockVmm::new()));
    let (manager, mut commands) = SessionManager::new(
        job.store.clone(),
        Arc::new(CidAllocator::default()),
        factory,
    );
    job.manager = manager;
    // The new machine is the stand-in: its socket leads there.
    let guest = world.guest.target().vm_id;
    let booted = async {
        let Some(ManagerCommand::CreateSession {
            session_id,
            vm_id,
            reply,
            ..
        }) = commands.recv().await
        else {
            panic!("no machine was asked for");
        };
        world.chat.node.wm.release_lock(SPACE, SESSION).unwrap();
        world.chat.node.lay_out(&session_id);
        let socket = vam_core::jail::vsock_uds_path(&vm_id);
        std::fs::create_dir_all(socket.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(vam_core::jail::vsock_uds_path(&guest), &socket).unwrap();
        reply.send(Ok(())).unwrap();
        socket
    };
    let (answer, socket) = tokio::join!(app_open::open(job), booted);
    let _ = std::fs::remove_file(socket);
    assert_eq!(answer.http_status, 200, "{}", answer.body);
    assert_eq!(answer.body["coldStart"], true);
}

#[tokio::test]
async fn a_parked_run_stays_parked_and_the_open_is_busy_at_once() {
    let world = pressing().await;
    let store = world.chat.node.store.clone();
    sql(&world, "UPDATE sessions SET observed_state = 'TERMINATED'");
    sql(
        &world,
        "INSERT INTO runs (run_id, state, revision) VALUES ('parked', 'PAUSED', 1)",
    );
    store.reserve_workspace(SPACE, "parked", i64::MAX).unwrap();
    assert_eq!(code(&open(&world).await), (429, "app_busy"));
    assert_eq!(stay(&world, &world.page(SNACKS), &owner(&world)), None);
    assert_eq!(store.get_run_state("parked").unwrap(), "PAUSED");
    assert!(store.live_session_on_workspace(SPACE).unwrap().is_none());
}

#[tokio::test]
async fn a_run_starts_after_a_running_open_and_before_all_that_wait() {
    let world = pressing().await;
    let go = Arc::new(Notify::new());
    world.set(|m| m.look_waits = Some(go.clone()));
    let waiting = async {
        until_asked(&world, "look").await;
        let run_start = queues().run_start(SPACE, Duration::from_secs(30));
        let press = app_call::handle(job(&world, "p1", "add", json!({"title": "tea"})));
        let second = open(&world);
        let order = async {
            let guard = run_start.await.expect("the run start");
            // The open is over, and nothing else was sent.
            assert_eq!(world.asked(), ["look"]);
            pause().await;
            assert!(world.asked().is_empty());
            world.set(|m| m.look_waits = None);
            drop(guard);
        };
        let release = async {
            pause().await;
            go.notify_one();
        };
        let (press, second, (), ()) = tokio::join!(press, second, order, release);
        (press, second)
    };
    let (first, (press, second)) = tokio::join!(open(&world), waiting);
    for answer in [first, press, second] {
        assert_eq!(answer.http_status, 200, "{}", answer.body);
    }
}

// ---- when something changes meanwhile (FA-R152, FA-R169) -------------------------------------

/// Holds the line, lets the open wait in it, does `meanwhile` and gives the open's answer.
async fn opened_after(world: &World, meanwhile: impl FnOnce()) -> Answer {
    let turn = queues().call_turn(SPACE).await.unwrap();
    let release = async {
        pause().await;
        meanwhile();
        drop(turn);
    };
    tokio::join!(open(world), release).0
}

#[tokio::test]
async fn what_changed_while_an_open_waited_counts() {
    let world = pressing().await;
    let answer = opened_after(&world, || {
        sql(&world, "UPDATE spaces SET agent_urn = 'urn:vam:agent:gone'");
    })
    .await;
    assert_eq!(code(&answer), (403, "agent_not_runnable"));
    sql(
        &world,
        &format!("UPDATE spaces SET agent_urn = '{}'", super::presses::AGENT),
    );
    let page = world.page(SNACKS).page_id;
    let answer = opened_after(&world, || {
        sql(
            &world,
            &format!("DELETE FROM pages WHERE page_id = '{page}'"),
        );
    })
    .await;
    assert_eq!(code(&answer), (404, "page_not_found"));
    assert_eq!(world.asked(), Vec::<&str>::new());
}

#[tokio::test]
async fn a_publish_while_the_open_waits_is_looked_at_and_one_after_the_look_is_not() {
    let mut world = pressing().await;
    let screen = SCREEN.replace("Text(data.total.line)", "Text(\"The new screen\")");
    world
        .chat
        .write("apps/snacks/app.blocks", screen.as_bytes());
    world.chat.turn();
    let turn = queues().call_turn(SPACE).await.unwrap();
    let publish = world.publish_the_turn(SNACKS);
    let opening = open_job(&world);
    let waiting = async {
        until_asked(&world, "check").await;
        pause().await;
        app_open::open(opening).await
    };
    let release = async {
        until_asked(&world, "check").await;
        pause().await;
        pause().await;
        drop(turn);
    };
    let (published, answer, ()) = tokio::join!(publish, waiting, release);
    assert_eq!(published.unwrap()["version"], 2);
    assert_eq!(answer.body["page"]["version"], 2, "{}", answer.body);
    assert!(body(&answer).contains("The new screen"), "{}", answer.body);

    let job = open_job(&world);
    let seen = app_open::looked(&job).await.expect("a look");
    let newer = screen.replace("The new screen", "A newer screen");
    world.chat.write("apps/snacks/app.blocks", newer.as_bytes());
    world.publish(SNACKS).await.unwrap();
    let answer = app_open::drawn(&job.store, seen, std::time::Instant::now()).await;
    assert_eq!(answer.body["page"]["version"], 2, "{}", answer.body);
    assert!(body(&answer).contains("The new screen"), "{}", answer.body);
}

#[tokio::test]
async fn an_open_whose_caller_hangs_up_is_finished() {
    let world = pressing().await;
    sql(&world, "UPDATE sessions SET origin = 'app'");
    let go = Arc::new(Notify::new());
    world.set(|m| m.look_waits = Some(go.clone()));
    tokio::select! {
        answer = open(&world) => panic!("the open ended: {}", answer.body),
        () = until_asked(&world, "look") => {}
    }
    assert!(!world.line_is_free(), "the open still has its place");
    go.notify_one();
    let store = &world.chat.node.store;
    let finished = async {
        while store.app_use.last(SESSION).is_none() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(30), finished)
        .await
        .expect("the open was not finished");
    pause().await;
    assert!(world.line_is_free());
}

// ---- a place in an app with screens (FA-R255 to FA-R257, FA-R266) ----------------------------

async fn open_at(world: &World, at: Value) -> Answer {
    let job = OpenJob {
        at: Some(at),
        ..open_job(world)
    };
    app_open::open(job).await
}

/// A look's answer for the place `at`.
fn looked_at(at: Value) -> Value {
    json!({"ok": true, "state": state(), "core": {"at": at}})
}

#[tokio::test]
async fn an_app_without_screens_takes_no_place() {
    let world = pressing().await;
    let answer = open_at(&world, json!({"screen": "people"})).await;
    assert_eq!(code(&answer), (400, "input_invalid"), "{}", answer.body);
    assert_eq!(answer.body["field"], "at");
    assert_eq!(world.asked(), Vec::<&str>::new());
}

#[tokio::test]
async fn an_app_with_screens_is_opened_at_a_place_that_is_checked_both_ways() {
    let mut world = pressing().await;
    let frame = "root = Page(\"Snack money\", [menu, screen])\nmenu = Nav([items, person])\n";
    let items = "route items()\nscreen = Column([Text(data.total.line), \
        Table(data.items, [Col(\"What\", item.title)]), \
        Form(\"add\", [Input(\"title\", \"What\", required: true)])])\n";
    let person = "route person(id: integer = 1)\nscreen = Column([Text(data.total.line)])\n";
    world.chat.write("apps/snacks/app.blocks", frame.as_bytes());
    world
        .chat
        .write("apps/snacks/screens/items.blocks", items.as_bytes());
    world
        .chat
        .write("apps/snacks/screens/person.blocks", person.as_bytes());
    world.chat.turn();
    world.publish(SNACKS).await.unwrap();
    // What the publish asked is read and forgotten.
    world.asked();

    // A wrong place starts nothing.
    let answer = open_at(&world, json!({"screen": "nobody"})).await;
    assert_eq!(answer.body["field"], "at.screen", "{}", answer.body);
    assert_eq!(world.asked(), Vec::<&str>::new());

    let there = json!({"screen": "person", "values": {"id": 2}, "menu": "person"});
    world.set(|m| m.look = Some(looked_at(there.clone())));
    let answer = open_at(&world, json!({"screen": "person", "values": {"id": "2"}})).await;
    assert_eq!(answer.http_status, 200, "{}", answer.body);
    assert_eq!(
        answer.body["at"],
        json!({"screen": "person", "title": "Person", "values": {"id": 2},
               "menu": "person", "back": false})
    );
    assert!(answer.body["page"].is_object(), "{}", answer.body);
    let seen = world.guest.seen();
    let CoreAsk::Look { at: Some(sent), .. } = &seen.last().unwrap().core.ask else {
        panic!("{:?}", seen.last().unwrap().core.ask);
    };
    assert_eq!(sent.values["id"], 2);

    // A prepare that the look asks for works out the same place.
    world.set(|m| {
        m.look = Some(needs(Needs::Tables));
        m.prepares = Prepares::Says(looked_at(there.clone()));
    });
    let answer = open_at(&world, json!({"screen": "person", "values": {"id": 2}})).await;
    assert_eq!(answer.body["at"]["values"]["id"], 2, "{}", answer.body);
    let seen = world.guest.seen();
    let asked = &seen.last().unwrap().core.ask;
    assert!(matches!(asked, CoreAsk::Prepare { at: Some(at), .. } if at.screen == "person"));

    // Another record than asked for, or a place that an older core does not say.
    let other = json!({"screen": "person", "values": {"id": 3}, "menu": "person"});
    for answered in [looked_at(other), json!({"ok": true, "state": state()})] {
        world.set(|m| m.look = Some(answered));
        let answer = open_at(&world, json!({"screen": "person", "values": {"id": 2}})).await;
        assert_eq!(
            code(&answer),
            (422, "handler_bad_output"),
            "{}",
            answer.body
        );
    }

    world.set(|m| m.look = Some(says(code::NOT_THERE, json!({"gone": true}))));
    let answer = open_at(&world, json!({"screen": "person", "values": {"id": 9}})).await;
    assert_eq!(code(&answer), (422, "app_error"), "{}", answer.body);
    assert_eq!(answer.body["appCode"], "not_there");
    assert!(answer.body.get("page").is_none(), "{}", answer.body);

    // The same when the open's own prepare ran changes and the record is gone.
    world.set(|m| {
        m.look = Some(needs(Needs::Changes));
        m.prepares = Prepares::Says(json!({"ok": true, "core": {"gone": true}}));
    });
    let answer = open_at(&world, json!({"screen": "person", "values": {"id": 9}})).await;
    assert_eq!(code(&answer), (422, "app_error"), "{}", answer.body);
    assert_eq!(answer.body["appCode"], "not_there");
    assert_eq!(answer.body["appMessage"], "This is no longer here.");
}
