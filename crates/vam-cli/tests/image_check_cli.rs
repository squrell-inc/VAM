//! `vam image check` runs on the files alone and names what it refuses.

use std::path::Path;
use std::process::Command;

fn check(dir: &Path) -> (bool, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_vam"))
        .args(["image", "check"])
        .arg(dir)
        .output()
        .expect("vam runs");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    (out.status.success(), text)
}

fn write(dir: &Path, name: &str, body: &str) {
    std::fs::write(dir.join(name), body).expect("write");
}

fn listing(vamfile: &str, lock: bool) -> tempfile::TempDir {
    let d = tempfile::tempdir().expect("tmp");
    write(d.path(), "Vamfile", vamfile);
    if lock {
        write(d.path(), "Vamfile.lock", "{}");
    }
    write(d.path(), "packages.txt", "jq 1.7.1\n");
    write(
        d.path(),
        "image.json",
<<<<<<< HEAD
        r#"{"urn":"urn:vam:image:acme.example/acme/jq-box","version":"1.0.0","description":"jq","runtimes":[]}"#,
=======
        r#"{"name":"acme/jq-box","version":"1.0.0","description":"jq","runtimes":[]}"#,
>>>>>>> 5604305ef49cf0fdd4faf0db09b127483a95cc32
    );
    d
}

#[test]
fn a_valid_listing_passes() {
    let d = listing(
        "# syntax=vamfile-lite/1\nFROM vam/base:2\nPACKAGES apt jq\nTEST jq --version\n",
        true,
    );
    let (ok, text) = check(d.path());
    assert!(ok, "{text}");
    assert!(text.contains("ok: acme/jq-box 1.0.0"), "{text}");
}

#[test]
fn a_run_step_fails_naming_the_directive() {
    let d = listing(
        "# syntax=vamfile-lite/1\nFROM vam/base:2\nRUN apt-get install jq\nTEST true\n",
        true,
    );
    let (ok, text) = check(d.path());
    assert!(!ok);
    assert!(text.contains("`RUN` is not allowed"), "{text}");
}

#[test]
fn a_missing_lock_fails_naming_the_lock() {
    let d = listing(
        "# syntax=vamfile-lite/1\nFROM vam/base:2\nPACKAGES apt jq\nTEST true\n",
        false,
    );
    let (ok, text) = check(d.path());
    assert!(!ok);
    assert!(text.contains("Vamfile.lock is missing"), "{text}");
}
