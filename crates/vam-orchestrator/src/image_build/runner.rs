//! From an installed image listing to an admitted image: unpack the recipe archive the
//! marketplace import stored, check it against its lock, build it, run its `TEST` and admit it.
//! `request` is what the import calls; the node registers the runner that does the work, and a
//! node with no runner (a process node) marks the image `failed` with the reason.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use vam_spec::image_lock::{AptLock, AptPackage, ImageLock};

use super::build::{build, BuildInputs};
use super::driver::{BuildDriver, Limits};
use super::service::{run_queued, Admission};
use crate::node_base::set_build_state;
use crate::skill_deps::transport::{Locator, Transport};
use crate::skill_deps::{Resolver, Target};

/// One image listing to build: the recipe directory as the import stored it (a tar.gz).
#[derive(Debug, Clone)]
pub struct BuildRequest {
    pub urn: String,
    pub archive: Vec<u8>,
    /// `ns/name:major` and `major.minor.patch`: what `status.images` calls the image while it
    /// builds, so a failure before the build's own queue can still be reported against it.
    pub name: String,
    pub version: String,
}

pub type Runner = Arc<dyn Fn(BuildRequest) + Send + Sync>;

static RUNNER: OnceLock<Runner> = OnceLock::new();

/// A microVM node registers the function that builds images.
pub fn register_runner(r: Runner) {
    let _ = RUNNER.set(r);
}

/// Called after a marketplace import installed an image listing. Returns at once: the build runs
/// in the background and `status.images` shows it.
pub fn request(mut req: BuildRequest, name_hint: &str, version: &str) {
    req.name = name_hint.into();
    req.version = version.into();
    match RUNNER.get() {
        Some(run) => {
            set_build_state(name_hint, version, "queued");
            run(req);
        }
        None => {
            tracing::warn!(
                image = name_hint,
                "image build skipped: this node has no microVM builder"
            );
            crate::node_base::set_build_failed(
                name_hint,
                version,
                "this node has no microVM builder",
            );
        }
    }
}

pub(crate) struct RunEnv<'a> {
    pub images_dir: &'a Path,
    /// Root filesystem of the recipe's `FROM` image.
    pub from_rootfs: &'a Path,
    pub transport: &'a dyn Transport,
    pub resolver: Option<&'a Resolver>,
    pub target: &'a Target,
    pub driver: &'a dyn BuildDriver,
    pub limits: &'a Limits,
    /// A directory the build may fill (each build makes and removes its own subdirectory).
    pub scratch: &'a Path,
}

/// What an uploaded recipe archive is, once its files agree with each other and with the lock.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveInfo {
    pub urn: String,
    /// `ns/name:major`, the name `status.images` shows and an agent's `imageRef` uses.
    pub name: String,
    /// `major.minor.patch`.
    pub version: String,
}

/// Checks a recipe archive without building it: the grammar, image.json, the lock and
/// `packages.txt` all agree. Every problem is returned in one message.
pub fn check_archive(archive: &[u8]) -> Result<ArchiveInfo, String> {
    let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
    unpack(archive, dir.path())?;
    let checked = vam_spec::image_dir::check_dir(dir.path()).map_err(|e| e.join("; "))?;
    let lock_text = std::fs::read_to_string(dir.path().join("Vamfile.lock"))
        .map_err(|e| format!("Vamfile.lock: {e}"))?;
    let packages = std::fs::read_to_string(dir.path().join("packages.txt")).ok();
    let lock = ImageLock::parse(&lock_text).map_err(|e| format!("Vamfile.lock: {e}"))?;
    let problems = lock.check(&checked.recipe, packages.as_deref());
    if !problems.is_empty() {
        return Err(problems.join("; "));
    }
    let major = checked.version.split('.').next().unwrap_or("0");
    Ok(ArchiveInfo {
        name: format!("{}:{major}", checked.name),
        urn: checked.urn,
        version: checked.version,
    })
}

/// Where the snapshot serves a locked `.deb`.
pub(crate) fn snapshot_locator(lock: &AptLock, p: &AptPackage) -> Locator {
    let url = format!(
        "https://snapshot.debian.org/archive/debian/{}/{}",
        lock.snapshot, p.filename
    );
    // The lock check admits only plain file names, so this parses; if it ever did not, a file
    // locator makes the HTTPS transport refuse the fetch rather than guess.
    match url.parse() {
        Ok(u) => Locator::Http(u),
        Err(_) => Locator::File(PathBuf::from("/nonexistent")),
    }
}

/// Builds and admits one listing. Returns the image's folder, or why it was not admitted.
pub(crate) fn run_request(req: &BuildRequest, env: &RunEnv<'_>) -> Result<PathBuf, String> {
    let work = tempfile::Builder::new()
        .prefix("image-build-")
        .tempdir_in(env.scratch)
        .map_err(|e| format!("making a build directory: {e}"))?;
    let recipe_dir = work.path().join("recipe");
    unpack(&req.archive, &recipe_dir)?;
    let checked = vam_spec::image_dir::check_dir(&recipe_dir).map_err(|e| e.join("; "))?;
    let lock_text = std::fs::read_to_string(recipe_dir.join("Vamfile.lock"))
        .map_err(|e| format!("Vamfile.lock: {e}"))?;
    let packages = std::fs::read_to_string(recipe_dir.join("packages.txt")).ok();
    let lock = ImageLock::parse(&lock_text).map_err(|e| format!("Vamfile.lock: {e}"))?;
    let problems = lock.check(&checked.recipe, packages.as_deref());
    if !problems.is_empty() {
        return Err(problems.join("; "));
    }
    let name = format!(
        "{}:{}",
        checked.name,
        checked.version.split('.').next().unwrap_or("0")
    );
    let extras = match env.resolver {
        Some(r) => super::deps::resolve(r, &lock, env.target).map_err(|e| e.to_string())?,
        None => Vec::new(),
    };
    let staging = work.path().join("staging");
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or_default();
    let created = chrono::DateTime::from_timestamp(secs, 0)
        .map(|t| t.format("%Y-%m-%dT%H:%M:%SZ").to_string())
        .unwrap_or_default();
    let runtimes: Vec<(String, String)> = checked
        .recipe
        .runtimes
        .iter()
        .map(|r| (r.name.clone(), r.major.to_string()))
        .collect();
    let test_command = if checked.recipe.tests.is_empty() {
        None
    } else {
        Some(checked.recipe.tests.join("\n"))
    };
    let admission = Admission {
        name: &name,
        version: &checked.version,
        runtimes: &runtimes,
        vm: (checked.recipe.vm.min_vcpu, checked.recipe.vm.min_memory_mib),
        lock: &lock,
        images_dir: env.images_dir,
        test: test_command.as_deref(),
        driver: env.driver,
        limits: env.limits,
    };
    let inputs = BuildInputs {
        base_rootfs: env.from_rootfs,
        recipe: &checked.recipe,
        recipe_dir: &recipe_dir,
        lock: &lock,
        image_urn: &checked.urn,
        version: &checked.version,
        extras: &extras,
        staging: &staging,
        created: &created,
    };
    run_queued(&admission, || {
        // The time limit starts when this build gets its turn, not when it was asked for: a build
        // that waited behind another would otherwise start out of time.
        let deadline = Instant::now() + Duration::from_secs(env.limits.timeout_secs);
        build(
            &inputs,
            env.transport,
            &snapshot_locator,
            env.driver,
            env.limits,
            deadline,
        )
    })
}

/// The runner a microVM node registers: each request builds on its own thread (the queue of one
/// in `service` makes them take turns), boots the builder with `vmm_factory` and installs the
/// admitted image under the node's images directory.
pub fn node_runner(
    vmm_factory: crate::VmmFactory,
    kernel: PathBuf,
    jail_owner: Option<(u32, u32)>,
) -> Runner {
    use std::sync::atomic::{AtomicU32, Ordering};
    static SEQ: AtomicU32 = AtomicU32::new(0);
    Arc::new(move |req: BuildRequest| {
        let vmm_factory = vmm_factory.clone();
        let kernel = kernel.clone();
        let spawned = std::thread::Builder::new()
            .name("image-build".into())
            .spawn(move || {
                let name_of = || {
                    vam_spec::image_dir::name_of(&req.urn)
                        .unwrap_or("unknown")
                        .to_string()
                };
                let result = node_build(&req, &vmm_factory, &kernel, jail_owner, || {
                    SEQ.fetch_add(1, Ordering::Relaxed)
                });
                match result {
                    Ok(folder) => {
                        tracing::info!(folder = %folder.display(), "image built and admitted");
                        // The image is now a held one: pick it up (it is verified off-thread).
                        crate::node_base::install_images_from_env(true);
                    }
                    Err(why) => {
                        tracing::warn!(image = name_of(), "image build failed: {why}");
                        crate::node_base::set_build_failed(&req.name, &req.version, &why);
                    }
                }
            });
        if let Err(e) = spawned {
            tracing::warn!("could not start an image build thread: {e}");
        }
    })
}

fn node_build(
    req: &BuildRequest,
    vmm_factory: &crate::VmmFactory,
    kernel: &Path,
    jail_owner: Option<(u32, u32)>,
    seq: impl Fn() -> u32,
) -> Result<PathBuf, String> {
    use super::firecracker::FirecrackerDriver;
    use crate::skill_deps::transport::HttpTransport;

    let images_dir = crate::node_base::images_dir();
    std::fs::create_dir_all(&images_dir).map_err(|e| e.to_string())?;
    let scratch = images_dir.join(".build");
    std::fs::create_dir_all(&scratch).map_err(|e| e.to_string())?;
    // The recipe's FROM decides the base: the default image's rootfs, or a held image's.
    let from = peek_from(&req.archive)?;
    let from_rootfs = match crate::node_base::rootfs_of(&from).map_err(|e| e.to_string())? {
        Some(p) => p,
        None => crate::golden::resolve_rootfs_path(),
    };
    let driver = FirecrackerDriver {
        vmm_factory: vmm_factory.clone(),
        kernel: kernel.to_path_buf(),
        from_rootfs: from_rootfs.clone(),
        vm_id: format!("image-build-{}", seq()),
        jail_owner,
    };
    let transport = HttpTransport::new(
        vec!["snapshot.debian.org".into(), "deb.debian.org".into()],
        &crate::skill_deps::Limits::default(),
    );
    let resolver = crate::skill_package_deps::node_resolver().map_err(|e| e.to_string())?;
    let target = crate::skill_package_deps::node_target();
    let limits = Limits::from_env();
    run_request(
        req,
        &RunEnv {
            images_dir: &images_dir,
            from_rootfs: &from_rootfs,
            transport: &transport,
            resolver: Some(&resolver),
            target: &target,
            driver: &driver,
            limits: &limits,
            scratch: &scratch,
        },
    )
}

/// The `FROM` of the archived recipe, as `ns/name:major`.
fn peek_from(archive: &[u8]) -> Result<String, String> {
    let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
    unpack(archive, dir.path())?;
    let text = std::fs::read_to_string(dir.path().join("Vamfile")).map_err(|e| e.to_string())?;
    let recipe = vam_spec::vamfile_lite::parse(&text).map_err(|e| {
        e.iter()
            .map(|x| x.to_string())
            .collect::<Vec<_>>()
            .join("; ")
    })?;
    Ok(recipe.from.to_string())
}

fn unpack(archive: &[u8], dest: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dest).map_err(|e| e.to_string())?;
    let gz = flate2::read::GzDecoder::new(archive);
    tar::Archive::new(gz)
        .unpack(dest)
        .map_err(|e| format!("unpacking the recipe: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_node_without_a_builder_marks_the_image_failed() {
        // No runner is registered in unit tests.
        request(
            BuildRequest {
                urn: "urn:vam:image:x/y/z".into(),
                archive: vec![],
                name: String::new(),
                version: String::new(),
            },
            "zz/no-runner:1",
            "1.0.0",
        );
        assert!(crate::node_base::report_images()
            .iter()
            .any(|i| i.name == "zz/no-runner:1" && i.state == "failed"));
        crate::node_base::clear_build_state("zz/no-runner:1");
    }

    #[test]
    fn an_archive_that_is_not_a_recipe_is_refused() {
        assert!(check_archive(b"nope").unwrap_err().contains("unpacking"));
    }

    #[test]
    fn a_broken_archive_is_refused_with_a_reason() {
        let dir = tempfile::tempdir().unwrap();
        let driver = super::super::driver::FakeDriver::default();
        let limits = Limits::default();
        let target = Target::new(12, 36);
        let transport = crate::skill_deps::transport::FileTransport::new(dir.path().into());
        let env = RunEnv {
            images_dir: dir.path(),
            from_rootfs: dir.path(),
            transport: &transport,
            resolver: None,
            target: &target,
            driver: &driver,
            limits: &limits,
            scratch: dir.path(),
        };
        let e = run_request(
            &BuildRequest {
                urn: "u".into(),
                archive: b"not a tarball".to_vec(),
                name: String::new(),
                version: String::new(),
            },
            &env,
        )
        .unwrap_err();
        assert!(e.contains("unpacking"), "{e}");
    }
}
