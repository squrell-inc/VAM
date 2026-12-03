//! Downloads the `.deb` files an apt lock names, into one directory, checking each against the
//! lock's SHA-256 and size while it streams. Anything else (a wrong hash, a file over the lock's
//! size, a name that is not plain) fails the build before the builder VM exists.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Instant;

use sha2::{Digest, Sha256};
use vam_spec::image_lock::{AptLock, AptPackage};

use crate::skill_deps::transport::{Fetched, Locator, Transport};
use crate::skill_deps::DepsError;

#[derive(Debug, thiserror::Error)]
pub enum FetchError {
    #[error("apt package '{0}' is not on the mirror")]
    NotFound(String),
    #[error("apt package '{0}' does not match the hash in Vamfile.lock")]
    HashMismatch(String),
    #[error("apt package '{0}' is larger than the {1} bytes the lock records")]
    TooBig(String, u64),
    #[error("fetching apt package '{0}': {1}")]
    Transport(String, String),
    #[error("writing the verified packages: {0}")]
    Io(#[from] std::io::Error),
}

/// Writes to a file and hashes what passes through, refusing more than `cap` bytes.
struct Sink {
    file: std::fs::File,
    hash: Sha256,
    written: u64,
    cap: u64,
}

impl Write for Sink {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.written += buf.len() as u64;
        if self.written > self.cap {
            return Err(std::io::Error::other("larger than the lock records"));
        }
        self.hash.update(buf);
        self.file.write_all(buf)?;
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.file.flush()
    }
}

/// Fetches every package of `lock` into `dir` as `NNN-<name>.deb` (NNN is the package's place in
/// the lock, which is dependency-agnostic but stable) and returns the paths in lock order.
/// `locate` turns the lock's filename into where the mirror serves it.
pub(crate) fn fetch_apt(
    transport: &dyn Transport,
    locate: &dyn Fn(&AptLock, &AptPackage) -> Locator,
    lock: &AptLock,
    dir: &Path,
    deadline: Instant,
) -> Result<Vec<PathBuf>, FetchError> {
    std::fs::create_dir_all(dir)?;
    let mut out = Vec::new();
    for (i, p) in lock.packages.iter().enumerate() {
        let path = dir.join(format!("{i:03}-{}.deb", p.name));
        let mut sink = Sink {
            file: std::fs::File::create(&path)?,
            hash: Sha256::new(),
            written: 0,
            cap: p.size,
        };
        let got = transport
            .get(&locate(lock, p), false, p.size, deadline, &mut sink)
            .map_err(|e| match e {
                DepsError::Refused(m) if m.contains("more than") => {
                    FetchError::TooBig(p.name.clone(), p.size)
                }
                other => FetchError::Transport(p.name.clone(), other.to_string()),
            });
        let hash = hex(&sink.hash.finalize_reset());
        let written = sink.written;
        drop(sink);
        match got {
            Ok(Fetched::Body(_)) => {}
            Ok(Fetched::NotFound) => return Err(FetchError::NotFound(p.name.clone())),
            Err(e) => {
                let _ = std::fs::remove_file(&path);
                return Err(e);
            }
        }
        if written != p.size || hash != p.sha256 {
            let _ = std::fs::remove_file(&path);
            return Err(FetchError::HashMismatch(p.name.clone()));
        }
        out.push(path);
    }
    Ok(out)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::skill_deps::transport::FileTransport;
    use std::time::Duration;

    fn lock_with(bytes: &[u8], sha: Option<String>) -> AptLock {
        AptLock {
            suite: "trixie".into(),
            snapshot: "20261101T000000Z".into(),
            in_release_sha256: "a".repeat(64),
            packages: vec![AptPackage {
                name: "jq".into(),
                version: "1".into(),
                arch: "amd64".into(),
                filename: "pool/main/j/jq/jq.deb".into(),
                sha256: sha.unwrap_or_else(|| hex(&Sha256::digest(bytes))),
                size: bytes.len() as u64,
            }],
        }
    }

    fn run(mirror_bytes: &[u8], lock: &AptLock) -> Result<Vec<PathBuf>, FetchError> {
        let mirror = tempfile::tempdir().expect("tmp");
        let file = mirror.path().join("pool/main/j/jq/jq.deb");
        std::fs::create_dir_all(file.parent().expect("parent")).expect("mkdir");
        std::fs::write(&file, mirror_bytes).expect("write");
        let root = mirror.path().canonicalize().expect("canon");
        let t = FileTransport::new(root.clone());
        let out = tempfile::tempdir().expect("tmp");
        let r = fetch_apt(
            &t,
            &|_, p| Locator::File(root.join(&p.filename)),
            lock,
            out.path(),
            Instant::now() + Duration::from_secs(30),
        );
        // The files vanish with `out`; the paths are enough for the assertions.
        r.map(|v| {
            v.iter()
                .map(|p| p.file_name().map(PathBuf::from).unwrap_or_default())
                .collect()
        })
    }

    #[test]
    fn a_matching_package_is_fetched() {
        let bytes = b"deb contents";
        let got = run(bytes, &lock_with(bytes, None)).expect("fetched");
        assert_eq!(got, vec![PathBuf::from("000-jq.deb")]);
    }

    #[test]
    fn a_changed_file_fails_the_hash_check() {
        let lock = lock_with(b"deb contents", None);
        let e = run(b"deb CONTENTS", &lock).expect_err("mismatch");
        assert!(matches!(e, FetchError::HashMismatch(_)), "{e}");
    }

    #[test]
    fn a_file_bigger_than_the_lock_says_is_refused() {
        let lock = lock_with(b"short", None);
        let e = run(b"much longer than five bytes", &lock).expect_err("too big");
        assert!(
            matches!(e, FetchError::TooBig(..) | FetchError::Transport(..)),
            "{e}"
        );
    }

    #[test]
    fn a_missing_file_is_named() {
        let lock = lock_with(b"x", None);
        let mirror = tempfile::tempdir().expect("tmp");
        let root = mirror.path().canonicalize().expect("canon");
        let t = FileTransport::new(root.clone());
        let out = tempfile::tempdir().expect("tmp");
        let e = fetch_apt(
            &t,
            &|_, p| Locator::File(root.join(&p.filename)),
            &lock,
            out.path(),
            Instant::now() + Duration::from_secs(5),
        )
        .expect_err("missing");
        assert!(matches!(e, FetchError::NotFound(_)), "{e}");
    }
}
