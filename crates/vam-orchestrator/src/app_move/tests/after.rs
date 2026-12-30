//! What goes on around a move and after it: the old workspace (team-apps TA-R17), and what was
//! already on its way when the app left: an upload, a change of the audience, a confirmed outside
//! action (TA-R8).

use serde_json::json;

use super::*;
use crate::api::workspace_files::put_file;
use crate::manager::SessionManager;
use crate::outside_action_confirm::{ActionHost, LiveHost};
use crate::page_calls::OutsideRow;

/// Whether the old workspace takes an upload to this path.
fn takes(rig: &Rig, path: &str) -> bool {
    put_file(&rig.node.store, &rig.node.layout, SPACE, path, b"upload").is_ok()
}

#[tokio::test]
async fn an_upload_comes_before_during_or_after_the_move() {
    let rig = Rig::new();
    // Before: nothing goes into the app's data.
    assert!(!takes(&rig, "workspace/apps/bills/data/a"));
    assert!(takes(&rig, "workspace/notes.md"));
    let (watch, reached, go) = held_at(MoveStep::Listed);
    let share = rig.share_watched(rig.row(), watch);
    let during = async {
        arrives(reached).await;
        assert!(!takes(&rig, "workspace/apps/bills/data/a"));
        assert!(takes(&rig, "workspace/during.md"));
        go.send(()).unwrap();
    };
    let (shared, ()) = tokio::join!(share, during);
    assert_eq!(shared, Ok(()));
    rig.moved();
    rig.whole();
    // After: an ordinary file of the old workspace, which never reaches the app.
    assert!(takes(&rig, "workspace/apps/bills/data/a"));
    assert_eq!(rig.node.newest(&rig.page), a(b"two"));
    rig.node.start("s-after", Some(RUN));
    for path in ["apps/bills/data/a", "notes.md", "during.md"] {
        let read = rig.node.read("s-after", path);
        assert_eq!(read.as_deref(), Some(b"upload".as_slice()), "{path}");
    }
}

/// TA-R17: the old workspace gets the app's files without its data, and what an agent writes
/// under the old folder is an ordinary file.
#[tokio::test]
async fn a_run_in_the_old_workspace_has_no_data_and_cannot_change_the_apps() {
    let rig = Rig::new();
    assert_eq!(rig.share().await, Ok(()));
    rig.node.start("s-after", Some(RUN));
    assert_eq!(rig.node.read("s-after", "apps/bills/data/a"), None);
    rig.node.write("s-after", "apps/bills/data/app.db", b"mine");
    rig.node.turn("s-after", RUN, 1);
    rig.node.end("s-after", Disposition::Live);
    assert_eq!(rig.node.newest(&rig.page), a(b"two"));
    rig.whole();
    // It stays with the workspace.
    rig.node.start("s-next", Some(RUN));
    let kept = rig.node.read("s-next", "apps/bills/data/app.db");
    assert_eq!(kept.as_deref(), Some(b"mine".as_slice()));
}

/// A finished mark of an app that was in the folder before counts while the register names the
/// folder. After the move it must not wake and cut what is written there (TA-R17).
#[tokio::test]
async fn an_old_mark_of_the_folder_does_not_wake_after_the_move() {
    let rig = Rig::new();
    let mark = |page: &str, at: &str| {
        rig.sql(&format!(
            "INSERT INTO data_removals (space_id, page_id, owner_user_id, folder, older_folders,
                 kind, state, who, as_admin, created_at, facts)
             VALUES ('{SPACE}', '{page}', 'alice', 'apps/bills/data', '[]', 'app', 'done',
                 'alice', 0, {at}, '{{}}')"
        ));
    };
    mark("pg_before", "1000");
    assert!(rig.node.store.marked_folders(SPACE).unwrap().is_empty());
    assert_eq!(rig.share().await, Ok(()));
    assert!(rig.node.store.marked_folders(SPACE).unwrap().is_empty());
    // One made after the move counts as any other.
    mark("pg_later", "(strftime('%s','now') + 60) * 1000");
    let marked = rig.node.store.marked_folders(SPACE).unwrap();
    assert_eq!(marked, ["apps/bills/data"]);
}

/// TA-R8: a stop of sharing that comes while the app moves must not be overwritten by the move.
#[tokio::test]
async fn a_stop_of_sharing_sent_during_the_move_takes_effect_after_it() {
    let rig = Rig::new();
    let (watch, reached, go) = held_at(MoveStep::Listed);
    let share = rig.share_watched(rig.row(), watch);
    let path = format!("/v1/pages/{}/audience", rig.page);
    let stop = async {
        arrives(reached).await;
        let put = call(&rig, "PUT", &path, r#"{"audience":"owner"}"#);
        tokio::pin!(put);
        let early = tokio::time::timeout(Duration::from_millis(300), &mut put).await;
        assert!(early.is_err(), "it answered during the move: {early:?}");
        go.send(()).unwrap();
        put.await
    };
    let (shared, (status, body)) = tokio::join!(share, stop);
    assert_eq!(shared, Ok(()));
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["audience"], "owner", "{body}");
    rig.moved();
    assert_eq!(rig.row().audience, "owner");
}

/// Three changes sent during one move: the last one sent is the one that holds.
#[tokio::test]
async fn the_changes_of_one_audience_take_effect_in_the_order_they_came() {
    let rig = Rig::new();
    let (watch, reached, go) = held_at(MoveStep::Listed);
    let share = rig.share_watched(rig.row(), watch);
    let others = async {
        arrives(reached).await;
        let mut sent = Vec::new();
        for audience in ["org", "owner", "org", "owner"] {
            let (changes, page) = (rig.changes.clone(), rig.row());
            sent.push(tokio::spawn(async move {
                changes
                    .share(
                        page,
                        crate::page_share::Audience::without_levels(audience, &[]),
                    )
                    .await
            }));
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        go.send(()).unwrap();
        for one in sent {
            assert_eq!(one.await.unwrap(), Ok(()));
        }
    };
    let (shared, ()) = tokio::join!(share, others);
    assert_eq!(shared, Ok(()));
    rig.moved();
    assert_eq!(rig.row().audience, "owner");
}

/// TA-R8: an action that its owner confirmed, and that waited for the workspace while the app
/// moved out, sends nothing.
#[tokio::test]
async fn a_confirmed_outside_action_that_waited_across_the_move_is_refused() {
    const AGENT: &str = "urn:vam:agent:local.vam.dev/acme/assistant";
    let rig = Rig::new();
    rig.sql(&format!("UPDATE spaces SET agent_urn = '{AGENT}'"));
    let spec = vam_spec::v1::AgentSpec {
        resource_id: Some(vam_spec::v1::ResourceId { urn: AGENT.into() }),
        display_name: "Assistant".into(),
        role: "assistant".into(),
        instruction_source: Some(
            vam_spec::v1::agent_spec::InstructionSource::SystemInstructions("x".into()),
        ),
        ..Default::default()
    };
    let store = rig.node.store.clone();
    store.put_agent_with_owner(&spec, "alice").unwrap();
    let (manager, mut commands) = SessionManager::new(
        store.clone(),
        Arc::new(vam_core::CidAllocator::default()),
        Arc::new(|_, _| Box::new(vam_core::MockVmm::new())),
    );
    let host = LiveHost {
        store: store.clone(),
        manager,
        vault: Arc::new(crate::secrets::SecretsVault::new(store.clone(), [1; 32])),
    };
    // The line that a confirmed action waits in is the node's.
    let changes = Changes {
        store,
        layout: rig.node.layout.clone(),
        queues: crate::app_queue::queues(),
        machines: rig.changes.machines.clone(),
    };
    let row = OutsideRow {
        call_id: "call-1".into(),
        confirm_id: "confirm-1".into(),
        page_id: rig.page.clone(),
        version: 1,
        space_id: SPACE.into(),
        user_id: "alice".into(),
        action: "send".into(),
        status: "confirmed".into(),
        expires_at: i64::MAX,
        tool: "mail".into(),
        connection_id: None,
        broker_id: None,
        args_sha256: String::new(),
        session_id: None,
    };
    let (watch, reached, go) = held_at(MoveStep::Listed);
    let users = vec!["bob".to_string()];
    let share = changes.share_watched(
        rig.row(),
        crate::page_share::Audience::without_levels("users", &users),
        watch,
    );
    let args = json!({});
    let action = async {
        arrives(reached).await;
        let prepared = host.prepare(&row, &args, None);
        tokio::pin!(prepared);
        let early = tokio::time::timeout(Duration::from_millis(300), &mut prepared).await;
        assert!(early.is_err(), "it did not wait for the move");
        go.send(()).unwrap();
        prepared.await.map(|_| ())
    };
    let (shared, prepared) = tokio::join!(share, action);
    assert_eq!(shared, Ok(()));
    assert_eq!(prepared, Err("page_gone".to_string()));
    assert!(commands.try_recv().is_err(), "a machine was asked for");
}
