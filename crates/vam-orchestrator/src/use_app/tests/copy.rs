//! Taking a copy of a shared app (team-apps TA-R130 to TA-R134). A stand-in for the run's machine
//! answers `PutNewFolder` on its socket; the scenarios in `e2e/scenarios/` use a real one.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use prost::Message;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixListener;
use vam_spec::v1::{ErrorStatus, PutNewFolderRequest, VsockEnvelope};

use super::shared_apps::{
    crm_actions, fresh, give, hers, is_clear, marked_with, placed, words, yes, MIRA, OMAR,
};
use super::*;
use crate::app_place::LinkedApp;
use crate::choice_use::tests::card as card_of;
use crate::page_share::Level;

const INVALID: i32 = 3;
const EXISTS: i32 = 6;
const UNIMPLEMENTED: i32 = 12;
const UNAVAILABLE: i32 = 14;

/// What the stand-in says to one folder: done, a code, or nothing.
#[derive(Clone, Copy)]
enum Says {
    Done,
    Code(i32),
    Nothing,
}

struct Machine {
    got: Arc<Mutex<Vec<PutNewFolderRequest>>>,
    socket: std::path::PathBuf,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Machine {
    fn drop(&mut self) {
        self.task.abort();
        let _ = std::fs::remove_file(&self.socket);
    }
}

impl Machine {
    fn folders(&self) -> Vec<String> {
        let got = self.got.lock().unwrap();
        got.iter().map(|r| r.folder.clone()).collect()
    }
}

/// The run's machine. It says `says` to the folders in turn, and "done" after that. With `old`
/// it doesn't know the message.
fn machine(w: &World, says: &[Says], old: bool) -> Machine {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let vm = format!(
        "copy-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    );
    sql(w, "UPDATE sessions SET vm_id = ?1", [&vm]);
    let socket = vam_core::jail::vsock_uds_path(&vm);
    let _ = std::fs::remove_file(&socket);
    let listener = UnixListener::bind(&socket).unwrap();
    let got = Arc::new(Mutex::new(Vec::new()));
    let seen = got.clone();
    let mut says: VecDeque<Says> = says.iter().copied().collect();
    let task = tokio::spawn(async move {
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut hello = [0u8; 11];
            stream.read_exact(&mut hello).await.unwrap();
            stream.write_all(b"OK 52\n").await.unwrap();
            // The empty request that asks whether the message is known, then the files.
            while let Ok(frame) = vam_vsock::frame::Frame::read_from(&mut stream).await {
                let env = VsockEnvelope::decode(&*frame.payload).unwrap();
                assert_eq!(env.method, "PutNewFolder");
                let answer = if env.payload.is_empty() {
                    Says::Code(if old { UNIMPLEMENTED } else { INVALID })
                } else {
                    let request = PutNewFolderRequest::decode(&*env.payload).unwrap();
                    seen.lock().unwrap().push(request);
                    says.pop_front().unwrap_or(Says::Done)
                };
                let code = match answer {
                    Says::Done => None,
                    Says::Code(code) => Some(code),
                    Says::Nothing => {
                        let _ = stream.read(&mut [0u8; 1]).await;
                        break;
                    }
                };
                let out = VsockEnvelope {
                    method: "PutNewFolderResponse".into(),
                    correlation_id: env.correlation_id,
                    payload: Vec::new(),
                    error: code.map(|code| ErrorStatus {
                        code,
                        ..Default::default()
                    }),
                    trace_context: None,
                };
                for frame in vam_runtime::app_handler::response_frames(&out) {
                    frame.write_to(&mut stream).await.unwrap();
                }
            }
        }
    });
    Machine { got, socket, task }
}

/// An app made of files of omar's that mira has `level` on. A file of its data is stored with it.
pub(super) fn shared_files(w: &World, title: &str, level: Level) -> String {
    let place = crate::app_place::new_place_id();
    let files = [
        ("page.json", manifest(crm_actions()).to_string()),
        ("app.blocks", "root = Page(\"CRM\", [])".to_string()),
        ("queries.sql", "-- name: all :many\nselect 1;".to_string()),
        ("sample.sql", "insert into t values (1);".to_string()),
        ("data/data.db", "the rows of the app".to_string()),
    ];
    let files = files.map(|(name, text)| (name.to_string(), text.into_bytes()));
    let id = publish_files(w, &place, OMAR, "apps/crm", title, files.to_vec());
    let conn = w.store.connection.lock().unwrap();
    crate::app_place::make_place_in(&conn, &place, OMAR, &id).unwrap();
    drop(conn);
    give(w, OMAR, &id, Some(level));
    id
}

fn copy(app: &str) -> Value {
    json!({ "app": app, "copy": true })
}

fn link(w: &World, folder: &str) -> Option<LinkedApp> {
    w.store.linked_app(&space(w), folder).unwrap()
}

fn links(w: &World) -> i64 {
    count(w, "SELECT COUNT(*) FROM app_copies")
}

#[tokio::test]
async fn a_copy_sends_the_published_files_and_links_the_folder() {
    let w = hers(&[]);
    let crm = shared_files(&w, "Harbour CRM", Level::Change);
    let machine = machine(&w, &[], false);
    fresh(&w);
    let (told, failed) = call(&w, "c0", copy("Harbour CRM")).await;
    assert!(!failed, "{told}");
    for part in [
        "without its data",
        r#""folder":"apps/harbour-crm""#,
        r#""version":1"#,
        r#""files":["app.blocks","queries.sql","sample.sql"]"#,
        "`data` \"sample\"",
        "page_publish",
    ] {
        assert!(told.contains(part), "{part}: {told}");
    }
    let sent = machine.got.lock().unwrap().clone();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].folder, "apps/harbour-crm");
    let names: Vec<&str> = sent[0].files.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["app.blocks", "queries.sql", "sample.sql"]);
    let linked = link(&w, "apps/harbour-crm").unwrap();
    assert!(linked.copy && !linked.being_made, "{linked:?}");
    assert_eq!(linked.link.page_id, crm);
    assert_eq!(linked.link.base_version, 1);
    assert_eq!(words(&w), marked_with(&crm));
    // The folder now names the app.
    let (told, failed) = call(&w, "c1", json!({ "app": "apps/harbour-crm" })).await;
    assert!(!failed && told.contains(&crm), "{told}");
}

#[tokio::test]
async fn each_refusal_before_the_machine() {
    let w = hers(&[]);
    let crm = shared_files(&w, "CRM", Level::Use);
    let secret = placed(&w, OMAR, "apps/secret", "Secret", &manifest(crm_actions()));
    let m = manifest(crm_actions());
    publish_in(&w, &space(&w), MIRA, "apps/here", "Here", &m);
    let old = placed(&w, MIRA, "apps/old", "Old", &m);
    let machine = machine(&w, &[], false);
    let mut n = 0;
    let mut told_on = |args: Value| {
        n += 1;
        (format!("c{n}"), args)
    };
    let refusals = [
        (copy(&crm), "level_too_low: "),
        (copy("apps/here"), "app_bad_request: only a shared app"),
        (copy(&secret), "app_not_found: "),
        (copy("Nothing"), "app_not_found: "),
        (json!({ "copy": true }), "app_bad_request: `copy` needs"),
        (
            json!({ "app": crm, "copy": "yes" }),
            "app_bad_request: `copy` must",
        ),
        (
            json!({ "app": crm, "copy": true, "button": "add" }),
            "app_bad_request: `copy` goes",
        ),
        (
            json!({ "app": crm, "copy": true, "values": {} }),
            "app_bad_request: `copy` goes",
        ),
        (
            json!({ "app": crm, "copy": true, "query": "SELECT 1" }),
            "app_bad_request: `copy` goes",
        ),
        // Not made of files.
        (copy(&old), "app_bad_request: only an app made of files"),
    ];
    for (args, says) in refusals {
        let (id, args) = told_on(args);
        let (told, failed) = call(&w, &id, args.clone()).await;
        assert!(failed && told.starts_with(says), "{args}: {told}");
        assert!(told.contains("; nothing was copied"), "{args}: {told}");
    }
    give(&w, OMAR, &crm, Some(Level::Look));
    let (told, _) = call(&w, "look", copy(&crm)).await;
    assert!(told.starts_with("level_too_low: "), "{told}");
    assert!(machine.folders().is_empty());
    assert_eq!((links(&w), rows(&w)), (0, 0));
}

#[tokio::test]
async fn what_the_machine_says_decides_the_link() {
    for (says, old, expected, kept) in [
        (
            vec![],
            true,
            "not_supported: this node needs the new image; nothing was copied",
            false,
        ),
        (
            vec![Says::Code(UNAVAILABLE)],
            false,
            "copy_failed: nothing was copied",
            false,
        ),
        (
            vec![Says::Code(INVALID)],
            false,
            "copy_failed: nothing was copied",
            false,
        ),
        (
            vec![Says::Nothing],
            false,
            "copy_failed: the folder may be there; take a new copy",
            true,
        ),
    ] {
        let w = hers(&[]);
        let crm = shared_files(&w, "CRM", Level::Change);
        let _machine = machine(&w, &says, old);
        let (told, failed) = call(&w, "c0", copy(&crm)).await;
        assert!(failed, "{told}");
        assert_eq!(told, expected);
        let linked = link(&w, "apps/crm");
        assert_eq!(linked.is_some(), kept, "{told}");
        assert!(linked.is_none_or(|l| l.being_made && l.copy));
    }
    // No machine is listening, so nothing was sent.
    let w = hers(&[]);
    let crm = shared_files(&w, "CRM", Level::Change);
    sql(&w, "UPDATE sessions SET vm_id = 'copy-nobody'", []);
    let (told, _) = call(&w, "c0", copy(&crm)).await;
    assert_eq!(told, "copy_failed: nothing was copied");
    assert_eq!(links(&w), 0);
}

/// VAM stops while the machine has the files: the link stays "being made".
#[tokio::test]
async fn a_call_that_is_cut_short_leaves_the_folder_refused() {
    let w = hers(&[]);
    let crm = shared_files(&w, "CRM", Level::Change);
    let machine = machine(&w, &[Says::Nothing], false);
    assert_allowed(&intent(&w, "c0", copy(&crm)));
    let cut = tokio::time::timeout(Duration::from_millis(500), execute(&w, "c0", copy(&crm)));
    assert!(cut.await.is_err());
    assert_eq!(machine.folders(), ["apps/crm"]);
    assert!(link(&w, "apps/crm").unwrap().being_made);
    // The next copy takes another folder.
    let (told, failed) = call(&w, "c1", copy(&crm)).await;
    assert!(!failed && told.contains("apps/crm-2"), "{told}");
}

#[tokio::test]
async fn a_copy_never_takes_a_name_that_is_in_use() {
    let w = hers(&[]);
    let crm = shared_files(&w, "CRM", Level::Change);
    // A page of the workspace has the first name, and the machine the next two.
    let m = manifest(crm_actions());
    publish_in(&w, &space(&w), MIRA, "apps/crm", "Mine", &m);
    let first = machine(&w, &[Says::Code(EXISTS), Says::Code(EXISTS)], false);
    let (told, failed) = call(&w, "c0", copy(&crm)).await;
    assert!(!failed, "{told}");
    assert_eq!(first.folders(), ["apps/crm-2", "apps/crm-3", "apps/crm-4"]);
    assert_eq!(links(&w), 1);
    drop(first);
    // A link keeps its name, although the folder may be gone.
    let second = machine(&w, &[], false);
    let (_, failed) = call(&w, "c1", copy(&crm)).await;
    assert!(!failed);
    assert_eq!(second.folders(), ["apps/crm-2"]);
    drop(second);
    // The number is taken five times and no more.
    let full = machine(&w, &[Says::Code(EXISTS); 8], false);
    let (told, _) = call(&w, "c2", copy(&crm)).await;
    assert_eq!(told, "copy_failed: nothing was copied");
    assert_eq!(full.folders().len(), 6);
    assert_eq!(links(&w), 2);
}

#[tokio::test]
async fn what_changed_since_the_check_stops_the_copy() {
    let w = hers(&[]);
    let crm = shared_files(&w, "CRM", Level::Change);
    let machine = machine(&w, &[], false);
    assert_allowed(&intent(&w, "c0", copy(&crm)));
    give(&w, OMAR, &crm, Some(Level::Use));
    let (told, _) = execute(&w, "c0", copy(&crm)).await;
    assert!(told.starts_with("level_too_low: "), "{told}");
    assert!(told.ends_with("; nothing was copied"), "{told}");

    give(&w, OMAR, &crm, Some(Level::Change));
    assert_allowed(&intent(&w, "c1", copy(&crm)));
    sql(&w, "UPDATE sessions SET observed_state = 'TERMINATED'", []);
    let (told, _) = execute(&w, "c1", copy(&crm)).await;
    assert!(told.starts_with("run_ended: "), "{told}");
    assert!(machine.folders().is_empty());
    assert_eq!(links(&w), 0);
}

#[tokio::test]
async fn an_ask_rule_shows_a_card_and_its_yes_copies() {
    let w = hers(&[("builtin:use_app", Ask)]);
    let crm = shared_files(&w, "CRM", Level::Change);
    let machine = machine(&w, &[], false);
    let request = card_of(&w, &intent(&w, "c0", copy(&crm)));
    let card = message(&w, &request);
    assert!(
        card.starts_with("Copy the files of the app \"CRM\" (shared by omar)"),
        "{card}"
    );
    assert!(is_clear(&w));
    yes(&w, &request);
    assert_allowed(&intent(&w, "c0", copy(&crm)));
    let (told, failed) = execute(&w, "c0", copy(&crm)).await;
    assert!(!failed, "{told}");
    assert_eq!(machine.folders(), ["apps/crm"]);
}

#[test]
fn try_app_takes_no_copy_of_the_data_for_a_linked_folder() {
    let w = hers(&[]);
    let crm = shared_files(&w, "CRM", Level::Change);
    let refusal =
        |args: Value| crate::app_copy::try_app_refusal(&w.store, SESSION, Some(&to_args(&args)));
    let at = |path: &str, data: Value| refusal(json!({ "path": path, "data": data }));
    assert_eq!(at("apps/crm/app.blocks", json!("copy")), None);
    let linked = crate::app_place::Link {
        space_id: space(&w),
        path: "apps/crm".into(),
        page_id: crm,
        base_version: 1,
        made_at: 1,
    };
    assert!(w.store.begin_copy(&linked).unwrap());
    for path in [
        "apps/crm/app.blocks",
        "./apps/crm/page.json",
        "/workspace/apps//crm/./app.blocks",
    ] {
        for data in [json!("copy"), Value::Null] {
            let told = at(path, data).unwrap_or_else(|| panic!("{path}"));
            assert!(told.starts_with("this app's data is in its own place"));
        }
        for data in ["sample", "empty"] {
            assert_eq!(at(path, json!(data)), None, "{path}");
        }
    }
    assert!(refusal(json!({ "path": "apps/crm/app.blocks" })).is_some());
    assert_eq!(at("apps/other/app.blocks", Value::Null), None);
}
