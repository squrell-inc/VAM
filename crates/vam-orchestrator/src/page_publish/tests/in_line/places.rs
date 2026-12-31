//! A press that names a place or a version (full-apps FA-R258 to FA-R261, FA-R266): on the node
//! of the publish tests, with the stand-in machine.

use vam_spec::app_core::CoreAsk;

use super::presses::{job, pressing};
use super::*;
use crate::app_call::{self, CallJob, MAY_BE_SAVED};
use crate::page_calls::Reply as Answer;

const NOW_ASKS: &str = "this button now asks first; nothing was changed, press it again";

fn code(answer: &Answer) -> (u16, &str) {
    (answer.http_status, answer.error_code().unwrap_or_default())
}

fn add(world: &World, key: &str, at: Option<Value>, version: Option<i64>) -> CallJob {
    CallJob {
        at,
        version,
        ..job(world, key, "add", json!({"title": "tea"}))
    }
}

async fn press(world: &World, key: &str, at: Option<Value>, version: Option<i64>) -> Answer {
    app_call::handle(add(world, key, at, version)).await
}

/// A press's answer from a core that worked out the place `at`.
fn saved_at(at: Value) -> Presses {
    Presses::SavesAndSays(json!({
        "ok": true, "result": {"message": "Added"}, "state": state(), "core": {"at": at}
    }))
}

/// Writes the frame and two screens; `note` is the values of the screen `note`, or none for an
/// app without it.
fn write_screens(world: &World, note: Option<&str>) {
    let frame = "root = Page(\"Snack money\", [menu, screen])\nmenu = Nav([items])\n";
    let open = match note {
        Some(values) if values.contains("tab") => {
            ", actions: [Go(\"Open\", note, id: item.id, tab: \"a\")]"
        }
        Some(_) => ", actions: [Go(\"Open\", note, id: item.id)]",
        None => "",
    };
    let items = format!(
        "route items()\nscreen = Column([Text(data.total.line), \
         Table(data.items, [Col(\"What\", item.title)]{open}), \
         Form(\"add\", [Input(\"title\", \"What\", required: true)])])\n"
    );
    world.chat.write("apps/snacks/app.blocks", frame.as_bytes());
    world
        .chat
        .write("apps/snacks/screens/items.blocks", items.as_bytes());
    let path = "apps/snacks/screens/note.blocks";
    match note {
        Some(values) => {
            let screen = format!("route note({values})\nscreen = Column([Text(\"One note\")])\n");
            world.chat.write(path, screen.as_bytes());
        }
        None => {
            let _ = std::fs::remove_file(world.chat.node.tree(SESSION).join(path));
        }
    }
}

async fn publish_screens(world: &mut World, note: Option<&str>) {
    write_screens(world, note);
    world.publish(SNACKS).await.unwrap();
    world.asked();
}

/// An app with screens that is published.
async fn screens() -> World {
    let mut world = pressing().await;
    publish_screens(&mut world, Some("id: integer = 1")).await;
    world
}

fn note() -> Value {
    json!({"screen": "note", "values": {"id": 2}})
}

fn does(world: &World, presses: Presses) {
    world.set(|m| m.presses = presses);
}

/// Where the last press asked for.
fn sent_at(world: &World) -> Option<String> {
    match &world.guest.seen().last().unwrap().core.ask {
        CoreAsk::Press { at, .. } => at.as_ref().map(|at| at.screen.clone()),
        other => panic!("not a press: {other:?}"),
    }
}

/// Holds the Space's turn while `meanwhile` runs, with the press of `waiting` in the line.
async fn while_waiting(world: &mut World, waiting: CallJob, note: Option<&str>) -> Answer {
    write_screens(world, note);
    world.chat.turn();
    world.asked();
    let turn = queues().call_turn(SPACE).await.unwrap();
    let pause = || tokio::time::sleep(std::time::Duration::from_millis(150));
    let publish = world.publish_the_turn(SNACKS);
    let press = async {
        while !world.machine.lock().unwrap().asked.contains(&"check") {
            pause().await;
        }
        pause().await;
        app_call::handle(waiting).await
    };
    let open = async {
        while world.machine.lock().unwrap().asked.is_empty() {
            pause().await;
        }
        for _ in 0..3 {
            pause().await;
        }
        drop(turn);
    };
    let publish = async {
        publish.await.unwrap();
    };
    let ((), answer, ()) = tokio::join!(publish, press, open);
    answer
}

// ---- the version (FA-R260) ------------------------------------------------------------------

#[tokio::test]
async fn a_press_that_names_a_version_does_not_run_a_button_that_asks_now() {
    let mut world = pressing().await;
    let actions = ACTIONS.replace(":free", ":ask");
    world
        .chat
        .write("apps/snacks/actions.sql", actions.as_bytes());
    world.chat.turn();
    world.publish_the_turn(SNACKS).await.unwrap();
    world.asked();

    let old = press(&world, "old", None, Some(1)).await;
    assert_eq!(code(&old), (400, "input_invalid"), "{}", old.body);
    assert_eq!(old.body["message"], NOW_ASKS);
    // Stored like that of FA-R46: the key gives it again.
    assert_eq!(press(&world, "old", None, Some(1)).await, old);
    // The same key with another version is another press.
    let other = press(&world, "old", None, Some(2)).await;
    assert_eq!(code(&other), (409, "idempotency_conflict"));
    for version in [0, 99] {
        let key = format!("v{version}");
        let none = press(&world, &key, None, Some(version)).await;
        assert_eq!(code(&none), (400, "input_invalid"), "{}", none.body);
        assert_eq!(none.body["field"], "version");
    }
    assert!(!world.asked().contains(&"press"));
    // On the version that asks, and without one, it runs as before.
    assert_eq!(press(&world, "seen", None, Some(2)).await.http_status, 200);
    assert_eq!(press(&world, "plain", None, None).await.http_status, 200);
}

#[tokio::test]
async fn a_press_that_waited_is_measured_from_the_version_that_it_names() {
    for (named, status) in [(Some(1), 400), (None, 400)] {
        let mut world = pressing().await;
        let waiting = add(&world, "waited", None, named);
        let actions = ACTIONS.replace(":free", ":ask");
        world
            .chat
            .write("apps/snacks/actions.sql", actions.as_bytes());
        world.chat.turn();
        world.asked();
        let turn = queues().call_turn(SPACE).await.unwrap();
        let publish = world.publish_the_turn(SNACKS);
        let pause = || tokio::time::sleep(std::time::Duration::from_millis(150));
        let press = async {
            while !world.machine.lock().unwrap().asked.contains(&"check") {
                pause().await;
            }
            pause().await;
            app_call::handle(waiting).await
        };
        let open = async {
            for _ in 0..8 {
                pause().await;
            }
            drop(turn);
        };
        let publish = async {
            publish.await.unwrap();
        };
        let ((), answer, ()) = tokio::join!(publish, press, open);
        assert_eq!(answer.http_status, status, "{}", answer.body);
        assert_eq!(answer.body["message"], NOW_ASKS);
        assert!(!world.asked().contains(&"press"));
    }
}

// ---- the place (FA-R258, FA-R259, FA-R266) --------------------------------------------------

#[tokio::test]
async fn a_press_answers_with_the_place_that_it_asked_for() {
    let world = screens().await;
    does(&world, saved_at(note()));
    let at = json!({"screen": "note", "values": {"id": "2"}});
    let answer = press(&world, "p", Some(at), None).await;
    assert_eq!(answer.http_status, 200, "{}", answer.body);
    assert_eq!(
        answer.body["at"],
        json!({"screen": "note", "title": "Note", "values": {"id": 2},
               "menu": null, "back": false})
    );
    assert!(answer.body["state"].is_object());
    let body = answer.body["page"]["clean"]["body"].as_str().unwrap();
    assert!(body.contains("One note"), "{body}");
    assert_eq!(sent_at(&world).as_deref(), Some("note"));
    // Its state is that of a place, so no page open takes it.
    let page = world.page(SNACKS);
    let kept = world
        .chat
        .node
        .store
        .newest_call_state(&page.page_id, Some(page.current_version));
    assert_eq!(kept.unwrap(), None);

    // A wrong place runs nothing.
    let wrong = press(&world, "w", Some(json!({"screen": "nobody"})), None).await;
    assert_eq!(wrong.body["field"], "at.screen", "{}", wrong.body);
    // Without `at`, the first screen; another place than that is damaged.
    does(&world, saved_at(note()));
    let damaged = press(&world, "d", None, None).await;
    assert_eq!(code(&damaged), (422, "handler_bad_output"));
    let words = damaged.body["message"].as_str().unwrap();
    assert!(words.ends_with(MAY_BE_SAVED), "{words}");
}

#[tokio::test]
async fn a_place_that_is_gone_or_not_shown_has_no_page() {
    let world = screens().await;
    let gone = json!({"ok": true, "result": {"message": "Removed 2"}, "core": {"gone": true}});
    does(&world, Presses::SavesAndSays(gone));
    let answer = press(&world, "g", Some(note()), None).await;
    assert_eq!(answer.http_status, 200, "{}", answer.body);
    assert_eq!(answer.body["gone"], true);
    assert_eq!(answer.body["result"]["message"], "Removed 2");
    for field in ["at", "state", "page"] {
        assert!(answer.body.get(field).is_none(), "{field}: {}", answer.body);
    }

    let unseen = json!({"ok": true, "result": {"message": "Added"}});
    does(&world, Presses::SavesAndSays(unseen));
    let answer = press(&world, "u", Some(note()), None).await;
    assert_eq!(answer.http_status, 200, "{}", answer.body);
    assert_eq!(
        answer.body["result"]["message"],
        "Saved, but the screen could not be updated"
    );
    for field in ["at", "state", "page", "gone"] {
        assert!(answer.body.get(field).is_none(), "{field}: {}", answer.body);
    }
}

/// FA-R258: the screen is gone, or takes a value that the place lacks.
#[tokio::test]
async fn a_place_of_the_version_before_runs_and_answers_with_the_first_screen() {
    let first = json!({"screen": "items", "values": {}, "menu": "items"});
    for newer in [None, Some("id: integer = 1, tab: text")] {
        // Sent after the publish, with the version it saw.
        let mut world = screens().await;
        publish_screens(&mut world, newer).await;
        let unnamed = press(&world, "unnamed", Some(note()), None).await;
        assert_eq!(code(&unnamed), (400, "input_invalid"), "{}", unnamed.body);
        assert!(!world.asked().contains(&"press"));
        does(&world, saved_at(first.clone()));
        let answer = press(&world, "named", Some(note()), Some(2)).await;
        assert_eq!(answer.body["at"]["screen"], "items", "{}", answer.body);
        assert_eq!(sent_at(&world), None);

        // Sent before it, and it waited. One world at a time.
        drop(world);
        let mut world = screens().await;
        does(&world, saved_at(first.clone()));
        let waiting = add(&world, "waited", Some(note()), None);
        let answer = while_waiting(&mut world, waiting, newer).await;
        assert_eq!(answer.body["at"]["screen"], "items", "{}", answer.body);
        assert_eq!(sent_at(&world), None);
    }
}

// ---- an old app (FA-R260) -------------------------------------------------------------------

/// Publishes an app with its own handler, whose button `add` asks first when `ask`.
async fn publish_old(world: &mut World, ask: bool, timeout: u64) {
    let manifest = json!({
        "v": 1, "format": "blocks/1", "page": "page.blocks",
        "handler": { "command": ["python3", "handler.py"], "timeoutSecs": timeout },
        "actions": { "add": { "askFirst": ask, "input": {} } },
        "snapshot": "snapshot.json",
        "schema": { "type": "object" }
    });
    let button = if ask {
        "Button(\"Add\", \"add\", confirm: \"Add it?\")"
    } else {
        "Button(\"Add\", \"add\")"
    };
    let screen = format!("root = Page(\"Counter\", [{button}])\n");
    for (file, text) in [
        ("page.json", manifest.to_string()),
        ("page.blocks", screen),
        ("handler.py", "print('{}')".to_string()),
    ] {
        world
            .chat
            .write(&format!("apps/counter/{file}"), text.as_bytes());
    }
    world.chat.turn();
    let list = args(&[
        ("path", s("apps/counter/page.json")),
        ("kind", s("app")),
        ("title", s("Counter")),
    ]);
    let call = format!("old-{timeout}-{ask}");
    let layout = world.chat.node.wm.layout().clone();
    let (store, run_id) = (&world.chat.node.store, &world.chat.run);
    publish_rate().forget(run_id);
    run(store, layout, SESSION, run_id, &call, &list, false)
        .await
        .map_err(|e| e.text().to_string())
        .unwrap();
}

fn counter(world: &World) -> PageRow {
    let store = &world.chat.node.store;
    let path = "apps/counter/page.json";
    store.page_at(SPACE, path).unwrap().unwrap()
}

fn old_job(world: &World, key: &str, version: Option<i64>) -> CallJob {
    CallJob {
        page: counter(world),
        version,
        ..job(world, key, "add", json!({}))
    }
}

#[tokio::test]
async fn an_old_app_that_names_a_version_runs_the_one_published_now() {
    let mut world = pressing().await;
    publish_old(&mut world, false, 10).await;
    // No machine answers: the press gets as far as its row says.
    let store = world.chat.node.store.clone();
    store
        .connection
        .lock()
        .unwrap()
        .execute("UPDATE sessions SET vm_id = 'nowhere'", [])
        .unwrap();
    let waiting = old_job(&world, "waited", Some(1));
    let asking = old_job(&world, "asking", Some(1));
    let turn = queues().call_turn(SPACE).await.unwrap();
    let pause = || tokio::time::sleep(std::time::Duration::from_millis(200));
    let meanwhile = async {
        pause().await;
        publish_old(&mut world, false, 11).await;
        drop(turn);
    };
    let (answer, ()) = tokio::join!(app_call::handle(waiting), meanwhile);
    assert_eq!(
        code(&answer),
        (503, "machine_unavailable"),
        "{}",
        answer.body
    );
    let page = counter(&world).page_id;
    let rows = store.app_calls_for_page(&page).unwrap();
    assert_eq!(rows[0].version, Some(2));

    publish_old(&mut world, true, 12).await;
    let mut asking = asking;
    asking.page = counter(&world);
    let refused = app_call::handle(asking).await;
    assert_eq!(code(&refused), (400, "input_invalid"), "{}", refused.body);
    assert_eq!(refused.body["message"], NOW_ASKS);
}

/// FA-R260: publishing an old app takes no turn, so it can happen while the machine starts.
#[tokio::test]
async fn a_button_that_asks_since_the_machine_started_does_not_run() {
    let mut world = pressing().await;
    publish_old(&mut world, false, 10).await;
    let store = world.chat.node.store.clone();
    let set = |sql: &str| {
        store.connection.lock().unwrap().execute(sql, []).unwrap();
    };
    // The press waits for a run's machine that is still booting.
    set("UPDATE sessions SET vm_id = 'nowhere', observed_state = 'BOOTING'");
    let waiting = old_job(&world, "waited", Some(1));
    let meanwhile = async {
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        publish_old(&mut world, true, 11).await;
        set("UPDATE sessions SET observed_state = 'RUNNING'");
    };
    let (answer, ()) = tokio::join!(app_call::handle(waiting), meanwhile);
    assert_eq!(code(&answer), (400, "input_invalid"), "{}", answer.body);
    assert_eq!(answer.body["message"], NOW_ASKS);
}
