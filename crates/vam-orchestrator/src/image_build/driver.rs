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

pub trait BuildDriver: Send + Sync {
    fn run(&self, job: &BuilderJob<'_>) -> Result<BuilderReport, BuildError>;
}

/// A driver that installs nothing and reports what it was asked to install. For tests.
#[derive(Default)]
pub struct FakeDriver {
    pub fail_with: Option<String>,
}

impl BuildDriver for FakeDriver {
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
