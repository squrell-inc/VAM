use std::collections::BTreeMap;
use std::ffi::CStr;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::report::MAX_REST_BYTES;
use super::*;

mod small;

const PLENTY: Duration = Duration::from_secs(600);

/// One program for every way a press can end.
const HANDLER: &str = r#"
import json, os, socket, sys, time
req = json.load(sys.stdin)
action, inp = req["action"], req.get("input") or {}
def answer(message, state=None):
    out = {"ok": True, "result": {"message": message}}
    if state is not None:
        out["state"] = state
    print(json.dumps(out))
def tried(what):
    try:
        what()
        return "allowed"
    except OSError as e:
        return e.strerror
def write(path):
    with open(path, "a") as f:
        f.write("changed")
if action == "add":
    os.makedirs("data", exist_ok=True)
    try:
        count = int(open("data/count.txt").read())
    except FileNotFoundError:
        count = 0
    count += int(inp.get("by", 1))
    open("data/count.txt", "w").write(str(count))
    answer("Added", {"count": count})
elif action == "crash":
    print("x" * 5000 + " no such column: price", file=sys.stderr)
    sys.exit(3)
elif action == "refuse":
    print(json.dumps({"ok": False, "error": {"code": "empty", "message": "The list is empty"}}))
elif action == "babble":
    print("hello")
elif action == "flood":
    print("x" * 400000)
elif action == "slow":
    print("still working", file=sys.stderr, flush=True)
    time.sleep(30)
elif action == "write":
    answer(tried(lambda: write(inp["to"])))
elif action == "connect":
    answer(tried(lambda: socket.socket(socket.AF_INET, socket.SOCK_STREAM)))
elif action == "echo":
    answer(json.dumps({"by": req["by"], "callId": req["callId"], "tmp": os.environ["TMPDIR"]}))
elif action == "large":
    answer("Large", {"text": "é" * 20000})
elif action == "leave":
    if os.fork() == 0:
        os.close(0); os.close(1); os.close(2)
        time.sleep(30)
        os._exit(0)
    answer("Left one")
"#;

const ACTIONS: [&str; 12] = [
    "add", "babble", "connect", "crash", "echo", "flood", "large", "leave", "refuse", "slow",
    "write", "zero",
];

struct App {
    _dir: tempfile::TempDir,
    workspace: PathBuf,
    scratch: PathBuf,
    folder: PathBuf,
    reader: Option<PathBuf>,
    files: &'static AppFiles,
    limits: Limits,
}

/// Lets the app's user write to a tree the test made as root.
fn give_to_agent(path: &Path) {
    for entry in walkdir::WalkDir::new(path).into_iter().flatten() {
        let _ = std::os::unix::fs::lchown(
            entry.path(),
            Some(crate::primitives::AGENT_UID),
            Some(crate::primitives::AGENT_GID),
        );
    }
}

fn manifest() -> Value {
    let mut actions = serde_json::Map::new();
    for action in ACTIONS {
        actions.insert(action.into(), json!({"input": {}}));
    }
    actions["add"] = json!({"input": {"by": {"type": "integer", "max": 9}}});
    actions["write"] = json!({"input": {"to": {"type": "string"}}});
    json!({
        "v": 1, "format": "blocks/1", "page": "page.blocks",
        "handler": {"command": ["python3", "handler.py"], "timeoutSecs": 60},
        "actions": actions,
        "effects": {"send": {
            "label": "Send", "tool": {"connection": "linear", "name": "save_issue"}, "args": {}
        }},
        "snapshot": "data/snapshot.json", "dataFolder": "data"
    })
}

impl App {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let open = |p: &Path| {
            std::fs::create_dir_all(p).unwrap();
            std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        open(dir.path());
        let (workspace, scratch) = (dir.path().join("workspace"), dir.path().join("scratch"));
        open(&workspace);
        open(&scratch);
        let folder = workspace.join("apps/counter");
        open(&folder.join("data"));
        let app = Self {
            _dir: dir,
            workspace,
            scratch,
            folder,
            reader: None,
            files: Box::leak(Box::new(AppFiles::new())),
            limits: Limits::default(),
        };
        app.write("page.json", manifest().to_string());
        app.write("page.blocks", "root = Page(\"Counter\", [])");
        app.write("handler.py", HANDLER);
        app.write("data/count.txt", "4");
        app.write("data/snapshot.json", r#"{"count": 4}"#);
        give_to_agent(&app.workspace);
        app
    }

    fn write(&self, name: &str, text: impl AsRef<[u8]>) {
        std::fs::write(self.folder.join(name), text).unwrap();
    }

    /// A stand-in for `vam-doc`: a shell script that gets the request on its input.
    fn with_reader(mut self, script: &str) -> Self {
        let path = self.scratch.join("reader.sh");
        std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        self.reader = Some(path);
        self
    }

    async fn call(&self, args: Value, remaining: Duration) -> Result<Value, String> {
        self.call_for(args, remaining, None).await
    }

    async fn call_for(
        &self,
        args: Value,
        remaining: Duration,
        lease: Option<&str>,
    ) -> Result<Value, String> {
        let setting = Setting {
            workspace: self.workspace.clone(),
            scratch: self.scratch.clone(),
            reader: self.reader.clone(),
            core: None,
            agent_name: "Builder",
            person: "",
            lease,
            files: self.files,
            limits: self.limits,
        };
        let args = vam_spec::harness::json_to_struct(&args).unwrap();
        let text = run_in(&args, &setting, remaining).await?;
        assert!(self.copies().is_empty(), "a copy is left");
        Ok(serde_json::from_str(&text).unwrap())
    }

    async fn press(&self, presses: Value) -> Value {
        let args = json!({"path": "apps/counter/page.json", "presses": presses});
        self.call(args, PLENTY).await.unwrap()
    }

    fn copies(&self) -> Vec<String> {
        std::fs::read_dir(&self.scratch)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .filter(|n| n.starts_with("vam-try-app-"))
            .collect()
    }

    /// Every file of the workspace with its bytes and mode.
    fn contents(&self) -> BTreeMap<PathBuf, (u32, Vec<u8>)> {
        walkdir::WalkDir::new(&self.workspace)
            .into_iter()
            .flatten()
            .filter(|e| e.file_type().is_file())
            .map(|e| {
                let mode = e.metadata().unwrap().permissions().mode();
                (e.path().into(), (mode, std::fs::read(e.path()).unwrap()))
            })
            .collect()
    }
}

fn button(name: &str) -> Value {
    json!({ "button": name })
}

// ---- who gets it and the arguments (UA-R41, UA-R44, UA-R57) -----------------------------------

#[test]
fn it_is_offered_only_beside_page_publish() {
    let names = |list: &[&str]| list.iter().map(|n| n.to_string()).collect::<Vec<_>>();
    let all = names(&["run", "try_app", "page_publish"]);
    assert_eq!(allowed_for(all.clone()), all);
    let alone = names(&["run", "try_app"]);
    assert_eq!(allowed_for(alone), names(&["run"]));
    // FA-R126: `run` is asked at the call, and only for an old app.
    let no_run = names(&["page_publish", "try_app"]);
    assert_eq!(allowed_for(no_run.clone()), no_run);
}

#[test]
fn the_description_is_short() {
    assert!(DESCRIPTION.len() <= 600, "{} bytes", DESCRIPTION.len());
}

/// FA-R102.
#[test]
fn the_texts_name_an_app_made_of_files_first_and_the_three_words_of_data() {
    for word in ["`copy`", "`empty`", "`sample`", "sample.sql", "app.blocks"] {
        assert!(DESCRIPTION.contains(word), "{word}");
    }
    let schema: Value = serde_json::from_str(INPUT_SCHEMA).unwrap();
    let path = schema["properties"]["path"]["description"]
        .as_str()
        .unwrap();
    let small = path.find("app.blocks").expect("app.blocks");
    assert!(small < path.find("page.json").expect("page.json"), "{path}");
    let example = crate::tool_examples::example_args(TOOL_NAME).unwrap();
    let example: Value = serde_json::from_str(example).unwrap();
    let args = vam_spec::harness::json_to_struct(&example).unwrap();
    let args = Args::read(&args).unwrap();
    assert!(args.small);
    assert_eq!(args.data, Data::Sample);
}

#[test]
fn a_bad_argument_is_named() {
    let path = "apps/counter/page.json";
    let many = vec![button("add"); MAX_PRESSES + 1];
    for (args, name) in [
        (json!({}), "path is required"),
        (json!({"path": 3}), "path must be a string"),
        (
            json!({"path": "page.json"}),
            "path must name app.blocks or page.json",
        ),
        (
            json!({"path": "apps/counter"}),
            "path must name app.blocks or page.json",
        ),
        (
            json!({"path": "../x/page.json"}),
            "path must name app.blocks or page.json",
        ),
        (
            json!({"path": "/etc/page.json"}),
            "path must name app.blocks or page.json",
        ),
        (
            json!({"path": ".vam/x/page.json"}),
            "path must name app.blocks or page.json",
        ),
        (json!({"path": path, "data": "real"}), "data must be"),
        (
            json!({"path": path, "presses": "add"}),
            "presses must be a list",
        ),
        (json!({"path": path, "presses": many}), "at most 40"),
        (
            json!({"path": path, "presses": ["add"]}),
            "presses[0].button",
        ),
        (
            json!({"path": path, "presses": [{"button": "add", "values": 1}]}),
            "presses[0].values",
        ),
    ] {
        let read = Args::read(&vam_spec::harness::json_to_struct(&args).unwrap());
        let error = read.unwrap_err();
        assert!(error.contains(name), "{args}: {error}");
    }
    for written in [
        "workspace/apps/counter/page.json",
        "./apps/counter/page.json",
    ] {
        assert_eq!(app_dir(written).unwrap().0, ["apps", "counter"]);
    }
    let mounted = "/mnt/drive9/workspace/apps/./counter/page.json";
    assert_eq!(app_dir(mounted).unwrap().0, ["apps", "counter"]);
}

#[test]
fn a_path_names_an_app_made_of_files_or_an_old_one() {
    for written in [
        "apps/todo/app.blocks",
        "./apps/todo/app.blocks",
        "workspace/apps/todo/app.blocks",
        "/mnt/drive9/workspace/apps/./todo/app.blocks",
    ] {
        let dir = vec!["apps".to_string(), "todo".to_string()];
        assert_eq!(app_dir(written).unwrap(), (dir, true), "{written}");
    }
    assert!(!app_dir("apps/todo/page.json").unwrap().1);
    assert!(!app_dir("elsewhere/page.json").unwrap().1);
    for other in [
        "app.blocks",
        "apps/app.blocks",
        "apps/Todo/app.blocks",
        "apps/a/b/app.blocks",
        "todo/app.blocks",
        "apps/todo/queries.sql",
        "/etc/apps/todo/app.blocks",
    ] {
        let error = app_dir(other).unwrap_err();
        assert!(
            error.contains("apps/todo/app.blocks or apps/todo/page.json"),
            "{error}"
        );
    }
    let read = |args: Value| Args::read(&vam_spec::harness::json_to_struct(&args).unwrap());
    let words = [
        ("copy", Data::Copy),
        ("empty", Data::Empty),
        ("sample", Data::Sample),
    ];
    for (word, data) in words {
        let args = json!({"path": "apps/todo/app.blocks", "data": word});
        assert_eq!(read(args).unwrap().data, data);
    }
    let args = json!({"path": "apps/todo/app.blocks"});
    assert_eq!(read(args).unwrap().data, Data::Copy);
    let args = json!({"path": "apps/todo/page.json", "data": "sample"});
    assert_eq!(
        read(args).unwrap_err(),
        "sample needs an app with app.blocks"
    );
    let schema: Value = serde_json::from_str(INPUT_SCHEMA).unwrap();
    assert_eq!(
        schema["properties"]["data"]["enum"],
        json!(["copy", "empty", "sample"])
    );
}

#[tokio::test]
async fn a_folder_that_is_not_there_or_is_a_link_is_refused() {
    let app = App::new();
    symlink(&app.folder, app.workspace.join("apps/linked")).unwrap();
    for name in ["other", "linked"] {
        let args = json!({ "path": format!("apps/{name}/page.json") });
        let error = app.call(args, PLENTY).await.unwrap_err();
        assert!(error.starts_with("page_not_found_in_workspace"), "{error}");
    }
}

// ---- the copy (UA-R45, UA-R46, UA-R47, UA-R55) ------------------------------------------------

#[tokio::test]
async fn presses_follow_each_other_on_a_copy_and_the_app_stays_as_it_was() {
    let app = App::new();
    let before = app.contents();
    let answer = app
        .press(json!([{"button": "add", "values": {"by": 2}}, button("add")]))
        .await;
    assert_eq!(answer["state"], json!({"count": 7}));
    assert_eq!(answer["presses"][0]["result"], "worked");
    assert_eq!(answer["presses"][0]["message"], "Added");
    assert_eq!(app.contents(), before);
}

#[tokio::test]
async fn with_empty_neither_the_data_nor_the_snapshot_is_there() {
    let app = App::new();
    let args =
        |presses| json!({"path": "apps/counter/page.json", "data": "empty", "presses": presses});
    let answer = app.call(args(json!([])), PLENTY).await.unwrap();
    assert_eq!(answer["state"], Value::Null);
    let answer = app
        .call(args(json!([button("add")])), PLENTY)
        .await
        .unwrap();
    assert_eq!(answer["state"], json!({"count": 1}));
}

#[tokio::test]
async fn links_are_left_out_and_named() {
    let app = App::new();
    let outside = app.scratch.join("outside.txt");
    std::fs::write(&outside, "secret").unwrap();
    for i in 0..7 {
        symlink(&outside, app.folder.join(format!("link{i}"))).unwrap();
    }
    let answer = app.press(json!([])).await;
    let left_out = answer["leftOut"].as_array().unwrap();
    assert_eq!(left_out.len(), 5);
    assert!(left_out[0].as_str().unwrap().ends_with("(a link)"));
}

#[tokio::test]
async fn a_file_the_app_could_not_read_is_left_out() {
    // SAFETY: geteuid has no preconditions.
    if unsafe { libc::geteuid() } != 0 {
        return;
    }
    let app = App::new();
    let secret = app.scratch.join("guest-only");
    std::fs::write(&secret, "secret").unwrap();
    std::fs::set_permissions(&secret, std::fs::Permissions::from_mode(0o600)).unwrap();
    std::fs::hard_link(&secret, app.folder.join("hard")).unwrap();
    let answer = app.press(json!([])).await;
    let left_out = answer["leftOut"][0].as_str().unwrap();
    assert_eq!(left_out, "hard (not a file the app can read)");
}

#[tokio::test]
async fn an_app_over_a_limit_is_refused_before_any_press() {
    let mut app = App::new();
    app.limits.copy = Duration::from_secs(30);
    let sized = |name: &str, bytes: u64| {
        let file = std::fs::File::create(app.folder.join(name)).unwrap();
        file.set_len(bytes).unwrap();
    };
    let args = json!({"path": "apps/counter/page.json"});
    sized("big.bin", 21 * 1024 * 1024);
    let error = app.call(args.clone(), PLENTY).await.unwrap_err();
    assert!(error.starts_with("app_too_large"), "{error}");
    std::fs::remove_file(app.folder.join("big.bin")).unwrap();

    sized("data/big.db", 65 * 1024 * 1024);
    let error = app.call(args.clone(), PLENTY).await.unwrap_err();
    assert!(error.starts_with("data_too_large"), "{error}");
    assert!(error.contains("`empty`"), "{error}");
    let empty = json!({"path": "apps/counter/page.json", "data": "empty"});
    app.call(empty, PLENTY).await.unwrap();
    std::fs::remove_file(app.folder.join("data/big.db")).unwrap();

    for i in 0..10_001 {
        app.write(&format!("data/{i}"), "");
    }
    let error = app.call(args, PLENTY).await.unwrap_err();
    assert!(error.starts_with("app_too_large"), "{error}");
    assert!(error.contains("10000 files"), "{error}");
    assert!(app.copies().is_empty());
}

#[tokio::test]
async fn a_copy_that_takes_too_long_is_given_up() {
    let mut app = App::new();
    app.limits.copy = Duration::ZERO;
    let args = json!({"path": "apps/counter/page.json"});
    let error = app.call(args, PLENTY).await.unwrap_err();
    assert!(error.starts_with("app_too_large"), "{error}");
    assert!(app.copies().is_empty());
}

#[tokio::test]
async fn the_copy_waits_for_a_real_press_and_then_gives_up() {
    let mut app = App::new();
    app.limits.busy = Duration::from_millis(200);
    let press = app.files.press().await;
    let args = json!({"path": "apps/counter/page.json"});
    let error = app.call(args.clone(), PLENTY).await.unwrap_err();
    assert!(error.starts_with("app_busy"), "{error}");

    app.limits.busy = Duration::from_secs(10);
    let end = async {
        tokio::time::sleep(Duration::from_millis(200)).await;
        drop(press);
    };
    let (answer, ()) = tokio::join!(app.call(args, PLENTY), end);
    answer.unwrap();
}

#[tokio::test]
async fn a_real_press_waits_for_the_copying_and_never_for_the_test() {
    let app = App::new();
    let files = app.files;
    let soon = Duration::from_millis(100);
    // While a copy is made, a press waits.
    let copying = files.copying(soon).await.unwrap();
    assert!(tokio::time::timeout(soon, files.press()).await.is_err());
    drop(copying);
    // While a test waits its turn, a press does not.
    let first = files.press().await;
    let waiting = tokio::spawn(files.copying(PLENTY));
    tokio::time::sleep(soon).await;
    drop(tokio::time::timeout(soon, files.press()).await.unwrap());
    drop(first);
    drop(waiting.await.unwrap());
    // While a test's own presses run, a press does not wait either.
    let press = async {
        tokio::time::sleep(Duration::from_millis(500)).await;
        tokio::time::timeout(soon, files.press()).await.is_ok()
    };
    let args = json!({"path": "apps/counter/page.json", "presses": [button("slow")]});
    let test = app.call(args, Duration::from_secs(15));
    tokio::pin!(test);
    tokio::select! {
        free = press => assert!(free),
        _ = &mut test => panic!("the test ended first"),
    }
}

#[tokio::test]
async fn a_real_press_takes_its_turn() {
    let app = App::new();
    let copying = APP_FILES.copying(PLENTY).await.unwrap();
    let request = RunAppHandlerRequest {
        argv: vec!["true".into()],
        cwd: app.folder.to_string_lossy().into_owned(),
        ..Default::default()
    };
    let press = crate::app_handler::run_app_handler(&request);
    tokio::pin!(press);
    let soon = Duration::from_millis(200);
    assert!(tokio::time::timeout(soon, &mut press).await.is_err());
    drop(copying);
    // It is outside this machine's workspace, so it ends with a refusal; it no longer waits.
    let ended = tokio::time::timeout(Duration::from_secs(5), press).await;
    assert!(ended.unwrap().is_err());
}

#[tokio::test]
async fn a_run_stopped_while_the_test_waits_presses_nothing() {
    let app = App::new();
    let _press = app.files.press().await;
    let args = json!({"path": "apps/counter/page.json", "presses": [button("add")]});
    let lease = "urn:vam:lease:try-app-waits";
    let stop = async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        crate::exec::cancel_active_lease(lease)
    };
    let (answer, stopped) = tokio::join!(app.call_for(args, PLENTY, Some(lease)), stop);
    assert!(stopped);
    assert_eq!(answer.unwrap_err(), "the run was stopped");
}

#[tokio::test]
async fn copies_a_crash_left_are_deleted_and_others_stay() {
    let app = App::new();
    let make = |name: &str| std::fs::create_dir_all(app.scratch.join(name).join("app")).unwrap();
    // No process has this id: it is over the largest one.
    make("vam-try-app-2147483647-1");
    make(&format!("vam-try-app-{}-old", std::process::id()));
    make("vam-try-app-1-in-use");
    make("something-else");
    let args = json!({"path": "apps/counter/page.json"});
    let _ = {
        let setting = Setting {
            workspace: app.workspace.clone(),
            scratch: app.scratch.clone(),
            reader: None,
            core: None,
            agent_name: "Builder",
            person: "",
            lease: None,
            files: app.files,
            limits: app.limits,
        };
        let args = vam_spec::harness::json_to_struct(&args).unwrap();
        run_in(&args, &setting, PLENTY).await.unwrap()
    };
    assert_eq!(app.copies(), ["vam-try-app-1-in-use"]);
    assert!(app.scratch.join("something-else").exists());
}

// ---- each press (UA-R48, UA-R49, UA-R50) ------------------------------------------------------

#[tokio::test]
async fn a_broken_manifest_gives_the_text_of_publishing_and_runs_nothing() {
    let app = App::new();
    let mut broken = manifest();
    broken["actions"]["add"]["input"]["by"]["type"] = json!("whole");
    // The one rule that differs is the node's own time limit.
    broken["handler"]["timeoutSecs"] = json!(10);
    app.write("page.json", broken.to_string());
    let args = json!({"path": "apps/counter/page.json", "presses": [button("add")]});
    let error = app.call(args.clone(), PLENTY).await.unwrap_err();
    let published = app_manifest::validate(&broken, 30).unwrap_err().text();
    assert_eq!(error, published);
    app.write("page.json", "{");
    let error = app.call(args, PLENTY).await.unwrap_err();
    assert!(error.starts_with("manifest_invalid: : page.json is not valid JSON"));
}

#[tokio::test]
async fn every_way_a_press_can_end_has_its_result() {
    let app = App::new();
    let huge = "x".repeat(MAX_INPUT_BYTES);
    let answer = app
        .press(json!([
            {"button": "add", "values": {"by": "x"}},
            button("refuse"),
            button("crash"),
            button("babble"),
            button("flood"),
            {"button": "write", "values": {"to": huge}},
            button("reset"),
            button("send"),
            button("add"),
        ]))
        .await;
    let presses = answer["presses"].as_array().unwrap();
    let ends: Vec<_> = presses
        .iter()
        .map(|p| (p["result"].as_str().unwrap(), p["error"].as_str()))
        .collect();
    assert_eq!(
        ends,
        [
            ("value_refused", None),
            ("app_refused", Some("empty")),
            ("failed", Some("handler_exit")),
            ("failed", Some("handler_bad_output")),
            ("failed", Some("output_too_large")),
            ("failed", Some("input_too_large")),
            ("no_such_button", None),
            ("connected_tool", None),
            ("worked", None),
        ]
    );
    assert_eq!(presses[0]["field"], "by");
    assert_eq!(presses[0]["message"], "must be a whole number");
    assert_eq!(presses[1]["message"], "The list is empty");
    let tail = presses[2]["errorOutput"].as_str().unwrap();
    assert!(tail.ends_with("no such column: price") && tail.len() <= 1024);
    assert!(presses[6]["message"]
        .as_str()
        .unwrap()
        .contains("add, babble"));
    // Only the logic that ran counts as pressed.
    let not_pressed = answer["notPressed"].as_array().unwrap();
    let is_in = |name: &str| not_pressed.contains(&json!(name));
    assert!(is_in("write") && is_in("slow") && is_in("zero"));
    assert!(!is_in("add") && !is_in("crash") && !is_in("refuse"));
}

#[tokio::test]
async fn a_command_that_cannot_start_says_why() {
    let app = App::new();
    let mut other = manifest();
    other["handler"]["command"] = json!(["no-such-program"]);
    app.write("page.json", other.to_string());
    let answer = app.press(json!([button("add")])).await;
    let press = &answer["presses"][0];
    assert_eq!(press["error"], "handler_not_started");
    let why = press["message"].as_str().unwrap();
    assert!(why.contains("No such file or directory"), "{why}");
    assert!(answer["notPressed"]
        .as_array()
        .unwrap()
        .contains(&json!("add")));
}

#[tokio::test]
async fn the_logic_writes_only_to_the_copy_and_reaches_no_network() {
    let app = App::new();
    let before = app.contents();
    let own = format!("/tmp/vam-try-app-test-{}", std::process::id());
    let to = |path: String| json!({"button": "write", "values": {"to": path}});
    let answer = app
        .press(json!([
            to(app.folder.join("data/count.txt").display().to_string()),
            to(app.workspace.join("new.txt").display().to_string()),
            to("/work/new.txt".into()),
            to(own.clone()),
            to("data/in-the-copy.txt".into()),
            to("/dev/null".into()),
            button("connect"),
            button("echo"),
        ]))
        .await;
    let said = |i: usize| answer["presses"][i]["message"].as_str().unwrap();
    for i in [0, 1, 3, 6] {
        assert_eq!(said(i), "Permission denied", "press {i}");
    }
    // Not there at all on a machine without `/work`.
    assert_ne!(said(2), "allowed");
    assert_eq!((said(4), said(5)), ("allowed", "allowed"));
    assert!(!Path::new(&own).exists());
    assert_eq!(app.contents(), before);
    // The message is cut to 200 characters: enough for `by` and `callId`.
    assert!(said(7).starts_with(r#"{"by": {"kind": "agent", "name": "Builder"}, "callId": "try_"#));
    assert!(said(7).contains("/tmp"), "{}", said(7));
}

/// Stands in for the init's read-only mount: leaves a folder beside the one it is given.
fn mark_read_only(folder: &CStr) {
    let mut name = [0u8; 512];
    let (path, end) = (folder.to_bytes(), b".read-only");
    name[..path.len()].copy_from_slice(path);
    name[path.len()..path.len() + end.len()].copy_from_slice(end);
    // SAFETY: `name` ends in a zero byte.
    unsafe { libc::mkdir(name.as_ptr().cast(), 0o755) };
}

/// The view itself is tested where it is made, in the init (`guest_init/pid1.rs`).
#[tokio::test]
async fn the_logic_starts_with_the_workspace_seen_read_only() {
    crate::app_handler::set_read_only_view(mark_read_only);
    let app = App::new();
    app.press(json!([button("add")])).await;
    assert!(app.workspace.with_extension("read-only").is_dir());
}

// ---- the page (UA-R51) ------------------------------------------------------------------------

/// Answers with a fault once the count is over 4, and refuses a request without its files.
const PICKY_READER: &str = r#"in=$(cat); case "$in" in
*'"files":[]'*) echo '{"fault":"no files"}';;
*'"count":4'*|*'"data":null'*) printf '"ok"';;
*) echo '{"fault":"error page.blocks:1:1: count is over 4"}';;
esac"#;

#[tokio::test]
async fn the_page_is_drawn_at_the_start_and_after_new_data() {
    let app = App::new().with_reader(PICKY_READER);
    let answer = app
        .press(json!([
            button("crash"),
            button("add"),
            button("echo"),
            button("add")
        ]))
        .await;
    assert_eq!(answer["page"], "ok");
    let page = |i: usize| &answer["presses"][i]["page"];
    let fault = "error page.blocks:1:1: count is over 4";
    // The last one is the same fault again, so it is not repeated.
    assert_eq!([page(0), page(2), page(3)], [&Value::Null; 3]);
    assert_eq!(page(1), fault);
}

#[tokio::test]
async fn a_machine_without_the_page_check_says_so() {
    let answer = App::new().press(json!([button("add")])).await;
    assert_eq!(answer["page"], "not_checked");
    assert_eq!(answer["presses"][0]["result"], "worked");
}

#[tokio::test]
async fn a_slow_drawing_is_a_fault_unless_the_test_itself_ran_out_of_time() {
    let mut app = App::new().with_reader("sleep 20");
    app.limits.draw = Duration::from_secs(1);
    let answer = app.press(json!([])).await;
    let fault = "drawing the page took longer than 1 seconds";
    assert_eq!(answer["page"], fault);
    app.limits.draw = Duration::from_secs(5);
    app.limits.total = Duration::from_secs(1);
    let started = Instant::now();
    let answer = app.press(json!([button("add")])).await;
    assert!(started.elapsed() < Duration::from_secs(4));
    assert_eq!(answer["page"], "not_checked");
    assert_eq!(answer["presses"][0]["result"], "not_run");
}

#[tokio::test]
async fn a_page_file_that_is_missing_is_a_fault() {
    let app = App::new().with_reader(PICKY_READER);
    std::fs::remove_file(app.folder.join("page.blocks")).unwrap();
    let answer = app.press(json!([button("add")])).await;
    assert_eq!(answer["page"], "page.blocks is missing");
    assert_eq!(answer["presses"][0]["result"], "worked");
}

// ---- time and the end (UA-R52, UA-R55) --------------------------------------------------------

#[tokio::test]
async fn too_little_time_starts_nothing() {
    let app = App::new();
    let args = json!({"path": "apps/counter/page.json", "presses": [button("add")]});
    let error = app.call(args, Duration::from_secs(14)).await.unwrap_err();
    assert!(error.starts_with("no_time_left"), "{error}");
}

#[tokio::test]
async fn the_rounds_own_time_ends_a_press_and_the_rest_is_not_run() {
    let app = App::new();
    let presses = [button("add"), button("slow"), button("add")];
    let args = json!({"path": "apps/counter/page.json", "presses": presses});
    let started = Instant::now();
    // 16 seconds are left: 6 for the test.
    let answer = app.call(args, Duration::from_secs(16)).await.unwrap();
    assert!(started.elapsed() < Duration::from_secs(9));
    let result = |i: usize| &answer["presses"][i]["result"];
    assert_eq!(
        [result(0), result(1), result(2)],
        ["worked", "timed_out", "not_run"]
    );
    assert_eq!(answer["presses"][1]["errorOutput"], "still working");
    assert_eq!(answer["state"], json!({"count": 5}));
}

#[tokio::test]
async fn a_press_keeps_the_apps_own_limit() {
    let app = App::new();
    let mut quick = manifest();
    quick["handler"]["timeoutSecs"] = json!(1);
    app.write("page.json", quick.to_string());
    let answer = app.press(json!([button("slow"), button("add")])).await;
    assert_eq!(answer["presses"][0]["result"], "timed_out");
    let why = answer["presses"][0]["message"].as_str().unwrap();
    assert!(why.contains("longer than 1 seconds"), "{why}");
    assert_eq!(answer["presses"][1]["result"], "worked");
}

#[tokio::test]
async fn time_that_ends_while_it_waits_still_gives_an_answer() {
    let mut app = App::new();
    app.limits.total = Duration::from_millis(200);
    let _press = app.files.press().await;
    let answer = app.press(json!([button("add")])).await;
    assert_eq!(answer["page"], "not_checked");
    assert_eq!(answer["presses"][0]["result"], "not_run");
    assert_eq!(
        answer["notPressed"].as_array().unwrap().len(),
        ACTIONS.len()
    );
}

/// Processes whose working folder is in `scratch`.
fn running_in(scratch: &Path) -> usize {
    std::fs::read_dir("/proc")
        .unwrap()
        .flatten()
        .filter_map(|p| std::fs::read_link(p.path().join("cwd")).ok())
        .filter(|cwd| cwd.starts_with(scratch))
        .count()
}

#[tokio::test]
async fn nothing_a_press_started_outlives_it() {
    let app = App::new();
    let answer = app.press(json!([button("leave")])).await;
    assert_eq!(answer["presses"][0]["message"], "Left one");
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(running_in(&app.scratch), 0);
}

#[tokio::test]
async fn a_test_that_is_dropped_half_way_leaves_no_process_and_no_copy() {
    let app = App::new();
    let args = json!({"path": "apps/counter/page.json", "presses": [button("slow")]});
    let test = app.call(args, PLENTY);
    assert!(tokio::time::timeout(Duration::from_secs(1), test)
        .await
        .is_err());
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(running_in(&app.scratch), 0);
    assert!(app.copies().is_empty());
}

#[tokio::test]
async fn a_stopped_run_ends_the_press_and_the_test() {
    let app = App::new();
    let args = json!({
        "path": "apps/counter/page.json",
        "presses": [button("slow"), button("add")]
    });
    let lease = "urn:vam:lease:try-app-test";
    let stop = async {
        tokio::time::sleep(Duration::from_secs(1)).await;
        crate::exec::cancel_active_lease(lease)
    };
    let started = Instant::now();
    let (answer, stopped) = tokio::join!(app.call_for(args, PLENTY, Some(lease)), stop);
    assert!(stopped);
    assert!(started.elapsed() < Duration::from_secs(5));
    let answer = answer.unwrap();
    assert_eq!(answer["presses"][1]["result"], "not_run");
    assert_eq!(running_in(&app.scratch), 0);
}

// ---- the size of the answer (UA-R54) ----------------------------------------------------------

#[tokio::test]
async fn long_data_is_cut_and_its_size_given() {
    let answer = App::new().press(json!([button("large")])).await;
    assert!(answer.get("state").is_none());
    let start = answer["stateStart"].as_str().unwrap();
    assert!(start.len() <= 16 * 1024 && start.starts_with("{\"text\":\"é"));
    assert_eq!(answer["stateBytes"], 40_000 + r#"{"text":""}"#.len());
    assert!(answer["notes"][0].as_str().unwrap().contains("deleted"));
}

#[test]
fn a_long_answer_loses_error_output_first_and_stays_json() {
    let manifest = app_manifest::validate(&manifest(), MAX_TIMEOUT_SECS).unwrap();
    let broken = |message: &str, output: &str| {
        Press::new("crash")
            .failed("handler_exit", message)
            .error_output(output.as_bytes())
            .ran()
    };
    let mut report = Report::new(manifest.actions.clone());
    for _ in 0..MAX_PRESSES {
        report.push(broken("The column is missing", &"\u{1}\"é".repeat(1000)));
    }
    let text = report.text();
    let answer: Value = serde_json::from_str(&text).unwrap();
    assert!(text.len() <= MAX_REST_BYTES + 100, "{}", text.len());
    let presses = answer["presses"].as_array().unwrap();
    assert!(presses[0].get("errorOutput").is_some());
    assert!(presses[39].get("errorOutput").is_none());
    assert_eq!(presses[39]["message"], "The column is missing");
    assert!(answer["notes"][0].as_str().unwrap().contains("left out"));

    // The worst that the texts can be.
    let mut report = Report::new(manifest.actions.clone());
    report.first_page(PageCheck::Fault("\"漢".repeat(5000)));
    for i in 0..MAX_PRESSES {
        let texts = "\"漢".repeat(500);
        report.push(broken(&texts, &texts).error(&texts).field(&texts));
        report.page_after_press(PageCheck::Fault(format!("{i}{}", "\"漢".repeat(900))));
    }
    let text = report.text();
    serde_json::from_str::<Value>(&text).unwrap();
    assert!(text.len() <= MAX_REST_BYTES + 100, "{}", text.len());
}
