//! The real builder: a Firecracker microVM with no network device that boots the `FROM`
//! image's root filesystem (read-only, as for every VM) with the work disk as `/dev/vdb`.
//! Guest init sees `vam_image_build=1`, installs the staged packages into the work disk through
//! a chroot, writes the result next to them and powers off (`vam-runtime`, `pid1.rs`). The host
//! reads the result back out of the disk.
//!
//! Only the microVM lane can run this; the host pipeline around it is tested with a fake driver.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use super::build::GUEST_DEBS;
use super::driver::{BuildDriver, BuildError, BuilderJob, BuilderReport, TestJob, TestReport};
use crate::VmmFactory;

/// The builder VM's guest CID. It has no host listener, so nothing connects; it only has to be
/// valid and distinct from a running session's.
const BUILDER_CID: u32 = 4;

pub struct FirecrackerDriver {
    pub vmm_factory: VmmFactory,
    pub kernel: PathBuf,
    /// Root filesystem of the `FROM` image (shared, read-only).
    pub from_rootfs: PathBuf,
    /// A name for this build's VM, unique among running VMs.
    pub vm_id: String,
    /// Set on a jailed node (the jail's uid and gid): the disk a VM wrote is taken back to root.
    pub jail_owner: Option<(u32, u32)>,
}

impl FirecrackerDriver {
    /// Boots one VM with `rootfs` as its root, `data` as `/dev/vdb` and `flag` on the kernel
    /// command line, and waits for the guest to power off. No network device is ever added.
    fn boot_and_wait(
        &self,
        rootfs: &Path,
        data: &Path,
        flag: &str,
        limits: &super::driver::Limits,
    ) -> Result<(), BuildError> {
        let fail =
            |what: &str, e: &dyn std::fmt::Display| BuildError::Builder(format!("{what}: {e}"));
        let mut vmm = (self.vmm_factory)(&self.vm_id, BUILDER_CID);
        vmm.spawn().map_err(|e| fail("starting the VMM", &e))?;
        let config = vam_core::MicroVmConfigBuilder::new()
            .with_kernel(self.kernel.clone())
            .with_rootfs(rootfs.to_path_buf())
            .with_limits(limits.vcpu, limits.mem_mib as usize)
            .with_guest_cid(BUILDER_CID)
            .with_boot_arg(&format!(
                "instance_id={} cid={BUILDER_CID} clocksource=kvm-clock {flag}",
                self.vm_id
            ))
            .with_data_drive(data.to_path_buf())
            .build()
            .map_err(|e| fail("configuring the VM", &e))?;
        vmm.configure_hardware(&config, None)
            .map_err(|e| fail("configuring the VM", &e))?;
        vmm.start_instance(None)
            .map_err(|e| fail("booting the VM", &e))?;

        // The guest powers off when it is done; the VMM process exits with it.
        let pid = vmm.get_pid();
        let deadline = Instant::now() + Duration::from_secs(limits.timeout_secs);
        let mut timed_out = false;
        while pid.is_some_and(vam_core::jail::process_alive) {
            if Instant::now() >= deadline {
                timed_out = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        let _ = vmm.shutdown();
        vmm.cleanup_after_exit();
        if timed_out {
            return Err(BuildError::Timeout(limits.timeout_secs));
        }
        if self.jail_owner.is_some() {
            // The jailed VMM wrote the disk as the jail uid; give it back to root (the node's
            // owner), as the golden bake does, so the next VM may use it as a read-only asset.
            vam_core::jail::reclaim_owned(data, 0, 0)
                .map_err(|e| fail("taking the disk back from the jail", &e))?;
        }
        Ok(())
    }
}

impl BuildDriver for FirecrackerDriver {
    fn run(&self, job: &BuilderJob<'_>) -> Result<BuilderReport, BuildError> {
        self.boot_and_wait(
            &self.from_rootfs,
            job.work_image,
            "vam_image_build=1",
            job.limits,
        )?;
        read_result(job.work_image)
    }

    fn test(&self, job: &TestJob<'_>) -> Result<TestReport, BuildError> {
        self.boot_and_wait(job.rootfs, job.test_disk, "vam_image_test=1", job.limits)?;
        read_test_result(job.test_disk)
    }
}

/// Runs one read-only debugfs command on the disk.
fn debugfs(image: &Path, command: &str) -> Option<String> {
    let out = Command::new("debugfs")
        .args(["-R", command])
        .arg(image)
        .stderr(Stdio::null())
        .output()
        .ok()?;
    // debugfs exits 0 and prints nothing to stdout for a file that is not there.
    (out.status.success() && !out.stdout.is_empty())
        .then(|| String::from_utf8_lossy(&out.stdout).to_string())
}

/// Reads what the guest left in `/var/cache/vam-build`, then removes it from the disk: the
/// result files are not part of the image.
pub fn read_result(image: &Path) -> Result<BuilderReport, BuildError> {
    let get = |name: &str| debugfs(image, &format!("cat /{GUEST_DEBS}/{name}"));
    let code = get("exit-code")
        .map(|c| c.trim().to_string())
        .ok_or_else(|| {
            BuildError::Builder("the builder left no result (it did not finish)".into())
        })?;
    if code != "0" {
        let log = get("build.log").unwrap_or_default();
        let tail: Vec<&str> = log.lines().rev().take(15).collect();
        let tail: Vec<&str> = tail.into_iter().rev().collect();
        return Err(BuildError::Builder(format!(
            "the install exited with {code}: {}",
            tail.join(" | ")
        )));
    }
    let installed = parse_installed(&get("installed.txt").unwrap_or_default());
    for name in ["exit-code", "installed.txt", "build.log"] {
        let _ = Command::new("debugfs")
            .args(["-w", "-R", &format!("rm /{GUEST_DEBS}/{name}")])
            .arg(image)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    Ok(BuilderReport { installed })
}

/// Reads what the test guest left on its disk.
pub fn read_test_result(disk: &Path) -> Result<TestReport, BuildError> {
    let get = |name: &str| debugfs(disk, &format!("cat /{name}"));
    let code = get("exit-code")
        .and_then(|c| c.trim().parse::<i32>().ok())
        .ok_or_else(|| BuildError::Builder("the test VM left no result".into()))?;
    Ok(TestReport {
        exit_code: code,
        log: get("test.log").unwrap_or_default(),
        installed: parse_installed(&get("installed.txt").unwrap_or_default()),
    })
}

/// A small ext4 disk holding `test.sh`, the recipe's `TEST` command. The command is the
/// author's own and runs only in the network-less test VM.
pub fn make_test_disk(path: &Path, command: &str) -> Result<(), BuildError> {
    let io = |e: std::io::Error| BuildError::Builder(format!("making the test disk: {e}"));
    let dir = path.with_extension("src");
    std::fs::create_dir_all(&dir).map_err(io)?;
    std::fs::write(dir.join("test.sh"), format!("set -e\n{command}\n")).map_err(io)?;
    let out = Command::new("mke2fs")
        .args([
            "-q",
            "-F",
            "-t",
            "ext4",
            "-O",
            "^has_journal",
            "-N",
            "64",
            "-d",
        ])
        .arg(&dir)
        .arg(path)
        .arg("8M")
        .output()
        .map_err(io)?;
    let _ = std::fs::remove_dir_all(&dir);
    if !out.status.success() {
        return Err(BuildError::Builder(format!(
            "making the test disk: {}",
            String::from_utf8_lossy(&out.stderr)
        )));
    }
    Ok(())
}

/// `name version` lines from `dpkg-query`.
pub fn parse_installed(text: &str) -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> = text
        .lines()
        .filter_map(|l| {
            let (n, ver) = l.split_once(' ')?;
            Some((n.to_string(), ver.trim().to_string()))
        })
        .collect();
    v.sort();
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dpkg_query_lines_are_read_and_sorted() {
        assert_eq!(
            parse_installed("libjq1 1.7.1-6\nbash 5.2.37-2\nbad-line\n"),
            vec![
                ("bash".to_string(), "5.2.37-2".to_string()),
                ("libjq1".to_string(), "1.7.1-6".to_string())
            ]
        );
    }

    fn disk_with(files: &[(&str, &str)]) -> Option<(tempfile::TempDir, PathBuf)> {
        let d = tempfile::tempdir().ok()?;
        let tree = d.path().join("tree");
        std::fs::create_dir_all(tree.join(GUEST_DEBS)).ok()?;
        for (n, c) in files {
            std::fs::write(tree.join(GUEST_DEBS).join(n), c).ok()?;
        }
        let img = d.path().join("d.ext4");
        std::fs::File::create(&img).ok()?.set_len(8 << 20).ok()?;
        Command::new("mke2fs")
            .args(["-q", "-F", "-N", "128", "-d"])
            .arg(&tree)
            .arg(&img)
            .stderr(Stdio::null())
            .status()
            .ok()?
            .success()
            .then_some(())?;
        Some((d, img))
    }

    #[test]
    fn a_finished_build_is_read_back_and_its_result_files_removed() {
        let Some((_d, img)) = disk_with(&[
            ("exit-code", "0"),
            ("installed.txt", "jq 1.7.1-6\n"),
            ("build.log", "ok\n"),
        ]) else {
            eprintln!("e2fsprogs missing: skipped");
            return;
        };
        let r = read_result(&img).expect("report");
        assert_eq!(r.installed, vec![("jq".to_string(), "1.7.1-6".to_string())]);
        assert!(debugfs(&img, &format!("cat /{GUEST_DEBS}/exit-code")).is_none_or(|s| s.is_empty()));
    }

    #[test]
    fn a_failed_install_carries_the_log_tail() {
        let Some((_d, img)) = disk_with(&[("exit-code", "1"), ("build.log", "a\ndpkg: error\n")])
        else {
            return;
        };
        let e = read_result(&img).expect_err("failed");
        assert!(e.to_string().contains("dpkg: error"), "{e}");
    }

    #[test]
    fn no_result_means_the_builder_did_not_finish() {
        let Some((_d, img)) = disk_with(&[]) else {
            return;
        };
        let e = read_result(&img).expect_err("no result");
        assert!(e.to_string().contains("did not finish"), "{e}");
    }
}
