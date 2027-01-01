//! Presses of an app made of files (full-apps FA-R43 to FA-R47), from the call to its answer:
//! on the node of the publish tests, with real data histories and the stand-in machine.

use std::time::Instant;

use vam_core::{CidAllocator, MockVmm};
use vam_spec::v1::{AgentSpec, ResourceId, RunAppHandlerResponse, Version};

use super::*;
use crate::app_call::{self, CallJob, MAY_BE_SAVED};
use crate::manager::SessionManager;
use crate::page_calls::{Begun, NewCall, Reply as Answer};

pub(super) const AGENT: &str = "urn:vam:agent:local.vam.dev/acme/app-agent";

/// The one who owns the published page, and so the only one who may press it.
pub(super) fn owner(world: &World) -> String {
    world.page(SNACKS).owner_user_id
}

/// The published app, a Space whose agent its owner may run, and the node's files for this test.
pub(super) async fn pressing() -> World {
    let world = published().await;
    let store = &world.chat.node.store;
    let owner = owner(&world);
    let role = crate::users::UserRole::Publisher;
    let _ = store.create_user_with_role(&owner, &owner, role);
    store
        .connection
        .lock()
        .unwrap()
        .execute(
            "INSERT INTO spaces (space_id, owner_user_id, agent_urn, label, is_default, \
             created_via, created_at, last_active_at) \
             VALUES (?1, ?2, ?3, 'Snacks', 0, 'api', 1, 1)",
            [SPACE, &owner, AGENT],
        )
        .unwrap();
    let spec = AgentSpec {
        resource_id: Some(ResourceId { urn: AGENT.into() }),
        display_name: "Helper".into(),
        description: "test".into(),
        role: "assistant".into(),
        instruction_source: Some(
            vam_spec::v1::agent_spec::InstructionSource::SystemInstructions("x".into()),
        ),
        ..Default::default()
    };
    store.publish_agent_draft_with_owner(&spec, &owner).unwrap();
    let version = Version {
        major: 1,
        ..Default::default()
    };
    store.release_agent(AGENT, &version).unwrap();
    app_call::test_layout::set(Some(world.chat.node.wm.layout().clone()));
    world
}

pub(super) fn job(world: &World, key: &str, action: &str, input: Value) -> CallJob {
    let store = world.chat.node.store.clone();
    let factory: crate::VmmFactory = Arc::new(|_, _| Box::new(MockVmm::new()));
    // The run's machine is there, so no press asks for a new one.
    let (manager, _commands) =
        SessionManager::new(store.clone(), Arc::new(CidAllocator::default()), factory);
    CallJob {
        page: world.page(SNACKS),
        store,
        manager,
        caller: owner(world),
        key: Some(key.into()),
        action: action.into(),
        input,
        at: None,
        version: None,
    }
}

async fn press(world: &World, key: &str) -> Answer {
    app_call::handle(job(world, key, "add", json!({"title": "tea"}))).await
}

fn message(answer: &Answer) -> &str {
    answer.body["message"].as_str().unwrap_or_default()
}

impl World {
    pub(super) fn pressing_does(&self, presses: Presses) {
        self.set(|m| m.presses = presses);
    }

    fn row(&self, key: &str) -> crate::page_calls::CallRow {
        let page = self.page(SNACKS);
        let store = &self.chat.node.store;
        store
            .app_call_by_key(&page.page_id, &page.owner_user_id, key)
            .unwrap()
            .unwrap()
    }
}

// ---- the request and the answer (FA-R43, FA-R44, FA-R33) ------------------------------------

#[tokio::test]
async fn a_press_asks_the_core_with_the_published_files_and_answers_as_always() {
    let world = pressing().await;
    // Edits that are not published don't count.
    world.chat.write("apps/snacks/actions.sql", b"broken");
    let from = world.guest.seen().len();
    let answer = press(&world, "p1").await;
    assert_eq!(answer.http_status, 200, "{}", answer.body);
    assert_eq!(answer.body["status"], "ok");
    assert_eq!(answer.body["result"]["message"], "Did add \"tea\"");
    assert_eq!(answer.body["state"], state());
    assert_eq!(answer.body["durable"], true);
    assert_eq!(answer.body["page"]["version"], 1);
    let body = answer.body["page"]["clean"]["body"].as_str().unwrap();
    assert!(body.contains("tea"), "{body}");

    let seen = world.guest.seen();
    assert_eq!(seen.len(), from + 1, "no prepare and no second greeting");
    let sent = &seen[from];
    assert_eq!(sent.request.argv, ["vam:app"]);
    assert!(sent.request.cwd.ends_with("/workspace/apps/snacks"));
    assert_eq!(sent.request.snapshot_path, "data/screen.json");
    assert!(!sent.request.only_look);
    assert!(sent.request.has_data);
    assert_eq!(sent.request.timeout.as_ref().map(|t| t.seconds), Some(10));
    assert_eq!(sent.core.limit_ms, 10_000);
    assert_eq!(sent.core.files["actions.sql"], ACTIONS);
    assert!(!sent.core.files.contains_key("page.json"));
    let CoreAsk::Press {
        action,
        values,
        data_folder,
        person,
        ..
    } = &sent.core.ask
    else {
        panic!("not a press: {:?}", sent.core.ask);
    };
    assert_eq!(action, "add");
    // The owner has no display name: the login name alone (TA-R179).
    assert_eq!(person.as_deref(), Some(owner(&world).as_str()));
    assert_eq!(values.get("title"), Some(&json!("tea")));
    assert!(data_folder.ends_with("/apps/snacks/data"), "{data_folder}");
    assert_eq!(world.newest_data(SNACKS), (3, Cause::Press, owner(&world)));
    let row = world.row("p1");
    assert_eq!((row.status.as_str(), row.version), ("ok", Some(1)));
}

#[tokio::test]
async fn each_answer_of_the_core_has_its_code_and_says_when_it_may_be_saved() {
    let world = pressing().await;
    for code in ["refused", "app_faults", "damaged", "too_much_data"] {
        world.pressing_does(Presses::Says(says(code, json!({}))));
        let answer = press(&world, code).await;
        assert_eq!(answer.http_status, 422, "{code}");
        assert_eq!(answer.error_code(), Some("app_error"), "{code}");
        assert_eq!(answer.body["appCode"], code);
        assert_eq!(answer.body["appMessage"], "the core's words");
        assert_eq!(message(&answer), "the app refused the call");
        assert_eq!(world.row(code).status, "app_error");
    }
    world.pressing_does(Presses::Says(says("too_slow", json!({}))));
    let answer = press(&world, "slow").await;
    assert_eq!(
        (answer.http_status, answer.error_code()),
        (504, Some("handler_timeout"))
    );
    assert_eq!(message(&answer), "the core's words");
    assert_eq!(world.row("slow").status, "timeout");

    world.pressing_does(Presses::Says(says("busy", json!({}))));
    let answer = press(&world, "busy").await;
    assert_eq!(
        (answer.http_status, answer.error_code()),
        (429, Some("app_busy"))
    );
    assert_eq!(answer.retry_after, Some(app_call::RETRY_AFTER_SECS));
    assert!(!message(&answer).contains("saved"), "{}", message(&answer));
}

#[tokio::test]
async fn a_press_that_fails_after_it_was_sent_says_that_it_may_be_saved() {
    let world = pressing().await;
    let response = |exit_code, stdout: &str, timed_out, stdout_truncated| RunAppHandlerResponse {
        exit_code,
        stdout: stdout.into(),
        timed_out,
        stdout_truncated,
        ..Default::default()
    };
    let exit = "the handler exited with code 2";
    let unread = "the handler's output is not the contract JSON: stdout is not one JSON object";
    for (key, presses, status, code, words) in [
        (
            "killed",
            Presses::Responds(response(124, "", true, false)),
            504,
            "handler_timeout",
            "the handler ran longer than 10 seconds and was stopped",
        ),
        (
            "exit",
            Presses::Responds(response(2, "", false, false)),
            422,
            "handler_exit",
            exit,
        ),
        (
            "unread",
            Presses::Responds(response(0, "not json", false, false)),
            422,
            "handler_bad_output",
            unread,
        ),
        (
            "long",
            Presses::Responds(response(0, "{", false, true)),
            422,
            "handler_bad_output",
            "the app's answer is too long to read",
        ),
    ] {
        world.pressing_does(presses);
        let answer = press(&world, key).await;
        assert_eq!(answer.http_status, status, "{key}");
        assert_eq!(answer.error_code(), Some(code), "{key}");
        assert_eq!(
            message(&answer),
            format!("{words}. {MAY_BE_SAVED}"),
            "{key}"
        );
    }

    // The machine or the connection is lost after the request was sent.
    world.pressing_does(Presses::Closes);
    let answer = press(&world, "lost").await;
    assert_eq!(
        (answer.http_status, answer.error_code()),
        (503, Some("machine_unavailable"))
    );
    assert!(
        message(&answer).ends_with(MAY_BE_SAVED),
        "{}",
        message(&answer)
    );
    // A guest that refuses the request has run nothing.
    for (key, code) in [("no-program", 12), ("old", 13)] {
        world.pressing_does(Presses::Fails(code));
        let answer = press(&world, key).await;
        assert_eq!(
            (answer.http_status, answer.error_code()),
            (503, Some("machine_unavailable"))
        );
        assert_eq!(message(&answer), crate::small_app::CANT_RUN);
    }
    world.pressing_does(Presses::Fails(3));
    let answer = press(&world, "broken").await;
    assert_eq!(answer.http_status, 503);
    assert!(!message(&answer).contains("saved"), "{}", message(&answer));
    // A repeat of a key gets the first answer.
    world.pressing_does(Presses::Saves);
    let again = press(&world, "lost").await;
    assert!(message(&again).ends_with(MAY_BE_SAVED));
}

/// The machine ran the press and its save is done, but the answer never arrived. The press is not
/// sent again: not by VAM, and not for a retry with its key, while it runs or later.
#[tokio::test]
async fn a_press_that_was_saved_and_got_no_answer_is_never_run_again() {
    let mut world = pressing().await;
    let rows = |world: &World| {
        let files = world.chat.node.newest(&world.page(SNACKS).page_id);
        let (_, database) = files.iter().find(|(name, _)| name == "app.db").unwrap();
        String::from_utf8_lossy(database).matches("a row\n").count()
    };
    world.set(|m| m.first = [Presses::SavesAndCloses].into());
    // A retry comes while the press runs, and another press waits behind it.
    let (lost, retry, waited) = tokio::join!(
        press(&world, "lost"),
        press(&world, "lost"),
        press(&world, "waited")
    );
    assert_eq!(
        (lost.http_status, lost.error_code()),
        (503, Some("machine_unavailable"))
    );
    assert!(message(&lost).ends_with(MAY_BE_SAVED), "{}", lost.body);
    assert_eq!(retry.body, lost.body);
    assert_eq!(waited.body["durable"], true, "{}", waited.body);
    // One row and one version for each of the two presses.
    assert_eq!(world.asked(), ["press", "press"]);
    assert_eq!((rows(&world), world.newest_data(SNACKS).0), (2, 4));

    // Nor is it sent to the machine that the run has next.
    world.new_machine();
    let again = press(&world, "lost").await;
    assert_eq!((again.http_status, &again.body), (503, &lost.body));
    assert!(world.asked().is_empty());
    assert_eq!((rows(&world), world.newest_data(SNACKS).0), (2, 4));
}

#[tokio::test]
async fn a_press_that_never_ran_leaves_no_save_open_and_a_lost_one_does() {
    let world = pressing().await;
    world.pressing_does(Presses::Fails(3));
    press(&world, "refused").await;
    assert!(world.save_is_refused().await);
    // The change may be in the machine, and its save still lands.
    world.pressing_does(Presses::Closes);
    press(&world, "lost").await;
    assert!(!world.save_is_refused().await);
    // Nobody is there to dial.
    world.guest.unplug();
    let from = world.guest.seen().len();
    let answer = press(&world, "nobody").await;
    assert_eq!(answer.error_code(), Some("machine_unavailable"));
    assert_eq!(world.guest.seen().len(), from);
    assert!(world.save_is_refused().await);
}

#[tokio::test]
async fn a_saved_press_without_data_says_that_it_is_saved_and_shows_the_last_screen() {
    let world = pressing().await;
    press(&world, "first").await;
    let fault = |wrong: &str| Fault {
        file: "queries.sql".into(),
        line: Some(1),
        place: Some(Place::Question("items".into())),
        wrong: wrong.into(),
        fix: String::new(),
    };
    let saved = |core: Value| json!({"ok": true, "result": {"message": "Added tea"}, "core": core});
    let words = "Saved, but the screen could not be updated";
    for (key, core, want) in [
        (
            "large",
            json!({"faults": [fault(vam_spec::app_core::TOO_MUCH)]}),
            format!("{words}: items gives too much data"),
        ),
        (
            "late",
            json!({"faults": [fault(vam_spec::app_core::LATE)]}),
            format!("{words}: items took too long"),
        ),
        (
            "failed",
            json!({"faults": [fault("no such column")]}),
            format!("{words}: items failed"),
        ),
        ("unnamed", json!({}), words.to_string()),
    ] {
        world.pressing_does(Presses::SavesAndSays(saved(core)));
        let before = world.newest_data(SNACKS).0;
        let answer = press(&world, key).await;
        assert_eq!(answer.http_status, 200, "{key}");
        assert_eq!(answer.body["result"]["message"], want.as_str(), "{key}");
        assert_eq!(answer.body["durable"], true, "{key}");
        assert!(answer.body.get("state").is_none(), "{key}");
        // As a page open would draw it: with the data of the press before.
        let body = answer.body["page"]["clean"]["body"].as_str().unwrap();
        assert!(body.contains("tea"), "{body}");
        assert_eq!(world.newest_data(SNACKS).0, before + 1, "{key}");
    }
}

#[tokio::test]
async fn a_press_on_a_machine_that_lost_the_data_changes_nothing() {
    let world = pressing().await;
    world.pressing_does(Presses::Fails(crate::small_app::NO_DATA));
    let from = world.guest.seen().len();
    let answer = press(&world, "lost").await;
    assert!(world.guest.seen()[from].request.has_data);
    assert_eq!(answer.http_status, 503);
    assert_eq!(answer.error_code(), Some("app_data_unavailable"));
    assert_eq!(answer.body["reason"], "missing");
    assert_eq!(
        message(&answer),
        "The app's data is missing from the agent's machine. Nothing was changed. It comes back \
         when the agent's work ends."
    );
    assert_eq!(world.row("lost").status, "refused");
    assert_eq!(world.newest_data(SNACKS).0, 2);
    // No save is left open for the machine.
    assert!(world.save_is_refused().await);
}

#[tokio::test]
async fn a_machine_that_cant_run_the_core_is_not_sent_the_press() {
    let world = pressing().await;
    let old = old_guest();
    world
        .chat
        .node
        .store
        .connection
        .lock()
        .unwrap()
        .execute("UPDATE sessions SET vm_id = ?1", [&old.vm])
        .unwrap();
    let answer = press(&world, "old").await;
    assert_eq!(
        (answer.http_status, answer.error_code()),
        (503, Some("machine_unavailable"))
    );
    assert_eq!(message(&answer), crate::small_app::CANT_RUN);
    // Only the short check went out.
    let seen = old.seen();
    assert_eq!(seen.len(), 1);
    assert!(matches!(seen[0].core.ask, CoreAsk::Check { .. }));
    assert!(world.save_is_refused().await);
}

#[tokio::test]
async fn a_press_cut_short_by_a_stop_of_vamd_says_that_it_may_be_saved() {
    let world = pressing().await;
    let store = &world.chat.node.store;
    let small = world.page(SNACKS).page_id;
    let begin = |page_id: &str, key: &str| {
        let call = NewCall {
            page_id,
            version: 1,
            space_id: SPACE,
            user_id: "alice",
            action: "add",
            key: Some(key),
            input_sha256: "h",
            input_bytes: 2,
            agent_run: None,
        };
        match store.begin_app_call(&call).unwrap() {
            Begun::New { call_id } => call_id,
            other => panic!("{other:?}"),
        }
    };
    let made_of_files = begin(&small, "a");
    let old = begin("pg_old", "b");
    assert_eq!(store.fail_running_app_calls(9).unwrap(), 2);
    let said = |id: &str| {
        let reply = store.app_call(id).unwrap().unwrap().reply().unwrap();
        reply.body["message"].as_str().unwrap().to_string()
    };
    let cut_short = "the call was cut short because the machine or vamd stopped";
    assert_eq!(said(&made_of_files), format!("{cut_short}. {MAY_BE_SAVED}"));
    assert_eq!(said(&old), cut_short);
}

// ---- a publish while a press waits (FA-R46) -------------------------------------------------

/// Publishes the app again with `actions` and `screen` while a press of `add` waits in the line,
/// and gives the press's answer.
async fn published_while_waiting(world: &mut World, actions: &str, screen: &str) -> Answer {
    world.write_small(SNACKS, TABLES);
    world
        .chat
        .write("apps/snacks/actions.sql", actions.as_bytes());
    world
        .chat
        .write("apps/snacks/app.blocks", screen.as_bytes());
    world.chat.turn();
    world.asked();
    let turn = queues().call_turn(SPACE).await.unwrap();
    let waiting = job(world, "waited", "add", json!({"title": "tea"}));
    let pause = || tokio::time::sleep(std::time::Duration::from_millis(150));
    let publish = world.publish_the_turn(SNACKS);
    // The publish is in the line first, then the press of the version before it.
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
    // A publish that failed would leave the two others waiting, so it is looked at first.
    let publish = async { assert_eq!(publish.await.unwrap()["version"], 2) };
    let ((), answer, ()) = tokio::join!(publish, press, open);
    answer
}

fn screen(fields: &str, form: &str) -> String {
    SCREEN.replace(
        "Form(\"add\", [Input(\"title\", \"What\", required: true)])",
        &format!("Text(\"The new screen\"), Form(\"{form}\", [{fields}])"),
    )
}

const TITLE: &str = "Input(\"title\", \"What\", required: true)";

#[tokio::test]
async fn a_press_that_waited_runs_the_new_version() {
    let mut world = pressing().await;
    let actions = ACTIONS.replace("values (:title)", "values (upper(:title))");
    let before = Instant::now();
    let answer = published_while_waiting(&mut world, &actions, &screen(TITLE, "add")).await;
    assert_eq!(answer.http_status, 200, "{}", answer.body);
    assert_eq!(answer.body["page"]["version"], 2);
    let body = answer.body["page"]["clean"]["body"].as_str().unwrap();
    assert!(body.contains("The new screen"), "{body}");
    assert_eq!(world.row("waited").version, Some(2));
    let seen = world.guest.seen();
    assert_eq!(seen.last().unwrap().core.files["actions.sql"], actions);
    // It counted once for the rate: nine more of the burst of ten are left.
    let page = world.page(SNACKS).page_id;
    let limiter = app_call::rate_limiter();
    for _ in 0..9 {
        app_call::check_rate(limiter, &owner(&world), &page, before).unwrap();
    }
    assert!(app_call::check_rate(limiter, &owner(&world), &page, before).is_err());
}

#[tokio::test]
async fn a_press_that_waited_is_refused_when_its_button_is_gone_or_takes_more() {
    let gone = (
        ACTIONS.replace("name: add", "name: note"),
        screen(TITLE, "note"),
    );
    let fields = format!("{TITLE}, Input(\"shop\", \"Where\", required: true)");
    let more = (
        ACTIONS
            .replace("(title: text)", "(title: text, shop: text)")
            .replace("values (:title)", "values (:title || :shop)"),
        screen(&fields, "add"),
    );
    for ((actions, screen), status, code) in [
        (gone, 404, "action_not_found"),
        (more, 400, "input_invalid"),
    ] {
        let mut world = pressing().await;
        let answer = published_while_waiting(&mut world, &actions, &screen).await;
        assert_eq!(
            (answer.http_status, answer.error_code()),
            (status, Some(code)),
            "{}",
            answer.body
        );
        assert_eq!(world.row("waited").status, "refused");
        assert!(!world.asked().contains(&"press"));
    }
}

#[tokio::test]
async fn a_button_that_began_to_ask_while_a_press_waited_is_not_run() {
    let mut world = pressing().await;
    let actions = ACTIONS.replace(":free", ":ask");
    let answer = published_while_waiting(&mut world, &actions, &screen(TITLE, "add")).await;
    assert_eq!(
        (answer.http_status, answer.error_code()),
        (400, Some("input_invalid")),
        "{}",
        answer.body
    );
    assert_eq!(
        message(&answer),
        "this button now asks first; nothing was changed, press it again"
    );
    assert!(!world.asked().contains(&"press"));
    // Pressed again, on the screen that now asks, it runs.
    assert_eq!(press(&world, "again").await.http_status, 200);
}

// ---- whose data is on the page (FA-R45, FA-R47) ----------------------------------------------

#[tokio::test]
async fn a_state_of_an_older_version_is_left_out_for_an_app_made_of_files_only() {
    let mut world = pressing().await;
    press(&world, "first").await;
    let store = world.chat.node.store.clone();
    let open = |page: &PageRow| crate::app_call_page::open_data(&store, page).unwrap();
    assert_eq!(open(&world.page(SNACKS)), AppData::Call(state()));
    world.write_small(SNACKS, &format!("{TABLES}-- again\n"));
    world.publish(SNACKS).await.unwrap();
    let page = world.page(SNACKS);
    assert!(
        matches!(open(&page), AppData::Stored(_)),
        "the picture of the data, not the older press: {:?}",
        open(&page)
    );
    // An old app keeps the state of its newest press, of any version.
    let mut old = page.clone();
    old.path = "apps/snacks/page.json".into();
    assert_eq!(open(&old), AppData::Call(state()));
}

#[tokio::test]
async fn a_press_whose_save_fails_is_not_durable_and_the_next_one_saves() {
    let world = pressing().await;
    world.pressing_does(Presses::LosesTheFolder);
    let answer = press(&world, "unsaved").await;
    assert_eq!(answer.http_status, 200, "{}", answer.body);
    assert_eq!(answer.body["durable"], false);
    assert_eq!(world.newest_data(SNACKS).0, 2);
    world.pressing_does(Presses::Saves);
    let answer = press(&world, "saved").await;
    assert_eq!(answer.body["durable"], true, "{}", answer.body);
    assert_eq!(world.newest_data(SNACKS).0, 3);
}

// ---- changes that have not run (FA-R75, FA-R76) ---------------------------------------------

const GO_NEWER: &str = "Go to newer data in the history, or delete the data.";

/// A prepare that runs the missing changes on the data and saves it.
pub(super) fn runs_changes() -> Prepares {
    Prepares::Runs(
        json!({"ok": true, "state": state(), "core": {"changes": ["changes/001-a.sql"]}}),
    )
}

impl World {
    /// The next press finds changes that have not run, and does as `after` from then on.
    pub(super) fn needs_changes(&self, first: Presses, prepares: Prepares, after: Presses) {
        self.set(|m| {
            m.first = [first].into();
            m.prepares = prepares;
            m.presses = after;
        });
    }

    /// The versions of the app's data after version `from`, oldest first, with who made each.
    fn data_after(&self, from: u64) -> Vec<(u64, Cause, String)> {
        let mut history = self.chat.node.history(&self.page(SNACKS).page_id);
        let mut versions: Vec<_> = history
            .versions()
            .unwrap()
            .into_iter()
            .filter(|v| v.number > from)
            .map(|v| (v.number, v.facts.cause, v.facts.who))
            .collect();
        versions.sort_by_key(|v| v.0);
        versions
    }

    pub(super) async fn until_prepared(&self) {
        let asked = async {
            while !self.machine.lock().unwrap().asked.contains(&"prepare") {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        };
        tokio::time::timeout(std::time::Duration::from_secs(30), asked)
            .await
            .expect("no prepare was sent");
    }

    fn data_is_safe(&self) -> bool {
        let page = self.page(SNACKS).page_id;
        let set = self.chat.node.store.data_set_of_page(&page).unwrap();
        set.unwrap().state == crate::data_sets::State::Safe
    }
}

#[tokio::test]
async fn a_press_on_data_that_needs_changes_prepares_and_presses_again() {
    let world = pressing().await;
    world.needs_changes(Presses::NeedsChanges, runs_changes(), Presses::Saves);
    let from = world.guest.seen().len();
    let answer = press(&world, "p1").await;
    assert_eq!(answer.http_status, 200, "{}", answer.body);
    assert_eq!(answer.body["result"]["message"], "Did add \"tea\"");
    assert_eq!(answer.body["durable"], true);
    assert_eq!(answer.body["page"]["version"], 1);
    assert_eq!(world.asked(), ["press", "prepare", "press"]);
    assert_eq!(world.row("p1").status, "ok");

    let seen = &world.guest.seen()[from..];
    let prepare = &seen[1];
    assert_eq!(prepare.core.files, seen[0].core.files);
    assert_eq!(prepare.core.files["actions.sql"], ACTIONS);
    assert!(prepare.request.has_data && !prepare.request.only_look);
    assert_eq!(prepare.core.limit_ms, 10_000);
    assert_eq!(seen[2].core, seen[0].core);

    // The changes are a version of their own, by VAM, before the press's (FA-R76).
    let want = [
        (3, Cause::TablesChanged, "vam".to_string()),
        (4, Cause::Press, owner(&world)),
    ];
    assert_eq!(world.data_after(2), want);
    let mut history = world.chat.node.history(&world.page(SNACKS).page_id);
    let versions = history.versions().unwrap();
    let changed = versions.iter().find(|v| v.number == 3).unwrap();
    assert_eq!(changed.facts.press, None);
}

#[tokio::test]
async fn a_press_whose_changes_fail_is_not_run() {
    let world = pressing().await;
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
    let says = |code| Prepares::Says(says(code, json!({})));
    for (key, prepares, status, code, row) in [
        (
            "change",
            Prepares::Says(change_failed),
            422,
            "app_error",
            "app_error",
        ),
        ("faults", says("app_faults"), 422, "app_error", "app_error"),
        ("busy", says("busy"), 429, "app_busy", "failed"),
        ("slow", says("too_slow"), 504, "handler_timeout", "timeout"),
        (
            "killed",
            response(124, "", true),
            504,
            "handler_timeout",
            "timeout",
        ),
        (
            "exit",
            response(2, "", false),
            422,
            "handler_exit",
            "failed",
        ),
        (
            "unread",
            response(0, "not json", false),
            422,
            "handler_bad_output",
            "failed",
        ),
        (
            "lost",
            Prepares::Closes,
            503,
            "machine_unavailable",
            "failed",
        ),
        (
            "gone",
            Prepares::Fails(crate::small_app::NO_DATA),
            503,
            "app_data_unavailable",
            "refused",
        ),
        (
            "old",
            Prepares::Fails(12),
            503,
            "machine_unavailable",
            "failed",
        ),
    ] {
        // The first press asks for no save, so that one that is noted as unsaved would show.
        world.needs_changes(Presses::Says(needs_changes()), prepares, Presses::Saves);
        let answer = press(&world, key).await;
        assert_eq!(answer.http_status, status, "{key}: {}", answer.body);
        assert_eq!(answer.error_code(), Some(code), "{key}");
        assert!(
            !message(&answer).contains("saved"),
            "{key}: {}",
            message(&answer)
        );
        assert_eq!(world.asked(), ["press", "prepare"], "{key}");
        assert_eq!(world.row(key).status, row, "{key}");
        assert_eq!(world.newest_data(SNACKS).0, 2, "{key}");
        assert!(world.data_is_safe(), "{key}");
        assert!(world.save_is_refused().await, "{key}");
        assert!(world.line_is_free(), "{key}");
        match key {
            "change" => {
                assert_eq!(answer.body["appCode"], "change_failed");
                assert_eq!(answer.body["appMessage"], format!("{failed} {GO_NEWER}"));
                assert_eq!(message(&answer), "the app refused the call");
            }
            "faults" => {
                assert_eq!(answer.body["appCode"], "app_faults");
                assert_eq!(answer.body["appMessage"], "the core's words");
            }
            "old" => assert_eq!(message(&answer), crate::small_app::CANT_RUN),
            "busy" => assert_eq!(answer.retry_after, Some(app_call::RETRY_AFTER_SECS)),
            _ => {}
        }
    }
}

#[tokio::test]
async fn a_hanging_prepare_is_a_timeout_and_never_says_that_it_may_be_saved() {
    let world = pressing().await;
    world.needs_changes(Presses::NeedsChanges, Prepares::Hangs, Presses::Saves);
    let clock = async {
        world.until_prepared().await;
        // Nothing else happens, so the clock runs on to the end of the wait.
        tokio::time::pause();
    };
    let (answer, ()) = tokio::join!(press(&world, "hung"), clock);
    tokio::time::resume();
    assert_eq!(
        (answer.http_status, answer.error_code()),
        (504, Some("handler_timeout"))
    );
    assert!(!message(&answer).contains("saved"), "{}", message(&answer));
    assert_eq!(world.asked(), ["press", "prepare"]);
    assert!(world.save_is_refused().await);
}

#[tokio::test]
async fn a_save_that_fails_after_the_prepare_leaves_both_to_the_press() {
    let world = pressing().await;
    world.needs_changes(Presses::NeedsChanges, Prepares::CantBeSaved, Presses::Saves);
    let answer = press(&world, "p1").await;
    assert_eq!(answer.http_status, 200, "{}", answer.body);
    assert_eq!(answer.body["durable"], true);
    assert_eq!(world.asked(), ["press", "prepare", "press"]);
    assert_eq!(world.data_after(2), [(3, Cause::Press, owner(&world))]);
    assert!(world.data_is_safe());
}

#[tokio::test]
async fn a_core_that_asks_for_changes_again_is_bad_output() {
    let world = pressing().await;
    // It asks for no save the second time, so that one that is noted as unsaved would show.
    world.needs_changes(
        Presses::NeedsChanges,
        runs_changes(),
        Presses::Says(needs_changes()),
    );
    let answer = press(&world, "twice").await;
    assert_eq!(
        (answer.http_status, answer.error_code()),
        (422, Some("handler_bad_output"))
    );
    assert!(!message(&answer).contains("saved"), "{}", message(&answer));
    assert_eq!(world.asked(), ["press", "prepare", "press"]);
    assert_eq!(world.row("twice").status, "failed");
    assert!(world.data_is_safe());
    // A late checkpoint must not count as this press.
    assert!(world.save_is_refused().await);

    // The words of a failed change are cut before what VAM adds to them.
    let long = json!({"ok": false,
        "error": {"code": code::CHANGE_FAILED, "message": "x".repeat(3000)}});
    world.needs_changes(Presses::NeedsChanges, Prepares::Says(long), Presses::Saves);
    let answer = press(&world, "long").await;
    let said = answer.body["appMessage"].as_str().unwrap();
    assert!(said.ends_with(&format!("x {GO_NEWER}")), "{said}");
}

#[tokio::test]
async fn a_press_after_vamd_stopped_before_the_prepare_runs_the_change() {
    let mut world = pressing().await;
    world.write_small(SNACKS, OTHER_TABLES);
    world.chat.write(
        "apps/snacks/changes/001-shop.sql",
        b"alter table snack add column shop text;",
    );
    world.set(|m| {
        m.look = Some(needs_changes());
        m.prepares = Prepares::Hangs;
    });
    world.chat.turn();
    // The publish is dropped while the machine prepares, as at a stop of vamd.
    tokio::select! {
        out = world.publish_the_turn(SNACKS) => panic!("the publish ended: {out:?}"),
        () = world.until_prepared() => {}
    }
    assert_eq!(world.version(SNACKS), 2);
    assert_eq!(world.newest_data(SNACKS).0, 2);
    world.new_machine();
    world.asked();

    world.needs_changes(Presses::NeedsChanges, runs_changes(), Presses::Saves);
    let answer = press(&world, "next").await;
    assert_eq!(answer.http_status, 200, "{}", answer.body);
    // The new machine is greeted first.
    assert_eq!(world.asked(), ["check", "press", "prepare", "press"]);
    let seen = world.guest.seen();
    let sent = &seen[seen.len() - 2].core;
    assert!(sent.files.contains_key("changes/001-shop.sql"));
    let want = [
        (3, Cause::TablesChanged, "vam".to_string()),
        (4, Cause::Press, owner(&world)),
    ];
    assert_eq!(world.data_after(2), want);
}

/// A press by the run's agent, as `use_app` hands it on, from the row to its end.
pub(super) async fn agent_press(world: &World, key: &str) -> (Answer, crate::page_calls::CallRow) {
    let store = world.chat.node.store.clone();
    let page = world.page(SNACKS);
    let call = NewCall {
        page_id: &page.page_id,
        version: page.current_version,
        space_id: SPACE,
        user_id: &page.owner_user_id,
        action: "add",
        key: Some(key),
        input_sha256: "h",
        input_bytes: 2,
        agent_run: Some(&world.chat.run),
    };
    let Ok(Begun::New { call_id }) = store.begin_app_call(&call) else {
        panic!("no new call");
    };
    let manifest = app_call::pinned_manifest(&store, &page).await.unwrap();
    let ctx = app_call::CallContext {
        call_id: call_id.clone(),
        space_id: SPACE.into(),
        owner: page.owner_user_id.clone(),
        caller: page.owner_user_id.clone(),
        agent: AgentSpec::default(),
        manifest,
        action: "add".into(),
        input: [("title".to_string(), json!("tea"))].into_iter().collect(),
        at: None,
        by: vam_spec::app_press::PressedBy::Agent {
            name: "Helper".into(),
        },
        started: Instant::now(),
        page,
    };
    let target = app_call::Target {
        session_id: SESSION.into(),
        vm_id: world.guest.vm.clone(),
        cold_start: false,
    };
    let answer = app_call::forward(&store, &ctx, &target).await;
    let row = store.app_call(&call_id).unwrap().unwrap();
    (answer, row)
}

#[tokio::test]
async fn an_agents_press_runs_the_changes_the_same_way() {
    let world = pressing().await;
    world.needs_changes(Presses::NeedsChanges, runs_changes(), Presses::Saves);
    let from = world.guest.seen().len();
    let (answer, row) = agent_press(&world, "a1").await;
    // An agent's press names its person, never the agent (TA-R179).
    let told = world.guest.seen()[from..]
        .iter()
        .find_map(|sent| match &sent.core.ask {
            CoreAsk::Press { person, .. } => person.clone(),
            _ => None,
        });
    assert_eq!(told, Some(owner(&world)));
    assert_eq!(answer.http_status, 200, "{}", answer.body);
    assert_eq!(row.session_id.as_deref(), Some(SESSION));
    assert_eq!(world.asked(), ["press", "prepare", "press"]);
    let want = [
        (3, Cause::TablesChanged, "vam".to_string()),
        (4, Cause::Press, owner(&world)),
    ];
    assert_eq!(world.data_after(2), want);

    // The app says why, and the press is on the receipt as any that the app refused.
    let refused = says(code::CHANGE_FAILED, json!({}));
    world.needs_changes(
        Presses::NeedsChanges,
        Prepares::Says(refused),
        Presses::Saves,
    );
    let (answer, row) = agent_press(&world, "a2").await;
    assert_eq!(answer.body["appCode"], "change_failed");
    assert_eq!(row.status, "app_error");
    assert_eq!(row.session_id.as_deref(), Some(SESSION));

    // Any other failure names no machine: the agent is not told that the press may have saved.
    for (key, prepares) in [("a3", Prepares::Closes), ("a4", Prepares::Fails(12))] {
        world.needs_changes(Presses::NeedsChanges, prepares, Presses::Saves);
        let (answer, row) = agent_press(&world, key).await;
        assert_eq!(answer.http_status, 503, "{key}");
        assert_eq!(row.session_id, None, "{key}");
    }
}

#[tokio::test]
async fn a_key_sent_again_never_runs_the_press_twice() {
    let world = pressing().await;
    let go = Arc::new(tokio::sync::Notify::new());
    world.needs_changes(
        Presses::NeedsChanges,
        Prepares::Waits(go.clone()),
        Presses::Saves,
    );
    // The same key comes again while the changes run.
    let again = async {
        world.until_prepared().await;
        let release = async {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            go.notify_one();
        };
        tokio::join!(press(&world, "same"), release).0
    };
    let (first, second) = tokio::join!(press(&world, "same"), again);
    assert_eq!(first.http_status, 200, "{}", first.body);
    assert_eq!(second.body["callId"], first.body["callId"]);
    assert_eq!(world.asked(), ["press", "prepare", "press"]);

    // The first ended between the prepare and the press: its answer is given again.
    world.needs_changes(Presses::NeedsChanges, runs_changes(), Presses::Fails(3));
    let first = press(&world, "ended").await;
    assert_eq!(first.http_status, 503);
    world.asked();
    let second = press(&world, "ended").await;
    assert_eq!(second.body, first.body);
    assert_eq!(world.asked(), Vec::<&str>::new());
}

// ---- the mark of an approvers-only button (TA-R175) -----------------------------------------

#[tokio::test]
async fn the_page_of_a_press_an_open_and_a_read_marks_an_approvers_only_button() {
    let mut world = pressing().await;
    world.write_small(SNACKS, TABLES);
    let actions = ACTIONS.replace(":free", ":approvers");
    world
        .chat
        .write("apps/snacks/actions.sql", actions.as_bytes());
    assert_eq!(world.publish(SNACKS).await.unwrap()["version"], 2);
    // An approvers-only button asks first, so its form names the action in `data-vam-asks`.
    let marked = "data-vam-asks=\"add\" data-vam-approvers=\"true\"";

    let pressed = press(&world, "marked").await;
    let body = pressed.body["page"]["clean"]["body"].as_str().unwrap();
    assert!(body.contains(marked), "{body}");

    let job = job(&world, "unused", "add", json!({}));
    let opened = crate::app_open::open(crate::app_open::OpenJob {
        store: job.store,
        manager: job.manager,
        page: job.page,
        caller: job.caller,
        at: None,
    })
    .await;
    let body = opened.body["page"]["clean"]["body"].as_str().unwrap();
    assert!(body.contains(marked), "{body}");

    let page = world.page(SNACKS);
    let version = world.chat.node.store.get_page_version(&page.page_id, 2);
    let read = crate::page_publish::read_app_rendered_guarded(
        world.chat.node.wm.layout().clone(),
        page.space_id.clone(),
        version.unwrap().unwrap().manifest_hash,
        page.path.clone(),
        AppData::Call(state()),
        None,
        Default::default(),
    )
    .await;
    let body = read.ok().and_then(Result::ok).unwrap().clean["body"].to_string();
    assert!(body.contains("data-vam-approvers"), "{body}");
}
