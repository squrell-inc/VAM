//! The state directory: mode 0700, one process per state dir (an exclusive `flock`).

use std::fs::{File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};

use crate::error::MemoryError;

pub const LOCK_FILE: &str = "vam-memory.lock";

/// The opened state directory. Holding it holds the lock; dropping it (or the process ending)
/// releases the lock.
#[derive(Debug)]
pub struct StateLock {
    dir: PathBuf,
    _lock: File,
}

impl StateLock {
    /// Create the directory (0700, parents included), tighten an existing one to 0700, and take
    /// the exclusive lock on `vam-memory.lock`. A second holder gets [`MemoryError::Locked`].
    pub fn open(dir: &Path) -> Result<Self, MemoryError> {
        std::fs::create_dir_all(dir).map_err(|e| MemoryError::io(dir, e))?;
        set_mode(dir, 0o700)?;
        let lock_path = dir.join(LOCK_FILE);
        let file = open_private(&lock_path)?;
        match file.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Err(MemoryError::Locked { path: dir.into() }),
            Err(TryLockError::Error(e)) => return Err(MemoryError::io(&lock_path, e)),
        }
        Ok(Self {
            dir: dir.to_path_buf(),
            _lock: file,
        })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }
}

fn open_private(path: &Path) -> Result<File, MemoryError> {
    let mut opts = OpenOptions::new();
    opts.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let file = opts.open(path).map_err(|e| MemoryError::io(path, e))?;
    set_mode(path, 0o600)?;
    Ok(file)
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) -> Result<(), MemoryError> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
        .map_err(|e| MemoryError::io(path, e))
}

#[cfg(not(unix))]
fn set_mode(_path: &Path, _mode: u32) -> Result<(), MemoryError> {
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn mode(p: &Path) -> u32 {
        std::fs::metadata(p).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn creates_nested_dir_0700_and_lock_0600() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("a/state");
        let _s = StateLock::open(&dir).unwrap();
        assert_eq!(mode(&dir), 0o700);
        assert_eq!(mode(&dir.join(LOCK_FILE)), 0o600);
    }

    #[test]
    fn second_holder_is_refused_until_the_first_drops() {
        let t = tempfile::tempdir().unwrap();
        let first = StateLock::open(t.path()).unwrap();
        let err = StateLock::open(t.path()).unwrap_err();
        assert!(matches!(err, MemoryError::Locked { .. }), "{err}");
        drop(first);
        StateLock::open(t.path()).unwrap();
    }
}
