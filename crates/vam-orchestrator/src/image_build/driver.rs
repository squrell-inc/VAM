//! What actually runs the install. The builder is behind a trait so the host pipeline is tested
//! with a fake; the Firecracker driver (a microVM with no network device, booting the work disk)
//! can only be proven on the microVM lane.

use std::path::Path;

#[derive(Debug, Clone)]
pub struct Limits {
    pub vcpu: u8,
    pub mem_mib: u32,
    pub timeout_secs: u64,
    /// Size of the work disk (the 4 GiB work quota).
    pub work_bytes: u64,
    /// The built image may not be larger than this (the 2 GiB image cap).
    pub image_max_bytes: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            vcpu: 2,
            mem_mib: 2048,
            timeout_secs: 20 * 60,
            work_bytes: 4 << 30,
            image_max_bytes: 2 << 30,
        }
    }
}

impl Limits {
    /// The defaults with `VAMD_IMAGE_BUILD_VCPU`, `_MEM_MIB`, `_TIMEOUT_SECS`, `_WORK_BYTES` and
    /// `_IMAGE_MAX_BYTES` applied. A value that is not a positive number is ignored.
    pub fn from_env() -> Self {
        Self::from_lookup(|k| std::env::var(k).ok())
    }

    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Self {
        let num = |k: &str| {
            get(&format!("VAMD_IMAGE_BUILD_{k}"))
                .and_then(|v| v.trim().parse::<u64>().ok())
                .filter(|n| *n > 0)
        };
        let d = Self::default();
        Limits {
            vcpu: num("VCPU")
                .and_then(|n| u8::try_from(n).ok())
                .unwrap_or(d.vcpu),
            mem_mib: num("MEM_MIB")
                .and_then(|n| u32::try_from(n).ok())
                .unwrap_or(d.mem_mib),
            timeout_secs: num("TIMEOUT_SECS").unwrap_or(d.timeout_secs),
            work_bytes: num("WORK_BYTES").unwrap_or(d.work_bytes),
            image_max_bytes: num("IMAGE_MAX_BYTES").unwrap_or(d.image_max_bytes),
        }
    }
}

/// One install job for the builder.
pub struct BuilderJob<'a> {
    /// The disk to boot and change in place.
    pub work_image: &'a Path,
    /// `.deb` file names under `/var/cache/vam-build` on the disk, in install order.
    pub debs: &'a [String],
    pub limits: &'a Limits,
}

/// What the builder reports having installed, as `(name, version)` from the package database.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BuilderReport {
    pub installed: Vec<(String, String)>,
}

#[derive(Debug, thiserror::Error)]
pub enum BuildError {
    #[error("the builder failed: {0}")]
    Builder(String),
    #[error("the build ran longer than {0} seconds")]
    Timeout(u64),
}

/// One run of a built image's `TEST`, in a fresh VM with no network device.
pub struct TestJob<'a> {
    /// The built image, booted as the VM's root filesystem.
    pub rootfs: &'a Path,
    /// A small disk holding `test.sh`; the guest leaves its result on it.
    pub test_disk: &'a Path,
    pub limits: &'a Limits,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TestReport {
    pub exit_code: i32,
    /// Output of the test, as the guest captured it.
    pub log: String,
    /// `(name, version)` of every package the built image has installed.
    pub installed: Vec<(String, String)>,
}

pub trait BuildDriver: Send + Sync {
    fn run(&self, job: &BuilderJob<'_>) -> Result<BuilderReport, BuildError>;
    fn test(&self, job: &TestJob<'_>) -> Result<TestReport, BuildError>;
}

/// A driver that installs nothing and reports what it was asked to install. For tests.
#[derive(Default)]
pub struct FakeDriver {
    pub fail_with: Option<String>,
    /// What `test` reports; the default is a passing test with nothing installed.
    pub test_report: Option<TestReport>,
}

impl BuildDriver for FakeDriver {
    fn test(&self, _job: &TestJob<'_>) -> Result<TestReport, BuildError> {
        if let Some(m) = &self.fail_with {
            return Err(BuildError::Builder(m.clone()));
        }
        Ok(self.test_report.clone().unwrap_or_default())
    }

    fn run(&self, job: &BuilderJob<'_>) -> Result<BuilderReport, BuildError> {
        if let Some(m) = &self.fail_with {
            return Err(BuildError::Builder(m.clone()));
        }
        Ok(BuilderReport {
            installed: job
                .debs
                .iter()
                .map(|d| (d.trim_end_matches(".deb").to_string(), String::new()))
                .collect(),
        })
    }
}

#[cfg(test)]
mod limit_tests {
    use super::*;

    #[test]
    fn env_values_override_the_defaults_and_junk_is_ignored() {
        let l = Limits::from_lookup(|k| match k {
            "VAMD_IMAGE_BUILD_VCPU" => Some("4".into()),
            "VAMD_IMAGE_BUILD_TIMEOUT_SECS" => Some("0".into()),
            "VAMD_IMAGE_BUILD_MEM_MIB" => Some("lots".into()),
            "VAMD_IMAGE_BUILD_WORK_BYTES" => Some(" 1048576 ".into()),
            _ => None,
        });
        let d = Limits::default();
        assert_eq!(l.vcpu, 4);
        assert_eq!(l.timeout_secs, d.timeout_secs);
        assert_eq!(l.mem_mib, d.mem_mib);
        assert_eq!(l.work_bytes, 1_048_576);
        assert_eq!(l.image_max_bytes, d.image_max_bytes);
    }
}
