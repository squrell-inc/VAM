//! Reads an app's data folder from a frozen image or from a folder on this machine, with the
//! same result for the same files.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;

use super::disk::OpenDir;
use super::error::Kind;
use crate::disk::Drive9ImageIo;
use crate::error::Drive9Error;
use crate::image_read::{
    normalised_file_mode, refuse_name, valid_component, ImageEntry, ImageEntryKind, ImageLimits,
    ImageVisitor, RESERVED_TOP_LEVEL,
};
use crate::manifest::{DataLimits, DataUsage};

/// Where an app's data is read from. `folder` is the data folder's path inside the workspace,
/// such as `apps/bills/data`; stored paths are relative to it.
pub enum DataInput<'a> {
    /// A frozen disk image of the workspace.
    Image {
        io: &'a dyn Drive9ImageIo,
        image: &'a Path,
        limits: &'a ImageLimits,
        folder: &'a str,
    },
    /// The workspace as a folder on this machine. Nothing may write to it meanwhile.
    Folder {
        workspace: &'a Path,
        folder: &'a str,
    },
    /// No files, and no folder to read.
    Empty,
}

/// What was in the data folder and is not in the version.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LeftOut {
    pub links: u64,
    /// Devices, pipes and sockets.
    pub special: u64,
    /// Names that can't be a plain file name on every machine.
    pub names: u64,
}

pub(super) struct InputFile<'a> {
    /// Relative to the data folder.
    pub path: &'a str,
    pub size: u64,
    /// `0o644` or `0o755`.
    pub mode: u32,
}

type OnFile<'a> = dyn FnMut(InputFile<'_>, &mut dyn Read) -> Result<(), Kind> + 'a;

impl DataInput<'_> {
    /// Hands every plain file of the data folder to `on_file`, within `limits`.
    pub(super) fn read(
        &self,
        limits: &DataLimits,
        on_file: &mut OnFile<'_>,
    ) -> Result<(LeftOut, DataUsage), Kind> {
        let folder = match self {
            DataInput::Image { folder, .. } | DataInput::Folder { folder, .. } => folder,
            DataInput::Empty => return Ok(Default::default()),
        };
        let mut parts = folder.split('/');
        let reserved = parts
            .next()
            .is_some_and(|first| RESERVED_TOP_LEVEL.contains(&first));
        if reserved || !folder.split('/').all(valid_component) {
            return Err(Kind::InputMissing);
        }
        let mut meter = Meter {
            limits: *limits,
            bytes: 0,
            entries: 0,
            left_out: LeftOut::default(),
        };
        match self {
            DataInput::Empty => {}
            DataInput::Image {
                io, image, limits, ..
            } => {
                let mut visitor = FromImage {
                    folder,
                    meter: &mut meter,
                    on_file,
                    found: false,
                    replaced: false,
                    failed: None,
                };
                let walked = io.walk_image(image, limits, &mut visitor);
                if let Some(kind) = visitor.failed {
                    return Err(kind);
                }
                walked.map_err(|e| unreadable_image(&e))?;
                if visitor.replaced {
                    return Err(Kind::InputReplaced);
                }
                if !visitor.found {
                    return Err(Kind::InputMissing);
                }
            }
            DataInput::Folder { workspace, .. } => {
                let mut dir = open_dir(workspace)?;
                let mut depth = 0;
                for part in folder.split('/') {
                    dir = open_dir(&dir.names().join(part))?;
                    depth += 1;
                }
                FromFolder {
                    meter: &mut meter,
                    on_file,
                }
                .walk(&dir, "", depth)?;
            }
        }
        let read = DataUsage {
            bytes: meter.bytes,
            entries: meter.entries,
        };
        Ok((meter.left_out, read))
    }
}

/// Counts what the data folder holds against the caller's limits.
struct Meter {
    limits: DataLimits,
    bytes: u64,
    entries: u64,
    left_out: LeftOut,
}

impl Meter {
    /// Every name inside the data folder counts, also what is left out.
    fn entry(&mut self) -> Result<(), Kind> {
        self.entries += 1;
        if self.entries > self.limits.max_entries {
            return Err(Kind::OverEntries {
                limit: self.limits.max_entries,
            });
        }
        Ok(())
    }

    /// Called before a file's content is read.
    fn file(&mut self, size: u64) -> Result<(), Kind> {
        self.bytes = self.bytes.saturating_add(size);
        if self.bytes > self.limits.max_bytes {
            return Err(Kind::OverBytes {
                limit: self.limits.max_bytes,
            });
        }
        Ok(())
    }
}

/// The reader's own messages can name paths, so only the system error code is kept.
fn unreadable_image(e: &Drive9Error) -> Kind {
    let code = match e {
        Drive9Error::Io(e) => e.raw_os_error(),
        Drive9Error::IoAt { source, .. } => source.raw_os_error(),
        _ => None,
    };
    Kind::unreadable("read the image", code)
}

struct FromImage<'a, 'b> {
    folder: &'a str,
    meter: &'a mut Meter,
    on_file: &'a mut OnFile<'b>,
    found: bool,
    replaced: bool,
    failed: Option<Kind>,
}

impl FromImage<'_, '_> {
    /// `path` relative to the data folder, when it is inside it.
    fn inside<'p>(&self, path: &'p str) -> Option<&'p str> {
        path.strip_prefix(self.folder)?.strip_prefix('/')
    }

    /// Stops the walk. The real reason stays in `failed`: the walk's error type can't hold it.
    fn note(&mut self, result: Result<(), Kind>) -> Result<(), Drive9Error> {
        result.map_err(|kind| {
            self.failed = Some(kind);
            Drive9Error::ImageLimit("the data folder was refused".to_string())
        })
    }
}

impl ImageVisitor for FromImage<'_, '_> {
    fn wants_content(&mut self, entry: &ImageEntry) -> bool {
        self.inside(&entry.path).is_some()
    }

    fn visit(
        &mut self,
        entry: &ImageEntry,
        content: Option<&mut dyn Read>,
    ) -> Result<(), Drive9Error> {
        let is_dir = entry.kind == ImageEntryKind::Dir;
        if entry.path == self.folder {
            self.found = is_dir;
        }
        let on_the_way = self
            .folder
            .strip_prefix(&entry.path)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'));
        self.replaced |= on_the_way && !is_dir;
        let Some(path) = self.inside(&entry.path) else {
            return Ok(());
        };
        let take = || -> Result<(), Kind> {
            self.meter.entry()?;
            match (entry.kind, content) {
                (ImageEntryKind::File, Some(content)) => {
                    self.meter.file(entry.size)?;
                    let file = InputFile {
                        path,
                        size: entry.size,
                        mode: entry.mode,
                    };
                    (self.on_file)(file, content)?;
                }
                (ImageEntryKind::File, None) => {
                    return Err(Kind::unreadable("read the image", None));
                }
                (ImageEntryKind::Dir, _) => {}
                (ImageEntryKind::Special("symlink"), _) => self.meter.left_out.links += 1,
                (ImageEntryKind::Special(_), _) => self.meter.left_out.special += 1,
            }
            Ok(())
        };
        let result = take();
        self.note(result)
    }

    fn refused(&mut self, dir: &str) -> Result<(), Drive9Error> {
        if dir != self.folder && self.inside(dir).is_none() {
            return Ok(());
        }
        self.meter.left_out.names += 1;
        let result = self.meter.entry();
        self.note(result)
    }
}

/// Opens a folder of the input; its last name must not be a link.
fn open_dir(path: &Path) -> Result<OpenDir, Kind> {
    match OpenDir::open(path) {
        Ok(dir) => Ok(dir),
        Err(e) => Err(match e.raw_os_error() {
            Some(libc::ENOENT) => Kind::InputMissing,
            Some(libc::ENOTDIR | libc::ELOOP) => Kind::InputReplaced,
            code => Kind::unreadable("open the data folder", code),
        }),
    }
}

struct FromFolder<'a, 'b> {
    meter: &'a mut Meter,
    on_file: &'a mut OnFile<'b>,
}

impl FromFolder<'_, '_> {
    /// `rel` is the folder's path inside the data folder, `depth` its depth in the workspace, which
    /// is limited as in an image.
    fn walk(&mut self, dir: &OpenDir, rel: &str, depth: usize) -> Result<(), Kind> {
        const STEP: &str = "list the data folder";
        let failed = |e: io::Error| Kind::unreadable(STEP, e.raw_os_error());
        if depth > ImageLimits::default().max_depth {
            return Err(Kind::unreadable("list folders this deep", None));
        }
        let base = dir.names();
        let mut names = Vec::new();
        for entry in fs::read_dir(base).map_err(failed)? {
            let name = entry.map_err(failed)?.file_name();
            self.meter.entry()?;
            match name.to_str() {
                Some(name) if refuse_name(name.as_bytes()).is_none() => {
                    names.push(name.to_string());
                }
                _ => {
                    debug_assert!(refuse_name(name.as_bytes()).is_some());
                    self.meter.left_out.names += 1;
                }
            }
        }
        names.sort();
        for name in names {
            let path = base.join(&name);
            let meta = fs::symlink_metadata(&path).map_err(failed)?;
            let rel = match rel {
                "" => name,
                _ => format!("{rel}/{name}"),
            };
            if meta.is_dir() {
                let child = open_dir(&path).map_err(|_| Kind::unreadable(STEP, None))?;
                self.walk(&child, &rel, depth + 1)?;
            } else if meta.is_file() {
                self.meter.file(meta.len())?;
                let mut content = open_file(&path)?;
                let file = InputFile {
                    path: &rel,
                    size: meta.len(),
                    mode: normalised_file_mode((meta.permissions().mode() & 0o777) as u16),
                };
                (self.on_file)(file, &mut content)?;
            } else if meta.is_symlink() {
                self.meter.left_out.links += 1;
            } else {
                self.meter.left_out.special += 1;
            }
        }
        Ok(())
    }
}

/// Opens a plain file, never through a link and never waiting on a pipe put in its place.
fn open_file(path: &Path) -> Result<File, Kind> {
    const STEP: &str = "open a file";
    let failed = |e: io::Error| Kind::unreadable(STEP, e.raw_os_error());
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(failed)?;
    if !file.metadata().map_err(failed)?.is_file() {
        return Err(Kind::unreadable(STEP, None));
    }
    Ok(file)
}
