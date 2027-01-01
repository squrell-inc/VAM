//! A stand-in for a guest that is asked for the core, and the tests of the asking.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use prost::Message;
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixListener;
use vam_spec::app_core::{code, CoreError, Fault, Place};
use vam_spec::app_files::{Question, Sql};
use vam_spec::v1::{ErrorStatus, VsockEnvelope};
use vam_vsock::frame::{Frame, FrameType};

use super::*;

/// What a stand-in does with a request.
pub(crate) enum Reply {
    /// Exit 0 with this output.
    Says(Value),
    Response(RunAppHandlerResponse),
    /// An error envelope with this code.
    Code(i32),
    /// Closes the connection.
    Close,
    /// Does this first: what a machine does while it is asked.
    After(Pin<Box<dyn Future<Output = Reply> + Send>>),
}

/// One request that a stand-in was sent.
#[derive(Clone)]
pub(crate) struct Seen {
    pub request: RunAppHandlerRequest,
    pub core: CoreRequest,
    pub in_pieces: bool,
}

pub(crate) struct Guest {
    pub vm: String,
    seen: Arc<Mutex<Vec<Seen>>>,
    socket: PathBuf,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Guest {
    fn drop(&mut self) {
        self.task.abort();
        let _ = std::fs::remove_file(&self.socket);
    }
}

impl Guest {
    pub fn seen(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }

    /// Takes the machine's socket away: the next dial reaches nobody.
    pub fn unplug(&self) {
        std::fs::remove_file(&self.socket).unwrap();
    }

    pub fn target(&self) -> Target {
        Target {
            session_id: "sess-core".into(),
            vm_id: self.vm.clone(),
            cold_start: false,
        }
    }
}

/// A guest that reads long requests and does `reply` with each request. With `old`, it closes
/// the connection on a request in pieces, as a runtime from before them does.
fn listen(old: bool, reply: impl Fn(&CoreRequest) -> Reply + Send + 'static) -> Guest {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let vm = format!(
        "core-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    );
    listen_at(vm, old, reply)
}

/// [`guest`] for the machine `vm`.
pub(crate) fn guest_at(vm: &str, reply: impl Fn(&CoreRequest) -> Reply + Send + 'static) -> Guest {
    listen_at(vm.to_string(), false, reply)
}

fn listen_at(
    vm: String,
    old: bool,
    reply: impl Fn(&CoreRequest) -> Reply + Send + 'static,
) -> Guest {
    let socket = vam_core::jail::vsock_uds_path(&vm);
    let _ = std::fs::create_dir_all(socket.parent().unwrap());
    let _ = std::fs::remove_file(&socket);
    let listener = UnixListener::bind(&socket).unwrap();
    let seen: Arc<Mutex<Vec<Seen>>> = Arc::default();
    let kept = seen.clone();
    let task = tokio::spawn(async move {
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut hello = [0u8; 11];
            stream.read_exact(&mut hello).await.unwrap();
            stream.write_all(b"OK 52\n").await.unwrap();
            let first = Frame::read_from(&mut stream).await.unwrap();
            let in_pieces = first.frame_type != FrameType::ControlGrpc;
            if old && in_pieces {
                continue;
            }
            let env = vam_runtime::app_handler::read_request(&mut stream, first)
                .await
                .unwrap();
            assert_eq!(env.method, "RunAppHandler");
            let request = RunAppHandlerRequest::decode(&*env.payload).unwrap();
            let core: CoreRequest = serde_json::from_slice(&request.stdin).unwrap();
            let answer = reply(&core);
            kept.lock().unwrap().push(Seen {
                request,
                core,
                in_pieces,
            });
            let mut answer = answer;
            while let Reply::After(first) = answer {
                answer = first.await;
            }
            let (response, error) = match answer {
                Reply::Says(output) => (
                    RunAppHandlerResponse {
                        stdout: output.to_string().into_bytes(),
                        ..Default::default()
                    },
                    None,
                ),
                Reply::Response(response) => (response, None),
                Reply::Code(code) => (
                    RunAppHandlerResponse::default(),
                    Some(ErrorStatus {
                        code,
                        ..Default::default()
                    }),
                ),
                Reply::Close => continue,
                Reply::After(_) => unreachable!("done above"),
            };
            let out = VsockEnvelope {
                method: "RunAppHandlerResponse".into(),
                correlation_id: env.correlation_id,
                payload: response.encode_to_vec(),
                error,
                trace_context: None,
            };
            for frame in vam_runtime::app_handler::response_frames(&out) {
                frame.write_to(&mut stream).await.unwrap();
            }
        }
    });
    Guest {
        vm,
        seen,
        socket,
        task,
    }
}

pub(crate) fn guest(reply: impl Fn(&CoreRequest) -> Reply + Send + 'static) -> Guest {
    listen(false, reply)
}

/// A guest with a runtime from before the core: it does not know the command and reads no
/// request in pieces.
pub(crate) fn old_guest() -> Guest {
    listen(true, |_| Reply::Code(13))
}

/// A guest that answers each check with `columns`, by question.
pub(crate) fn guest_with_columns(columns: Value) -> Guest {
    guest(move |_| Reply::Says(json!({"ok": true, "core": {"columns": columns.clone()}})))
}

fn files(bytes: usize) -> Files {
    Files::from([("app.blocks".to_string(), "x".repeat(bytes))])
}

fn page() -> &'static str {
    "apps/todo/app.blocks"
}

#[tokio::test]
async fn each_request_is_filled_in_after_one_short_check() {
    let machine = guest(|_| Reply::Says(json!({"ok": true})));
    let target = machine.target();
    for ask_for in [
        CoreAsk::Check { old: None },
        CoreAsk::Look {
            data_folder: String::new(),
            at: None,
        },
        CoreAsk::Prepare {
            data_folder: String::new(),
            at: None,
        },
    ] {
        ask(&target, page(), files(10), ask_for, false)
            .await
            .unwrap();
    }

    let root = guest_workspace_root(&target.session_id);
    let folder = root.join("apps/todo");
    let data = folder.join("data").to_string_lossy().into_owned();
    let seen = machine.seen();
    assert_eq!(seen.len(), 4, "one short check for the machine");

    let short = &seen[0];
    assert_eq!(short.request.cwd, root.to_string_lossy());
    assert!(short.core.files.is_empty());
    assert_eq!(short.core.ask, CoreAsk::Check { old: None });

    let kinds = [
        (&seen[1], CoreAsk::Check { old: None }, true, "", 10_000),
        (
            &seen[2],
            CoreAsk::Look {
                data_folder: data.clone(),
                at: None,
            },
            true,
            "",
            5_000,
        ),
        (
            &seen[3],
            CoreAsk::Prepare {
                data_folder: data.clone(),
                at: None,
            },
            false,
            "data/screen.json",
            10_000,
        ),
    ];
    for (seen, ask, only_look, picture, limit_ms) in kinds {
        assert_eq!(seen.request.argv, ["vam:app"]);
        assert_eq!(seen.request.cwd, folder.to_string_lossy());
        assert_eq!(seen.core.ask, ask);
        assert_eq!(seen.core.files, files(10));
        assert_eq!(seen.core.limit_ms, limit_ms);
        assert_eq!(
            seen.request.timeout.as_ref().unwrap().seconds as u64,
            limit_ms / 1000
        );
        assert_eq!(seen.request.only_look, only_look);
        assert_eq!(seen.request.snapshot_path, picture);
    }
}

/// FA-R156.
#[test]
fn vamd_waits_after_the_guest_10_s_and_2_s_for_the_look_of_an_open() {
    let look = CoreAsk::Look {
        data_folder: String::new(),
        at: None,
    };
    let prepare = CoreAsk::Prepare {
        data_folder: String::new(),
        at: None,
    };
    let waits = [
        (look.clone(), OPEN_LOOK_GRACE, 8),
        // The look of a publish, and a prepare: 10 are for saving.
        (look, GUEST_GRACE, 16),
        (prepare, GUEST_GRACE, 21),
    ];
    for (asked, grace, secs) in waits {
        let (_, wait) = request(Path::new("/w"), files(1), asked, false, grace).unwrap();
        assert_eq!(wait, Duration::from_secs(secs));
    }
}

/// FA-R156.
#[tokio::test]
async fn a_guest_that_never_answers_the_look_of_an_open_is_given_up_after_8_s() {
    let machine = guest(|core| match core.ask {
        CoreAsk::Look { .. } => Reply::After(Box::pin(std::future::pending())),
        _ => Reply::Says(json!({"ok": true})),
    });
    let target = machine.target();
    greet(&target).await.unwrap();
    tokio::time::pause();
    let started = tokio::time::Instant::now();
    let look = CoreAsk::Look {
        data_folder: String::new(),
        at: None,
    };
    let got = ask_within(&target, page(), files(10), look, false, OPEN_LOOK_GRACE).await;
    assert!(matches!(got, Err(NoAnswer::Hung(_))), "{got:?}");
    assert_eq!(started.elapsed().as_secs(), 8);
}

#[tokio::test]
async fn a_long_request_reaches_a_new_guest_in_pieces() {
    let machine = guest(|_| Reply::Says(json!({"ok": true})));
    ask(
        &machine.target(),
        page(),
        files(100 * 1024),
        CoreAsk::Check { old: None },
        false,
    )
    .await
    .unwrap();
    let pieces: Vec<bool> = machine.seen().iter().map(|s| s.in_pieces).collect();
    assert_eq!(pieces, [false, true]);
}

#[tokio::test]
async fn a_long_request_to_an_old_guest_sends_the_short_check_first_and_nothing_after_it() {
    let machine = old_guest();
    let got = ask(
        &machine.target(),
        page(),
        files(100 * 1024),
        CoreAsk::Check { old: None },
        false,
    )
    .await;
    assert_eq!(got.unwrap_err(), NoAnswer::CantRun);
    let seen = machine.seen();
    assert_eq!(seen.len(), 1);
    assert!(seen[0].core.files.is_empty());
}

#[tokio::test]
async fn codes_12_and_13_say_that_the_machine_cant_run_it() {
    for code in [12, 13] {
        let machine = guest(move |_| Reply::Code(code));
        let got = ask(
            &machine.target(),
            page(),
            files(10),
            CoreAsk::Check { old: None },
            false,
        )
        .await;
        assert_eq!(got.unwrap_err(), NoAnswer::CantRun, "{code}");
    }
    // Code 13 also when the guest can't start the core any more.
    let machine = guest(|core| {
        if core.files.is_empty() {
            Reply::Says(json!({"ok": true}))
        } else {
            Reply::Code(12)
        }
    });
    let got = ask(
        &machine.target(),
        page(),
        files(10),
        CoreAsk::Check { old: None },
        false,
    )
    .await;
    assert_eq!(got.unwrap_err(), NoAnswer::CantRun);
}

#[tokio::test]
async fn what_cant_be_used_is_no_answer() {
    let said = |response: RunAppHandlerResponse| async move {
        let machine = guest(move |core| {
            if core.files.is_empty() {
                Reply::Says(json!({"ok": true}))
            } else {
                Reply::Response(response.clone())
            }
        });
        ask(
            &machine.target(),
            page(),
            files(10),
            CoreAsk::Check { old: None },
            false,
        )
        .await
    };
    let ok = |stdout: String| RunAppHandlerResponse {
        stdout: stdout.into_bytes(),
        ..Default::default()
    };
    let timed_out = RunAppHandlerResponse {
        timed_out: true,
        exit_code: 124,
        ..Default::default()
    };
    assert!(matches!(said(timed_out).await, Err(NoAnswer::Hung(_))));
    let long = json!({"ok": true, "result": {"message": "x".repeat(MAX_ANSWER_BYTES)}});
    let failed = RunAppHandlerResponse {
        exit_code: 2,
        ..ok(r#"{"ok":true}"#.into())
    };
    let got = said(failed).await;
    assert!(matches!(got, Err(NoAnswer::Bad { exit_code: 2, .. })));
    for response in [
        RunAppHandlerResponse {
            stdout_truncated: true,
            ..ok(r#"{"ok":true}"#.into())
        },
        ok(long.to_string()),
        ok("not JSON".into()),
    ] {
        assert!(matches!(
            said(response).await,
            Err(NoAnswer::Bad { exit_code: 0, .. })
        ));
    }
    for reply in [3, 14] {
        let machine = guest(move |_| Reply::Code(reply));
        let got = ask(
            &machine.target(),
            page(),
            files(10),
            CoreAsk::Check { old: None },
            false,
        )
        .await;
        assert!(matches!(got, Err(NoAnswer::Unreachable(_))), "{reply}");
    }
    let machine = guest(|_| Reply::Close);
    let got = ask(
        &machine.target(),
        page(),
        files(10),
        CoreAsk::Check { old: None },
        false,
    )
    .await;
    assert!(matches!(got, Err(NoAnswer::Unreachable(_))));
}

fn app() -> App {
    let question = |name: &str| Question {
        name: name.into(),
        many: true,
        page: None,
        file: "queries.sql".into(),
        sql: Sql {
            text: "select 1".into(),
            line: 2,
        },
    };
    App {
        questions: vec![question("items"), question("total"), question("more")],
        ..App::default()
    }
}

fn answered(ok: bool, error: Option<(&str, &str)>, core: CorePart) -> Answered {
    Answered {
        answer: CoreAnswer {
            ok,
            error: error.map(|(code, message)| CoreError {
                code: code.into(),
                message: message.into(),
            }),
            ..Default::default()
        },
        core,
    }
}

fn columns(question: &str, names: &[&str]) -> CorePart {
    let columns = names
        .iter()
        .map(|name| Column {
            name: name.to_string(),
            kind: "TEXT".into(),
            note: None,
        })
        .collect();
    CorePart {
        columns: BTreeMap::from([(question.to_string(), columns)]),
        ..Default::default()
    }
}

/// `core` with plain columns for each question of [`app`] that it has none for.
fn with_the_rest(mut core: CorePart) -> CorePart {
    for question in ["items", "total", "more"] {
        let plain = columns(question, &["id"]).columns;
        for (name, columns) in plain {
            core.columns.entry(name).or_insert(columns);
        }
    }
    core
}

#[test]
fn an_answer_without_the_columns_of_a_question_is_no_answer() {
    let app = app();
    for core in [
        CorePart::default(),
        columns("items", &["id"]),
        columns("other", &["id"]),
    ] {
        assert_eq!(judge_check(&app, &answered(true, None, core)), None);
    }
}

#[test]
fn columns_are_believed_only_for_questions_of_the_files_and_with_good_names() {
    let app = app();
    let good = with_the_rest(columns("items", &["id", "Title_2"]));
    assert_eq!(
        judge_check(&app, &answered(true, None, good.clone())),
        Some(CheckFound::Columns(good.columns.clone()))
    );

    // Three questions of 200 long names are over 256 KB together.
    let long: Vec<String> = (0..200)
        .map(|n| format!("{n}_{}", "c".repeat(450)))
        .collect();
    let long: Vec<&str> = long.iter().map(String::as_str).collect();
    let mut over = CorePart::default();
    for question in ["items", "total", "more"] {
        over.columns.extend(columns(question, &long).columns);
    }
    for core in [
        columns("other", &["id"]),
        columns("items", &["a b"]),
        columns("items", &[""]),
        columns("items", &["é"]),
        columns("items", &["id", "id"]),
        over,
    ] {
        let core = with_the_rest(core);
        assert_eq!(judge_check(&app, &answered(true, None, core)), None);
    }
}

#[test]
fn a_check_tells_what_is_wrong_or_nothing() {
    let app = app();
    let fault = Fault {
        file: "actions.sql".into(),
        line: Some(3),
        place: Some(Place::Action("add".into())),
        wrong: "table snack has no column named titel".into(),
        fix: "Did you mean title?".into(),
    };
    let core = CorePart {
        faults: vec![fault.clone()],
        ..Default::default()
    };
    let error = Some((code::APP_FAULTS, "the first fault"));
    assert_eq!(
        judge_check(&app, &answered(false, error, core)),
        Some(CheckFound::Wrong(vec![fault.to_string()]))
    );
    let error = Some((code::TOO_MUCH_DATA, "question items: too much"));
    assert_eq!(
        judge_check(&app, &answered(false, error, CorePart::default())),
        Some(CheckFound::Wrong(vec!["question items: too much".into()]))
    );
    let busy = Some((code::BUSY, "busy"));
    assert_eq!(
        judge_check(&app, &answered(false, busy, CorePart::default())),
        None
    );
    assert_eq!(
        judge_check(&app, &answered(false, None, CorePart::default())),
        None
    );
}

/// A screen's folder, and later `logic/`, hold no change files (FA-R60).
#[test]
fn only_files_of_changes_are_counted_as_changes() {
    let files: Files = [
        "app.blocks",
        "screens/people.blocks",
        "queries/people.sql",
        "actions/people.sql",
        "logic/people.js",
        "changes/001-due.sql",
    ]
    .into_iter()
    .map(|name| (name.to_string(), String::new()))
    .collect();
    assert_eq!(change_count(&files), 1);
}
