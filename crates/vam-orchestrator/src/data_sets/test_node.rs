//! A node for tests: published apps, a database, and sessions on the process backend that start,
//! save and end the way the manager and the finalizer do it.

use std::path::PathBuf;
use std::sync::Arc;

use vam_spec::v1::CommitTurnResponse;
use vam_storage::app_data_state::{HeldData, HeldSet, LastSave};
use vam_storage::{Drive9Backend, StorageProfile, WorkspaceManager};

use super::saving::{DataSession, Why};
use super::tests::{Files, Lab, Root, SPACE};
use crate::app_data::{CheckpointOutcome, Permit};
use crate::session_end::{plan_end, settle_with_plan, Disposition, PreparedSummary, SettleOutcome};
use crate::turn_commit::{TurnCommitRequest, TurnCommitter};

pub(crate) const QUOTA: u64 = 64 << 20;

pub(crate) struct Node {
    pub lab: Lab,
    pub wm: Arc<WorkspaceManager>,
}

impl std::ops::Deref for Node {
    type Target = Lab;
    fn deref(&self) -> &Lab {
        &self.lab
    }
}

impl Node {
    pub fn new() -> Self {
        Self::of(Lab::new())
    }

    /// The node in a folder that is there already, as a started vamd finds it.
    pub fn open(root: &std::path::Path) -> Self {
        Self::of(Lab::open(Root::At(root.to_path_buf())))
    }

    /// The node in this folder.
    pub fn of_root(root: Root) -> Self {
        Self::of(Lab::open(root))
    }

    fn of(lab: Lab) -> Self {
        let root = lab.root.path().join("drive9");
        let wm = vam_storage::open_workspace_manager_with(&root, Drive9Backend::Directory).unwrap();
        super::starting::bind(&lab.store, &wm);
        Self {
            lab,
            wm: Arc::new(wm),
        }
    }

    /// Rows of a running session, with a run or as an app's session.
    pub fn add_session(&self, session: &str, run: Option<&str>) {
        let origin = if run.is_some() { "run" } else { "app" };
        let conn = self.store.connection.lock().unwrap();
        conn.execute(
            "INSERT INTO sessions (session_id, desired_state, observed_state, vm_id, workspace_id,
                storage_profile_id, created_at, updated_at, origin)
             VALUES (?1, 'RUNNING', 'RUNNING', 'vm-' || ?1, ?2, 'profile', 0, 0, ?3)",
            [session, SPACE, origin],
        )
        .unwrap();
        drop(conn);
        if let Some(run) = run {
            self.add_run(session, run);
        }
    }

    pub fn add_run(&self, session: &str, run: &str) {
        let spec = r#"{"inputs":{"prompt":"go"}}"#;
        let (agent, user) = ("urn:vam:agent:test", "User::\"alice\"");
        self.store
            .persist_run_spec(run, spec, Some(session), agent, None, user)
            .unwrap();
    }

    pub fn data_session<'a>(&'a self, session: &'a str) -> DataSession<'a> {
        DataSession {
            store: &self.lab.store,
            wm: &self.wm,
            space_id: SPACE,
            session_id: session,
        }
    }

    /// Starts a session as `handle_create_session` does.
    pub fn start(&self, session: &str, run: Option<&str>) {
        self.add_session(session, run);
        self.lay_out(session);
    }

    pub fn lay_out(&self, session: &str) {
        self.wm.acquire_lock(SPACE, session).unwrap();
        let data = self.data_session(session);
        data.move_before_start().unwrap();
        let profile = StorageProfile::new("t".into(), QUOTA);
        self.wm
            .materialize(session, SPACE, &profile, None, None, None)
            .unwrap();
        data.put_in(QUOTA).unwrap();
    }

    /// The session's files, as the machine sees them under `/workspace`.
    pub fn tree(&self, session: &str) -> PathBuf {
        let dir = self.wm.layout().session_dir(session);
        dir.join("materialized/workspace")
    }

    pub fn write(&self, session: &str, path: &str, bytes: &[u8]) {
        let path = self.tree(session).join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    pub fn read(&self, session: &str, path: &str) -> Option<Vec<u8>> {
        std::fs::read(self.tree(session).join(path)).ok()
    }

    pub fn held(&self, session: &str) -> HeldData {
        self.data_session(session).held().unwrap()
    }

    pub fn held_set(&self, session: &str, page: &str) -> HeldSet {
        self.held(session).get(page).unwrap().clone()
    }

    /// The save a machine asks for when a handler of `page` has run.
    pub async fn press(
        &self,
        session: &str,
        run: Option<&str>,
        page: &str,
        call: &str,
    ) -> CommitTurnResponse {
        self.mark_press(session, page, call);
        self.save_after_press(session, run).await
    }

    pub fn mark_press(&self, session: &str, page: &str, call: &str) {
        let permit = Permit {
            page_id: page.to_string(),
            why: Why {
                cause: vam_storage::Cause::Press,
                who: "alice".to_string(),
                press: Some(call.to_string()),
            },
        };
        self.store.app_data.allow_save(session, permit);
    }

    pub fn committer(&self) -> Arc<dyn TurnCommitter> {
        crate::turn_commit::committer_for(&self.wm, &self.lab.store)
    }

    pub async fn save_after_press(&self, session: &str, run: Option<&str>) -> CommitTurnResponse {
        let committer = self.committer();
        crate::app_data::handle_app_data_commit(&self.lab.store, &committer, session, run).await
    }

    pub fn outcome(&self, session: &str) -> Option<CheckpointOutcome> {
        self.store.app_data.outcome(session)
    }

    /// Turn commit `round` of a run whose boundary did not come yet.
    pub fn turn_pending(&self, session: &str, run: &str, round: u32) {
        let digest = |n: u32| format!("{n:02x}").repeat(32);
        let request = TurnCommitRequest {
            workspace_id: SPACE.to_string(),
            session_id: session.to_string(),
            run_id: run.to_string(),
            round,
            messages_digest: digest(170),
            wrote_files: true,
        };
        let handle = self.committer().snapshot(&request).unwrap();
        self.store
            .record_turn_commit_pending(run, session, round, 3, &digest(170), &digest(round))
            .unwrap();
        self.store
            .set_turn_commit_manifest(run, round, &handle.0)
            .unwrap();
    }

    /// Turn commit `round` of a run, complete.
    pub fn turn(&self, session: &str, run: &str, round: u32) {
        self.turn_pending(session, run, round);
        let digest = |n: u32| format!("{n:02x}").repeat(32);
        self.store
            .match_turn_commit_tail(run, &digest(round), 4, &digest(204))
            .unwrap();
    }

    /// The files of a list under `workspace/`, without `PLAN.md`, which every start makes.
    pub fn manifest(&self, hash: &str) -> Vec<String> {
        let mut paths = self.lab.manifest(hash);
        paths.retain(|p| p != "PLAN.md" && !p.starts_with(".vam/"));
        paths
    }

    /// [`Node::manifest`] of HEAD.
    pub fn head(&self) -> Vec<String> {
        self.manifest(&self.head_hash().unwrap())
    }

    /// The bytes of a file in HEAD, by its path under `workspace/`.
    pub fn saved_file(&self, path: &str) -> Vec<u8> {
        let path = format!("workspace/{path}");
        vam_storage::read_workspace_file_from_head(&self.layout, SPACE, &path, u64::MAX).unwrap()
    }

    /// The end of a session as its run's finalizer or the idle sweep makes it.
    pub fn end(&self, session: &str, how: Disposition) -> (PreparedSummary, SettleOutcome) {
        let (store, wm) = (&self.lab.store, &self.wm);
        let (plan, summary) = plan_end(store, wm, session, SPACE, how, true).unwrap();
        let done = settle_with_plan(store, wm, session, SPACE, how, Some(plan), false);
        self.close(session);
        (summary, done)
    }

    pub fn close(&self, session: &str) {
        let conn = self.store.connection.lock().unwrap();
        conn.execute(
            "UPDATE sessions SET observed_state = 'TERMINATED' WHERE session_id = ?1",
            [session],
        )
        .unwrap();
    }

    /// The payloads of a run's events of one type.
    pub fn events(&self, run: &str, kind: &str) -> Vec<serde_json::Value> {
        let events = self.store.read_outbox_for_run(run, 0).unwrap();
        let events = events.iter().filter(|e| e.event_type == kind);
        events
            .map(|e| serde_json::from_str(&e.payload).unwrap())
            .collect()
    }

    /// An app `bills` with this data in version 1, moved out of a HEAD.
    pub fn with_bills(data: &[(&str, &[u8])]) -> (Self, String) {
        let node = Self::new();
        let page = node.publish("bills", Some("data"));
        let page_json = super::tests::page_json(Some("data")).into_bytes();
        let mut head: Files = Files::new();
        head.insert("apps/bills/page.json".into(), (page_json, 0o100_644));
        head.insert("notes.md".into(), (b"notes".to_vec(), 0o100_644));
        for (path, bytes) in data {
            let path = format!("apps/bills/data/{path}");
            head.insert(path, (bytes.to_vec(), 0o100_644));
        }
        node.set_head(&head);
        node.move_all();
        (node, page)
    }

    /// Puts the app in its own place, as a share does: only there does a level count.
    pub fn to_own_place(&self, page: &str) {
        let conn = self.store.connection.lock().unwrap();
        let (owner, from): (String, String) = conn
            .query_row(
                "SELECT owner_user_id, space_id FROM pages WHERE page_id = ?1",
                [page],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        // The published files go along, as in a move.
        copy_files(
            &self.layout.workspace_dir(&from),
            &self.layout.workspace_dir("sp_own_place"),
        );
        crate::app_place::make_place_in(&conn, "sp_own_place", &owner, page).unwrap();
        conn.execute(
            "UPDATE pages SET space_id = 'sp_own_place' WHERE page_id = ?1",
            [page],
        )
        .unwrap();
    }

    /// Damages an app's history so that it can't be read.
    pub fn damage(&self, page: &str) {
        std::fs::write(self.history_path(page), b"not a history").unwrap();
    }

    /// The names and bytes of the newest version.
    pub fn newest(&self, page: &str) -> Vec<(String, Vec<u8>)> {
        let data = self.data(page).into_iter();
        data.map(|(path, (bytes, _))| (path, bytes)).collect()
    }

    pub fn at(run: &str, round: u32) -> LastSave {
        LastSave {
            run: run.to_string(),
            round,
        }
    }
}

fn copy_files(from: &std::path::Path, to: &std::path::Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).into_iter().flatten() {
        let entry = entry.unwrap();
        let to = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_files(&entry.path(), &to);
        } else {
            std::fs::copy(entry.path(), to).unwrap();
        }
    }
}
