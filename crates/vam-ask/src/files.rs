//! Finding the app's SQLite file (UA-R86), noticing that it changed (UA-R89), and the private copy
//! of one that needs a repair (UA-R90).

use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

use vam_spec::app_ask::{AskInput, Stop, Stopped};

use crate::Clock;

/// Files and folders that a search for the database looks at.
const MAX_ENTRIES: usize = 1000;
/// How many file names an answer gives.
const MAX_NAMES: usize = 5;
/// Most bytes to copy, the three files together: the default limit of a data folder.
const MAX_COPY_BYTES: u64 = 256 * 1024 * 1024;
const MAGIC: &[u8; 16] = b"SQLite format 3\0";
/// The header of a SQLite file. It holds a counter that each change of a file without `-wal`
/// moves on.
const HEADER_BYTES: usize = 100;

fn io_failed(e: std::io::Error) -> Stopped {
    match e.raw_os_error() {
        Some(libc::ENOSPC | libc::EDQUOT) => Stop::CopyNoRoom.into(),
        _ => Stopped {
            why: Stop::Sqlite,
            detail: format!("the data file could not be read ({e})"),
        },
    }
}

/// Opens a plain file: not through a link, and without waiting on a pipe.
fn open_plain(path: &Path) -> std::io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::other("it is not a plain file"));
    }
    Ok(file)
}

/// The first bytes of a file, fewer when it is shorter.
fn head(path: &Path) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::with_capacity(HEADER_BYTES);
    open_plain(path)?
        .take(HEADER_BYTES as u64)
        .read_to_end(&mut bytes)?;
    Ok(bytes)
}

fn is_sqlite(path: &Path) -> bool {
    head(path).is_ok_and(|bytes| bytes.starts_with(MAGIC))
}

/// `relative` under `root`, when no part of it is a link.
fn without_links(root: &Path, relative: &str) -> Option<PathBuf> {
    let mut path = root.to_path_buf();
    for part in relative.split('/') {
        path.push(part);
        if path.symlink_metadata().ok()?.is_symlink() {
            return None;
        }
    }
    Some(path)
}

/// The app's database: the one that `page.json` names, or the only one in the data folder.
pub(crate) fn find(input: &AskInput) -> Result<PathBuf, Stopped> {
    let app = Path::new(&input.app_folder);
    if let Some(file) = &input.file {
        let path = without_links(app, file).ok_or(Stop::FileMissing)?;
        return if is_sqlite(&path) {
            Ok(path)
        } else {
            Err(Stop::FileOther.into())
        };
    }
    let mut found: Vec<PathBuf> = Vec::new();
    let mut seen = 0;
    let mut folders = Vec::from_iter(without_links(app, &input.data_folder));
    while let Some(folder) = folders.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten() {
            seen += 1;
            if seen > MAX_ENTRIES {
                return Err(Stop::TooManyEntries.into());
            }
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => folders.push(entry.path()),
                Ok(kind) if kind.is_file() && is_sqlite(&entry.path()) => found.push(entry.path()),
                _ => {}
            }
        }
    }
    found.sort();
    match found.len() {
        0 => Err(Stop::NoFile.into()),
        1 => Ok(found.remove(0)),
        _ => Err(Stopped {
            why: Stop::SeveralFiles,
            detail: found
                .iter()
                .take(MAX_NAMES)
                .map(|f| f.strip_prefix(app).unwrap_or(f).to_string_lossy())
                .collect::<Vec<_>>()
                .join(", "),
        }),
    }
}

/// `book.db-wal` for `book.db`.
fn beside(file: &Path, ending: &str) -> PathBuf {
    let mut name = OsString::from(file);
    name.push(ending);
    name.into()
}

/// What a change of a file moves: its kind, size, number and times.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Look {
    plain: bool,
    size: u64,
    inode: u64,
    changed: [i64; 4],
}

impl Look {
    fn of(path: &Path) -> Option<Self> {
        let meta = path.symlink_metadata().ok()?;
        Some(Look {
            plain: meta.is_file(),
            size: meta.len(),
            inode: meta.ino(),
            changed: [
                meta.mtime(),
                meta.mtime_nsec(),
                meta.ctime(),
                meta.ctime_nsec(),
            ],
        })
    }
}

const ENDINGS: [&str; 3] = ["", "-wal", "-journal"];

/// How the database and its two helper files look at one moment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Stamp {
    files: [Option<Look>; 3],
    header: Vec<u8>,
    /// The journal holds nothing to undo: SQLite zeroes its start when it keeps the file after a
    /// commit (`journal_mode = PERSIST`), and goes by the first byte itself.
    journal_done: bool,
}

impl Stamp {
    pub(crate) fn of(file: &Path) -> Self {
        Stamp {
            files: ENDINGS.map(|ending| Look::of(&beside(file, ending))),
            header: head(file).unwrap_or_default(),
            journal_done: head(&beside(file, "-journal"))
                .is_ok_and(|start| start.first() == Some(&0)),
        }
    }

    /// Whether a write was cut off, or its rows are still in the `-wal` file.
    pub(crate) fn needs_repair(&self) -> bool {
        let holds_something = |look: &Look| look.size > 0 || !look.plain;
        let [_, wal, journal] = &self.files;
        wal.as_ref().is_some_and(holds_something)
            || journal.as_ref().is_some_and(holds_something) && !self.journal_done
    }

    fn bytes(&self) -> u64 {
        self.files.iter().flatten().map(|look| look.size).sum()
    }
}

/// Copies the database and its helper files, so that SQLite can repair the copy.
pub(crate) fn copy(
    file: &Path,
    stamp: &Stamp,
    folder: Option<&str>,
    clock: &Clock,
) -> Result<PathBuf, Stopped> {
    if stamp.bytes() > MAX_COPY_BYTES {
        return Err(Stop::CopyTooLarge.into());
    }
    let target = Path::new(folder.ok_or(Stop::CopyNoRoom)?).join("copy.db");
    for (ending, look) in ENDINGS.iter().zip(&stamp.files) {
        let to = beside(&target, ending);
        // An earlier try may have left one.
        match std::fs::remove_file(&to) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(io_failed(e)),
            _ => {}
        }
        if look.is_some() {
            copy_file(&beside(file, ending), &to, clock)?;
        }
    }
    Ok(target)
}

fn copy_file(from: &Path, to: &Path, clock: &Clock) -> Result<(), Stopped> {
    let from = open_plain(from).map_err(io_failed)?;
    // One that grows meanwhile must not fill the disk; the stamp tells that it changed.
    let mut from = from.take(MAX_COPY_BYTES);
    let mut to = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(to)
        .map_err(io_failed)?;
    let mut buffer = vec![0u8; 256 * 1024];
    loop {
        if let Some(late) = clock.late(Duration::ZERO) {
            return Err(late.into());
        }
        let n = from.read(&mut buffer).map_err(io_failed)?;
        if n == 0 {
            return Ok(());
        }
        to.write_all(&buffer[..n]).map_err(io_failed)?;
    }
}
