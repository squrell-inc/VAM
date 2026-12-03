//! The host pipeline of one image build: fetch and verify, make the work disk, put the inputs on
//! it, run the builder, write the SBOM. It ends with a built image that is *not yet admitted*:
//! the `TEST` run, the package-list comparison and admission are W5.

use std::path::{Path, PathBuf};
use std::time::Instant;

use vam_spec::image_lock::{AptLock, AptPackage, ImageLock};
use vam_spec::vamfile_lite::Recipe;

use super::driver::{BuildDriver, BuildError, BuilderJob, BuilderReport, Limits};
use super::fetch::{fetch_apt, FetchError};
use super::sbom;
use super::workdisk::{self, DiskError};
use crate::skill_deps::transport::{Locator, Transport};

/// Where the builder finds the `.deb` files on the work disk.
pub const GUEST_DEBS: &str = "var/cache/vam-build";

#[derive(Debug, thiserror::Error)]
pub enum ImageBuildError {
    #[error(transparent)]
    Fetch(#[from] FetchError),
    #[error(transparent)]
    Disk(#[from] DiskError),
    #[error(transparent)]
    Builder(#[from] BuildError),
    #[error("the built image is {have} bytes, over the {limit} byte image cap")]
    ImageTooBig { have: u64, limit: u64 },
    #[error("{0}")]
    Io(#[from] std::io::Error),
}

/// Trees to copy into the image besides the `.deb` files, such as the unpacked pip and npm
/// packages, each with the directory it goes to.
pub struct ExtraTree {
    pub host_dir: PathBuf,
    pub guest_prefix: String,
}

pub struct BuildInputs<'a> {
    /// Root filesystem image of the `FROM` image.
    pub base_rootfs: &'a Path,
    pub recipe: &'a Recipe,
    pub recipe_dir: &'a Path,
    pub lock: &'a ImageLock,
    pub image_urn: &'a str,
    pub version: &'a str,
    pub extras: &'a [ExtraTree],
    /// A fresh directory the build may fill; the caller removes it.
    pub staging: &'a Path,
    /// RFC 3339, written into the SBOM.
    pub created: &'a str,
}

#[derive(Debug)]
pub struct BuiltImage {
    pub rootfs: PathBuf,
    pub sbom: PathBuf,
    pub report: BuilderReport,
}

pub(crate) fn build(
    inputs: &BuildInputs<'_>,
    transport: &dyn Transport,
    locate: &dyn Fn(&AptLock, &AptPackage) -> Locator,
    driver: &dyn BuildDriver,
    limits: &Limits,
    deadline: Instant,
) -> Result<BuiltImage, ImageBuildError> {
    std::fs::create_dir_all(inputs.staging)?;
    let debs_dir = inputs.staging.join("debs");
    let debs = match &inputs.lock.apt {
        Some(apt) => fetch_apt(transport, locate, apt, &debs_dir, deadline)?,
        None => Vec::new(),
    };
    tracing::info!(
        packages = debs.len(),
        "image build: packages fetched and checked"
    );
    let deb_names: Vec<String> = debs
        .iter()
        .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().to_string()))
        .collect();

    let work = inputs.staging.join("work.ext4");
    workdisk::create(inputs.base_rootfs, &work, limits.work_bytes)?;
    if !debs.is_empty() {
        workdisk::put_tree(&work, &debs_dir, GUEST_DEBS)?;
    }
    for extra in inputs.extras {
        workdisk::put_tree(&work, &extra.host_dir, &extra.guest_prefix)?;
    }
    let copies = stage_copies(inputs.recipe, inputs.recipe_dir, inputs.staging)?;
    if let Some(dir) = copies {
        workdisk::put_tree(&work, &dir, "")?;
    }

    tracing::info!("image build: work disk ready, booting the builder VM");
    let report = driver.run(&BuilderJob {
        work_image: &work,
        debs: &deb_names,
        limits,
    })?;

    tracing::info!(
        installed = report.installed.len(),
        "image build: the builder finished"
    );
    // The work disk ran under a 4 GiB quota; the image is what is in it.
    let have = workdisk::shrink(&work)?;
    tracing::info!(bytes = have, "image build: image shrunk to its used size");
    if have > limits.image_max_bytes {
        return Err(ImageBuildError::ImageTooBig {
            have,
            limit: limits.image_max_bytes,
        });
    }
    let sbom_path = inputs.staging.join("sbom.spdx.json");
    let doc = sbom::spdx(
        inputs.image_urn,
        inputs.version,
        inputs.lock,
        inputs.created,
    );
    std::fs::write(
        &sbom_path,
        serde_json::to_vec_pretty(&doc).unwrap_or_default(),
    )?;
    Ok(BuiltImage {
        rootfs: work,
        sbom: sbom_path,
        report,
    })
}

/// Lays the recipe's `COPY` sources out as a tree under their destinations. `None` if there are
/// none. The sources were checked to be regular files inside the recipe directory.
fn stage_copies(
    recipe: &Recipe,
    recipe_dir: &Path,
    staging: &Path,
) -> Result<Option<PathBuf>, std::io::Error> {
    if recipe.copies.is_empty() {
        return Ok(None);
    }
    let root = staging.join("copy");
    for c in &recipe.copies {
        let dest = root.join(c.dest.trim_start_matches('/'));
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::copy(recipe_dir.join(&c.src), dest)?;
    }
    Ok(Some(root))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image_build::driver::FakeDriver;
    use crate::skill_deps::transport::FileTransport;
    use sha2::{Digest, Sha256};
    use std::process::Command;
    use std::time::Duration;
    use vam_spec::vamfile_lite;

    fn tools() -> bool {
        ["mke2fs", "debugfs", "resize2fs", "e2fsck", "dumpe2fs"]
            .iter()
            .all(|t| Command::new(t).arg("-V").output().is_ok())
    }

    struct World {
        _dir: tempfile::TempDir,
        base: PathBuf,
        recipe_dir: PathBuf,
        mirror: PathBuf,
        staging: PathBuf,
        lock: ImageLock,
        recipe: Recipe,
    }

    fn world() -> World {
        let dir = tempfile::tempdir().expect("tmp");
        let p = dir.path().to_path_buf();
        let tree = p.join("tree");
        std::fs::create_dir_all(tree.join("etc")).expect("mkdir");
        std::fs::write(tree.join("etc/os"), "x").expect("write");
        let base = p.join("base.ext4");
        std::fs::File::create(&base)
            .expect("f")
            .set_len(8 << 20)
            .expect("len");
        assert!(Command::new("mke2fs")
            .args(["-q", "-F", "-O", "^has_journal", "-N", "1024", "-d"])
            .arg(&tree)
            .arg(&base)
            .status()
            .expect("mke2fs")
            .success());
        let mirror = p.join("mirror").canonicalize_or(&p);
        let deb = b"jq deb";
        std::fs::create_dir_all(mirror.join("pool/main/j/jq")).expect("mkdir");
        std::fs::write(mirror.join("pool/main/j/jq/jq.deb"), deb).expect("write");
        let recipe_dir = p.join("recipe");
        std::fs::create_dir_all(recipe_dir.join("files")).expect("mkdir");
        std::fs::write(recipe_dir.join("files/a.pem"), "pem").expect("write");
        let recipe = vamfile_lite::parse("# syntax=vamfile-lite/1\nFROM vam/base:2\nPACKAGES apt jq\nCOPY files/a.pem /opt/a.pem\nVM min-memory=1024\nTEST jq --version\n").expect("recipe");
        let lock = ImageLock {
            schema: vam_spec::image_lock::SCHEMA.into(),
            recipe_hash: vam_spec::image_lock::recipe_hash(&recipe),
            apt: Some(AptLock {
                suite: "trixie".into(),
                snapshot: "20261101T000000Z".into(),
                in_release_sha256: "a".repeat(64),
                packages: vec![AptPackage {
                    name: "jq".into(),
                    version: "1".into(),
                    arch: "amd64".into(),
                    filename: "pool/main/j/jq/jq.deb".into(),
                    sha256: Sha256::digest(deb)
                        .iter()
                        .map(|b| format!("{b:02x}"))
                        .collect(),
                    size: deb.len() as u64,
                }],
            }),
            pip: vec![],
            npm: vec![],
        };
        World {
            staging: p.join("staging"),
            _dir: dir,
            base,
            recipe_dir,
            mirror,
            lock,
            recipe,
        }
    }

    trait CanonOr {
        fn canonicalize_or(self, parent: &Path) -> PathBuf;
    }
    impl CanonOr for PathBuf {
        fn canonicalize_or(self, parent: &Path) -> PathBuf {
            std::fs::create_dir_all(&self).expect("mkdir");
            self.canonicalize().unwrap_or_else(|_| parent.to_path_buf())
        }
    }

    fn run(
        w: &World,
        driver: &dyn BuildDriver,
        limits: &Limits,
    ) -> Result<BuiltImage, ImageBuildError> {
        let t = FileTransport::new(w.mirror.clone());
        let root = w.mirror.clone();
        build(
            &BuildInputs {
                base_rootfs: &w.base,
                recipe: &w.recipe,
                recipe_dir: &w.recipe_dir,
                lock: &w.lock,
                image_urn: "urn:vam:image:d/ns/jq-box",
                version: "1.0.0",
                extras: &[],
                staging: &w.staging,
                created: "2026-12-01T00:00:00Z",
            },
            &t,
            &move |_, p| Locator::File(root.join(&p.filename)),
            driver,
            limits,
            Instant::now() + Duration::from_secs(60),
        )
    }

    fn small() -> Limits {
        Limits {
            work_bytes: 32 << 20,
            image_max_bytes: 64 << 20,
            ..Limits::default()
        }
    }

    #[test]
    fn a_build_puts_the_verified_inputs_on_the_disk_and_writes_an_sbom() {
        if !tools() {
            return;
        }
        let w = world();
        let built = run(&w, &FakeDriver::default(), &small()).expect("built");
        assert_eq!(built.report.installed.len(), 1);
        let cat = |path: &str| {
            Command::new("debugfs")
                .args([
                    "-R",
                    &format!("cat {path}"),
                    &built.rootfs.to_string_lossy(),
                ])
                .output()
                .expect("debugfs")
                .stdout
        };
        assert_eq!(cat("/var/cache/vam-build/000-jq.deb"), b"jq deb");
        assert_eq!(cat("/opt/a.pem"), b"pem");
        let sbom: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&built.sbom).expect("sbom")).expect("json");
        assert_eq!(sbom["spdxVersion"], "SPDX-2.3");
    }

    #[test]
    fn a_failing_builder_and_a_too_big_image_both_fail_the_build() {
        if !tools() {
            return;
        }
        let w = world();
        let failing = FakeDriver {
            test_report: None,
            fail_with: Some("dpkg exited 1".into()),
        };
        let e = run(&w, &failing, &small()).expect_err("fails");
        assert!(matches!(e, ImageBuildError::Builder(_)), "{e}");
        let w = world();
        let limits = Limits {
            image_max_bytes: 1024,
            ..small()
        };
        let e = run(&w, &FakeDriver::default(), &limits).expect_err("too big");
        assert!(matches!(e, ImageBuildError::ImageTooBig { .. }), "{e}");
    }

    #[test]
    fn a_tampered_mirror_stops_the_build_before_the_disk_exists() {
        if !tools() {
            return;
        }
        let w = world();
        std::fs::write(w.mirror.join("pool/main/j/jq/jq.deb"), b"evil!!").expect("write");
        let e = run(&w, &FakeDriver::default(), &small()).expect_err("hash");
        assert!(matches!(e, ImageBuildError::Fetch(_)), "{e}");
        assert!(!w.staging.join("work.ext4").exists());
    }
}
