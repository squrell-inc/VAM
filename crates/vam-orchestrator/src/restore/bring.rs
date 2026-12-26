//! Fetches the apps of a set and checks them, and with a place to build makes their histories and
//! files there (DS-R708 to R712, R728, R729).

use std::fs::{File, OpenOptions, Permissions};
use std::io::{self, Seek, SeekFrom};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;

use vam_storage::copy_format::{
    bring_back, read_files, AppList, BringBackError, CameBack, CopiedFile, CopyError, SetList,
};
use vam_storage::{Drive9Layout, HistoryStore};

use super::source::{App, Seen, Source, READS};
use super::{Exit, Halt};
use crate::copies::storage::{join, ReadFail};
use crate::page_publish::{store_files, Stored};

/// Why an app isn't back, or not whole.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Lost {
    /// The folder is named and has no list.
    NoList,
    /// The list doesn't open.
    ListDamaged,
    /// No version of the data is good.
    NoData,
    /// Another app at the same address was made later.
    SamePath { page_id: String },
    /// The same page is in another folder of the set, with newer data.
    Twice,
    /// Nobody in the list of people owns it.
    NoOwner,
}

/// An app that is back.
#[derive(Debug)]
pub(super) struct Back {
    pub list: AppList,
    pub seen: Seen,
    pub data: CameBack,
    /// The published files are there.
    pub has_files: bool,
    /// Where they are now. `None` in a rehearsal.
    pub stored: Option<Stored>,
}

impl Back {
    pub fn whole(&self) -> bool {
        self.data.whole && self.has_files
    }

    /// The last version that is back.
    pub fn newest(&self) -> u64 {
        self.data.versions.last().map_or(0, |v| v.version.number)
    }
}

/// How one folder of the set came out.
#[derive(Debug)]
pub(super) enum Outcome {
    Back(Box<Back>),
    Not {
        list: Option<Box<AppList>>,
        seen: Option<Seen>,
        why: Lost,
    },
}

/// Where histories and files are made: a data folder of its own, on the same disk as VAM's.
pub(super) struct Workshop {
    pub layout: Drive9Layout,
}

impl Workshop {
    pub fn new(dir: &Path) -> io::Result<Self> {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
        std::fs::set_permissions(dir, Permissions::from_mode(0o700))?;
        Ok(Self {
            layout: Drive9Layout::new(dir),
        })
    }

    pub fn histories(&self) -> HistoryStore {
        HistoryStore::new(self.layout.clone())
    }

    /// Removes what was built for an app before.
    pub fn forget(&self, page: &str) -> io::Result<()> {
        let path = self.layout.data_set_path(page);
        for suffix in ["", "-journal", "-wal", "-shm"] {
            let mut name = path.clone().into_os_string();
            name.push(suffix);
            match std::fs::remove_file(name) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
        }
        Ok(())
    }
}

/// A file without a name, which is gone when this process ends, however it ends. Only locked
/// pieces lie in it (DS-R728).
#[cfg(target_os = "linux")]
fn unnamed(dir: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_TMPFILE)
        .open(dir)
}

/// Other systems can't make a file without a name, so it loses its name at once.
#[cfg(not(target_os = "linux"))]
fn unnamed(dir: &Path) -> io::Result<File> {
    let path = dir.join(crate::copies::random_name());
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)?;
    std::fs::remove_file(&path)?;
    Ok(file)
}

fn here(e: &io::Error) -> Halt {
    let text = match e.kind() {
        io::ErrorKind::StorageFull => "The disk is full.".to_string(),
        kind => format!("This machine can't write or read a file ({kind})."),
    };
    Halt::new(Exit::Failure, text)
}

pub(super) struct Bringer<'a> {
    pub source: &'a Source<'a>,
    /// `None`: only check.
    pub workshop: Option<&'a Workshop>,
    /// Where locked pieces wait to be opened.
    pub pieces_dir: std::path::PathBuf,
}

impl Bringer<'_> {
    /// Brings back one app folder. A list that changes meanwhile is read again, before anything is
    /// called damaged (DS-R712).
    pub fn app(&self, set: &SetList, folder: &str, first: &App) -> Result<Outcome, Halt> {
        let mut app = first.clone();
        for read in 1.. {
            let outcome = self.once(set, folder, &app)?;
            let good = matches!(&outcome, Outcome::Back(back) if back.whole());
            if good || read >= READS {
                return Ok(outcome);
            }
            let Ok(now) = self.source.app(set, folder)? else {
                return Ok(outcome);
            };
            if now.seen() == app.seen() {
                return Ok(outcome);
            }
            app = now;
        }
        unreachable!("the loop ends by itself")
    }

    fn once(&self, set: &SetList, folder: &str, app: &App) -> Result<Outcome, Halt> {
        let not = |why, seen: Option<&Seen>| Outcome::Not {
            list: app.list().cloned().map(Box::new),
            seen: seen.cloned(),
            why,
        };
        let (list, seen) = match app {
            App::Good(list, seen) => (list, seen),
            App::NoList => return Ok(not(Lost::NoList, None)),
            App::Damaged(seen) => return Ok(not(Lost::ListDamaged, Some(seen))),
        };
        let path = join(&self.source.path(&set.set), folder);
        let page = list.page.page_id.as_str();
        let histories = match self.workshop {
            Some(workshop) => {
                workshop.forget(page).map_err(|e| here(&e))?;
                Some(workshop.histories())
            }
            None => None,
        };
        let build = histories.as_ref().map(|store| (store, page));
        let mut fetch = |piece: &vam_storage::copy_format::Piece| {
            self.piece(&join(&path, &piece.name), piece.bytes)
        };
        let data = bring_back(&list.history, self.source.key, &mut fetch, build);
        let data = data.map_err(|e| match e {
            BringBackError::Fetch(halt) => halt,
            BringBackError::Io(e) => here(&e),
            BringBackError::History(e) => {
                tracing::error!("a history can't be built: {e}");
                let full = self.free_is_low();
                Halt::new(
                    Exit::Failure,
                    match full {
                        true => "The disk is full.",
                        false => "A history can't be written on this machine.",
                    },
                )
            }
        })?;
        if data.versions.is_empty() {
            return Ok(not(Lost::NoData, Some(seen)));
        }
        let files = self.files(&path, list)?;
        let stored = match self.workshop {
            Some(workshop) => {
                let all: Vec<(String, Vec<u8>)> = files
                    .iter()
                    .flatten()
                    .map(|file| (file.path.clone(), file.bytes.clone()))
                    .collect();
                let count = i64::try_from(all.len()).unwrap_or(i64::MAX);
                let space = &list.workspace.space_id;
                let stored = store_files(&workshop.layout, space, &all, count);
                Some(stored.map_err(|_| match self.free_is_low() {
                    true => Halt::new(Exit::Failure, "The disk is full."),
                    false => Halt::new(Exit::Failure, "The files of an app can't be written."),
                })?)
            }
            None => None,
        };
        Ok(Outcome::Back(Box::new(Back {
            list: (**list).clone(),
            seen: seen.clone(),
            data,
            has_files: files.is_some(),
            stored,
        })))
    }

    fn free_is_low(&self) -> bool {
        vam_storage::image_snapshot::free_bytes(&self.pieces_dir)
            .is_ok_and(|free| free < 16 * 1024 * 1024)
    }

    /// The published files, or `None` when they are missing or damaged.
    fn files(&self, path: &str, list: &AppList) -> Result<Option<Vec<CopiedFile>>, Halt> {
        let piece = &list.files.piece;
        let Some(locked) = self.piece(&join(path, &piece.name), piece.bytes)? else {
            return Ok(None);
        };
        match read_files(piece, locked, self.source.key) {
            Ok(files) => Ok(Some(files)),
            Err(CopyError::Io(e)) => Err(here(&e)),
            Err(_) => Ok(None),
        }
    }

    /// A piece as it is stored, still locked, or `None` when it isn't there.
    fn piece(&self, key: &str, bytes: u64) -> Result<Option<File>, Halt> {
        let file = unnamed(&self.pieces_dir).map_err(|e| here(&e))?;
        let there = self.source.ask(|| async {
            let mut file = &file;
            let start = file.seek(SeekFrom::Start(0)).and_then(|_| file.set_len(0));
            if let Err(e) = start {
                return Ok(Err(e));
            }
            // One byte more than it should have, so that a longer one is noticed.
            let read = self.source.storage;
            let read = read.read_into(key, bytes.saturating_add(1), &mut file);
            match read.await {
                Ok(there) => Ok(Ok(there)),
                Err(ReadFail::Here(e)) => Ok(Err(e)),
                Err(ReadFail::Storage(e)) => Err(e),
            }
        })?;
        if !there.map_err(|e| here(&e))? {
            return Ok(None);
        }
        let mut file = file;
        file.seek(SeekFrom::Start(0)).map_err(|e| here(&e))?;
        Ok(Some(file))
    }
}
