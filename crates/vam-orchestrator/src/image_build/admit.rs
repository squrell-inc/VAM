//! Admission of a built image: the package-list comparison and the install into the node's images
//! directory. The comparison is pure; the install writes the image atomically (a temporary
//! folder renamed into place) so a node never sees half an image.

use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use vam_spec::image_lock::ImageLock;

/// Every way the packages the builder found installed disagree with the lock. Only the apt
/// packages are compared: the lock lists exactly what the build added, so each must be there at
/// the locked version. Anything else installed belongs to the base image and is ignored.
pub fn compare(installed: &[(String, String)], lock: &ImageLock) -> Vec<String> {
    let mut problems = Vec::new();
    let Some(apt) = &lock.apt else {
        return problems;
    };
    for p in &apt.packages {
        match installed.iter().find(|(n, _)| *n == p.name) {
            None => problems.push(format!(
                "{} {} is locked but not installed",
                p.name, p.version
            )),
            Some((_, v)) if *v != p.version => problems.push(format!(
                "{} is locked at {} but {} is installed",
                p.name, p.version, v
            )),
            Some(_) => {}
        }
    }
    problems
}

/// The folder name an image has under the images directory: `ns-name-version`, with every
/// character outside `[a-z0-9._-]` made a dash.
pub fn folder_name(image: &str, version: &str) -> String {
    format!("{image}-{version}")
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect()
}

#[derive(Debug, thiserror::Error)]
pub enum AdmitError {
    #[error("{0}")]
    Io(#[from] std::io::Error),
}

/// Moves `rootfs` into `<images_dir>/<folder>/rootfs.ext4` with a `rootfs.base.json` next to it,
/// and returns the folder. The manifest holds the image's name, version, sha256 digest and the
/// runtimes the recipe declared.
pub fn install(
    images_dir: &Path,
    name: &str,
    version: &str,
    runtimes: &[(String, String)],
    vm: (Option<u32>, Option<u32>),
    rootfs: &Path,
) -> Result<PathBuf, AdmitError> {
    let folder = images_dir.join(folder_name(name, version));
    let tmp = images_dir.join(format!(".{}.partial", folder_name(name, version)));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp)?;
    let dest = tmp.join("rootfs.ext4");
    std::fs::copy(rootfs, &dest)?;
    let digest = sha256_file(&dest)?;
    let runtimes: serde_json::Map<String, serde_json::Value> = runtimes
        .iter()
        .map(|(k, v)| (k.clone(), serde_json::Value::String(v.clone())))
        .collect();
    let manifest = serde_json::json!({
        "name": name,
        "version": version,
        "digest": format!("sha256:{digest}"),
        "runtimes": runtimes,
        "vm": { "minVcpu": vm.0, "minMemoryMib": vm.1 },
    });
    std::fs::write(
        tmp.join("rootfs.base.json"),
        serde_json::to_vec_pretty(&manifest).map_err(std::io::Error::other)?,
    )?;
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::rename(&tmp, &folder)?;
    Ok(folder)
}

fn sha256_file(path: &Path) -> std::io::Result<String> {
    use std::io::Read as _;
    let mut f = std::fs::File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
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

    #[test]
    fn a_missing_or_different_package_is_named() {
        let l = lock();
        assert!(compare(
            &[("jq".into(), "1.7".into()), ("bash".into(), "5".into())],
            &l
        )
        .is_empty());
        assert_eq!(compare(&[], &l).len(), 1);
        let p = compare(&[("jq".into(), "1.6".into())], &l);
        assert!(p[0].contains("1.6"), "{p:?}");
    }

    #[test]
    fn an_install_writes_the_manifest_with_the_digest() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("r.ext4");
        std::fs::write(&src, b"abc").unwrap();
        let images = dir.path().join("images");
        std::fs::create_dir(&images).unwrap();
        let f = install(
            &images,
            "ns/pdf:1",
            "1.0.0",
            &[("python".into(), "3.12".into())],
            (None, Some(2048)),
            &src,
        )
        .unwrap();
        assert_eq!(f.file_name().unwrap(), "ns-pdf-1-1.0.0");
        let m: serde_json::Value =
            serde_json::from_slice(&std::fs::read(f.join("rootfs.base.json")).unwrap()).unwrap();
        assert_eq!(
            m["digest"],
            "sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(m["runtimes"]["python"], "3.12");
        assert_eq!(m["vm"]["minMemoryMib"], 2048);
        assert!(f.join("rootfs.ext4").exists());
    }
}
