use std::os::fd::BorrowedFd;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::{Map, Value};
use vam_spec::app_core::CoreAsk;

use super::*;
use crate::app_handler::{
    run_app_handler_in, run_app_handler_with, run_then_checkpoint, HandlerSetup, GUEST_GID,
};
use crate::landlock::CorePolicy;

/// A workspace with room for apps, and the stand-in core. All of it can be reached by the agent's
/// user, which the core runs as when the tests run as root.
struct Machine {
    _dir: tempfile::TempDir,
    root: PathBuf,
    core: PathBuf,
}

fn open_to_all(path: &Path) {
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o777)).unwrap();
}

/// Builds the stand-in core in `dir`, for tests here and in `try_app`. Only call it where the
/// core can be locked.
pub(crate) fn build_stand_in(dir: &Path) -> PathBuf {
    let core = dir.join("vam-app");
    let source = dir.join("stand_in.rs");
    std::fs::write(&source, include_str!("stand_in.rs")).unwrap();
    let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
    let built = std::process::Command::new(rustc)
        .args([
            "--edition",
            "2021",
            "-C",
            "target-feature=+crt-static",
            "-o",
        ])
        .arg(&core)
        .arg(&source)
        .status()
        .unwrap();
    assert!(built.success(), "the stand-in needs the static C library");
    std::fs::set_permissions(&core, std::fs::Permissions::from_mode(0o755)).unwrap();
    core
}

/// A folder for a test, and `None` on a kernel that can't lock the core: there every start is
/// refused (see `a_kernel_without_the_locks_starts_no_core`).
fn machine() -> Option<Machine> {
    if !network_deny_available() {
        eprintln!("skipped: kernel lacks Landlock ABI 4");
        return None;
    }
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    open_to_all(dir.path());
    let base = dir.path().canonicalize().unwrap();
    let root = base.join("workspace");
    std::fs::create_dir(&root).unwrap();
    open_to_all(&root);
    let core = build_stand_in(&base);
    Some(Machine {
        _dir: dir,
        root,
        core,
    })
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    Check,
    Look,
    Trial,
    Prepare,
    Press,
    /// Only a test of an app sends it.
    Sample,
}

const ALL: [Kind; 5] = [
    Kind::Check,
    Kind::Look,
    Kind::Trial,
    Kind::Prepare,
    Kind::Press,
];

/// What a vamd might send as the folder for a trial's copy: the guest takes no notice of it.
const SENT_COPY_FOLDER: &str = "/etc";

impl Machine {
    /// Where the guest keeps the folders for copies: beside the workspace.
    fn disk(&self) -> &Path {
        self.root.parent().unwrap()
    }

    /// The folders for copies that there are now.
    fn copies(&self) -> Vec<String> {
        names(&self.disk().join(".vam"))
    }

    fn app(&self) -> PathBuf {
        self.root.join("apps/todo")
    }

    /// An app folder with its data folder and a database, as after a first publish.
    fn with_data(self) -> Self {
        let data = self.app().join("data");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(data.join("app.db"), "rows").unwrap();
        std::fs::write(self.app().join("app.blocks"), "page").unwrap();
        for path in [
            self.root.join("apps"),
            self.app(),
            data.clone(),
            data.join("app.db"),
        ] {
            open_to_all(&path);
        }
        self
    }

    /// The request that vamd sends, with `marks` in its files for the stand-in.
    fn request(&self, kind: Kind, marks: &str) -> RunAppHandlerRequest {
        let cwd = self.app().to_str().unwrap().to_string();
        let data_folder = format!("{cwd}/data");
        let ask = match kind {
            Kind::Check => CoreAsk::Check { old: None },
            Kind::Look => CoreAsk::Look {
                data_folder,
                at: None,
            },
            Kind::Trial => CoreAsk::Trial {
                data_folder,
                copy_folder: SENT_COPY_FOLDER.into(),
                at: None,
            },
            Kind::Prepare => CoreAsk::Prepare {
                data_folder,
                at: None,
            },
            Kind::Sample => CoreAsk::Sample { data_folder },
            Kind::Press => CoreAsk::Press {
                person: None,
                data_folder,
                action: "add".into(),
                values: Map::new(),
                by: None,
                at: None,
            },
        };
        let request = CoreRequest {
            files: [("app.blocks".to_string(), marks.to_string())]
                .into_iter()
                .collect(),
            ask,
            limit_ms: 5_000,
            no_values: false,
        };
        RunAppHandlerRequest {
            argv: vec![vam_spec::small_app::COMMAND.into()],
            cwd,
            stdin: serde_json::to_vec(&request).unwrap(),
            timeout: Some(prost_types::Duration {
                seconds: 5,
                nanos: 0,
            }),
            snapshot_path: PICTURE.into(),
            only_look: matches!(kind, Kind::Check | Kind::Look | Kind::Trial),
            ..Default::default()
        }
    }

    async fn run(
        &self,
        req: &RunAppHandlerRequest,
    ) -> Result<RunAppHandlerResponse, AppHandlerError> {
        run_with(&self.core, req, &self.root).await
    }

    /// What the stand-in found out in a request of `kind`.
    async fn probe(&self, kind: Kind, marks: &str) -> Value {
        let out = self.run(&self.request(kind, marks)).await.unwrap();
        state_of(&out)
    }
}

fn state_of(out: &RunAppHandlerResponse) -> Value {
    assert_eq!(
        out.exit_code,
        0,
        "{}",
        String::from_utf8_lossy(&out.stderr_tail)
    );
    let answer: CoreAnswer = serde_json::from_slice(&out.stdout).unwrap();
    Value::Object(answer.state.unwrap())
}

const EPERM: &str = "1";
const EACCES: &str = "13";
const EFBIG: &str = "27";

/// The names in `dir`, sorted.
fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

fn agent() -> (u32, u32) {
    // SAFETY: these calls have no preconditions.
    unsafe {
        if libc::geteuid() == 0 {
            (GUEST_UID, GUEST_GID)
        } else {
            (libc::getuid(), libc::getgid())
        }
    }
}

#[tokio::test]
async fn a_kernel_without_the_locks_starts_no_core() {
    if network_deny_available() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let cwd = root.join("apps/todo").to_str().unwrap().to_string();
    let request = RunAppHandlerRequest {
        argv: vec!["vam:app".into()],
        stdin: br#"{"files":{},"ask":{"kind":"check"},"limit_ms":5}"#.to_vec(),
        only_look: true,
        cwd,
        ..Default::default()
    };
    let err = run_with(Path::new("/bin/true"), &request, &root)
        .await
        .unwrap_err();
    assert_eq!(err.code(), 14, "{err}");
}

#[tokio::test]
async fn a_press_reaches_its_data_folder_and_nothing_else() {
    let Some(m) = machine().map(Machine::with_data) else {
        return;
    };
    let other = m.root.join("apps/other/data");
    std::fs::create_dir_all(&other).unwrap();
    std::fs::write(other.join("app.db"), "theirs").unwrap();
    for path in [
        m.root.join("apps/other"),
        other.clone(),
        other.join("app.db"),
    ] {
        open_to_all(&path);
    }
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let refused = [
        m.app().join("app.blocks"),
        m.app(),
        m.root.clone(),
        other.join("app.db"),
        PathBuf::from("/etc/passwd"),
        PathBuf::from("/tmp"),
        PathBuf::from("/proc/self/environ"),
    ];
    let mut marks: String = refused
        .iter()
        .map(|p| format!("@@{}## ", p.display()))
        .collect();
    marks.push_str(&format!("%%{}## ", listener.local_addr().unwrap()));
    // The one device that the locks open, and only to read.
    marks.push_str("@@/dev/urandom##");

    // Variables and an open file that the runtime itself has, without the close-on-exec flag.
    std::env::set_var("VAM_SECRET_CORE_TEST", "s3cret");
    let secret = std::fs::File::open(m.app().join("app.blocks")).unwrap();
    // SAFETY: a plain copy of a descriptor, which has no close-on-exec flag.
    let inherited = unsafe { libc::dup(secret.as_raw_fd()) };
    let found = m.probe(Kind::Press, &marks).await;
    // SAFETY: ours.
    unsafe { libc::close(inherited) };
    std::env::remove_var("VAM_SECRET_CORE_TEST");

    for path in &refused {
        let path = path.display();
        assert_eq!(found[format!("read {path}")], EACCES, "read {path}");
        assert_ne!(found[format!("write {path}")], "ok", "write {path}");
    }
    let (uid, gid) = agent();
    let real = m.app().join("data");
    for (what, want) in [
        ("env", "0".to_string()),
        ("uid", uid.to_string()),
        ("gid", gid.to_string()),
        ("descriptors", String::new()),
        ("tcp", EACCES.into()),
        ("tcp bind", EACCES.into()),
        ("unix", EACCES.into()),
        ("tmp", EACCES.into()),
        ("read /dev/urandom", "ok".into()),
        ("write /dev/urandom", EACCES.into()),
        ("other program", EACCES.into()),
        ("new process", EPERM.into()),
        ("thread", "ok".into()),
        ("300 MiB of memory", "refused".into()),
        ("data folder", real.to_str().unwrap().into()),
        ("list data", "ok".into()),
        ("read data", "ok".into()),
        ("write data", "ok".into()),
        ("truncate data", "ok".into()),
        ("create in data", "ok".into()),
        ("remove in data", "ok".into()),
        ("folder in data", EACCES.into()),
        ("101 MiB", "ok".into()),
        ("257 MiB", EFBIG.into()),
    ] {
        assert_eq!(found[what], want.as_str(), "{what}: {found:#}");
    }
    if uid == GUEST_UID {
        assert_eq!(found["groups"], "0");
    }
    assert_eq!(std::fs::read(other.join("app.db")).unwrap(), b"theirs");
}

#[tokio::test]
async fn a_look_only_reads_and_a_check_reaches_no_data() {
    let Some(m) = machine().map(Machine::with_data) else {
        return;
    };
    let found = m.probe(Kind::Look, "").await;
    assert_eq!(found["list data"], "ok");
    assert_eq!(found["read data"], "ok");
    for what in ["write data", "truncate data", "create in data", "tmp"] {
        assert_eq!(found[what], EACCES, "{what}");
    }
    assert_eq!(found["101 MiB"], EACCES);
    assert_eq!(std::fs::read(m.app().join("data/app.db")).unwrap(), b"rows");

    // A check has no data folder: it is told the path here, and may not open it.
    let db = m.app().join("data/app.db");
    let found = m.probe(Kind::Check, &format!("@@{}##", db.display())).await;
    assert_eq!(found[format!("read {}", db.display())], EACCES);
    assert_eq!(found[format!("write {}", db.display())], EACCES);
    assert_eq!(found.get("data folder"), None);
}

#[tokio::test]
async fn a_missing_app_folder_is_made_for_a_prepare_and_a_press_only() {
    for kind in ALL {
        let Some(m) = machine() else {
            return;
        };
        let out = m.run(&m.request(kind, "")).await.unwrap();
        assert_eq!(out.exit_code, 0, "{kind:?}");
        if matches!(kind, Kind::Check | Kind::Look | Kind::Trial) {
            assert!(names(&m.root).is_empty(), "{kind:?} made something");
            // The short check before a long request names the workspace itself.
            let mut at_root = m.request(Kind::Check, "");
            at_root.cwd = m.root.to_str().unwrap().into();
            assert_eq!(m.run(&at_root).await.unwrap().exit_code, 0);
            continue;
        }
        for folder in ["apps", "apps/todo", "apps/todo/data"] {
            let meta = std::fs::symlink_metadata(m.root.join(folder)).unwrap();
            assert!(meta.is_dir());
            assert_eq!((meta.uid(), meta.gid()), agent(), "{kind:?} {folder}");
            assert_eq!(meta.permissions().mode() & 0o777, 0o755, "{folder}");
        }
        assert_eq!(state_of(&out)["create in data"], "ok", "{kind:?}");
    }
}

/// Takes the right to give files away (CAP_CHOWN) from the calling thread, and no other.
fn drop_chown_right() {
    // Version 3 of the call, for this thread; then effective, permitted and inheritable, twice.
    let header: [u32; 2] = [0x2008_0522, 0];
    let mut sets = [0u32; 6];
    // SAFETY: both arrays have the size that version 3 reads and writes.
    unsafe {
        assert_eq!(
            libc::syscall(libc::SYS_capget, header.as_ptr(), sets.as_mut_ptr()),
            0
        );
        sets[0] &= !1;
        assert_eq!(
            libc::syscall(libc::SYS_capset, header.as_ptr(), sets.as_ptr()),
            0
        );
    }
}

#[test]
fn a_folder_that_stayed_with_root_is_given_away_or_removed() {
    // SAFETY: no preconditions.
    if unsafe { libc::geteuid() } != 0 {
        eprintln!("skipped: not root");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap().join("workspace");
    let inside = [OsStr::new("apps"), OsStr::new("todo")];
    let data = root.join("apps/todo/data");
    let owner = |path: &Path| std::fs::metadata(path).unwrap().uid();

    // A new folder that can't be given away does not stay.
    std::fs::create_dir(&root).unwrap();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            drop_chown_right();
            let err = open_data(&root, &inside, true).unwrap_err();
            assert_eq!(err.code(), 14, "{err}");
        });
    });
    assert!(names(&root).is_empty());

    // A stop left an empty folder to root, at any level. A look leaves it so.
    for level in ["apps", "apps/todo", "apps/todo/data"] {
        let left = root.join(level);
        std::fs::create_dir_all(&left).unwrap();
        open_data(&root, &inside, false).unwrap();
        assert_eq!(owner(&left), 0, "{level}");
        open_data(&root, &inside, true).unwrap();
        assert_eq!(owner(&left), GUEST_UID, "{level}");
        assert_eq!(owner(&data), GUEST_UID, "{level}");
        std::fs::remove_dir_all(root.join("apps")).unwrap();
    }

    // One with content, or of another owner, is not touched.
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("app.db"), "rows").unwrap();
    open_data(&root, &inside, true).unwrap();
    assert_eq!(owner(&data), 0);
    std::fs::remove_file(data.join("app.db")).unwrap();
    std::os::unix::fs::chown(&data, Some(4242), None).unwrap();
    open_data(&root, &inside, true).unwrap();
    assert_eq!(owner(&data), 4242);
}

#[tokio::test]
async fn a_link_on_the_way_to_the_data_folder_is_refused() {
    for level in ["", "apps", "apps/todo", "apps/todo/data"] {
        let Some(m) = machine().map(Machine::with_data) else {
            return;
        };
        // The folder at `level` moves aside, and a link to it takes its place.
        let at = m.root.join(level);
        let at = if level.is_empty() { m.root.clone() } else { at };
        let aside = m.root.parent().unwrap().join("aside");
        std::fs::rename(&at, &aside).unwrap();
        std::os::unix::fs::symlink(&aside, &at).unwrap();
        let before = names(&aside);
        for kind in [Kind::Look, Kind::Trial, Kind::Prepare, Kind::Press] {
            let err = m.run(&m.request(kind, "")).await.unwrap_err();
            assert_eq!(err.code(), 3, "{level} {kind:?}: {err}");
        }
        assert_eq!(names(&aside), before, "{level}");
        // A link that leads nowhere is not a folder that is missing.
        std::fs::remove_file(&at).unwrap();
        std::os::unix::fs::symlink(aside.join("nowhere"), &at).unwrap();
        let err = m.run(&m.request(Kind::Press, "")).await.unwrap_err();
        assert_eq!(err.code(), 3, "{level}: {err}");
        assert!(!aside.join("nowhere").exists(), "{level}");
    }
}

#[tokio::test]
async fn a_link_above_the_workspace_is_the_machines_own() {
    let Some(m) = machine().map(Machine::with_data) else {
        return;
    };
    let above = m.root.parent().unwrap();
    std::os::unix::fs::symlink(above, above.join("way")).unwrap();
    let root = above.join("way/workspace");
    let mut request = m.request(Kind::Press, "");
    let cwd = root.join("apps/todo").to_str().unwrap().to_string();
    request.stdin = String::from_utf8(request.stdin)
        .unwrap()
        .replace(m.app().to_str().unwrap(), &cwd)
        .into_bytes();
    request.cwd = cwd;
    let out = run_with(&m.core, &request, &root).await.unwrap();
    // The core gets the real path: it follows no link.
    assert_eq!(
        state_of(&out)["data folder"],
        m.app().join("data").to_str().unwrap()
    );
}

#[tokio::test]
async fn nothing_is_saved_after_a_check_and_a_look() {
    for kind in ALL {
        let Some(m) = machine().map(Machine::with_data) else {
            return;
        };
        let request = m.request(kind, "");
        let saves = AtomicUsize::new(0);
        let out = run_then_checkpoint(request.only_look, m.run(&request), || async {
            saves.fetch_add(1, Ordering::SeqCst);
            crate::pep::DataCheckpointOutcome::Accepted("m".into())
        })
        .await
        .unwrap();
        let writes = matches!(kind, Kind::Prepare | Kind::Press);
        assert_eq!(
            saves.load(Ordering::SeqCst),
            usize::from(writes),
            "{kind:?}"
        );
        assert_eq!(out.snapshot_written, writes, "{kind:?}");
        assert_eq!(out.snapshot_error, "");
        let picture = m.app().join("data/screen.json");
        assert_eq!(picture.exists(), writes, "{kind:?}");
        if writes {
            let kept: Value = serde_json::from_slice(&std::fs::read(&picture).unwrap()).unwrap();
            assert_eq!(kept, state_of(&out));
            assert_eq!(std::fs::metadata(&picture).unwrap().uid(), agent().0);
        }
    }
}

#[tokio::test]
async fn a_mark_that_does_not_fit_the_kind_is_refused() {
    for kind in ALL {
        let Some(m) = machine() else {
            return;
        };
        let mut request = m.request(kind, "");
        request.only_look = !request.only_look;
        let err = m.run(&request).await.unwrap_err();
        assert_eq!(err.code(), 3, "{kind:?}: {err}");
        assert!(names(&m.root).is_empty(), "{kind:?}");
        assert!(!m.disk().join(".vam").exists(), "{kind:?}");
    }
    // An app with its own program has no such mark: what it writes is saved.
    let dir = tempfile::tempdir().unwrap();
    let request = RunAppHandlerRequest {
        argv: vec!["/bin/true".into()],
        cwd: dir.path().to_str().unwrap().into(),
        only_look: true,
        ..Default::default()
    };
    let err = run_app_handler_in(&request, dir.path()).await.unwrap_err();
    assert_eq!(err.code(), 3, "{err}");
}

#[tokio::test]
async fn a_sample_that_vamd_sends_is_refused_and_makes_nothing() {
    let Some(m) = machine() else {
        return;
    };
    let mut request = m.request(Kind::Prepare, "");
    let text = String::from_utf8(request.stdin).unwrap();
    request.stdin = text
        .replace(r#""kind":"prepare""#, r#""kind":"sample""#)
        .into_bytes();
    let err = m.run(&request).await.unwrap_err();
    assert_eq!(err.code(), 3, "{err}");
    assert!(err.to_string().contains("sample"), "{err}");
    assert!(names(&m.root).is_empty());
}

#[tokio::test]
async fn a_broken_request_is_refused_and_makes_nothing() {
    let Some(m) = machine() else {
        return;
    };
    let good = m.request(Kind::Press, "");
    let root = m.root.to_str().unwrap();
    let text = String::from_utf8(good.stdin.clone()).unwrap();
    let with = |edit: &dyn Fn(&mut RunAppHandlerRequest)| {
        let mut request = good.clone();
        edit(&mut request);
        request
    };
    let requests = [
        with(&|r| r.stdin = b"not a request".to_vec()),
        with(&|r| r.stdin = vec![b' '; MAX_REQUEST_BYTES + 1]),
        with(&|r| r.stdin = text.replace("todo/data", "other/data").into_bytes()),
        with(&|r| r.cwd = "apps/todo".into()),
        with(&|r| r.cwd = "/etc".into()),
        with(&|r| {
            r.cwd = format!("{root}/apps/../..");
            r.stdin = text
                .replace(
                    &format!("{root}/apps/todo/data"),
                    &format!("{}/data", r.cwd),
                )
                .into_bytes();
        }),
        with(&|r| r.snapshot_path = "data/app.db".into()),
    ];
    for request in requests {
        let err = m.run(&request).await.unwrap_err();
        assert_eq!(err.code(), 3, "{}: {err}", request.cwd);
    }
    assert!(names(&m.root).is_empty());
}

/// Whether the process is gone: not there, or a zombie that only waits to be collected.
fn gone(pid: &str) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .map(|stat| {
            stat.rsplit_once(')')
                .is_some_and(|(_, s)| s.trim_start().starts_with('Z'))
        })
        .unwrap_or(true)
}

#[tokio::test]
async fn a_core_that_hangs_is_killed_with_its_group_and_the_next_press_works() {
    let Some(m) = machine().map(Machine::with_data) else {
        return;
    };
    let mut request = m.request(Kind::Press, "HANG");
    request.timeout = Some(prost_types::Duration {
        seconds: 0,
        nanos: 500_000_000,
    });
    let started = Instant::now();
    let out = m.run(&request).await.unwrap();
    let took = started.elapsed();
    assert!(out.timed_out);
    assert_ne!(out.exit_code, 0);
    assert!(!out.snapshot_written);
    // Half a second of its own, and one more before it is killed.
    assert!(took >= Duration::from_millis(1_500), "{took:?}");
    assert!(took < Duration::from_secs(10), "{took:?}");
    let child = std::fs::read_to_string(m.app().join("data/pid")).unwrap();
    for _ in 0..100 {
        if gone(&child) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(gone(&child), "the core is still running");

    let found = m.probe(Kind::Press, "").await;
    assert_eq!(found["write data"], "ok");
}

#[tokio::test]
async fn no_more_than_the_allowed_output_is_read() {
    let Some(m) = machine().map(Machine::with_data) else {
        return;
    };
    for (asked, read) in [(0, MAX_STDOUT_BYTES), (1000, 1000)] {
        let mut request = m.request(Kind::Press, "FLOOD");
        request.max_output_bytes = asked;
        let out = m.run(&request).await.unwrap();
        assert_eq!(out.stdout.len(), read);
        assert!(out.stdout_truncated);
        assert!(!out.snapshot_written);
    }
}

/// FA-R42: code of a hostile author in the core can't reach a process of the same user, start
/// one, or change the mode of a file that Landlock keeps it from writing.
#[tokio::test]
async fn the_core_signals_nothing_starts_nothing_and_changes_no_mode() {
    let Some(m) = machine().map(Machine::with_data) else {
        return;
    };
    let (uid, gid) = agent();
    let mut other = std::process::Command::new("sleep");
    other.arg("60").uid(uid).gid(gid);
    let mut other = other.spawn().unwrap();
    let victim = i64::from(other.id());
    // A file of the agent's user outside the app.
    let outside = m.root.join("notes.md");
    std::fs::write(&outside, "mine").unwrap();
    std::fs::set_permissions(&outside, std::fs::Permissions::from_mode(0o644)).unwrap();
    std::os::unix::fs::chown(&outside, Some(uid), Some(gid)).unwrap();

    let kill = i64::from(libc::SIGKILL);
    let refused: &[(&str, libc::c_long, &[i64])] = &[
        ("kill", libc::SYS_kill, &[victim, kill]),
        ("kill all", libc::SYS_kill, &[victim, 0]),
        ("tkill", libc::SYS_tkill, &[victim, kill]),
        ("tgkill", libc::SYS_tgkill, &[victim, victim, kill]),
        ("sigqueue", libc::SYS_rt_sigqueueinfo, &[victim, 0]),
        ("tgsigqueue", libc::SYS_rt_tgsigqueueinfo, &[victim, victim]),
        ("pidfd_open", libc::SYS_pidfd_open, &[victim]),
        ("pidfd_signal", libc::SYS_pidfd_send_signal, &[-1, kill]),
        // F_SETOWN, F_SETOWN_EX, FIOSETOWN and SIOCSPGRP on its own output.
        ("owner", libc::SYS_fcntl, &[1, 8, victim]),
        ("owner_ex", libc::SYS_fcntl, &[1, 15, 0]),
        ("fioowner", libc::SYS_ioctl, &[1, 0x8901, 0]),
        ("siocpgrp", libc::SYS_ioctl, &[1, 0x8902, 0]),
        ("clone", libc::SYS_clone, &[libc::SIGCHLD as i64]),
        ("setsid", libc::SYS_setsid, &[]),
        ("setpgid", libc::SYS_setpgid, &[0, 0]),
        ("socketpair", libc::SYS_socketpair, &[1, 1]),
        ("setpriority", libc::SYS_setpriority, &[0, victim, 19]),
        ("ioprio_set", libc::SYS_ioprio_set, &[1, victim, 3 << 13]),
        ("setscheduler", libc::SYS_sched_setscheduler, &[victim, 5]),
        ("setparam", libc::SYS_sched_setparam, &[victim]),
        ("setattr", libc::SYS_sched_setattr, &[victim]),
        ("setaffinity", libc::SYS_sched_setaffinity, &[victim]),
        ("fchmod", libc::SYS_fchmod, &[1, 0o777]),
        ("fchown", libc::SYS_fchown, &[1, -1, -1]),
        ("utimensat", libc::SYS_utimensat, &[1]),
        ("fsetxattr", libc::SYS_fsetxattr, &[-1]),
        ("unshare", libc::SYS_unshare, &[0]),
        ("setns", libc::SYS_setns, &[-1]),
        ("prlimit", libc::SYS_prlimit64, &[victim, 7, 0, 0]),
        ("bpf", libc::SYS_bpf, &[-1]),
        ("perf", libc::SYS_perf_event_open, &[0]),
        ("userfaultfd", libc::SYS_userfaultfd, &[0]),
        ("keyctl", libc::SYS_keyctl, &[-1]),
        ("add_key", libc::SYS_add_key, &[0]),
        ("request_key", libc::SYS_request_key, &[0]),
        // `file_setattr`, which `libc` lacks.
        ("file_setattr", 469, &[-1]),
    ];
    let mut marks: String = refused
        .iter()
        .map(|(name, number, args)| {
            let name = name.replace(' ', "_");
            let args: String = args.iter().map(|a| format!(" {a}")).collect();
            format!("!!{name} {number}{args}##")
        })
        .collect();
    marks.push_str(&format!("!!clone3 {}##", libc::SYS_clone3));
    marks.push_str(&format!("!!own_limit {} 0 7##", libc::SYS_prlimit64));
    marks.push_str(&format!("^^{}##", outside.display()));
    let found = m.probe(Kind::Press, &marks).await;

    for (name, ..) in refused {
        let name = name.replace(' ', "_");
        assert_eq!(found[&name], EPERM, "{name}: {found:#}");
    }
    assert_eq!(found["clone3"], libc::ENOSYS.to_string().as_str());
    assert_eq!(found["own_limit"], "ok");
    assert_eq!(found["new process"], EPERM);
    assert_eq!(found["thread"], "ok");
    assert_eq!(found[format!("chmod {}", outside.display())], EPERM);
    let mode = std::fs::metadata(&outside).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o644);
    assert!(other.try_wait().unwrap().is_none(), "the process was ended");
    other.kill().unwrap();
    other.wait().unwrap();
}

/// How `run` starts under the core's locks for `program`: `None` when it did, else the error.
fn start_under(
    run: &Path,
    data: Option<(&std::fs::File, bool)>,
    copy: Option<&std::fs::File>,
    program: &Path,
) -> Option<i32> {
    use std::os::fd::AsFd;
    let fd = data.map(|(file, writable)| (file.as_fd().as_raw_fd(), writable));
    let copy = copy.map(|file| file.as_fd().as_raw_fd());
    let program = program.to_path_buf();
    let mut command = std::process::Command::new(run);
    command.stdin(Stdio::null()).stdout(Stdio::null());
    // SAFETY: the closure makes system calls only, on a descriptor that outlives the start.
    unsafe {
        command.pre_exec(move || {
            crate::landlock::apply_for_core(&CorePolicy {
                program: &program,
                data: fd.map(|(fd, w)| (BorrowedFd::borrow_raw(fd), w)),
                copy: copy.map(|fd| BorrowedFd::borrow_raw(fd)),
            })
        });
    }
    match command.status() {
        Ok(_) => None,
        Err(e) => e.raw_os_error(),
    }
}

#[test]
fn a_lock_that_cannot_be_set_is_an_error() {
    let Some(m) = machine().map(Machine::with_data) else {
        return;
    };
    let core = m.core.as_path();
    let folder = std::fs::File::open(m.app().join("data")).unwrap();
    let file = std::fs::File::open(m.app().join("data/app.db")).unwrap();
    assert_eq!(
        start_under(core, Some((&folder, true)), Some(&folder), core),
        None
    );
    // Only the program that the policy names can be started.
    assert_eq!(
        start_under(core, None, None, Path::new("/bin/true")),
        Some(libc::EACCES)
    );
    // A program that is not there, and a data or copy folder that is a file: the kernel takes no
    // rule, and none is left out.
    assert_eq!(
        start_under(core, None, None, &m.root.join("gone")),
        Some(libc::ENOENT)
    );
    assert_eq!(
        start_under(core, Some((&file, false)), None, core),
        Some(libc::EINVAL)
    );
    assert_eq!(
        start_under(core, Some((&folder, false)), Some(&file), core),
        Some(libc::EINVAL)
    );
}

#[tokio::test]
async fn a_core_that_cannot_be_started_is_machine_unavailable() {
    let Some(m) = machine().map(Machine::with_data) else {
        return;
    };
    let request = m.request(Kind::Press, "");
    let not_a_program = m.app().join("app.blocks");
    for program in [not_a_program, m.root.join("gone")] {
        let err = run_with(&program, &request, &m.root).await.unwrap_err();
        assert_eq!(err.code(), 14, "{err}");
    }
}

#[tokio::test]
async fn only_the_guests_own_vam_app_is_started() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let app = root.join("apps/todo");
    std::fs::create_dir_all(&app).unwrap();
    for name in ["vam-app", "vam:app"] {
        for folder in [&root, &app] {
            let script = folder.join(name);
            std::fs::write(&script, "#!/bin/sh\necho from the workspace\n").unwrap();
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
    let request = RunAppHandlerRequest {
        argv: vec!["vam:app".into()],
        cwd: app.to_str().unwrap().into(),
        stdin: br#"{"files":{},"ask":{"kind":"check"},"limit_ms":5000}"#.to_vec(),
        only_look: true,
        ..Default::default()
    };
    // Beside the test program and in the image there is none, unless this machine has one.
    match run_app_handler_in(&request, &root).await {
        Ok(out) => assert!(!String::from_utf8_lossy(&out.stdout).contains("workspace")),
        Err(e) => assert!(matches!(e.code(), 12 | 14), "{e}"),
    }
    // As an ordinary command, which is all that an older runtime knows, it does not start. That
    // runtime answers 13.
    for argv in [vec!["vam:app", "x"], vec!["vam:app"]] {
        let mut ordinary = request.clone();
        ordinary.argv = argv.iter().map(|a| a.to_string()).collect();
        ordinary.only_look = false;
        ordinary.stdin = Vec::new();
        let err = run_app_handler_with(&ordinary, &root, HandlerSetup::real_press()).await;
        if network_deny_available() {
            assert_eq!(err.unwrap_err().code(), 13);
        }
    }
}

#[tokio::test]
async fn a_guest_without_vam_app_answers_code_12() {
    let dir = tempfile::tempdir().unwrap();
    let request = RunAppHandlerRequest {
        argv: vec!["vam:app".into()],
        cwd: dir.path().to_str().unwrap().into(),
        only_look: true,
        ..Default::default()
    };
    std::env::set_var("VAM_APP_BIN", dir.path().join("vam-app"));
    let answer = run_app_handler_in(&request, dir.path()).await;
    std::env::remove_var("VAM_APP_BIN");
    let err = answer.unwrap_err();
    assert_eq!(err.code(), 12, "{err}");
}

/// DS-R238: an agent may have removed the data in its run. The core would make an empty database
/// that VAM saves, so it is not started.
#[tokio::test]
async fn an_app_with_data_is_not_started_without_its_database() {
    fn no_folder(data: &Path) {
        std::fs::remove_dir_all(data).unwrap();
    }
    fn no_file(data: &Path) {
        std::fs::remove_file(data.join("app.db")).unwrap();
    }
    fn empty_file(data: &Path) {
        std::fs::write(data.join("app.db"), "").unwrap();
    }
    fn link(data: &Path) {
        std::fs::remove_file(data.join("app.db")).unwrap();
        std::fs::write(data.join("other"), "rows").unwrap();
        std::os::unix::fs::symlink("other", data.join("app.db")).unwrap();
    }
    let lost: [fn(&Path); 4] = [no_folder, no_file, empty_file, link];
    for kind in [Kind::Look, Kind::Trial, Kind::Prepare, Kind::Press] {
        for (case, lose) in lost.iter().enumerate() {
            let Some(m) = machine().map(Machine::with_data) else {
                return;
            };
            let data = m.app().join("data");
            lose(&data);
            let before = data.exists().then(|| names(&data));
            let mut request = m.request(kind, "");
            request.has_data = true;
            let saves = AtomicUsize::new(0);
            let error = run_then_checkpoint(request.only_look, m.run(&request), || async {
                saves.fetch_add(1, Ordering::SeqCst);
                crate::pep::DataCheckpointOutcome::Accepted("m".into())
            })
            .await
            .unwrap_err();
            assert_eq!(error.code(), 9, "{kind:?} {case}: {error}");
            assert_eq!(saves.load(Ordering::SeqCst), 0, "{kind:?} {case}");
            let after = data.exists().then(|| names(&data));
            assert_eq!(after, before, "{kind:?} {case}");
        }
        // With its database it runs.
        let Some(m) = machine().map(Machine::with_data) else {
            return;
        };
        let mut request = m.request(kind, "");
        request.has_data = true;
        assert_eq!(m.run(&request).await.unwrap().exit_code, 0, "{kind:?}");
    }
}

/// FA-R72: a trial reads the data folder and writes only in a fresh folder of its own, which the
/// guest names, whatever vamd sent.
#[tokio::test]
async fn a_trial_writes_in_its_copy_folder_and_nowhere_else() {
    let Some(m) = machine().map(Machine::with_data) else {
        return;
    };
    let other = m.root.join("apps/other/data");
    std::fs::create_dir_all(&other).unwrap();
    std::fs::write(other.join("app.db"), "theirs").unwrap();
    // Another copy of the same user, beside the trial's own.
    let beside = m.disk().join(".vam/someone-else");
    std::fs::create_dir_all(&beside).unwrap();
    std::fs::write(beside.join("copy.db"), "theirs").unwrap();
    for path in [
        m.root.join("apps/other"),
        other.clone(),
        other.join("app.db"),
        beside.clone(),
        beside.join("copy.db"),
    ] {
        open_to_all(&path);
    }
    let refused = [
        beside.join("copy.db"),
        beside.clone(),
        m.disk().join(".vam"),
        m.disk().to_path_buf(),
        m.root.clone(),
        m.app(),
        m.app().join("app.blocks"),
        other.join("app.db"),
        PathBuf::from("/etc/passwd"),
        PathBuf::from("/tmp"),
    ];
    let marks: String = refused
        .iter()
        .map(|p| format!("@@{}## ", p.display()))
        .collect();
    let found = m.probe(Kind::Trial, &marks).await;

    for path in &refused {
        let path = path.display();
        assert_eq!(found[format!("read {path}")], EACCES, "read {path}");
        assert_ne!(found[format!("write {path}")], "ok", "write {path}");
    }
    // The guest's own folder: absolute, in `.vam` beside the workspace.
    let copy = found["copy folder"].as_str().unwrap();
    assert!(
        copy.starts_with(m.disk().join(".vam").join("vam-ask-").to_str().unwrap()),
        "{copy}"
    );
    for (what, want) in [
        ("list data", "ok"),
        ("read data", "ok"),
        ("write data", EACCES),
        ("truncate data", EACCES),
        ("create in data", EACCES),
        ("folder in data", EACCES),
        ("101 MiB", EACCES),
        ("tmp", EACCES),
        ("unix", EACCES),
        ("tcp bind", EACCES),
        ("other program", EACCES),
        ("list copy", "ok"),
        ("create in copy", "ok"),
        ("write copy", "ok"),
        ("read copy", "ok"),
        ("truncate copy", "ok"),
        ("remove in copy", "ok"),
        ("folder in copy", EACCES),
        ("101 MiB in copy", "ok"),
        ("257 MiB in copy", EFBIG),
    ] {
        assert_eq!(found[what], want, "{what}: {found:#}");
    }
    assert_ne!(found["move to data"], "ok");
    assert_eq!(names(&m.app().join("data")), ["app.db"]);
    assert_eq!(std::fs::read(m.app().join("data/app.db")).unwrap(), b"rows");
    // Its own folder is gone, the one beside it is not.
    assert_eq!(m.copies(), ["someone-else"]);
}

#[tokio::test]
async fn the_copy_folder_is_the_agents_alone_and_gone_after_a_crash_and_a_kill() {
    let Some(m) = machine().map(Machine::with_data) else {
        return;
    };
    let out = m.run(&m.request(Kind::Trial, "CRASH")).await.unwrap();
    let said = String::from_utf8_lossy(&out.stderr_tail);
    assert!(out.exit_code != 0 && !said.contains("panicked"), "{said}");
    assert!(m.copies().is_empty());

    let mut request = m.request(Kind::Trial, "HANG");
    request.timeout = Some(prost_types::Duration {
        seconds: 0,
        nanos: 500_000_000,
    });
    let out = m.run(&request).await.unwrap();
    assert!(out.timed_out);
    assert!(m.copies().is_empty());

    // A crash of the guest itself leaves one; the next trial removes it.
    let left = m.disk().join(".vam/vam-ask-1-999999");
    std::fs::create_dir(&left).unwrap();
    std::fs::write(left.join("copy.db"), "rows").unwrap();
    m.probe(Kind::Trial, "").await;
    assert!(m.copies().is_empty());
}

#[tokio::test]
async fn a_dropped_trial_is_killed_and_its_copy_folder_removed() {
    let Some(m) = machine().map(Machine::with_data) else {
        return;
    };
    let request = m.request(Kind::Trial, "HANG");
    let mut trial = Box::pin(m.run(&request));
    let copies = m.disk().join(".vam");
    // The core is at work when its child's number is in the copy folder.
    let at_work = async {
        loop {
            for name in std::fs::read_dir(&copies).into_iter().flatten().flatten() {
                let pid = std::fs::read_to_string(name.path().join("pid")).unwrap_or_default();
                if !pid.is_empty() {
                    return (name.path(), pid);
                }
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    let (folder, child) = tokio::select! {
        out = &mut trial => panic!("the trial ended: {out:?}"),
        found = at_work => found,
    };
    let meta = std::fs::symlink_metadata(&folder).unwrap();
    assert_eq!((meta.uid(), meta.gid()), agent());
    assert_eq!(meta.permissions().mode() & 0o777, 0o700);
    // A question about data that comes meanwhile leaves the folder of the trial (UA-R90).
    let question = CopyFolder::new(&m.root).unwrap();
    assert!(folder.join("pid").exists());
    drop(question);

    drop(trial);
    assert!(m.copies().is_empty(), "{:?}", m.copies());
    for _ in 0..100 {
        if gone(&child) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(gone(&child), "the core is still running");
}

/// Only a full disk leaves a trial without a folder, and the core then says that there is no room
/// (FA-R72).
#[test]
fn only_a_full_disk_leaves_a_trial_without_a_folder() {
    let failed = |errno| unless_full::<()>(Err(std::io::Error::from_raw_os_error(errno)));
    for errno in [libc::ENOSPC, libc::EDQUOT] {
        assert!(matches!(failed(errno), Ok(None)), "{errno}");
    }
    for errno in [libc::EACCES, libc::EROFS, libc::EIO, libc::ENOTDIR] {
        let out = failed(errno);
        assert!(
            matches!(out, Err(AppHandlerError::MachineUnavailable(_))),
            "{errno}: {out:?}"
        );
    }
}

/// A folder that can't be made, but not for lack of room, is a fault of the machine and not a
/// trial that had no room (FA-R73).
#[tokio::test]
async fn a_trial_whose_folder_cant_be_made_is_a_fault_of_the_machine() {
    for link in [true, false] {
        let Some(m) = machine().map(Machine::with_data) else {
            return;
        };
        let theirs = m.disk().join("theirs");
        std::fs::create_dir(&theirs).unwrap();
        let copies = m.disk().join(".vam");
        if link {
            std::os::unix::fs::symlink(&theirs, &copies).unwrap();
        } else {
            std::fs::create_dir(&copies).unwrap();
            open_to_all(&copies);
        }
        let out = m.run(&m.request(Kind::Trial, "")).await;
        assert!(
            matches!(out, Err(AppHandlerError::MachineUnavailable(_))),
            "{link}: {out:?}"
        );
        assert!(names(&theirs).is_empty(), "{link}");
    }
}

// ---- the core for a test (FA-R97, FA-R98) -------------------------------------------------------

/// The data folder of a test's copy, as `try_app` makes it: its real path and the opened folder.
struct TestCopy {
    root: PathBuf,
    path: PathBuf,
    folder: OwnedFd,
}

impl Machine {
    /// A copy beside the workspace, with a `tmp` folder that the core may not use.
    fn test_copy(&self) -> TestCopy {
        let root = self.disk().join("scratch");
        let path = root.join("app/data");
        std::fs::create_dir_all(&path).unwrap();
        std::fs::create_dir(root.join("tmp")).unwrap();
        std::fs::write(path.join("app.db"), "copied rows").unwrap();
        for open in [
            &root,
            &root.join("tmp"),
            &root.join("app"),
            &path,
            &path.join("app.db"),
        ] {
            open_to_all(open);
        }
        let folder = std::fs::File::open(&path).unwrap().into();
        TestCopy { root, path, folder }
    }

    async fn test_run(
        &self,
        request: &CoreRequest,
        copy: &TestCopy,
    ) -> Result<RunAppHandlerResponse, AppHandlerError> {
        run_for_test(&self.core, request, Some(&copy.folder), &|_| true).await
    }
}

fn test_request(kind: Kind, copy: &TestCopy, marks: &str) -> CoreRequest {
    let data_folder = copy.path.to_str().unwrap().to_string();
    let ask = match kind {
        Kind::Check => CoreAsk::Check { old: None },
        Kind::Prepare => CoreAsk::Prepare {
            data_folder,
            at: None,
        },
        Kind::Sample => CoreAsk::Sample { data_folder },
        _ => CoreAsk::Press {
            person: None,
            data_folder,
            action: "add".into(),
            values: Map::new(),
            by: None,
            at: None,
        },
    };
    CoreRequest {
        files: [("app.blocks".to_string(), marks.to_string())]
            .into_iter()
            .collect(),
        ask,
        limit_ms: 5_000,
        no_values: false,
    }
}

#[tokio::test]
async fn the_core_of_a_test_reaches_the_copy_and_nothing_else() {
    let Some(machine) = machine().map(Machine::with_data) else {
        return;
    };
    let copy = machine.test_copy();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let real = machine.app().join("data/app.db");
    let beside = [
        real.clone(),
        machine.root.clone(),
        machine.app().join("app.blocks"),
        copy.root.join("tmp"),
    ];
    let mut marks: String = beside
        .iter()
        .map(|p| format!("@@{}##", p.display()))
        .collect();
    marks += &format!("%%{}##", listener.local_addr().unwrap());
    for kind in [Kind::Prepare, Kind::Sample, Kind::Press] {
        let out = machine
            .test_run(&test_request(kind, &copy, &marks), &copy)
            .await
            .unwrap();
        assert!(!out.snapshot_written, "{kind:?}");
        let found = state_of(&out);
        for path in &beside {
            let path = path.display();
            assert_eq!(found[format!("read {path}")], EACCES, "{kind:?} {path}");
            assert_ne!(found[format!("write {path}")], "ok", "{kind:?} {path}");
        }
        for (name, expected) in [
            ("data folder", copy.path.to_str().unwrap()),
            ("list data", "ok"),
            ("read data", "ok"),
            ("write data", "ok"),
            ("create in data", "ok"),
            ("env", "0"),
            ("tcp", EACCES),
            ("tcp bind", EACCES),
            ("unix", EACCES),
            ("folder in data", EACCES),
            ("tmp", EACCES),
            ("other program", EACCES),
            ("300 MiB of memory", "refused"),
            ("descriptors", ""),
        ] {
            assert_eq!(found[name], expected, "{kind:?} {name}");
        }
        assert_eq!(found["uid"], agent().0.to_string());
    }
    // No picture, in the copy or in the workspace.
    assert_eq!(names(&copy.path), ["app.db"]);
    assert_eq!(names(&machine.app().join("data")), ["app.db"]);
    assert_eq!(std::fs::read_to_string(&real).unwrap(), "rows");
}

#[tokio::test]
async fn a_check_in_a_test_reaches_no_data() {
    let Some(machine) = machine().map(Machine::with_data) else {
        return;
    };
    let copy = machine.test_copy();
    let file = copy.path.join("app.db");
    let marks = format!("@@{}##@@{}##", file.display(), copy.path.display());
    // Also when the caller hands the copy's folder to a check.
    let out = machine
        .test_run(&test_request(Kind::Check, &copy, &marks), &copy)
        .await
        .unwrap();
    let found = state_of(&out);
    assert_eq!(found[format!("read {}", file.display())], EACCES);
    assert_eq!(found[format!("write {}", file.display())], EACCES);
    assert_eq!(found[format!("read {}", copy.path.display())], EACCES);
}

#[tokio::test]
async fn a_file_over_100_mib_is_refused_in_a_test_and_not_in_a_press() {
    let Some(machine) = machine().map(Machine::with_data) else {
        return;
    };
    let copy = machine.test_copy();
    let out = machine
        .test_run(&test_request(Kind::Press, &copy, ""), &copy)
        .await
        .unwrap();
    assert_eq!(state_of(&out)["101 MiB"], EFBIG);
    let found = machine.probe(Kind::Press, "").await;
    assert_eq!(found["101 MiB"], "ok");
    assert_eq!(found["257 MiB"], EFBIG);
}

#[tokio::test]
async fn a_test_without_its_lock_or_its_program_starts_no_core() {
    let Some(machine) = machine() else {
        return;
    };
    let copy = machine.test_copy();
    let request = test_request(Kind::Press, &copy, "");
    // A lock on the folder can't be set on a file.
    let file: OwnedFd = std::fs::File::open(copy.path.join("app.db"))
        .unwrap()
        .into();
    let unlocked = run_for_test(&machine.core, &request, Some(&file), &|_| true).await;
    let missing = machine.disk().join("no-vam-app");
    let gone = run_for_test(&missing, &request, Some(&copy.folder), &|_| true).await;
    for result in [unlocked, gone] {
        assert!(
            matches!(result, Err(AppHandlerError::MachineUnavailable(_))),
            "{result:?}"
        );
    }
}

#[tokio::test]
async fn the_core_of_a_test_ends_when_told_when_late_and_when_dropped() {
    let Some(machine) = machine() else {
        return;
    };
    let copy = machine.test_copy();
    let mut request = test_request(Kind::Press, &copy, "SLEEP");

    // The run was stopped before it began.
    let seen = AtomicUsize::new(0);
    let since = Instant::now();
    let out = run_for_test(&machine.core, &request, Some(&copy.folder), &|group| {
        seen.store(group as usize, Ordering::SeqCst);
        false
    })
    .await
    .unwrap();
    assert!(seen.load(Ordering::SeqCst) > 1);
    assert_ne!(out.exit_code, 0);
    assert!(!out.timed_out && since.elapsed() < Duration::from_secs(4));

    // Its time and 1 s.
    request.limit_ms = 200;
    let since = Instant::now();
    let out = machine.test_run(&request, &copy).await.unwrap();
    assert!(out.timed_out);
    let took = since.elapsed();
    assert!(
        took >= Duration::from_millis(1_200) && took < Duration::from_secs(4),
        "{took:?}"
    );

    // Dropped half way: also what it started is gone.
    let request = test_request(Kind::Press, &copy, "HANG");
    let pid = copy.path.join("pid");
    {
        let run = machine.test_run(&request, &copy);
        tokio::pin!(run);
        while !std::fs::read_to_string(&pid).is_ok_and(|text| !text.is_empty()) {
            tokio::select! {
                done = &mut run => panic!("{done:?}"),
                () = tokio::time::sleep(Duration::from_millis(10)) => {}
            }
        }
    }
    let pid = std::fs::read_to_string(&pid).unwrap();
    for _ in 0..100 {
        if gone(&pid) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("process {pid} is still there");
}

#[tokio::test]
async fn the_stand_in_gives_the_answer_that_the_files_ask_for() {
    let Some(machine) = machine() else {
        return;
    };
    let copy = machine.test_copy();
    let marks = "-- ANSWER check {\"ok\":true}##\n\
                 -- ANSWER press {\"ok\":false,\"error\":{\"code\":\"refused\",\"message\":\"a \\\"b\\\"\"}}##\n\
                 -- ANSWER press:add {\"ok\":true,\"state\":{}}##\n\
                 -- ANSWER prepare EXIT 7##\n\
                 -- ANSWER sample SLEEP##\n";
    let said = |kind, mut limit: u64| {
        let mut request = test_request(kind, &copy, marks);
        std::mem::swap(&mut request.limit_ms, &mut limit);
        request
    };
    let text = |out: &RunAppHandlerResponse| String::from_utf8(out.stdout.clone()).unwrap();
    let out = machine
        .test_run(&said(Kind::Check, 5_000), &copy)
        .await
        .unwrap();
    assert_eq!(text(&out), "{\"ok\":true}");
    let out = machine
        .test_run(&said(Kind::Press, 5_000), &copy)
        .await
        .unwrap();
    assert_eq!(text(&out), "{\"ok\":true,\"state\":{}}");
    let mut other = said(Kind::Press, 5_000);
    if let CoreAsk::Press { action, .. } = &mut other.ask {
        *action = "done".into();
    }
    let out = machine.test_run(&other, &copy).await.unwrap();
    let answer: CoreAnswer = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(answer.error.unwrap().message, "a \"b\"");
    let out = machine
        .test_run(&said(Kind::Prepare, 5_000), &copy)
        .await
        .unwrap();
    assert_eq!(out.exit_code, 7);
    let out = machine
        .test_run(&said(Kind::Sample, 100), &copy)
        .await
        .unwrap();
    assert!(out.timed_out);
}

/// What [`split`] gets from a core that printed `answer` and ended with `exit_code`.
fn ran(answer: &Value, exit_code: i32) -> Captured {
    Captured::of(serde_json::to_vec(answer).unwrap(), exit_code)
}

fn picture_in(bytes: Option<Vec<u8>>) -> Option<Value> {
    bytes.map(|bytes| serde_json::from_slice(&bytes).unwrap())
}

#[test]
fn the_picture_of_another_place_is_kept_and_taken_out_of_the_answer() {
    // FA-R261. A press at another place, and a prepare whose record is gone: `ok: false`.
    for ok in [true, false] {
        let answer = serde_json::json!({
            "ok": ok, "state": {"person": 2},
            "core": {"gone": !ok, "picture": {"people": [1]}},
        });
        let mut run = ran(&answer, 0);
        let kept = picture_in(split(&mut run, MAX_STDOUT_BYTES));
        assert_eq!(kept, Some(serde_json::json!({"people": [1]})));
        let sent: Value = serde_json::from_slice(&run.stdout).unwrap();
        assert!(sent["core"].get("picture").is_none(), "{sent}");
        assert_eq!(sent["state"], answer["state"]);
    }
    // Printed by a core that then failed: not kept, and not sent on.
    let mut run = ran(&serde_json::json!({"ok": true, "core": {"picture": {}}}), 1);
    assert_eq!(split(&mut run, MAX_STDOUT_BYTES), None);
    assert!(!String::from_utf8(run.stdout).unwrap().contains("picture"));
}

#[test]
fn without_a_picture_the_state_is_kept_unless_the_old_one_stays() {
    let answer = serde_json::json!({"ok": true, "state": {"items": []}});
    let mut run = ran(&answer, 0);
    let printed = run.stdout.clone();
    assert_eq!(
        picture_in(split(&mut run, MAX_STDOUT_BYTES)),
        Some(serde_json::json!({"items": []}))
    );
    assert_eq!(
        run.stdout, printed,
        "an answer without a picture is as it was"
    );

    let stale = serde_json::json!({"ok": true, "state": {}, "core": {"old_picture": true}});
    assert_eq!(split(&mut ran(&stale, 0), MAX_STDOUT_BYTES), None);
}

#[test]
fn both_parts_at_their_limit_are_read_and_only_the_answer_is_sent() {
    let text = "x".repeat(MAX_STDOUT_BYTES - 100);
    let answer = serde_json::json!({
        "ok": true, "state": {"a": text}, "core": {"picture": {"a": text}},
    });
    let mut run = ran(&answer, 0);
    assert!(run.stdout.len() < MAX_STDOUT_BYTES + PICTURE_ROOM);
    assert!(split(&mut run, MAX_STDOUT_BYTES).is_some());
    assert!(!run.stdout_truncated && run.stdout.len() <= MAX_STDOUT_BYTES);

    // An answer that is too long by itself is cut as before, and leaves no picture.
    let long = serde_json::json!({"ok": true, "state": {"a": "x".repeat(MAX_STDOUT_BYTES)}});
    let mut run = ran(&long, 0);
    assert_eq!(split(&mut run, MAX_STDOUT_BYTES), None);
    assert!(run.stdout_truncated);
    assert_eq!(run.stdout.len(), MAX_STDOUT_BYTES);
}
