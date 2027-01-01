//! What the publish of an app made of files does in the Space's line (full-apps FA-R35, FA-R38,
//! FA-R50, FA-R73, FA-R74): on a node with real data histories, with a stand-in for the machine that
//! writes into the session's files and asks vamd to save them, as the guest does.

use std::sync::{Arc, Mutex};

use vam_spec::app_core::{code, CoreRequest, Fault, Needs, OldTables, Place};
use vam_spec::v1::CommitTurnResponse;
use vam_storage::app_data_state::write_held_data;
use vam_storage::Cause;

use super::*;
use crate::app_queue::queues;
use crate::small_app::tests::{guest, old_guest, Guest, Reply};

mod app_owner;
mod app_place;
mod approvers;
mod approvers_route;
mod levels;
mod opens;
mod places;
mod presses;
mod restore;
mod table;
mod values;

const SNACKS: &str = "snacks";
const TABLES: &str = "create table snack (id integer primary key, title text, cost integer);\n";
const OTHER_TABLES: &str =
    "create table snack (id integer primary key, title text, cost integer, shop text);\n";
const QUERIES: &str = "-- name: items :many\nselect id, title, cost from snack;\n\n\
    -- name: total :one\nselect 'x' as line;\n";
const ACTIONS: &str = "-- name: add (title: text) :free \"Added {title}\"\n\
    insert into snack (title) values (:title);\n";
const SCREEN: &str = "root = Page(\"Snack money\", [Text(data.total.line), \
    Table(data.items, [Col(\"What\", item.title), Col(\"Cost\", item.cost)], empty: \"None\"), \
    Form(\"add\", [Input(\"title\", \"What\", required: true)])])\n";

/// The tests share one Space and so one line.
static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// What the machine does with a prepare.
#[derive(Clone)]
enum Prepares {
    /// Makes the data and the picture, has vamd save them, and answers.
    Saves,
    /// Answers without having asked for a save.
    Says(Value),
    Closes,
    /// The guest's error.
    Fails(i32),
    /// The guest's response, without a save.
    Responds(vam_spec::v1::RunAppHandlerResponse),
    /// Asks a node that can't save app data, and answers.
    CantBeSaved,
    /// Takes the data folder away, then asks for the save.
    LosesTheFolder,
    /// Writes a row to the data, has vamd save it, and answers this.
    Runs(Value),
    /// Never answers.
    Hangs,
    /// Saves once the test lets it.
    Waits(Arc<tokio::sync::Notify>),
}

/// What the machine does with a trial.
#[derive(Clone)]
enum Trials {
    /// The changes pass on the copy.
    Passes,
    Says(Value),
    /// The guest's error.
    Fails(i32),
    Closes,
}

/// What the machine does with a press.
#[derive(Clone)]
enum Presses {
    /// Writes the data and the picture, has vamd save them, and answers with the data.
    Saves,
    /// Does that, and then answers this.
    SavesAndSays(Value),
    /// Does that, and is gone before it answers.
    SavesAndCloses,
    /// Answers this without having asked for a save.
    Says(Value),
    /// Writes nothing, asks for the save as after every press, and says that changes are missing.
    NeedsChanges,
    /// The guest's response, without a save.
    Responds(vam_spec::v1::RunAppHandlerResponse),
    /// The guest's error.
    Fails(i32),
    Closes,
    /// Takes the data folder away, then asks for the save.
    LosesTheFolder,
}

struct Machine {
    presses: Presses,
    /// What the next presses do, before `presses`.
    first: std::collections::VecDeque<Presses>,
    /// What a look answers. `None`: whether there is data decides.
    look: Option<Value>,
    /// Closes the connection on a look.
    silent_look: bool,
    /// Answers a look once the test lets it.
    look_waits: Option<Arc<tokio::sync::Notify>>,
    /// The guest of a machine that has lost the app's data: it starts no core.
    lost: bool,
    /// Asks for a save when it is looked at.
    saves_after_a_look: bool,
    /// Asks for a save when it is checked.
    saves_after_a_check: bool,
    trials: Trials,
    prepares: Prepares,
    /// What each check was to compare with.
    old: Vec<Option<OldTables>>,
    /// The requests, as `check`, `look`, `trial` and `prepare`.
    asked: Vec<&'static str>,
    saves: Vec<CommitTurnResponse>,
}

/// A save as the guest asks for it.
#[derive(Clone)]
struct Saver {
    store: Arc<SqliteWorkflowStore>,
    committer: Arc<dyn crate::turn_commit::TurnCommitter>,
    run: String,
    machine: Arc<Mutex<Machine>>,
}

impl Saver {
    async fn save(&self) {
        let (store, committer) = (&self.store, &self.committer);
        let run = Some(self.run.as_str());
        let reply = crate::app_data::handle_app_data_commit(store, committer, SESSION, run).await;
        self.machine.lock().unwrap().saves.push(reply);
    }
}

impl Saver {
    async fn save_without_a_node(&self) {
        let none: Arc<dyn crate::turn_commit::TurnCommitter> =
            Arc::new(crate::turn_commit::NoopTurnCommitter);
        let run = Some(self.run.as_str());
        let reply = crate::app_data::handle_app_data_commit(&self.store, &none, SESSION, run).await;
        self.machine.lock().unwrap().saves.push(reply);
    }
}

struct World {
    chat: Chat,
    guest: Guest,
    machine: Arc<Mutex<Machine>>,
    calls: std::sync::atomic::AtomicUsize,
    _one: tokio::sync::MutexGuard<'static, ()>,
}

fn columns() -> Value {
    let column = |name: &str, kind: &str| json!({"name": name, "type": kind});
    json!({
        "items": [column("id", "INTEGER"), column("title", "TEXT"), column("cost", "INTEGER")],
        "total": [column("line", "")],
    })
}

fn state() -> Value {
    json!({"items": [{"id": 1, "title": "tea", "cost": 3}], "total": {"line": "3"}})
}

/// The answer of a core that says `code`.
fn says(code: &str, core: Value) -> Value {
    json!({"ok": false, "error": {"code": code, "message": "the core's words"}, "core": core})
}

/// The answer of a core that did not press because change files have not run.
fn needs_changes() -> Value {
    says(code::NEEDS_PREPARE, json!({"needs": Needs::Changes}))
}

impl World {
    async fn new() -> Self {
        let one = ONE_AT_A_TIME.lock().await;
        let chat = Chat::new();
        let machine = Arc::new(Mutex::new(Machine {
            presses: Presses::Saves,
            first: Default::default(),
            look: None,
            silent_look: false,
            look_waits: None,
            lost: false,
            saves_after_a_look: false,
            saves_after_a_check: false,
            trials: Trials::Passes,
            prepares: Prepares::Saves,
            old: Vec::new(),
            asked: Vec::new(),
            saves: Vec::new(),
        }));
        let saver = Saver {
            store: chat.node.store.clone(),
            committer: chat.node.committer(),
            run: chat.run.clone(),
            machine: machine.clone(),
        };
        let tree = chat.node.tree(SESSION);
        let guest = guest(move |request| answer(request, &tree, &saver));
        chat.node
            .store
            .connection
            .lock()
            .unwrap()
            .execute("UPDATE sessions SET vm_id = ?1", [&guest.vm])
            .unwrap();
        Self {
            chat,
            guest,
            machine,
            calls: Default::default(),
            _one: one,
        }
    }

    /// Gives the session a machine that answers as the first did. The stand-in takes one request
    /// at a time, so one that was left hanging answers nothing else.
    fn new_machine(&mut self) {
        let saver = Saver {
            store: self.chat.node.store.clone(),
            committer: self.chat.node.committer(),
            run: self.chat.run.clone(),
            machine: self.machine.clone(),
        };
        let tree = self.chat.node.tree(SESSION);
        self.guest = guest(move |request| answer(request, &tree, &saver));
        let store = &self.chat.node.store;
        store
            .connection
            .lock()
            .unwrap()
            .execute("UPDATE sessions SET vm_id = ?1", [&self.guest.vm])
            .unwrap();
    }

    /// Writes the files of an app made of files, with `tables` as its `tables.sql`.
    fn write_small(&self, name: &str, tables: &str) {
        for (file, text) in [
            ("app.blocks", SCREEN),
            ("queries.sql", QUERIES),
            ("actions.sql", ACTIONS),
            ("tables.sql", tables),
        ] {
            self.chat
                .write(&format!("apps/{name}/{file}"), text.as_bytes());
        }
    }

    /// Takes a turn commit of the files and publishes the app from it.
    async fn publish(&mut self, name: &str) -> Result<Value, String> {
        self.chat.turn();
        self.publish_the_turn(name).await
    }

    async fn publish_the_turn(&self, name: &str) -> Result<Value, String> {
        self.publish_as(name, "app").await
    }

    /// Publishes the app's `app.blocks` as a page of `kind`.
    async fn publish_as(&self, name: &str, kind: &str) -> Result<Value, String> {
        let path = format!("apps/{name}/app.blocks");
        let list = args(&[
            ("path", s(&path)),
            ("kind", s(kind)),
            ("title", s("Snack money")),
        ]);
        let call = self
            .calls
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let call = format!("small-{call}");
        let layout = self.chat.node.wm.layout().clone();
        let (store, run_id) = (&self.chat.node.store, &self.chat.run);
        // More publishes than a run makes in a minute.
        publish_rate().forget(run_id);
        let out = run(store, layout, SESSION, run_id, &call, &list, false).await;
        out.map(|out| serde_json::from_str(&out).unwrap())
            .map_err(|e| e.text().to_string())
    }

    fn set(&self, change: impl FnOnce(&mut Machine)) {
        change(&mut self.machine.lock().unwrap());
    }

    fn asked(&self) -> Vec<&'static str> {
        std::mem::take(&mut self.machine.lock().unwrap().asked)
    }

    fn saves(&self) -> Vec<CommitTurnResponse> {
        std::mem::take(&mut self.machine.lock().unwrap().saves)
    }

    fn page(&self, name: &str) -> PageRow {
        let path = format!("apps/{name}/app.blocks");
        let store = &self.chat.node.store;
        store.page_at(SPACE, &path).unwrap().unwrap()
    }

    fn version(&self, name: &str) -> i64 {
        self.page(name).current_version
    }

    /// The newest version of an app's data: its number, cause and who made it.
    fn newest_data(&self, name: &str) -> (u64, Cause, String) {
        let mut history = self.chat.node.history(&self.page(name).page_id);
        let newest = history.newest().unwrap();
        (newest.number, newest.facts.cause, newest.facts.who)
    }

    /// The machine asks for a save that nothing allowed.
    async fn save_is_refused(&self) -> bool {
        let reply = self
            .chat
            .node
            .save_after_press(SESSION, Some(&self.chat.run))
            .await;
        reply.error.is_some_and(|e| e.code == 9)
    }

    fn line_is_free(&self) -> bool {
        queues().try_idle_turn(SPACE).is_some()
    }
}

/// What the stand-in does with a request.
fn answer(request: &CoreRequest, tree: &std::path::Path, saver: &Saver) -> Reply {
    let mut machine = saver.machine.lock().unwrap();
    let folder = |data: &str| {
        let data = data
            .split_once("/workspace/")
            .map_or(data, |(_, rest)| rest);
        tree.join(data)
    };
    match &request.ask {
        CoreAsk::Check { old } => {
            machine.asked.push("check");
            machine.old.push(old.clone());
            let answer = json!({"ok": true, "core": {"columns": columns()}});
            if !machine.saves_after_a_check {
                return Reply::Says(answer);
            }
            let saver = saver.clone();
            Reply::After(Box::pin(async move {
                saver.save().await;
                Reply::Says(answer)
            }))
        }
        CoreAsk::Trial { .. } => {
            machine.asked.push("trial");
            let ran: Vec<&String> = request
                .files
                .keys()
                .filter(|name| name.starts_with("changes/"))
                .collect();
            match machine.trials.clone() {
                Trials::Passes => Reply::Says(json!({"ok": true, "core": {"changes": ran}})),
                Trials::Says(answer) => Reply::Says(answer),
                Trials::Fails(code) => Reply::Code(code),
                Trials::Closes => Reply::Close,
            }
        }
        CoreAsk::Look { data_folder, .. } => {
            machine.asked.push("look");
            if machine.silent_look {
                return Reply::Close;
            }
            if machine.lost {
                return Reply::Code(crate::small_app::NO_DATA);
            }
            let answer = machine.look.clone().unwrap_or_else(|| {
                if folder(data_folder).join("app.db").exists() {
                    json!({"ok": true, "state": state()})
                } else {
                    says(code::NEEDS_PREPARE, json!({"needs": Needs::Tables}))
                }
            });
            if let Some(go) = machine.look_waits.clone() {
                return Reply::After(Box::pin(async move {
                    go.notified().await;
                    Reply::Says(answer)
                }));
            }
            if !machine.saves_after_a_look {
                return Reply::Says(answer);
            }
            let saver = saver.clone();
            Reply::After(Box::pin(async move {
                saver.save().await;
                Reply::Says(answer)
            }))
        }
        CoreAsk::Sample { .. } => unreachable!("vamd sends no sample"),
        CoreAsk::Prepare { data_folder, .. } => {
            machine.asked.push("prepare");
            let prepares = machine.prepares.clone();
            let folder = folder(data_folder);
            let tables = request.files["tables.sql"].clone();
            let saver = saver.clone();
            let write = move |folder: &std::path::Path| {
                std::fs::create_dir_all(folder).unwrap();
                if !folder.join("app.db").exists() {
                    std::fs::write(folder.join("app.db"), tables).unwrap();
                }
                std::fs::write(folder.join("screen.json"), state().to_string()).unwrap();
            };
            let done = json!({"ok": true, "state": state()});
            match prepares {
                Prepares::Saves => Reply::After(Box::pin(async move {
                    write(&folder);
                    saver.save().await;
                    Reply::Says(done)
                })),
                Prepares::Says(answer) => Reply::Says(answer),
                Prepares::Closes => Reply::Close,
                Prepares::Fails(code) => Reply::Code(code),
                Prepares::Responds(response) => Reply::Response(response),
                Prepares::CantBeSaved => Reply::After(Box::pin(async move {
                    write(&folder);
                    saver.save_without_a_node().await;
                    Reply::Says(done)
                })),
                Prepares::LosesTheFolder => Reply::After(Box::pin(async move {
                    let _ = std::fs::remove_dir_all(&folder);
                    saver.save().await;
                    Reply::Says(done)
                })),
                Prepares::Runs(answer) => Reply::After(Box::pin(async move {
                    write(&folder);
                    let database = folder.join("app.db");
                    let mut rows = std::fs::read(&database).unwrap();
                    rows.extend_from_slice(b"a change\n");
                    std::fs::write(database, rows).unwrap();
                    saver.save().await;
                    Reply::Says(answer)
                })),
                Prepares::Hangs => Reply::After(Box::pin(std::future::pending())),
                Prepares::Waits(go) => Reply::After(Box::pin(async move {
                    go.notified().await;
                    write(&folder);
                    saver.save().await;
                    Reply::Says(done)
                })),
            }
        }
        CoreAsk::Press {
            data_folder,
            action,
            values,
            ..
        } => {
            machine.asked.push("press");
            let first = machine.first.pop_front();
            let presses = first.unwrap_or_else(|| machine.presses.clone());
            let folder = folder(data_folder);
            let saver = saver.clone();
            let message = format!(
                "Did {action} {}",
                values.get("title").unwrap_or(&Value::Null)
            );
            let done = json!({"ok": true, "result": {"message": message}, "state": state()});
            let write = move |folder: &std::path::Path| {
                std::fs::create_dir_all(folder).unwrap();
                let database = folder.join("app.db");
                let mut rows = std::fs::read(&database).unwrap_or_default();
                rows.extend_from_slice(b"a row\n");
                std::fs::write(database, rows).unwrap();
                std::fs::write(folder.join("screen.json"), state().to_string()).unwrap();
            };
            match presses {
                Presses::Saves | Presses::SavesAndSays(_) => Reply::After(Box::pin(async move {
                    write(&folder);
                    saver.save().await;
                    Reply::Says(match presses {
                        Presses::SavesAndSays(answer) => answer,
                        _ => done,
                    })
                })),
                Presses::SavesAndCloses => Reply::After(Box::pin(async move {
                    write(&folder);
                    saver.save().await;
                    Reply::Close
                })),
                Presses::Says(answer) => Reply::Says(answer),
                Presses::NeedsChanges => Reply::After(Box::pin(async move {
                    saver.save().await;
                    Reply::Says(needs_changes())
                })),
                Presses::Responds(response) => Reply::Response(response),
                Presses::Fails(code) => Reply::Code(code),
                Presses::Closes => Reply::Close,
                Presses::LosesTheFolder => Reply::After(Box::pin(async move {
                    let _ = std::fs::remove_dir_all(&folder);
                    saver.save().await;
                    Reply::Says(done)
                })),
            }
        }
    }
}

fn warnings(answer: &Value) -> Vec<String> {
    let listed = answer["warnings"].as_array().cloned().unwrap_or_default();
    listed
        .iter()
        .map(|w| w.as_str().unwrap().to_string())
        .collect()
}

/// An app that is published and has data.
async fn published() -> World {
    let mut world = World::new().await;
    world.write_small(SNACKS, TABLES);
    let out = world.publish(SNACKS).await.unwrap();
    assert_eq!(warnings(&out), Vec::<String>::new());
    world.asked();
    world.saves();
    world
}

// ---- the look (FA-R35) ----------------------------------------------------------------------

#[tokio::test]
async fn the_look_comes_after_the_check_and_before_the_version_is_stored() {
    let mut world = World::new().await;
    world.write_small(SNACKS, TABLES);
    let out = world.publish(SNACKS).await.unwrap();
    assert_eq!(out["version"], 1);
    // The first check is the short one that a machine gets once.
    assert_eq!(world.asked(), ["check", "check", "look", "prepare"]);
    let seen = world.guest.seen();
    assert!(seen[2].request.only_look);
    assert!(!seen[3].request.only_look);
    assert!(world.line_is_free());
}

#[tokio::test]
async fn each_line_of_the_look_goes_on_or_leaves_the_old_version() {
    let mut world = published().await;
    let fault = Fault {
        file: "queries.sql".into(),
        line: Some(1),
        place: Some(Place::Question("items".into())),
        wrong: "there is no such column".into(),
        fix: "Check the name.".into(),
    };
    let cant = "VAM could not try the app on its data: the core's words";
    let goes_on: [(Value, &[&str]); 5] = [
        (json!({"ok": true, "state": state()}), &[]),
        (
            says(code::NEEDS_PREPARE, json!({"needs": Needs::Tables})),
            &[],
        ),
        (
            says(code::NEEDS_PREPARE, json!({"needs": Needs::Repair})),
            &[cant],
        ),
        (says(code::DAMAGED, json!({})), &[cant]),
        (says("something_new", json!({})), &[]),
    ];
    for (look, want) in goes_on {
        let before = world.version(SNACKS);
        world.set(|m| m.look = Some(look.clone()));
        // Another comment in the files makes another version.
        world.write_small(SNACKS, &format!("{TABLES}-- {before}\n"));
        let out = world.publish(SNACKS).await.unwrap();
        assert_eq!(warnings(&out), want, "{look}");
        assert_eq!(out["version"], before + 1, "{look}");
        assert!(world.line_is_free());
    }
    world.set(|m| m.silent_look = true);
    world.write_small(SNACKS, &format!("{TABLES}-- silent\n"));
    let out = world.publish(SNACKS).await.unwrap();
    assert_eq!(warnings(&out), Vec::<String>::new());
    world.set(|m| m.silent_look = false);

    let version = world.version(SNACKS);
    let refused = [
        (
            says(code::BUSY, json!({})),
            "page_not_saved: the app is busy; publish again in a few seconds".to_string(),
        ),
        (
            says(code::APP_FAULTS, json!({"faults": [fault.clone()]})),
            format!("page_refused: {fault}"),
        ),
        (
            says(code::TOO_MUCH_DATA, json!({})),
            "page_refused: the core's words".to_string(),
        ),
        (
            says(code::TOO_SLOW, json!({})),
            "page_refused: the core's words".to_string(),
        ),
    ];
    for (look, want) in refused {
        world.set(|m| m.look = Some(look.clone()));
        world.write_small(SNACKS, &format!("{TABLES}-- {want}\n"));
        world.asked();
        assert_eq!(world.publish(SNACKS).await.unwrap_err(), want);
        assert_eq!(world.version(SNACKS), version, "{look}");
        assert_eq!(world.asked(), ["check", "look"], "{look}");
        assert!(world.line_is_free());
        assert!(world.save_is_refused().await);
    }
}

#[tokio::test]
async fn data_that_vamd_cant_read_is_not_looked_at_and_not_prepared() {
    let mut world = published().await;
    // The machine was started with a note in place of data whose history can't be read.
    let data = world.chat.node.data_session(SESSION);
    let mut held = data.held().unwrap();
    held.sets[0].version = None;
    write_held_data(world.chat.node.wm.layout(), SESSION, &held).unwrap();

    let out = world.publish(SNACKS).await.unwrap();
    assert_eq!(
        warnings(&out),
        ["VAM could not try the app on its data: the data can't be read"]
    );
    assert_eq!(world.asked(), ["check"]);
}

#[tokio::test]
async fn a_full_line_refuses_the_publish_and_stores_nothing() {
    let mut world = published().await;
    let turn = queues().call_turn(SPACE).await.unwrap();
    let waiting: Vec<_> = (0..crate::app_queue::MAX_WAITING)
        .map(|_| tokio::spawn(async { queues().call_turn(SPACE).await.map(drop) }))
        .collect();
    tokio::task::yield_now().await;
    let text = world.publish(SNACKS).await.unwrap_err();
    assert_eq!(
        text,
        "page_not_saved: the app is busy; publish again in a few seconds"
    );
    assert_eq!(world.version(SNACKS), 1);
    assert_eq!(world.asked(), ["check"]);
    drop(turn);
    for waiter in waiting {
        waiter.await.unwrap().unwrap();
    }
}

#[tokio::test]
async fn the_rows_warning_of_an_app_goes_by_the_data_of_the_look() {
    let mut world = published().await;
    let long = "x".repeat(900);
    let items: Vec<Value> = (0..200)
        .map(|id| json!({"id": id, "title": long, "cost": 1}))
        .collect();
    world.set(|m| {
        m.look = Some(json!({"ok": true, "state": {"items": items, "total": {"line": "x"}}}));
    });
    // Four tables of all of them are over what a page holds.
    let table = "Table(data.items, [Col(\"What\", item.title)], limit: 200)";
    let screen = format!("root = Page(\"A\", [{}])\n", [table; 4].join(", "));
    world
        .chat
        .write("apps/snacks/app.blocks", screen.as_bytes());
    let out = world.publish(SNACKS).await.unwrap();
    let said = warnings(&out);
    assert!(
        said.iter()
            .any(|w| w.starts_with("With today's data this page is too big.")),
        "{said:?}"
    );
}

// ---- data that the machine has lost (DS-R238) ----------------------------------------------

/// Whether each request to the machine said that the app has data.
fn told_of_data(world: &World, from: usize) -> Vec<bool> {
    let seen = world.guest.seen();
    seen[from..].iter().map(|s| s.request.has_data).collect()
}

#[tokio::test]
async fn a_publish_on_a_machine_that_lost_the_data_warns_and_prepares_nothing() {
    let mut world = published().await;
    let from = world.guest.seen().len();
    world.set(|m| m.lost = true);
    world.write_small(SNACKS, &format!("{TABLES}-- same tables\n"));
    let out = world.publish(SNACKS).await.unwrap();
    assert_eq!(out["version"], 2);
    assert_eq!(
        warnings(&out),
        ["VAM could not try the app on its data: the data is missing from the agent's machine"]
    );
    assert_eq!(world.asked(), ["check", "look"]);
    assert_eq!(told_of_data(&world, from), [false, true]);
    assert_eq!(world.saves().len(), 0);
    assert_eq!(world.newest_data(SNACKS).0, 2);
}

#[tokio::test]
async fn an_app_without_data_is_not_said_to_have_any_until_it_was_saved() {
    let mut world = World::new().await;
    world.write_small(SNACKS, TABLES);
    world.publish(SNACKS).await.unwrap();
    // The checks, the look of an app that is new, and the prepare on its empty data set.
    assert_eq!(told_of_data(&world, 0), [false, false, false, false]);
    let from = world.guest.seen().len();
    world.publish(SNACKS).await.unwrap();
    assert_eq!(told_of_data(&world, from), [false, true, true]);
}

#[tokio::test]
async fn after_the_owner_deleted_the_data_a_publish_makes_new_tables() {
    let mut world = published().await;
    let page = world.page(SNACKS).page_id;
    // What a delete of the data leaves: an empty newest version, and no folder on the machine.
    let facts = vam_storage::VersionFacts {
        at_ms: 9,
        cause: Cause::NewApp,
        who: "alice".into(),
        press: None,
        app_version: None,
    };
    let layout = world.chat.node.wm.layout();
    let cleared = crate::data_sets::histories(layout)
        .clear(&page, &facts, crate::data_sets::HISTORY_WAIT)
        .unwrap();
    // As a machine that starts after it holds the data.
    let data = world.chat.node.data_session(SESSION);
    let mut held = data.held().unwrap();
    held.sets[0].version = Some(cleared.version);
    write_held_data(layout, SESSION, &held).unwrap();
    let folder = world.chat.node.tree(SESSION).join("apps/snacks/data");
    std::fs::remove_dir_all(folder).unwrap();

    let from = world.guest.seen().len();
    world.write_small(SNACKS, OTHER_TABLES);
    let out = world.publish(SNACKS).await.unwrap();
    assert_eq!(warnings(&out), Vec::<String>::new());
    assert_eq!(world.asked(), ["check", "look", "prepare"]);
    assert_eq!(told_of_data(&world, from), [false, false, false]);
    assert_eq!(world.newest_data(SNACKS).1, Cause::AgentEdit);
    let kept = world.chat.node.newest(&page);
    assert_eq!(kept[0], ("app.db".to_string(), OTHER_TABLES.into()));
}

// ---- what was judged before the line ---------------------------------------------------------

/// Publishes the snacks while the line is held, and does `meanwhile` while the publish waits.
async fn publish_after_a_wait(world: &mut World, meanwhile: impl FnOnce(&World)) -> String {
    world.write_small(SNACKS, TABLES);
    world.chat.turn();
    let held = queues().try_idle_turn(SPACE).unwrap();
    let release = async {
        while queues().waiting(SPACE) == 0 {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        meanwhile(world);
        drop(held);
    };
    let (out, ()) = tokio::join!(world.publish_the_turn(SNACKS), release);
    assert!(world.line_is_free());
    let path = "apps/snacks/app.blocks";
    let store = &world.chat.node.store;
    assert!(store.page_at(SPACE, path).unwrap().is_none());
    out.unwrap_err()
}

#[tokio::test]
async fn a_data_folder_taken_while_the_publish_waited_refuses_it() {
    let mut world = World::new().await;
    world.chat.write_app("bills", "data");
    world.chat.write("apps/bills/data/rows", b"1");
    let bills = world.chat.turn_and_publish("bills").await;
    let text = publish_after_a_wait(&mut world, |world| {
        let store = &world.chat.node.store;
        store
            .set_data_set_folder(&bills, "apps/snacks/data")
            .unwrap();
    })
    .await;
    names_the_folder(&text, "apps/snacks/data");
}

#[tokio::test]
async fn a_space_that_filled_up_while_the_publish_waited_refuses_it() {
    let mut world = World::new().await;
    let text = publish_after_a_wait(&mut world, |world| {
        for n in 0..crate::pages::MAX_PAGES_PER_SPACE {
            let path = format!("page-{n}.html");
            world
                .chat
                .node
                .store
                .publish_page_version(&NewVersion {
                    owner_user_id: "alice",
                    space_id: SPACE,
                    path: &path,
                    kind: "document",
                    title: "Filler",
                    size: None,
                    refresh_note: None,
                    agent_urn: "urn:vam:agent:test",
                    agent_version: "1.0.0",
                    thread_id: "",
                    manifest_hash: "none",
                    source_manifest: None,
                    run_id: "filler",
                    call_id: &path,
                    bytes_total: 0,
                    asset_count: 0,
                    clean_report: "[]",
                    published_by: None,
                    made_from: None,
                })
                .unwrap();
        }
    })
    .await;
    assert!(text.starts_with("too_large: a Space holds"), "{text}");
}

// ---- the prepare (FA-R38, FA-R41) -----------------------------------------------------------

#[tokio::test]
async fn the_prepare_saves_the_tables_and_the_picture_as_an_agent_edit_of_the_run() {
    let world = published().await;
    let run = world.chat.run.clone();
    assert_eq!(world.newest_data(SNACKS), (2, Cause::AgentEdit, run));
    let page = world.page(SNACKS).page_id;
    let names: Vec<String> = world
        .chat
        .node
        .newest(&page)
        .into_iter()
        .map(|(n, _)| n)
        .collect();
    assert_eq!(names, ["app.db", "screen.json"]);
    // The prepare is no press: no press row, no receipt line of one.
    let store = &world.chat.node.store;
    let rows: i64 = store
        .connection
        .lock()
        .unwrap()
        .query_row("SELECT COUNT(*) FROM page_app_calls", [], |r| r.get(0))
        .unwrap();
    assert_eq!(rows, 0);
    let lines = crate::app_call::receipt_lines(store, &world.chat.run);
    assert_eq!(lines, Vec::<Value>::new());
    // The permit was for that one save.
    assert!(world.save_is_refused().await);
}

#[tokio::test]
async fn a_prepare_that_changed_nothing_saves_nothing() {
    let mut world = published().await;
    world.publish(SNACKS).await.unwrap();
    assert_eq!(world.asked(), ["check", "look", "prepare"]);
    let saves = world.saves();
    assert!(saves.iter().all(|reply| reply.accepted), "{saves:?}");
    assert_eq!(world.newest_data(SNACKS).0, 2);
}

#[tokio::test]
async fn an_unchanged_save_after_a_prepare_is_not_warned_of() {
    let mut world = published().await;
    let out = world.publish(SNACKS).await.unwrap();
    assert_eq!(warnings(&out), Vec::<String>::new());
    assert_eq!(world.saves().len(), 1);
}

/// What an earlier request left open is not there for a check either, unless a press holds the
/// line: then the permit is the press's own.
#[tokio::test]
async fn a_save_asked_after_a_check_is_refused_unless_a_press_holds_the_line() {
    for press_runs in [false, true] {
        let mut world = published().await;
        let page = world.page(SNACKS).page_id;
        world.chat.node.mark_press(SESSION, &page, "lost");
        world
            .chat
            .write("apps/snacks/data/app.db", b"changed by the machine");
        world.set(|m| {
            m.saves_after_a_check = true;
            m.prepares = Prepares::Says(json!({"ok": true}));
        });
        world.chat.turn();
        let held = press_runs.then(|| queues().try_idle_turn(SPACE).unwrap());
        let release = async {
            while world.machine.lock().unwrap().saves.is_empty() {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
            drop(held);
        };
        let (out, ()) = tokio::join!(world.publish_the_turn(SNACKS), release);
        out.unwrap();
        let saves = world.saves();
        assert_eq!(saves.len(), 1);
        assert_eq!(saves[0].accepted, press_runs, "{saves:?}");
    }
}

#[tokio::test]
async fn a_save_asked_after_a_look_is_refused() {
    let mut world = published().await;
    // What a press that got no answer leaves open.
    let page = world.page(SNACKS).page_id;
    world.chat.node.mark_press(SESSION, &page, "lost");
    world
        .chat
        .write("apps/snacks/data/app.db", b"changed by the machine");
    world.set(|m| {
        m.saves_after_a_look = true;
        m.prepares = Prepares::Says(json!({"ok": true}));
    });
    world.publish(SNACKS).await.unwrap();
    let saves = world.saves();
    assert_eq!(saves.len(), 1);
    assert_eq!(saves[0].error.as_ref().map(|e| e.code), Some(9));
    assert_eq!(world.newest_data(SNACKS).0, 2);
}

#[tokio::test]
async fn a_failing_prepare_leaves_the_publish_standing_with_a_warning() {
    let failures = [
        (
            Prepares::Says(says(code::APP_FAULTS, json!({}))),
            "the core's words",
        ),
        (Prepares::Closes, "the machine gave no answer"),
        (
            Prepares::LosesTheFolder,
            "its data was not saved (folder_missing)",
        ),
        // It answers as done and no save came.
        (
            Prepares::Says(json!({"ok": true})),
            "screen: its data was not saved",
        ),
        (Prepares::CantBeSaved, "screen: its data was not saved"),
        (
            Prepares::Fails(crate::small_app::NO_DATA),
            "screen: the data is missing from the agent's machine",
        ),
        (Prepares::Fails(12), crate::small_app::CANT_RUN),
    ];
    for (n, (prepares, why)) in failures.into_iter().enumerate() {
        let mut world = published().await;
        world.set(|m| m.prepares = prepares);
        world.write_small(SNACKS, &format!("{TABLES}-- {n}\n"));
        let out = world.publish(SNACKS).await.unwrap();
        assert_eq!(out["version"], 2, "{why}");
        let said = warnings(&out);
        assert!(
            said[0].starts_with("The app is published, but VAM could not make"),
            "{said:?}"
        );
        assert!(said[0].contains(why), "{said:?}");
        assert_eq!(world.version(SNACKS), 2);
        assert!(world.save_is_refused().await, "{why}");
        assert!(world.line_is_free(), "{why}");
    }
}

#[tokio::test]
async fn vamd_stopped_between_the_version_and_the_prepare_leaves_a_press_to_make_the_tables() {
    let mut world = World::new().await;
    world.write_small(SNACKS, TABLES);
    world.set(|m| m.prepares = Prepares::Hangs);
    world.chat.turn();
    // The publish is dropped while the machine prepares, as at a stop of vamd.
    let asked = async {
        while !world.machine.lock().unwrap().asked.contains(&"prepare") {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    };
    tokio::select! {
        out = world.publish_the_turn(SNACKS) => panic!("the publish ended: {out:?}"),
        () = asked => {}
    }
    // The version stands, nothing is saved, and neither the line nor a permit is held.
    assert_eq!(world.version(SNACKS), 1);
    assert_eq!(world.newest_data(SNACKS).0, 1);
    assert!(world.line_is_free());
    assert!(world.save_is_refused().await);

    // The next press makes the tables and saves them.
    let page = world.page(SNACKS).page_id;
    world
        .chat
        .write("apps/snacks/data/app.db", b"made by a press");
    let durable = CheckpointOutcome::Durable { version: 2 };
    assert_eq!(world.chat.press(&page).await, Some(durable));
    assert_eq!(world.newest_data(SNACKS).1, Cause::Press);
}

/// The stop may come before the data set is made too: the version alone is stored.
#[tokio::test]
async fn an_app_with_no_data_set_yet_gets_one_at_the_next_start_and_its_first_press_saves() {
    let world = World::new().await;
    world.write_small(SNACKS, TABLES);
    let node = &world.chat.node;
    let files: Files = [
        ("app.blocks", SCREEN),
        ("queries.sql", QUERIES),
        ("actions.sql", ACTIONS),
        ("tables.sql", TABLES),
    ]
    .into_iter()
    .map(|(name, text)| (name.to_string(), text.to_string()))
    .collect();
    let app = app_files::read(&files).unwrap();
    let columns = serde_json::from_value(columns()).unwrap();
    let page_json = vam_spec::small_app::page_json(&app, &columns, 10).to_string();
    let mut pinned: Vec<(String, Vec<u8>)> = files
        .into_iter()
        .map(|(name, text)| (name, text.into_bytes()))
        .collect();
    pinned.push(("page.json".to_string(), page_json.into_bytes()));
    let layout = node.wm.layout();
    let stored = store_files(layout, SPACE, &pinned, 5).unwrap();
    let published = node
        .store
        .publish_page_version(&NewVersion {
            owner_user_id: "alice",
            space_id: SPACE,
            path: "apps/snacks/app.blocks",
            kind: "app",
            title: "Snack money",
            size: None,
            refresh_note: None,
            agent_urn: "urn:vam:agent:test",
            agent_version: "1.0.0",
            thread_id: "",
            manifest_hash: &stored.manifest_hash,
            source_manifest: None,
            run_id: &world.chat.run,
            call_id: "call",
            bytes_total: stored.bytes_total,
            asset_count: stored.asset_count,
            clean_report: "[]",
            published_by: None,
            made_from: None,
        })
        .unwrap();
    let page = published.page_id;
    assert_eq!(node.row(&page), None);
    node.end(SESSION, crate::session_end::Disposition::Live);

    node.start("sess-next", None);
    assert_eq!(node.newest(&page), []);
    node.write("sess-next", "apps/snacks/data/app.db", b"made by a press");
    node.press("sess-next", None, &page, "first").await;
    let durable = CheckpointOutcome::Durable { version: 2 };
    assert_eq!(node.outcome("sess-next"), Some(durable));
    assert_eq!(node.versions(&page)[0], (2, Cause::Press));
}

#[tokio::test]
async fn a_copy_for_a_background_job_gets_no_prepare() {
    let mut world = World::new().await;
    world
        .chat
        .node
        .store
        .connection
        .lock()
        .unwrap()
        .execute(
            "INSERT INTO background_jobs (job_id, owner_user_id, agent_urn, main_space_id, \
             main_thread_id, parent_run_id, copy_space_id, copy_thread_id, run_id, title, \
             state, created_at) \
             VALUES ('j', 'alice', 'a', 'main', 't', 'p', ?1, 't', 'r', 't', 'running', 0)",
            [SPACE],
        )
        .unwrap();
    world.write_small(SNACKS, TABLES);
    let out = world.publish(SNACKS).await.unwrap();
    assert_eq!(warnings(&out), Vec::<String>::new());
    assert_eq!(world.asked(), ["check", "check", "look"]);
}

#[tokio::test]
async fn the_publish_holds_the_line_until_its_save_so_a_press_keeps_its_own_permit() {
    let mut world = published().await;
    let bills = {
        world.write_small("bills", TABLES);
        world.publish("bills").await.unwrap();
        world.page("bills").page_id
    };
    world.asked();
    world.saves();
    let go = Arc::new(tokio::sync::Notify::new());
    world.set(|m| m.prepares = Prepares::Waits(go.clone()));
    // A change in the data of the snacks, so that the prepare has something to save.
    world.chat.write("apps/snacks/data/app.db", b"prepared");
    world.chat.turn();

    let press = async {
        while !world.machine.lock().unwrap().asked.contains(&"prepare") {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        // A press of the other app comes while the prepare runs.
        let turn = async {
            let _turn = queues().call_turn(SPACE).await.unwrap();
            world
                .chat
                .write("apps/bills/data/app.db", b"pressed by alice");
            world.chat.press(&bills).await
        };
        let release = async {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            go.notify_one();
        };
        tokio::join!(turn, release).0
    };
    let (published, pressed) = tokio::join!(world.publish_the_turn(SNACKS), press);
    published.unwrap();
    assert!(matches!(pressed, Some(CheckpointOutcome::Durable { .. })));
    let run = world.chat.run.clone();
    assert_eq!(world.newest_data(SNACKS), (3, Cause::AgentEdit, run));
    assert_eq!(world.newest_data("bills").1, Cause::Press);
}

#[tokio::test]
async fn two_publishes_in_one_session_each_save_with_their_own_permit() {
    let mut world = World::new().await;
    world.write_small(SNACKS, TABLES);
    world.write_small("bills", TABLES);
    world.chat.turn();
    let (one, two) = tokio::join!(
        world.publish_the_turn(SNACKS),
        world.publish_the_turn("bills")
    );
    for out in [one.unwrap(), two.unwrap()] {
        assert_eq!(warnings(&out), Vec::<String>::new());
    }
    let saves = world.saves();
    assert_eq!(saves.len(), 2);
    assert!(saves.iter().all(|reply| reply.accepted), "{saves:?}");
    for name in [SNACKS, "bills"] {
        assert_eq!(world.newest_data(name).1, Cause::AgentEdit);
        assert_eq!(world.newest_data(name).0, 2);
    }
}

/// The app's page can show another kind for a while, and its data stays its own.
#[tokio::test]
async fn an_app_published_as_a_document_in_between_can_be_published_as_an_app_again() {
    for kind in ["document", "card"] {
        let mut world = published().await;
        let page = world.page(SNACKS).page_id;
        if kind == "card" {
            let card = "root = Page(\"Snacks\", [Text(\"Closed today\")])\n";
            world.chat.write("apps/snacks/app.blocks", card.as_bytes());
        }
        world.chat.turn();
        world.publish_as(SNACKS, kind).await.unwrap();
        assert_eq!(world.page(SNACKS).kind, kind);

        // The new tables are compared with those of the version that was an app.
        world.set(|m| m.old.clear());
        world.write_small(SNACKS, OTHER_TABLES);
        let out = world.publish(SNACKS).await.unwrap();
        let old = OldTables {
            tables: TABLES.to_string(),
            changes: 0,
        };
        assert_eq!(world.machine.lock().unwrap().old, [Some(old)], "{kind}");
        assert_eq!(out["version"], 3, "{kind}");
        assert_eq!(world.page(SNACKS).kind, "app");
        assert_eq!(world.page(SNACKS).page_id, page);
    }
}

/// Twenty versions of another kind prune the last one that was an app (PG-R18).
#[tokio::test]
async fn tables_cant_be_compared_once_no_app_version_is_kept() {
    let mut world = published().await;
    for n in 0..crate::pages::MAX_VERSIONS {
        let text = format!("Closed {n}");
        world.chat.write("apps/snacks/app.blocks", text.as_bytes());
        world.chat.turn();
        world.publish_as(SNACKS, "document").await.unwrap();
    }
    let version = world.version(SNACKS);
    world.write_small(SNACKS, TABLES);
    let text = world.publish(SNACKS).await.unwrap_err();
    assert_eq!(
        text,
        "page_refused: no published version of this app is left to compare its tables with. Ask \
         the owner to delete the app's data first."
    );
    assert_eq!(world.version(SNACKS), version);
    // Without tables there is nothing to compare.
    world.set(|m| m.look = Some(says(code::NEEDS_PREPARE, json!({"needs": Needs::Tables}))));
    assert_eq!(world.publish(SNACKS).await.unwrap()["version"], version + 1);

    // A page that never was an app has no data.
    // One world at a time.
    drop(world);
    let mut world = World::new().await;
    world.chat.write("apps/snacks/app.blocks", b"Closed");
    world.chat.turn();
    world.publish_as(SNACKS, "document").await.unwrap();
    world.write_small(SNACKS, TABLES);
    assert_eq!(world.publish(SNACKS).await.unwrap()["version"], 2);
}

// ---- an old and a small app in one folder (FA-R50) ------------------------------------------

/// The refusal that names the folder, and not a place in `page.json`.
fn names_the_folder(text: &str, folder: &str) {
    assert!(
        text.starts_with(&format!(
            "manifest_invalid: {folder}: another app of this workspace keeps its data in this \
             folder"
        )),
        "{text}"
    );
    assert!(!text.contains("dataFolder"), "{text}");
}

#[tokio::test]
async fn an_app_made_of_files_after_an_old_app_of_its_folder_is_refused_by_the_folders_name() {
    let mut world = World::new().await;
    world.chat.write_app(SNACKS, "data");
    world.chat.write("apps/snacks/data/rows", b"1");
    let old = world.chat.turn_and_publish(SNACKS).await;
    for file in ["page.json", "page.blocks", "handler.py"] {
        let path = world.chat.node.tree(SESSION).join("apps/snacks").join(file);
        std::fs::remove_file(path).unwrap();
    }
    world.write_small(SNACKS, TABLES);
    let text = world.publish(SNACKS).await.unwrap_err();
    names_the_folder(&text, "apps/snacks/data");
    let apps = world.chat.node.store.apps_in_space(SPACE).unwrap();
    assert_eq!(apps.len(), 1);
    assert_eq!(apps[0].page_id, old);
    assert!(world.line_is_free());
}

#[tokio::test]
async fn an_old_app_after_an_app_made_of_files_of_its_folder_is_refused_by_the_folders_name() {
    let mut world = published().await;
    world.chat.write_app(SNACKS, "data");
    world.chat.turn();
    let text = world.chat.publish(SNACKS).await.unwrap_err();
    names_the_folder(&text, "apps/snacks/data");
    assert_eq!(world.chat.node.store.apps_in_space(SPACE).unwrap().len(), 1);
}

#[tokio::test]
async fn the_kept_picture_after_a_session_goes_by_the_published_version() {
    let world = published().await;
    let page = world.page("snacks");
    let (store, layout) = (&world.chat.node.store, world.chat.node.wm.layout());
    let sql = "UPDATE pages SET snapshot_manifest = NULL WHERE page_id = ?1";
    store
        .connection
        .lock()
        .unwrap()
        .execute(sql, [&page.page_id])
        .unwrap();
    let manager = ManifestManager::new(layout.clone(), ChunkStore::new(layout.clone()));
    // The saved files of the Space hold no `page.json` of the app.
    let empty = MerkleManifest::new(SPACE.to_string(), None);
    let head = manager.commit_manifest(&empty).unwrap();
    let updated = refresh_app_snapshots(store, layout, SPACE, &head, 1).unwrap();
    assert_eq!(updated, 1);
    let kept = world.page("snacks").snapshot_manifest.unwrap();
    assert_eq!(serde_json::from_str::<Value>(&kept).unwrap(), state());
}

// ---- the other readers (FA-R39) --------------------------------------------------------------

/// What the page's owner gets from a route of `routes`.
async fn owner_calls(
    world: &World,
    routes: axum::Router<crate::api::AppState>,
    method: &str,
    uri: &str,
    body: Value,
) -> Value {
    use tower::ServiceExt;
    let state = crate::api::decide::tests::app(world.chat.node.store.clone());
    let record = crate::keys::ApiKeyRecord {
        key_id: "owner-key".into(),
        owner_user_id: world.page(SNACKS).owner_user_id,
        scopes: vec!["runs:write".into()],
        ..Default::default()
    };
    let auth = crate::api::auth::AuthContext {
        key: crate::keys::AuthenticatedKey {
            record,
            source: crate::keys::AuthSource::ApiKey,
            role: crate::users::UserRole::Publisher,
        },
    };
    let request = axum::http::Request::builder()
        .method(method)
        .uri(uri)
        .extension(auth)
        .body(axum::body::Body::from(body.to_string()))
        .unwrap();
    let response = routes.with_state(state).oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let text = String::from_utf8_lossy(&bytes);
    assert!(status.is_success(), "{method} {uri}: {status} {text}");
    serde_json::from_slice(&bytes).unwrap()
}

#[tokio::test]
async fn every_other_reader_takes_the_page_json_of_the_published_version() {
    let world = published().await;
    let page = world.page(SNACKS);
    crate::app_call::test_layout::set(Some(world.chat.node.wm.layout().clone()));
    // The workspace has lost the data folder, and never had a `page.json`.
    let tree = world.chat.node.tree(SESSION).join("apps/snacks");
    std::fs::remove_dir_all(tree.join("data")).unwrap();
    assert!(!tree.join("page.json").exists());

    // Opening, with what the share dialog lists and a download takes.
    let uri = format!("/v1/pages/{}", page.page_id);
    let pages = crate::api::pages::routes();
    let open = owner_calls(&world, pages, "GET", &uri, Value::Null).await;
    let listed: Vec<&str> = open["version"]["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|file| file["path"].as_str().unwrap())
        .collect();
    assert_eq!(
        listed,
        [
            "actions.sql",
            "app.blocks",
            "page.json",
            "queries.sql",
            "tables.sql"
        ]
    );
    assert_eq!(open["version"]["effects"], json!([]));
    let html = open["version"]["html"].as_str().unwrap();
    assert!(html.contains("Snack money"), "{html}");

    // A pin, and the pin in the list of pins.
    let body = json!({"kind": "page", "pageId": page.page_id});
    let pins = crate::api::pins::routes();
    let pin = owner_calls(&world, pins.clone(), "POST", "/v1/pins", body).await;
    assert_eq!(pin["page"]["pageId"], page.page_id.as_str(), "{pin}");
    assert_eq!(pin["page"]["kind"], "app", "{pin}");
    let all = owner_calls(&world, pins, "GET", "/v1/pins", Value::Null).await;
    assert!(all.to_string().contains(&page.page_id), "{all}");

    // The data folder is known although the workspace has none of it.
    let store = &world.chat.node.store;
    let app = store.apps_in_space(SPACE).unwrap().remove(0);
    let layout = world.chat.node.wm.layout();
    let folder = crate::data_sets::page_folder(layout, &app).ok().flatten();
    assert_eq!(folder.as_deref(), Some("apps/snacks/data"));
    assert_eq!(
        snapshot_path(layout, &world.page(SNACKS), &app.manifest_hash).as_deref(),
        Some("workspace/apps/snacks/data/screen.json")
    );
}
