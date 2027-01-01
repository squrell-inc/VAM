//! Presses and opens of an app that waited while it was passed on (team-apps TA-R201): they go
//! on, and the machine that starts for them is the new owner's.

use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::json;
use vam_core::{CidAllocator, MockVmm};
use vam_spec::app_press::PressedBy;
use vam_spec::v1::AgentSpec;
use vam_storage::StorageProfile;

use super::app_place::{move_out, moved_page, sql};
use super::presses::pressing;
use super::*;
use crate::app_call::{self, CallJob};
use crate::app_open::{self, OpenJob};
use crate::app_owner::{PassOn, PassStep, Watch};
use crate::data_sets::saving::DataSession;
use crate::data_sets::test_node::QUOTA;
use crate::error::OrchestratorError;
use crate::manager::{ManagerCommand, SessionManager};
use crate::page_calls::{Begun, NewCall};
use crate::page_data::turn::{Changes, EndAppSession};
use crate::page_share::{Audience, Level};

/// Ends the app's machine as far as the database knows.
#[derive(Clone)]
struct Ends(Arc<SqliteWorkflowStore>);

impl EndAppSession for Ends {
    async fn end(&self, session: String, _space: String) -> Result<(), OrchestratorError> {
        let conn = self.0.connection.lock().unwrap();
        let sql = "UPDATE sessions SET observed_state = 'TERMINATED' WHERE session_id = ?1";
        conn.execute(sql, [session]).unwrap();
        Ok(())
    }
}

#[tokio::test]
async fn presses_and_opens_that_waited_over_a_change_of_owner_start_the_new_owners_machine() {
    let world = pressing().await;
    let id = world.page(SNACKS).page_id;
    let place = move_out(&world);
    let store = world.chat.node.store.clone();
    let role = crate::users::UserRole::Publisher;
    for who in ["olga", "nia", "tom"] {
        store.create_user_with_role(who, who, role).unwrap();
    }
    // The world's owner is one of VAM's own accounts, which keeps no level: a person's app here.
    let first = moved_page(&world, &id).owner_user_id;
    for table in ["pages", "spaces", "data_sets"] {
        let theirs = "SET owner_user_id = 'olga' WHERE owner_user_id";
        sql(&world, &format!("UPDATE {table} {theirs} = '{first}'"));
    }
    let old = "olga".to_string();
    let to = Audience {
        audience: "users".into(),
        org_level: None,
        people: vec![
            ("nia".to_string(), Some(Level::Use)).into(),
            ("tom".to_string(), Some(Level::Use)).into(),
        ],
    };
    assert!(store.save_page_audience(&old, &id, &to).unwrap());
    // The machine that starts later answers without a save of its own.
    world.set(|m| {
        m.presses = Presses::Says(json!({"ok": true, "state": state()}));
        m.look = Some(json!({"ok": true, "state": state()}));
    });

    let factory: crate::VmmFactory = Arc::new(|_, _| Box::new(MockVmm::new()));
    let (manager, mut commands) =
        SessionManager::new(store.clone(), Arc::new(CidAllocator::default()), factory);
    // All three read the page before the change.
    let before = moved_page(&world, &id);
    let people = [old.as_str(), "nia", "tom"];
    let press = |who: &str| CallJob {
        store: store.clone(),
        manager: manager.clone(),
        page: before.clone(),
        caller: who.into(),
        key: Some(format!("waited-{who}")),
        action: "add".into(),
        input: json!({"title": "tea"}),
        at: None,
        version: None,
    };
    let open = |who: &str| OpenJob {
        store: store.clone(),
        manager: manager.clone(),
        page: before.clone(),
        caller: who.into(),
        at: None,
    };

    let (there, reached) = mpsc::channel();
    let (go, wait) = mpsc::channel::<()>();
    let (there, wait) = (Mutex::new(there), Mutex::new(wait));
    let watch: Watch = Arc::new(move |step| {
        if step == PassStep::Held {
            there.lock().unwrap().send(()).unwrap();
            let _ = wait.lock().unwrap().recv_timeout(Duration::from_secs(30));
        }
        true
    });
    let changes = Changes {
        store: store.clone(),
        layout: world.chat.node.wm.layout().clone(),
        queues: queues(),
        machines: Ends(store.clone()),
    };
    let asked = PassOn {
        page_id: id.clone(),
        by: old.clone(),
        to: "nia".into(),
        admin: false,
    };
    let passing = tokio::spawn(async move { changes.pass_on_watched(asked, watch).await });
    tokio::task::spawn_blocking(move || reached.recv_timeout(Duration::from_secs(30)).unwrap())
        .await
        .unwrap();

    let pressed: Vec<_> = people
        .map(|who| tokio::spawn(app_call::handle(press(who))))
        .into_iter()
        .collect();
    while queues().waiting(&place) < 3 {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let opened: Vec<_> = people
        .map(|who| tokio::spawn(app_open::open(open(who))))
        .into_iter()
        .collect();

    // The stand-in for the node: it lays the place out for the new machine.
    let guest = world.guest.target().vm_id;
    let wm = &world.chat.node.wm;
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
        wm.acquire_lock(&place, &session_id).unwrap();
        let data = DataSession {
            store: &store,
            wm,
            space_id: &place,
            session_id: &session_id,
        };
        data.move_before_start().unwrap();
        let profile = StorageProfile::new("t".into(), QUOTA);
        wm.materialize(&session_id, &place, &profile, None, None, None)
            .unwrap();
        data.put_in(QUOTA).unwrap();
        let socket = vam_core::jail::vsock_uds_path(&vm_id);
        std::fs::create_dir_all(socket.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(vam_core::jail::vsock_uds_path(&guest), &socket).unwrap();
        running(&store, &session_id);
        reply.send(Ok(())).unwrap();
        (session_id, vm_id, socket)
    };
    // The old owner's agent has its press written too, and waits.
    let call = NewCall {
        page_id: &id,
        version: before.current_version,
        space_id: &place,
        user_id: &old,
        action: "add",
        key: Some("waited-agent"),
        input_sha256: "h",
        input_bytes: 2,
        agent_run: Some(&world.chat.run),
    };
    let Ok(Begun::New { call_id }) = store.begin_app_call(&call) else {
        panic!("no new call");
    };
    go.send(()).unwrap();
    let (session, vm_id, socket) = booted.await;
    let passed = passing.await.unwrap().unwrap();
    assert_eq!(passed.owner_user_id, "nia");

    for (who, pressed) in people.iter().zip(pressed) {
        let answer = pressed.await.unwrap();
        assert_eq!(answer.http_status, 200, "{who}: {}", answer.body);
    }
    for (who, opened) in people.iter().zip(opened) {
        let answer = opened.await.unwrap();
        assert_eq!(answer.http_status, 200, "{who}: {}", answer.body);
    }
    let page = moved_page(&world, &id);
    let ctx = app_call::CallContext {
        call_id,
        space_id: place.clone(),
        owner: "nia".into(),
        caller: old.clone(),
        agent: AgentSpec::default(),
        manifest: app_call::pinned_manifest(&store, &page).await.unwrap(),
        action: "add".into(),
        input: [("title".to_string(), json!("tea"))].into_iter().collect(),
        by: PressedBy::Agent {
            name: "Helper".into(),
        },
        started: Instant::now(),
        page,
        at: None,
    };
    let target = app_call::Target {
        session_id: session.clone(),
        vm_id,
        cold_start: false,
    };
    let answer = app_call::forward(&store, &ctx, &target).await;
    assert_eq!(answer.http_status, 200, "{}", answer.body);

    let _ = std::fs::remove_file(socket);
    // What the old owner or their agent typed before the change is not kept after it.
    let gone = |by: &str| (old.clone(), by.to_string(), "gone".to_string(), false);
    let kept = |who: &str| (who.to_string(), "person".into(), "kept".to_string(), true);
    assert_eq!(
        values_of(&store),
        [kept("nia"), gone("agent"), gone("person"), kept("tom")]
    );
    let conn = store.connection.lock().unwrap();
    let owner: String = conn
        .query_row(
            "SELECT owner_user_id FROM sessions WHERE session_id = ?1",
            [&session],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(owner, "nia");
}

/// Who pressed and how, the state of what is kept, and whether values are there.
fn values_of(store: &SqliteWorkflowStore) -> Vec<(String, String, String, bool)> {
    let conn = store.connection.lock().unwrap();
    let sql = "SELECT c.user_id, c.pressed_by, v.state, v.values_json IS NOT NULL
         FROM app_values v JOIN page_app_calls c ON c.call_id = v.call_id
         ORDER BY c.user_id, c.pressed_by";
    let mut stmt = conn.prepare(sql).unwrap();
    let rows = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .unwrap();
    rows.collect::<Result<_, _>>().unwrap()
}

fn running(store: &SqliteWorkflowStore, session: &str) {
    let conn = store.connection.lock().unwrap();
    let set = "UPDATE sessions SET observed_state = 'RUNNING' WHERE session_id = ?1";
    conn.execute(set, [session]).unwrap();
}
