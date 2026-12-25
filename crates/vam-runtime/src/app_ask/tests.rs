use std::os::unix::fs::PermissionsExt;

use tempfile::TempDir;

use super::*;

/// A workspace with one app, and a shell script in the place of `vam-ask`.
struct Machine {
    dir: TempDir,
    program: PathBuf,
}

/// Finds the folder for copies in the request and leaves a file in it.
const LOOK: &str = r#"
request=$(cat)
copies=$(printf '%s' "$request" | sed 's/.*"copy_folder":"\([^"]*\)".*/\1/')
echo x > "$copies/copy.db"
"#;
const ANSWER: &str = r#"echo '{"rows":{"columns":["n"],"rows":[[1]],"cut":false}}'"#;

impl Machine {
    fn new(script: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        // A test that runs as root starts the script as the agent's user.
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::create_dir_all(dir.path().join("workspace/apps/a")).unwrap();
        let program = dir.path().join("vam-ask");
        std::fs::write(&program, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        Machine { dir, program }
    }

    fn workspace(&self) -> PathBuf {
        self.dir.path().join("workspace")
    }

    fn request(&self) -> AskAppDataRequest {
        AskAppDataRequest {
            cwd: self.workspace().join("apps/a").display().to_string(),
            data_folder: "data".into(),
            query: "SELECT 'secret words'".into(),
            ..Default::default()
        }
    }

    async fn ask(&self) -> Result<AskAnswer, AskError> {
        let answer = ask_with(&self.program, &self.request(), &self.workspace()).await?;
        Ok(serde_json::from_slice(&answer.answer_json).unwrap())
    }

    fn copies(&self) -> usize {
        std::fs::read_dir(self.dir.path().join(".vam")).map_or(0, |entries| entries.count())
    }
}

/// Unlike one of the test's own, a script that was just written can still be open for writing in a
/// child that another test forked; starting it then fails, so ask again.
async fn ask(machine: &Machine) -> AskAnswer {
    for _ in 0..50 {
        match machine.ask().await {
            Err(AskError::Internal(e)) if e.contains("Text file busy") => {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            answer => return answer.unwrap(),
        }
    }
    panic!("the script stayed busy")
}

#[tokio::test]
async fn the_request_goes_to_the_input_and_the_folder_is_gone_after() {
    let machine = Machine::new(&format!(
        r#"{LOOK}
        case "$request$*" in *"secret words"*) ;; *) exit 9 ;; esac
        [ $# -eq 0 ] || exit 8
        [ -z "$HOME" ] || exit 7
        {ANSWER}"#
    ));
    let AskAnswer::Rows(rows) = ask(&machine).await else {
        panic!("no rows")
    };
    assert_eq!(rows.rows, [[serde_json::json!(1)]]);
    assert_eq!(machine.copies(), 0);
}

#[tokio::test]
async fn a_program_that_fails_leaves_no_folder() {
    for (end, says) in [
        ("exit 3", "exit code 3"),
        ("kill -9 $$", "signal 9"),
        ("echo junk", "exit code 0"),
    ] {
        let machine = Machine::new(&format!("{LOOK}\n{end}"));
        let AskAnswer::Stopped(stopped) = ask(&machine).await else {
            panic!("{end}: an answer")
        };
        assert_eq!(stopped.why, Stop::Sqlite);
        assert!(stopped.detail.contains(says), "{}", stopped.detail);
        assert_eq!(machine.copies(), 0, "{end}");
    }
}

/// Whether any process still has `mark` in its command line.
fn runs(mark: &str) -> bool {
    std::fs::read_dir("/proc").unwrap().flatten().any(|p| {
        std::fs::read(p.path().join("cmdline"))
            .is_ok_and(|line| String::from_utf8_lossy(&line).contains(mark))
    })
}

#[tokio::test]
async fn a_program_past_its_time_is_killed_with_its_children() {
    let machine = Machine::new(&format!("{LOOK}\nsleep 71.31 & sleep 71.31"));
    let started = Instant::now();
    let mut req = machine.request();
    req.timeout = Some(prost_types::Duration {
        seconds: 0,
        nanos: 300_000_000,
    });
    let answer = loop {
        match ask_with(&machine.program, &req, &machine.workspace()).await {
            Err(AskError::Internal(e)) if e.contains("Text file busy") => {}
            answer => break answer.unwrap(),
        }
    };
    let answer: AskAnswer = serde_json::from_slice(&answer.answer_json).unwrap();
    assert_eq!(answer, AskAnswer::Stopped(Stop::OutOfTime.into()));
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(machine.copies(), 0);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!runs("sleep\u{0}71.31"));
}

#[tokio::test]
async fn an_abandoned_question_ends_and_leaves_nothing() {
    let machine = Machine::new(&format!("{LOOK}\nsleep 72.32 & sleep 72.32"));
    for _ in 0..50 {
        if tokio::time::timeout(Duration::from_millis(400), machine.ask())
            .await
            .is_err()
        {
            break;
        }
    }
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!runs("sleep\u{0}72.32"));
    assert_eq!(machine.copies(), 0);
}

#[tokio::test]
async fn the_next_question_removes_what_a_crash_left() {
    let machine = Machine::new(&format!("cat > /dev/null\n{ANSWER}"));
    let left = machine.dir.path().join(".vam/vam-ask-1-99");
    std::fs::create_dir_all(&left).unwrap();
    std::fs::write(left.join("copy.db"), "x").unwrap();
    let other = machine.dir.path().join(".vam/something");
    std::fs::write(&other, "x").unwrap();
    ask(&machine).await;
    assert!(!left.exists());
    assert!(other.exists(), "only folders of vam-ask are removed");
}

/// The agent may put a link where the folder goes: nothing is made or removed behind it.
#[tokio::test]
async fn a_link_in_the_place_of_the_folder_is_not_followed() {
    let machine = Machine::new(&format!(
        r#"case "$(cat)" in *'"copy_folder":null'*) {ANSWER} ;; esac"#
    ));
    let outside = tempfile::tempdir().unwrap();
    std::fs::create_dir(outside.path().join("vam-ask-1-1")).unwrap();
    std::os::unix::fs::symlink(outside.path(), machine.dir.path().join(".vam")).unwrap();
    assert!(matches!(ask(&machine).await, AskAnswer::Rows(_)));
    assert!(outside.path().join("vam-ask-1-1").exists());
}

#[tokio::test]
async fn a_folder_outside_the_workspace_is_refused() {
    let machine = Machine::new(ANSWER);
    let req = AskAppDataRequest {
        cwd: "/etc".into(),
        ..machine.request()
    };
    let refused = ask_with(&machine.program, &req, &machine.workspace()).await;
    assert_eq!(refused.unwrap_err().code(), 3);
}

/// UA-R99: `VAM_ASK_BIN` when it is set, and only it; then beside the runtime's own program; then
/// the image's path.
#[test]
fn the_program_is_looked_for_in_three_places() {
    let dir = tempfile::tempdir().unwrap();
    let given = dir.path().join("given");
    let image = dir.path().join("image");
    let image_path = image.to_str().unwrap();
    // Names of this test alone: other tests run beside it.
    const ENV: &str = "VAM_TEST_HELPER_BIN";
    const NAME: &str = "vam-test-helper-beside";
    let beside = std::env::current_exe().unwrap().with_file_name(NAME);
    let find = || crate::docs::find_helper(ENV, NAME, image_path);

    assert_eq!(find(), None);
    std::fs::write(&image, "").unwrap();
    assert_eq!(find(), Some(image.clone()));
    std::fs::write(&beside, "").unwrap();
    let found = find();
    std::env::set_var(ENV, &given);
    let named_but_gone = find();
    std::fs::write(&given, "").unwrap();
    let named = find();
    std::env::remove_var(ENV);
    std::fs::remove_file(&beside).unwrap();
    assert_eq!(found, Some(beside));
    assert_eq!(named_but_gone, None);
    assert_eq!(named, Some(given));
}

#[tokio::test]
async fn a_link_to_another_app_is_not_followed() {
    let machine = Machine::new(ANSWER);
    assert!(matches!(ask(&machine).await, AskAnswer::Rows(_)));
    let apps = machine.workspace().join("apps");
    std::fs::rename(apps.join("a"), apps.join("b")).unwrap();
    std::os::unix::fs::symlink("b", apps.join("a")).unwrap();
    assert_eq!(ask(&machine).await, AskAnswer::Stopped(Stop::NoFile.into()));
}

#[tokio::test]
async fn a_folder_that_others_can_write_in_is_neither_used_nor_emptied() {
    let machine = Machine::new(ANSWER);
    let vam = machine.dir.path().join(".vam");
    std::fs::create_dir_all(vam.join("vam-ask-old/workspace")).unwrap();
    std::fs::set_permissions(&vam, std::fs::Permissions::from_mode(0o777)).unwrap();
    ask(&machine).await;
    assert!(vam.join("vam-ask-old/workspace").is_dir());
    assert_eq!(machine.copies(), 1);
}

#[test]
fn a_machine_without_the_program_answers_like_one_that_does_not_know_the_request() {
    assert_eq!(AskError::NoProgram.code(), 12);
}
