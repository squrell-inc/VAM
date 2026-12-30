//! Source-level guards for the process-guest boundary. They run in every build
//! (default and `process-guest`) and read the repository as text.

use std::path::{Path, PathBuf};

fn rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rs_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

const FORBIDDEN_BUILD_FLAGS: [&str; 3] = ["process-guest", "--features", "--all-features"];

#[test]
fn build_guest_script_builds_the_default_guest() {
    // build-guest.sh is the one place that compiles the guest init.
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/release/build-guest.sh");
    let text = std::fs::read_to_string(&script).unwrap();
    for forbidden in FORBIDDEN_BUILD_FLAGS {
        assert!(
            !text.contains(forbidden),
            "build-guest.sh must not contain {forbidden:?}: the rootfs guest is the default build"
        );
    }
    assert!(
        text.contains("--bin vam-runtime"),
        "build-guest.sh builds vam-runtime"
    );
}

#[test]
fn rootfs_build_scripts_call_build_guest_and_never_enable_process_guest() {
    let scripts = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts");
    let mut seen = 0;
    for entry in std::fs::read_dir(&scripts).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if !(name.starts_with("build-rootfs") && name.ends_with(".sh")) {
            continue;
        }
        seen += 1;
        let text = std::fs::read_to_string(&path).unwrap();
        for forbidden in FORBIDDEN_BUILD_FLAGS {
            assert!(
                !text.contains(forbidden),
                "{name} must not contain {forbidden:?}: the rootfs guest is the default build"
            );
        }
        assert!(
            text.contains("release/build-guest.sh"),
            "{name} builds the guest init through scripts/release/build-guest.sh"
        );
    }
    assert!(seen >= 2, "found the rootfs scripts");
}

#[test]
fn machine_wide_actions_live_only_in_the_pid1_init() {
    // Everything that acts on the whole machine is in guest_init/pid1.rs, which
    // the process-guest feature compiles out.
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    rs_files(&src, &mut files);
    let forbidden = [
        "libc::reboot",
        "libc::kill(-1",
        "libc::umount",
        "libc::mount(",
        "libc::clock_settime",
        "\"/dev/urandom\"",
        "\"/bin/busybox\"",
        "bring_up_loopback",
    ];
    for file in files {
        if file.ends_with("guest_init/pid1.rs") {
            continue;
        }
        let text = without_allowed(&file, &std::fs::read_to_string(&file).unwrap());
        for f in forbidden {
            assert!(
                !text.contains(f),
                "{} contains {f:?}; machine-wide actions belong in guest_init/pid1.rs",
                file.display()
            );
        }
    }
}

/// The one line outside pid1.rs that may name a forbidden thing. It only lets the core of an app
/// read the device (`ACCESS_FS_READ_FILE` in a Landlock rule): it writes nothing, so it does not
/// reseed or change anything for the machine.
const READ_ONLY_URANDOM: &str = "add_file(c\"/dev/urandom\", ACCESS_FS_READ_FILE)?;";

/// `text` of `file` without that line: the first such line of `src/landlock.rs` only.
fn without_allowed(file: &Path, text: &str) -> String {
    let mut allowed = file.ends_with("src/landlock.rs");
    let lines: Vec<&str> = text
        .lines()
        .filter(|line| {
            let skip = allowed && line.trim() == READ_ONLY_URANDOM;
            allowed &= !skip;
            !skip
        })
        .collect();
    lines.join("\n")
}

#[test]
fn the_exception_is_one_line_of_one_file() {
    let landlock = Path::new("x/src/landlock.rs");
    let line = format!("    {READ_ONLY_URANDOM}\n");
    let left = |file: &Path, text: &str| without_allowed(file, text).contains("/dev/urandom\"");
    assert!(!left(landlock, &line));
    assert!(left(Path::new("x/src/other.rs"), &line));
    assert!(left(landlock, &line.repeat(2)));
    assert!(left(landlock, &line.replace("READ_FILE", "WRITE_FILE")));
    assert!(left(landlock, &line.replace('\n', " // and more\n")));
}

#[test]
fn no_guest_code_outside_tests_binds_a_wildcard_address() {
    // The microVM proxy used to fall back to a wildcard bind. Neither build binds
    // one now: the proxy listens on loopback or its unix socket only. Test modules
    // sit at the end of each file, so everything from `#[cfg(test)]` on is skipped.
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    rs_files(&src, &mut files);
    assert!(!files.is_empty());
    for file in files {
        let text = std::fs::read_to_string(&file).unwrap();
        let production = text.split("#[cfg(test)]").next().unwrap();
        for forbidden in [
            "0.0.0.0:3128",
            "\"0.0.0.0",
            "\"[::]",
            "Ipv4Addr::UNSPECIFIED",
            "Ipv6Addr::UNSPECIFIED",
        ] {
            assert!(
                !production.contains(forbidden),
                "{} names a wildcard address ({forbidden:?}); the guest proxy listens on loopback or its unix socket only",
                file.display()
            );
        }
    }
}
