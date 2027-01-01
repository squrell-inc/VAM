//! The machine of a shared app's place (team-apps TA-R104 to TA-R108): its start, its line, and
//! what is asked again after a wait. The guest is not there: a press that reaches it ends as
//! `machine_unavailable`, and the scenarios in `e2e/scenarios/` run the app's logic.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use vam_spec::app_core::{CoreAsk, CoreRequest};

use super::ask::{machine_at, some_rows, Machine};
use super::shared_apps::*;
use super::*;
use crate::app_queue::{queues, Turn, PLACE_WAITING_OF_ONE};
use crate::manager::{ManagerCommand, SessionManager};
use crate::page_share::Level;
use crate::small_app::tests::{guest_at, Guest, Reply};

/// A manager whose machines are up after `boot`, each with a guest that answers questions.
pub(super) struct Node {
    _manager: SessionManager,
    started: std::sync::Arc<AtomicUsize>,
    guests: std::sync::Arc<Mutex<Vec<Machine>>>,
    /// The guests of [`looking_node`].
    cores: std::sync::Arc<Mutex<Vec<Guest>>>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Node {
    fn drop(&mut self) {
        self.task.abort();
    }
}

pub(super) fn node(w: &World, boot: Duration) -> Node {
    node_of(w, boot, None)
}

/// What a stand-in core answers, for every machine of a node.
type Core = std::sync::Arc<dyn Fn(&CoreRequest) -> Reply + Send + Sync>;

fn node_of(w: &World, boot: Duration, core: Option<Core>) -> Node {
    crate::node_base::hold_for_test("vam/base:2");
    crate::app_call::test_layout::set(Some(layout()));
    let (manager, mut commands) = SessionManager::new(
        w.store.clone(),
        std::sync::Arc::new(vam_core::CidAllocator::default()),
        std::sync::Arc::new(|_, _| Box::new(vam_core::MockVmm::new())),
    );
    let started = std::sync::Arc::new(AtomicUsize::new(0));
    let guests = std::sync::Arc::new(Mutex::new(Vec::new()));
    let cores = std::sync::Arc::new(Mutex::new(Vec::new()));
    let (store, count, held) = (w.store.clone(), started.clone(), guests.clone());
    let looked = cores.clone();
    let task = tokio::spawn(async move {
        while let Some(command) = commands.recv().await {
            let ManagerCommand::CreateSession {
                session_id,
                vm_id,
                reply,
                ..
            } = command
            else {
                panic!("a call only ever starts a machine");
            };
            count.fetch_add(1, Ordering::Relaxed);
            tokio::time::sleep(boot).await;
            match core.clone() {
                Some(core) => looked
                    .lock()
                    .unwrap()
                    .push(guest_at(&vm_id, move |asked| core(asked))),
                None => held.lock().unwrap().push(machine_at(&vm_id, some_rows())),
            }
            // As the manager does, the new machine gets the data that the run's one holds here.
            let data = vam_storage::app_data_state::read_session_data(&layout(), SESSION).unwrap();
            if let vam_storage::app_data_state::SessionData::Held(data) = data {
                vam_storage::app_data_state::write_held_data(&layout(), &session_id, &data)
                    .unwrap();
            }
            for state in [ObservedState::Booting, ObservedState::Running] {
                store.update_observed_state(&session_id, state).unwrap();
            }
            let _ = reply.send(Ok(()));
        }
    });
    Node {
        _manager: manager,
        started,
        guests,
        cores,
        task,
    }
}

impl Node {
    pub(super) fn started(&self) -> usize {
        self.started.load(Ordering::Relaxed)
    }
}

fn place_of(w: &World, page: &str) -> String {
    w.store.get_page_any_owner(page).unwrap().unwrap().space_id
}

/// The turn of the app's place, held by somebody else.
async fn held(w: &World, page: &str) -> Turn {
    queues()
        .place_turn(&place_of(w, page), Some(OMAR), tokio::time::Instant::now())
        .await
        .unwrap()
}

fn question(app: &str) -> Value {
    json!({ "app": app, "query": "SELECT 1" })
}

fn with_database(w: &World, level: Level) -> String {
    let mut m = manifest(crm_actions());
    m["dataFolder"] = json!("data");
    m["snapshot"] = json!("data/snapshot.json");
    let id = placed(w, OMAR, "apps/crm", "CRM", &m);
    give(w, OMAR, &id, Some(level));
    id
}

fn state_of_the_row(w: &World) -> String {
    text(w, "SELECT status FROM page_app_calls", []).unwrap()
}

#[tokio::test]
async fn without_a_manager_no_machine_is_started() {
    let w = hers(&[]);
    let crm = shared_with_her(&w, "apps/crm", "CRM", Level::Use);
    let (told, failed) = call(&w, "c0", to_press(&crm, "add")).await;
    assert!(failed);
    assert_eq!(
        told,
        "machine_unavailable: the app's machine could not be started; nothing was pressed"
    );
    assert_eq!(state_of_the_row(&w), status::REFUSED);
    let data = with_database(&w, Level::Look);
    let (told, _) = call(&w, "c1", question(&data)).await;
    assert_eq!(
        told,
        "machine_unavailable: the app's machine could not be started; nothing was changed"
    );
}

#[tokio::test]
async fn a_press_starts_the_machine_of_the_place_and_is_the_persons() {
    let w = hers(&[]);
    let crm = shared_with_her(&w, "apps/crm", "CRM", Level::Use);
    let node = node(&w, Duration::ZERO);
    // The guest here only answers questions, so the press ends without an answer of the app.
    let (told, _) = call(&w, "c0", to_press(&crm, "add")).await;
    assert_eq!(node.started(), 1, "{told}");
    let of_the_place = text(
        &w,
        "SELECT origin || ' ' || owner_user_id FROM sessions WHERE workspace_id = ?1",
        [&place_of(&w, &crm)],
    );
    assert_eq!(of_the_place.as_deref(), Some("app omar"));
    let row = text(
        &w,
        "SELECT user_id || ' ' || pressed_by || ' ' || run_id || ' ' || space_id \
         FROM page_app_calls",
        [],
    );
    assert_eq!(
        row,
        Some(format!("{MIRA} agent {RUN} {}", place_of(&w, &crm)))
    );
    // The receipt says which app and whose, and no value (TA-R106).
    let lines = crate::app_call::receipt_lines(&w.store, RUN);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0]["title"], "CRM");
    assert_eq!(lines[0]["owner"], OMAR);
    assert_eq!(lines[0]["by"], "agent");
    assert!(lines[0].get("values").is_none() && lines[0].get("input").is_none());
    // Without a level, what the app is called now is no news to the run.
    give(&w, OMAR, &crm, None);
    let lines = crate::app_call::receipt_lines(&w.store, RUN);
    assert!(
        lines[0].get("title").is_none() && lines[0].get("owner").is_none(),
        "{lines:?}"
    );
}

/// The history's `by` of an agent's press (TA-R106).
#[tokio::test]
async fn the_history_names_the_person_and_the_agent_and_keeps_a_colleagues_run() {
    let w = hers(&[]);
    let crm = shared_with_her(&w, "apps/crm", "CRM", Level::Use);
    let _node = node(&w, Duration::ZERO);
    call(&w, "c0", to_press(&crm, "add")).await;
    let call_id = text(&w, "SELECT call_id FROM page_app_calls", []).unwrap();
    let mut press = w.store.app_call(&call_id).unwrap().unwrap();
    let by = |press: &crate::page_calls::CallRow| {
        crate::page_data::looking::agent_by(&w.store, OMAR, press).unwrap()
    };
    let run = place(&w.store, RUN).unwrap();
    let agent = press::agent_name(&w.store, &run);
    // A colleague's agent: the person and the agent, and no run of theirs.
    let colleagues = by(&press);
    assert_eq!(
        colleagues,
        json!({ "kind": "agent", "userId": MIRA, "displayName": MIRA,
                "agent": { "name": agent } })
    );
    // The owner's own agent: the run too.
    let mut owners = colleagues.clone();
    owners["runId"] = json!(RUN);
    assert_eq!(
        crate::page_data::looking::agent_by(&w.store, MIRA, &press).unwrap(),
        owners
    );
    // A run that is gone has no agent's name.
    press.agent_run = Some("run-gone".into());
    assert_eq!(by(&press)["agent"], json!({ "name": "" }));
    // A press in a workspace app keeps its old form.
    press.space_id = run.space_id.clone();
    assert_eq!(by(&press), json!({ "kind": "agent", "runId": "run-gone" }));
}

#[tokio::test]
async fn a_question_starts_the_machine_and_the_reading_then_has_the_tables() {
    let w = hers(&[]);
    let crm = with_database(&w, Level::Look);
    let node = node(&w, Duration::ZERO);
    let (read, _) = call(&w, "c0", json!({ "app": crm })).await;
    assert!(read.contains("the app's machine is asleep"), "{read}");
    assert_eq!(node.started(), 0);
    let (rows_told, failed) = call(&w, "c1", question(&crm)).await;
    assert!(!failed, "{rows_told}");
    assert!(rows_told.contains("245.5"), "{rows_told}");
    assert_eq!(node.started(), 1);
    assert_eq!(rows(&w), 0);
    assert_eq!(words(&w), marked_with(&crm));
    // Awake now: the reading asks it, and starts no other.
    let (read, _) = call(&w, "c2", json!({ "app": crm })).await;
    assert!(!read.contains("asleep"), "{read}");
    assert_eq!(node.started(), 1);
    let asked = node.guests.lock().unwrap()[0].asked();
    assert_eq!(asked.len(), 2);
    assert_eq!(asked[1].query, "");
}

#[tokio::test]
async fn a_question_starts_a_machine_below_56_places_and_a_press_below_64() {
    let w = hers(&[]);
    let crm = with_database(&w, Level::Use);
    let node = node(&w, Duration::ZERO);
    let held = count(&w, "SELECT COUNT(*) FROM sessions") as usize;
    for i in held..crate::app_call::OPEN_CAP {
        let id = format!("other-{i}");
        w.store
            .create_app_session(&id, &id, &id, &id, MIRA, usize::MAX >> 1)
            .unwrap();
    }
    let (told, _) = call(&w, "c0", question(&crm)).await;
    assert_eq!(
        told,
        "machine_unavailable: this node is running its most sessions, try again soon; \
         nothing was changed"
    );
    assert_eq!(node.started(), 0);
    call(&w, "c1", to_press(&crm, "add")).await;
    assert_eq!(node.started(), 1);
}

#[tokio::test]
async fn a_call_dropped_during_the_start_leaves_no_half_machine_and_no_open_row() {
    let w = hers(&[]);
    let crm = with_database(&w, Level::Use);
    let node = node(&w, Duration::from_millis(300));
    for (call_id, args) in [("c0", to_press(&crm, "add")), ("c1", question(&crm))] {
        sql(
            &w,
            "UPDATE sessions SET observed_state = 'TERMINATED' WHERE workspace_id = ?1",
            [&place_of(&w, &crm)],
        );
        assert_allowed(&intent(&w, call_id, args.clone()));
        let cut = tokio::time::timeout(Duration::from_millis(100), execute(&w, call_id, args));
        assert!(cut.await.is_err());
        tokio::time::sleep(Duration::from_millis(500)).await;
        let up = text(
            &w,
            "SELECT group_concat(DISTINCT observed_state) FROM sessions \
             WHERE workspace_id = ?1 AND observed_state != 'TERMINATED'",
            [&place_of(&w, &crm)],
        );
        assert_eq!(up.as_deref(), Some("RUNNING"), "{call_id}");
        // The turn was given back.
        drop(held(&w, &crm).await);
    }
    assert_eq!(node.started(), 2);
    assert_ne!(state_of_the_row(&w), status::RUNNING);
}

/// What can change while a call waits, and what the agent is then told.
#[derive(Debug, Clone, Copy)]
enum Change {
    Taken,
    Lowered,
    Published,
    Stopped,
}

fn make(w: &World, page: &str, change: Change) {
    match change {
        Change::Taken => give(w, OMAR, page, None),
        Change::Lowered => give(w, OMAR, page, Some(Level::Look)),
        Change::Published => {
            let m = manifest(crm_actions());
            publish_in(w, &place_of(w, page), OMAR, "apps/crm", "CRM", &m);
        }
        Change::Stopped => w
            .store
            .update_observed_state(SESSION, ObservedState::Terminating)
            .unwrap(),
    }
}

fn code_of(change: Change) -> &'static str {
    match change {
        Change::Taken => "app_not_found: ",
        Change::Lowered => "level_too_low: ",
        Change::Published => "app_changed: ",
        Change::Stopped => "run_ended: ",
    }
}

#[tokio::test]
async fn each_change_during_the_line_or_the_start_drops_a_press() {
    for change in [
        Change::Taken,
        Change::Lowered,
        Change::Published,
        Change::Stopped,
    ] {
        for in_line in [true, false] {
            let w = hers(&[]);
            let crm = shared_with_her(&w, "apps/crm", "CRM", Level::Use);
            let node = node(&w, Duration::from_millis(200));
            assert_allowed(&intent(&w, "c1", to_press(&crm, "add")));
            let turn = if in_line {
                Some(held(&w, &crm).await)
            } else {
                None
            };
            let ((told, _), ()) = tokio::join!(execute(&w, "c1", to_press(&crm, "add")), async {
                tokio::time::sleep(Duration::from_millis(50)).await;
                make(&w, &crm, change);
                drop(turn);
            });
            let at = format!("{change:?} in line {in_line}: {told}");
            assert!(told.starts_with(code_of(change)), "{at}");
            assert!(told.ends_with("; nothing was pressed"), "{at}");
            assert_eq!(node.started(), usize::from(!in_line), "{at}");
            assert_eq!(state_of_the_row(&w), status::REFUSED, "{at}");
        }
    }
}

#[tokio::test]
async fn each_change_during_the_line_or_the_start_drops_a_question() {
    // A lowered level still asks.
    for change in [Change::Taken, Change::Published, Change::Stopped] {
        for in_line in [true, false] {
            let w = hers(&[]);
            let crm = with_database(&w, Level::Use);
            let node = node(&w, Duration::from_millis(200));
            assert_allowed(&intent(&w, "c1", question(&crm)));
            let turn = if in_line {
                Some(held(&w, &crm).await)
            } else {
                None
            };
            let ((told, _), ()) = tokio::join!(execute(&w, "c1", question(&crm)), async {
                tokio::time::sleep(Duration::from_millis(50)).await;
                make(&w, &crm, change);
                drop(turn);
            });
            let at = format!("{change:?} in line {in_line}: {told}");
            assert!(told.starts_with(code_of(change)), "{at}");
            assert!(told.ends_with("; nothing was changed"), "{at}");
            let asked: usize = node
                .guests
                .lock()
                .unwrap()
                .iter()
                .map(|g| g.asked().len())
                .sum();
            assert_eq!(asked, 0, "{at}");
        }
    }
}

#[tokio::test]
async fn a_level_taken_while_the_card_waits_stops_the_press() {
    let w = hers(&[]);
    let crm = shared_with_her(&w, "apps/crm", "CRM", Level::Use);
    let id = card(&w, &intent(&w, "c1", to_press(&crm, "remove")));
    give(&w, OMAR, &crm, None);
    yes(&w, &id);
    let (told, _) = call(&w, "c1", to_press(&crm, "remove")).await;
    assert!(told.starts_with("app_not_found: "), "{told}");
    assert!(told.ends_with("; nothing was pressed"), "{told}");
    assert_eq!(rows(&w), 0);
}

#[tokio::test]
async fn the_fifth_waiting_call_of_one_person_is_busy() {
    let w = hers(&[]);
    let crm = with_database(&w, Level::Use);
    let _node = node(&w, Duration::ZERO);
    let space = place_of(&w, &crm);
    let turn = held(&w, &crm).await;
    let by_hand: Vec<_> = (0..PLACE_WAITING_OF_ONE)
        .map(|_| {
            let space = space.clone();
            tokio::spawn(async move {
                let now = tokio::time::Instant::now();
                drop(queues().place_turn(&space, Some(MIRA), now).await);
            })
        })
        .collect();
    tokio::time::sleep(Duration::from_millis(50)).await;
    let (pressed, _) = call(&w, "c0", to_press(&crm, "add")).await;
    assert!(pressed.starts_with("app_busy: "), "{pressed}");
    let (asked, _) = call(&w, "c1", question(&crm)).await;
    assert!(asked.starts_with("query_busy: "), "{asked}");
    by_hand.iter().for_each(|w| w.abort());
    drop(turn);
}

#[tokio::test]
async fn presses_by_hand_and_by_the_agent_are_one_count() {
    let w = hers(&[]);
    let crm = shared_with_her(&w, "apps/crm", "CRM", Level::Use);
    // 20 presses of hers in the app within 40 seconds: ten, then what came back, twice.
    let now = Instant::now();
    for ago in [40, 20] {
        for _ in 0..10 {
            let at = now - Duration::from_secs(ago);
            crate::app_call::check_rate(crate::app_call::rate_limiter(), MIRA, &crm, at).unwrap();
        }
    }
    // Ten more by her agent, and the eleventh is one too many.
    for i in 0..11 {
        let (told, _) = call(&w, &format!("c{i}"), to_press(&crm, "add")).await;
        let expected = if i < 10 {
            "machine_unavailable: "
        } else {
            "rate_limited: "
        };
        assert!(told.starts_with(expected), "{i}: {told}");
    }
}

#[tokio::test]
async fn a_repeat_asks_the_level_before_it_gives_the_stored_answer() {
    let w = hers(&[]);
    let crm = shared_with_her(&w, "apps/crm", "CRM", Level::Use);
    let first = call(&w, "c1", to_press(&crm, "add")).await;
    assert_eq!(call(&w, "c1", to_press(&crm, "add")).await, first);
    for (level, code) in [
        (Some(Level::Look), "level_too_low: "),
        (None, "app_not_found: "),
    ] {
        give(&w, OMAR, &crm, level);
        fresh(&w);
        let (told, failed) = call(&w, "c1", to_press(&crm, "add")).await;
        assert!(failed && told.starts_with(code), "{told}");
        assert!(told.ends_with("; nothing was pressed"), "{told}");
        assert!(is_clear(&w));
    }
    assert_eq!(rows(&w), 1);
}

// ---- one screen of a shared app (full-apps FA-R396 with team-apps TA-R104 to TA-R107) --------

/// A core that answers a look and a press at the place it is asked for.
fn answers_the_place(asked: &CoreRequest) -> Reply {
    let at = match &asked.ask {
        CoreAsk::Look { at, .. } | CoreAsk::Press { at, .. } => at,
        _ => return Reply::Says(json!({ "ok": true })),
    };
    let mut answer = json!({
        "ok": true,
        "state": { "person": { "name": "Ada" } },
        "core": { "at": at }
    });
    if matches!(asked.ask, CoreAsk::Press { .. }) {
        answer["result"] = json!({ "message": "Added" });
    }
    Reply::Says(answer)
}

fn looking_node(w: &World, boot: Duration) -> Node {
    node_of(w, boot, Some(std::sync::Arc::new(answers_the_place)))
}

impl Node {
    /// What the stand-in cores were asked, without their checks.
    fn asked_cores(&self) -> Vec<CoreAsk> {
        self.cores
            .lock()
            .unwrap()
            .iter()
            .flat_map(Guest::seen)
            .map(|seen| seen.core.ask)
            .filter(|ask| !matches!(ask, CoreAsk::Check { .. }))
            .collect()
    }
}

/// Publishes a version of Omar's app of two screens at `space_id`.
fn publish_club(w: &World, space_id: &str, title: &str) -> String {
    let page_json = json!({
        "v": 1, "format": "blocks/1", "page": "app.blocks",
        "handler": { "command": ["vam:app"], "timeoutSecs": 3 },
        "actions": { "add": { "askFirst": false, "input": {} } },
        "schema": { "type": "object" },
        "screens": {
            "people": { "title": title, "menu": true, "values": {} },
            "person": { "title": "Person", "menu": false, "values": {
                "id": { "type": "integer", "required": true }
            } }
        },
        "first": "people"
    });
    let files = vec![("page.json".to_string(), page_json.to_string().into_bytes())];
    let stored = crate::page_publish::store_files(&layout(), space_id, &files, 0).unwrap();
    w.store
        .publish_page_version(&crate::pages::NewVersion {
            owner_user_id: OMAR,
            space_id,
            path: "apps/club/app.blocks",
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
        .unwrap()
        .page_id
}

/// Omar's app of two screens, shared with her.
fn her_club(w: &World, level: Level) -> String {
    let space_id = crate::app_place::new_place_id();
    let id = publish_club(w, &space_id, "People");
    let conn = w.store.connection.lock().unwrap();
    crate::app_place::make_place_in(&conn, &space_id, OMAR, &id).unwrap();
    drop(conn);
    give(w, OMAR, &id, Some(level));
    id
}

fn read_person(app: &str) -> Value {
    json!({ "app": app, "at": { "screen": "person", "values": { "id": 1 } } })
}

fn add_at_person(app: &str) -> Value {
    let mut args = read_person(app);
    args["button"] = json!("add");
    args
}

#[tokio::test]
async fn look_reads_a_place_and_starts_the_machine_below_56_places() {
    let w = hers(&[]);
    let club = her_club(&w, Level::Look);
    let node = looking_node(&w, Duration::ZERO);
    let held = count(&w, "SELECT COUNT(*) FROM sessions") as usize;
    for i in held..crate::app_call::OPEN_CAP {
        let id = format!("other-{i}");
        w.store
            .create_app_session(&id, &id, &id, &id, MIRA, usize::MAX >> 1)
            .unwrap();
    }
    let (told, failed) = call(&w, "c0", read_person(&club)).await;
    assert!(
        failed && told.starts_with("machine_unavailable: "),
        "{told}"
    );
    assert_eq!(node.started(), 0);
    sql(
        &w,
        "UPDATE sessions SET observed_state = 'TERMINATED' WHERE session_id = ?1",
        [format!("other-{held}")],
    );
    let (told, failed) = call(&w, "c1", read_person(&club)).await;
    assert!(!failed, "{told}");
    assert!(
        told.contains(r#""at":{"screen":"person","values":{"id":1},"title":"Person"}"#),
        "{told}"
    );
    assert!(told.contains("Ada"), "{told}");
    assert_eq!(node.started(), 1);
    assert_eq!(words(&w), marked_with(&club));
    // One look, and nothing that saves or presses.
    let asked = node.asked_cores();
    assert!(matches!(asked[..], [CoreAsk::Look { .. }]), "{asked:?}");
    assert_eq!(rows(&w), 0);
}

#[tokio::test]
async fn a_read_of_a_place_that_cannot_mark_the_chat_answers_nothing() {
    let w = hers(&[]);
    let club = her_club(&w, Level::Look);
    let node = looking_node(&w, Duration::ZERO);
    assert_allowed(&intent(&w, "c1", read_person(&club)));
    sql(&w, "DROP TABLE paused_marks", []);
    let (told, failed) = execute(&w, "c1", read_person(&club)).await;
    assert!(failed && !told.contains("Ada"), "{told}");
    assert_eq!(node.started(), 0);
}

#[tokio::test]
async fn each_change_during_the_line_or_the_start_drops_a_read_of_a_place() {
    // A lowered level still reads.
    for change in [Change::Taken, Change::Published, Change::Stopped] {
        for in_line in [true, false] {
            let w = hers(&[]);
            let club = her_club(&w, Level::Use);
            let node = looking_node(&w, Duration::from_millis(200));
            assert_allowed(&intent(&w, "c1", read_person(&club)));
            let turn = if in_line {
                Some(held(&w, &club).await)
            } else {
                None
            };
            let ((told, failed), ()) = tokio::join!(execute(&w, "c1", read_person(&club)), async {
                tokio::time::sleep(Duration::from_millis(50)).await;
                match change {
                    Change::Published => {
                        publish_club(&w, &place_of(&w, &club), "Members");
                    }
                    _ => make(&w, &club, change),
                }
                drop(turn);
            });
            let at = format!("{change:?} in line {in_line}: {told}");
            assert!(failed && told.starts_with(code_of(change)), "{at}");
            assert!(!told.contains("Ada"), "{at}");
            assert!(node.asked_cores().is_empty(), "{at}");
            // A start that was under way goes on to the end.
            tokio::time::sleep(Duration::from_millis(300)).await;
            assert_eq!(node.started(), usize::from(!in_line), "{at}");
            let up = text(
                &w,
                "SELECT group_concat(observed_state) FROM sessions WHERE workspace_id = ?1",
                [&place_of(&w, &club)],
            );
            assert_eq!(up.as_deref(), (!in_line).then_some("RUNNING"), "{at}");
        }
    }
}

#[tokio::test]
async fn a_wrong_place_of_a_shared_app_keeps_the_owners_names_apart() {
    let w = hers(&[]);
    let club = her_club(&w, Level::Use);
    let args = json!({ "app": club, "at": { "screen": "person", "values": { "secretname": 1 } } });
    let (told, failed) = call(&w, "c0", args).await;
    assert!(failed, "{told}");
    let ours = "input_invalid: at is wrong";
    assert!(told.starts_with(ours), "{told}");
    // The name is after VAM's words, in the fenced part.
    assert!(told.find("secretname").unwrap() > ours.len(), "{told}");
}

#[tokio::test]
async fn use_presses_from_a_place_and_look_does_not() {
    let w = hers(&[]);
    let club = her_club(&w, Level::Use);
    let node = looking_node(&w, Duration::ZERO);
    let (told, failed) = call(&w, "c0", add_at_person(&club)).await;
    assert!(!failed, "{told}");
    assert!(
        told.contains(r#""at":{"screen":"person","values":{"id":1},"title":"Person"}"#),
        "{told}"
    );
    let asked = node.asked_cores();
    assert!(
        matches!(&asked[..], [CoreAsk::Press { at: Some(at), .. }] if at.screen == "person"),
        "{asked:?}"
    );
    give(&w, OMAR, &club, Some(Level::Look));
    let (told, failed) = call(&w, "c1", add_at_person(&club)).await;
    assert!(failed && told.starts_with("level_too_low: "), "{told}");
    assert_eq!(node.asked_cores().len(), 1);
}

/// TA-R56 with full-apps FA-R255: what an open keeps is of one screen with its values, and
/// answers no open of another.
#[tokio::test]
async fn two_screens_of_a_shared_app_do_not_get_each_others_kept_look() {
    let w = hers(&[]);
    let club = her_club(&w, Level::Look);
    let node = looking_node(&w, Duration::ZERO);
    let person = |id: u32| json!({ "screen": "person", "values": { "id": id } });
    for id in [1, 2, 1, 2] {
        let opened = crate::app_open::open(crate::app_open::OpenJob {
            store: w.store.clone(),
            manager: node._manager.clone(),
            page: w.store.get_page_any_owner(&club).unwrap().unwrap(),
            caller: OMAR.to_string(),
            at: Some(person(id)),
        })
        .await;
        assert_eq!(opened.body["at"]["values"]["id"], id, "{:?}", opened.body);
    }
    // One look for each screen: the second round was answered from what was kept.
    assert_eq!(node.asked_cores().len(), 2);
}
