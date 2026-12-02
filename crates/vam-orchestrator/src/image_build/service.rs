//! The node's build queue: one image build at a time, each ending admitted or failed. A build
//! that finds the queue busy waits its turn. While it waits or runs, `status.images` shows the
//! image as `building`; if it fails it shows `failed` until the next attempt.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use vam_spec::image_lock::ImageLock;

use super::admit;
use super::build::{BuiltImage, ImageBuildError};
use super::driver::{BuildDriver, Limits, TestJob};
use super::firecracker::make_test_disk;
use crate::node_base::{clear_build_state, set_build_failed, set_build_state};

/// Held for the length of a build: the queue of one.
static QUEUE: Mutex<()> = Mutex::new(());

pub struct Admission<'a> {
    /// The image's name as `status.images` shows it, `ns/name:major`.
    pub name: &'a str,
    pub version: &'a str,
    pub runtimes: &'a [(String, String)],
    /// `(min vCPU, min memory MiB)` from the recipe's `VM` line.
    pub vm: (Option<u32>, Option<u32>),
    pub lock: &'a ImageLock,
    pub images_dir: &'a Path,
    /// The recipe's `TEST` command, run in a fresh VM with no network before admission.
    pub test: Option<&'a str>,
    pub driver: &'a dyn BuildDriver,
    pub limits: &'a Limits,
}

/// Runs `build` once the queue is free, checks what the builder installed against the lock and
/// installs the image. Returns the image's folder, or why it was not admitted.
pub(crate) fn run_queued<F>(a: &Admission<'_>, build: F) -> Result<PathBuf, String>
where
    F: FnOnce() -> Result<BuiltImage, ImageBuildError>,
{
    set_build_state(a.name, a.version, "queued");
    let _turn = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    set_build_state(a.name, a.version, "building");
    let result = admit_one(a, build);
    match &result {
        Ok(_) => clear_build_state(a.name),
        Err(e) => set_build_failed(a.name, a.version, e),
    }
    result
}

fn admit_one<F>(a: &Admission<'_>, build: F) -> Result<PathBuf, String>
where
    F: FnOnce() -> Result<BuiltImage, ImageBuildError>,
{
    let built = build().map_err(|e| e.to_string())?;
    let mut installed = built.report.installed.clone();
    if let Some(command) = a.test {
        let disk = built.rootfs.with_file_name("test.ext4");
        make_test_disk(&disk, command).map_err(|e| e.to_string())?;
        let report = a
            .driver
            .test(&TestJob {
                rootfs: &built.rootfs,
                test_disk: &disk,
                limits: a.limits,
            })
            .map_err(|e| e.to_string())?;
        if report.exit_code != 0 {
            let tail: Vec<&str> = report.log.lines().rev().take(15).collect();
            let tail: Vec<&str> = tail.into_iter().rev().collect();
            return Err(format!(
                "the image's TEST exited with {}: {}",
                report.exit_code,
                tail.join(" | ")
            ));
        }
        // What the booted image reports is the truth the lock is compared with.
        installed = report.installed;
    }
    let problems = admit::compare(&installed, a.lock);
    if !problems.is_empty() {
        return Err(format!(
            "the built image does not match its lock: {}",
            problems.join("; ")
        ));
    }
    admit::install(
        a.images_dir,
        a.name,
        a.version,
        a.runtimes,
        a.vm,
        &built.rootfs,
    )
    .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image_build::driver::{BuilderReport, FakeDriver, TestReport};
    use vam_spec::image_lock::{AptLock, AptPackage, SCHEMA};

    fn lock() -> ImageLock {
        ImageLock {
            schema: SCHEMA.into(),
            recipe_hash: "x".into(),
            apt: Some(AptLock {
                suite: "trixie".into(),
                snapshot: "20261101T000000Z".into(),
                in_release_sha256: "a".repeat(64),
                packages: vec![AptPackage {
                    name: "jq".into(),
                    version: "1.7".into(),
                    arch: "amd64".into(),
                    filename: "pool/main/j/jq.deb".into(),
                    sha256: "b".repeat(64),
                    size: 1,
                }],
            }),
            pip: vec![],
            npm: vec![],
        }
    }

    fn built(dir: &Path, installed: Vec<(String, String)>) -> BuiltImage {
        let rootfs = dir.join("work.ext4");
        std::fs::write(&rootfs, b"img").unwrap();
        BuiltImage {
            rootfs,
            sbom: dir.join("sbom.json"),
            report: BuilderReport { installed },
        }
    }

    #[test]
    fn a_matching_build_is_installed_and_a_mismatch_is_failed() {
        let dir = tempfile::tempdir().unwrap();
        let images = dir.path().join("images");
        std::fs::create_dir(&images).unwrap();
        let l = lock();
        let driver = FakeDriver::default();
        let limits = Limits::default();
        let a = Admission {
            name: "zz/svc-test:1",
            version: "1.0.0",
            runtimes: &[],
            vm: (None, None),
            lock: &l,
            images_dir: &images,
            test: None,
            driver: &driver,
            limits: &limits,
        };
        let bad = run_queued(&a, || Ok(built(dir.path(), vec![])));
        assert!(bad.unwrap_err().contains("jq 1.7 is locked"));
        assert!(crate::node_base::report_images()
            .iter()
            .any(|i| i.name == a.name
                && i.state == "failed"
                && i.error.contains("jq 1.7 is locked")));
        let ok = run_queued(&a, || {
            Ok(built(dir.path(), vec![("jq".into(), "1.7".into())]))
        })
        .unwrap();
        assert!(ok.join("rootfs.ext4").exists());
        assert!(!crate::node_base::report_images()
            .iter()
            .any(|i| i.name == a.name));
    }

    #[test]
    fn a_failing_test_keeps_the_image_out_and_the_vm_list_is_what_is_compared() {
        let dir = tempfile::tempdir().unwrap();
        let images = dir.path().join("images");
        std::fs::create_dir(&images).unwrap();
        let l = lock();
        let limits = Limits::default();
        let failing = FakeDriver {
            test_report: Some(TestReport {
                exit_code: 3,
                log: "boom\n".into(),
                installed: vec![],
            }),
            ..Default::default()
        };
        let a = Admission {
            name: "zz/svc-test2:1",
            version: "1.0.0",
            runtimes: &[],
            vm: (None, None),
            lock: &l,
            images_dir: &images,
            test: Some("jq --version"),
            driver: &failing,
            limits: &limits,
        };
        let e = run_queued(&a, || {
            Ok(built(dir.path(), vec![("jq".into(), "1.7".into())]))
        })
        .unwrap_err();
        assert!(e.contains("exited with 3") && e.contains("boom"), "{e}");
        assert_eq!(std::fs::read_dir(&images).unwrap().count(), 0);
    }
}
