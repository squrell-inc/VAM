use std::ffi::{CString, OsString};
use std::fs;
use std::io::{Read as _, Write as _};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

use glob::Pattern;
use prost_types::Struct;
use regex::Regex;
use vam_spec::v1::{SideEffectClass, ToolSpec};
use vam_spec::validation::reserved_builtin_tool_names;
use vam_spec::workspace_path::{place, Place};
use walkdir::WalkDir;

use crate::exec::SubprocessToolResult;
use crate::skills::SKILLS_MOUNT;

pub const BUILTIN_ABI_VERSION: &str = "v1";
/// Guest-visible prefix stamped on skills-mount `read_file` / `grep` output.
pub const SOURCE_STAMP_PREFIX: &str = "Source: ";
const MAX_READ_BYTES: usize = 256 * 1024;
const MAX_GLOB_RESULTS: usize = 200;
const MAX_GREP_RESULTS: usize = 200;
/// Added to the note of a search that left matches out (TU-R323).
const NARROW: &str = "Narrow the pattern, or set path.";
const TODO_FILE: &str = ".vam/agent/todos.json";

pub fn is_builtin(tool_name: &str) -> bool {
    reserved_builtin_tool_names().contains(&tool_name)
}

pub fn builtin_digest(tool_name: &str) -> String {
    vam_spec::validation::builtin_tool_digest(tool_name)
}

pub fn workspace_root() -> PathBuf {
    std::env::var("VAM_WORKSPACE_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(crate::landlock::DEFAULT_WORKSPACE_ROOT))
}

fn get_string(args: &Struct, key: &str) -> Option<String> {
    args.fields.get(key).and_then(|v| {
        if let Some(prost_types::value::Kind::StringValue(s)) = &v.kind {
            Some(s.clone())
        } else {
            None
        }
    })
}

fn get_i64(args: &Struct, key: &str) -> Option<i64> {
    args.fields.get(key).and_then(|v| {
        if let Some(prost_types::value::Kind::NumberValue(n)) = &v.kind {
            Some(*n as i64)
        } else {
            None
        }
    })
}

fn get_bool(args: &Struct, key: &str) -> bool {
    args.fields
        .get(key)
        .and_then(|v| {
            if let Some(prost_types::value::Kind::BoolValue(b)) = &v.kind {
                Some(*b)
            } else {
                None
            }
        })
        .unwrap_or(false)
}

/// The path argument of a file tool: `path`, else `filepath`.
pub(crate) fn path_arg(args: &Struct) -> Option<String> {
    get_string(args, "path").or_else(|| get_string(args, "filepath"))
}

/// The path of a file tool as every later step takes it, read by the rule the node reads it with
/// (BA-R100): relative to the workspace (`.` for the workspace itself), or in the skills folder
/// this machine was given.
pub(crate) fn tool_path(raw: &str) -> Result<String, String> {
    let skills = skills_mount_root();
    let found = place(raw, &skills.to_string_lossy()).map_err(|e| e.to_string())?;
    Ok(match found {
        Place::Workspace(rel) if rel.is_empty() => ".".to_string(),
        Place::Workspace(rel) => rel,
        Place::Skills(rel) if rel.is_empty() => skills.display().to_string(),
        Place::Skills(rel) => skills.join(rel).display().to_string(),
    })
}

/// [`tool_path`] of a path that must be in the workspace.
fn normalize_rel_path(path: &str) -> Result<PathBuf, String> {
    let rel = PathBuf::from(tool_path(path)?);
    if rel.is_absolute() {
        return Err(vam_spec::workspace_path::Refused::Outside.to_string());
    }
    Ok(rel)
}

/// Why `read_file` gives nothing for a folder, and what lists it (BA-R140). `path` is as sent.
fn is_a_folder(path: &str, in_skills: bool) -> String {
    let list = if in_skills {
        "glob with this path"
    } else {
        "glob"
    };
    format!("'{path}' is a folder, not a file. Use {list} to list its files.")
}

pub(crate) fn skills_mount_root() -> PathBuf {
    std::env::var("VAM_SKILLS_MOUNT")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(SKILLS_MOUNT))
}

fn is_skills_mount_path(canonical: &Path) -> bool {
    let skills = skills_mount_root();
    let skills_canonical = skills.canonicalize().unwrap_or(skills);
    canonical.starts_with(&skills_canonical)
}

/// Map a canonical on-disk skills path to `/mnt/drive9/skills/<skill-id>/...`.
/// Never returns a host filesystem path.
fn guest_visible_skills_path(canonical: &Path) -> Option<String> {
    let skills_root = skills_mount_root();
    let skills_canonical = skills_root
        .canonicalize()
        .unwrap_or_else(|_| skills_root.clone());
    let rel = canonical.strip_prefix(&skills_canonical).ok()?;
    let rel_str = rel.to_string_lossy().replace('\\', "/");
    if rel_str.is_empty() {
        Some(SKILLS_MOUNT.to_string())
    } else {
        Some(format!("{SKILLS_MOUNT}/{rel_str}"))
    }
}

fn stamp_source(body: String, guest_path: &str) -> String {
    if body.is_empty() {
        format!("{SOURCE_STAMP_PREFIX}{guest_path}")
    } else {
        format!("{SOURCE_STAMP_PREFIX}{guest_path}\n{body}")
    }
}

fn display_search_path(path: &Path, root_canonical: &Path) -> String {
    if let Some(guest) = guest_visible_skills_path(path) {
        return guest;
    }
    path.strip_prefix(root_canonical)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

fn is_protected_write_path(rel: &Path) -> bool {
    let rel_str = rel.to_string_lossy().replace('\\', "/");
    if rel_str == ".vam/workspace.json"
        || rel_str == ".vam/SYSTEM.md"
        || rel_str.starts_with(".vam/threads/")
    {
        return true;
    }
    false
}

fn verify_inside_jail(canonical: &Path, root_canonical: &Path, path: &str) -> Result<(), String> {
    if !canonical.starts_with(root_canonical) {
        return Err(format!("path '{}' resolves outside workspace jail", path));
    }
    if is_skills_mount_path(canonical) {
        return Err("access to /mnt/drive9/skills is forbidden from workspace tools".to_string());
    }
    Ok(())
}

/// Resolve a read path: workspace-relative jail paths, or absolute read-only skills mount paths.
pub fn resolve_read_path(path: &str) -> Result<PathBuf, String> {
    let candidate = Path::new(path);
    if candidate.is_absolute() {
        let skills_root = skills_mount_root();
        let skills_canonical = skills_root
            .canonicalize()
            .unwrap_or_else(|_| skills_root.clone());
        let canonical = candidate
            .canonicalize()
            .map_err(|e| format!("failed to resolve path '{}': {}", path, e))?;
        if canonical.starts_with(&skills_canonical) {
            if !canonical.is_file() && !canonical.is_dir() {
                return Err(format!("failed to resolve path '{}': file not found", path));
            }
            return Ok(canonical);
        }
        return Err("absolute paths outside the workspace jail are not allowed".to_string());
    }
    resolve_jailed_path(path, false)
}

/// Base directory for glob/grep: `path` as [`tool_path`] gives it, else the workspace root.
fn search_root(path: Option<&str>) -> Result<PathBuf, String> {
    if let Some(path) = path {
        let p = Path::new(path);
        if p.is_absolute() {
            let skills_root = skills_mount_root();
            let skills_canonical = skills_root
                .canonicalize()
                .unwrap_or_else(|_| skills_root.clone());
            let canonical = p
                .canonicalize()
                .map_err(|e| format!("failed to resolve path '{}': {}", path, e))?;
            if !canonical.starts_with(&skills_canonical) {
                return Err(format!(
                    "path '{}' is outside the allowed skills mount",
                    path
                ));
            }
            if !canonical.is_dir() {
                return Err(format!("path '{}' is not a directory", path));
            }
            return Ok(canonical);
        }
        let resolved = resolve_jailed_path(path, false)?;
        if !resolved.is_dir() {
            return Err(format!("path '{}' is not a directory", path));
        }
        return Ok(resolved);
    }
    let root = workspace_root();
    Ok(root.canonicalize().unwrap_or(root))
}

/// Resolve a user-supplied path against the workspace jail.
///
/// For writes the protected-path checks run on the path as given and again on where it really
/// lands (after links), so a link inside the workspace cannot reach a protected path (RA-R12).
pub fn resolve_jailed_path(path: &str, for_write: bool) -> Result<PathBuf, String> {
    if for_write {
        let root = workspace_root();
        let root_canonical = root.canonicalize().unwrap_or_else(|_| root.clone());
        let rel = normalize_rel_path(path)?;
        // The deepest part of the path that exists already, resolved, before anything is created.
        let mut probe = root.join(&rel);
        while !probe.exists() {
            match probe.parent() {
                Some(p) => probe = p.to_path_buf(),
                None => break,
            }
        }
        if let Ok(real) = probe.canonicalize() {
            check_real_write_target(&real, &root_canonical, path)?;
        }
    }
    let resolved = resolve_jailed_path_unchecked(path, for_write)?;
    if for_write {
        let root = workspace_root();
        let root_canonical = root.canonicalize().unwrap_or_else(|_| root.clone());
        check_real_write_target(&resolved, &root_canonical, path)?;
    }
    Ok(resolved)
}

/// Refuse a write whose real target is a protected path or the parsed-document cache.
fn check_real_write_target(real: &Path, root_canonical: &Path, path: &str) -> Result<(), String> {
    if let Ok(rel) = real.strip_prefix(root_canonical) {
        if rel.starts_with(crate::docs::DOCS_DIR) {
            return Err(format!(
                "writes to '{}' are forbidden (parsed document copies are read-only)",
                path
            ));
        }
        if is_protected_write_path(rel) {
            return Err(format!(
                "writes to '{}' are forbidden (it resolves to a protected path)",
                path
            ));
        }
    }
    Ok(())
}

fn resolve_jailed_path_unchecked(path: &str, for_write: bool) -> Result<PathBuf, String> {
    let rel = normalize_rel_path(path)?;
    if for_write && is_protected_write_path(&rel) {
        return Err(format!(
            "writes to '{}' are forbidden (host timeline metadata)",
            rel.display()
        ));
    }
    if for_write && rel.starts_with(crate::docs::DOCS_DIR) {
        return Err(format!(
            "writes to '{}' are forbidden (parsed document copies are read-only)",
            rel.display()
        ));
    }

    let root = workspace_root();
    let candidate = root.join(&rel);
    let root_canonical = root.canonicalize().unwrap_or_else(|_| root.clone());

    if candidate.exists() {
        let canonical = candidate
            .canonicalize()
            .map_err(|e| format!("failed to resolve path '{}': {}", path, e))?;
        verify_inside_jail(&canonical, &root_canonical, path)?;
        return Ok(canonical);
    }

    if for_write {
        let parent = candidate
            .parent()
            .ok_or_else(|| format!("failed to resolve path '{}': no parent directory", path))?;
        fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create parent directories: {}", e))?;

        let canonical_parent = parent
            .canonicalize()
            .map_err(|e| format!("failed to resolve path '{}': {}", path, e))?;
        verify_inside_jail(&canonical_parent, &root_canonical, path)?;

        let file_name = candidate
            .file_name()
            .ok_or_else(|| format!("failed to resolve path '{}': no file name", path))?;
        let resolved = canonical_parent.join(file_name);
        verify_inside_jail(&resolved, &root_canonical, path)?;
        return Ok(resolved);
    }

    Err(format!("failed to resolve path '{}': file not found", path))
}

pub fn execute_builtin(
    tool_name: &str,
    args: Option<&Struct>,
) -> Result<SubprocessToolResult, String> {
    let args = args.cloned().unwrap_or_default();
    let output = match tool_name {
        "read_file" => read_file(&args)?,
        "write_file" => write_file(&args)?,
        "edit_file" => edit_file(&args)?,
        "delete_file" => delete_file(&args)?,
        "glob" => glob_search(&args)?,
        "grep" => grep_search(&args)?,
        "todo_write" => todo_write(&args)?,
        // The text line only: the agent loop runs `view_page` itself to attach the image part
        // and apply the live-image limit (`crate::view_page`).
        "view_page" => crate::view_page::run(&args, 0)?.text,
        // It needs the round's remaining time and the run's lease (`crate::try_app`).
        crate::try_app::TOOL_NAME => return Err("try_app runs in the agent loop only".to_string()),
        other => return Err(format!("unknown builtin tool '{}'", other)),
    };

    Ok(SubprocessToolResult {
        stdout: output.into_bytes(),
        stderr: Vec::new(),
        system_logs: String::new(),
        exit_code: 0,
        error: None,
        resource_usage: None,
    })
}

/// A string selector; a number (`pages: 7`) is read as its decimal text.
fn get_selector(args: &Struct, key: &str) -> Option<String> {
    get_string(args, key)
        .or_else(|| get_i64(args, key).map(|n| n.to_string()))
        .filter(|s| !s.trim().is_empty())
}

/// The lines of `content` from `offset` (from 1), at most `limit` of them and at most
/// [`MAX_READ_BYTES`] of whole lines, then a note that names the next offset when any are left
/// (TU-R320, TU-R321). A first line over the size limit is cut between two letters (TU-R322).
fn read_lines(content: &str, offset: usize, limit: Option<usize>) -> String {
    let lines: Vec<&str> = content.lines().collect();
    let start = offset.saturating_sub(1);
    let Some(first) = lines.get(start) else {
        return String::new();
    };
    if first.len() > MAX_READ_BYTES {
        return format!(
            "{}\n\n[Truncated: line {} is longer than 256 KB. Use run to read part of it, such as \
             cut -c.{}]",
            vam_spec::compaction::cap_str(first, MAX_READ_BYTES),
            start + 1,
            after_line(start + 1, lines.len())
        );
    }
    let last = limit.map_or(lines.len(), |l| start.saturating_add(l).min(lines.len()));
    let mut end = start + 1;
    let mut size = first.len();
    while end < last && size + 1 + lines[end].len() <= MAX_READ_BYTES {
        size += 1 + lines[end].len();
        end += 1;
    }
    let mut body = lines[start..end].join("\n");
    if end < lines.len() {
        if !body.is_empty() {
            body.push('\n');
        }
        body.push('\n');
        body.push_str(&read_on_note(start + 1, end, lines.len()));
    }
    body
}

const READ_ON_PREFIX: &str = "[Truncated: showing lines ";

/// The note under a file that is not shown whole.
fn read_on_note(from: usize, to: usize, total: usize) -> String {
    format!(
        "{READ_ON_PREFIX}{from}-{to} of {total} total. Read on with offset {}.]",
        to + 1
    )
}

/// Ends the note on a line that is too long to show: where the lines after it start (TU-R321).
fn after_line(line: usize, total: usize) -> String {
    if line < total {
        format!(" For the lines after it, use offset {}.", line + 1)
    } else {
        String::new()
    }
}

/// [`read_on_note`] read back: the first and last line shown and the file's total.
fn parse_read_on_note(note: &str) -> Option<(usize, usize, usize)> {
    let (range, rest) = note.strip_prefix(READ_ON_PREFIX)?.split_once(" of ")?;
    let (from, to) = range.split_once('-')?;
    let total = rest.split_once(' ')?.0;
    let parsed = (from.parse().ok()?, to.parse().ok()?, total.parse().ok()?);
    (read_on_note(parsed.0, parsed.1, parsed.2) == note).then_some(parsed)
}

/// Cuts a `read_file` result again, to at most `room` bytes of whole lines, and corrects its
/// [`read_on_note`] to the lines still shown. `None` when the result does not end in that note.
/// The returned note belongs after everything else in the message.
pub(crate) fn recut_read(text: &str, room: usize) -> Option<(String, String)> {
    let (body, note) = text.rsplit_once('\n')?;
    let (from, _, total) = parse_read_on_note(note)?;
    let body = body.strip_suffix('\n').unwrap_or(body);
    // The `Source:` line of a skill file is not one of the file's lines.
    let (stamp, lines) = match body.split_once('\n') {
        Some((stamp, rest)) if stamp.starts_with(SOURCE_STAMP_PREFIX) => (Some(stamp), rest),
        _ => (None, body),
    };
    let room = room.saturating_sub(stamp.map_or(0, |s| s.len() + 1));
    let kept = vam_spec::compaction::cap_str(lines, room);
    let whole = if kept.len() == lines.len() || lines.as_bytes().get(kept.len()) == Some(&b'\n') {
        Some(kept.as_str())
    } else {
        kept.rfind('\n').map(|end| &kept[..end])
    };
    let (kept, note) = match whole {
        Some(whole) => (
            whole,
            read_on_note(from, from + whole.matches('\n').count(), total),
        ),
        // Not even the first line fits: an offset would not move the reader on.
        None => (
            kept.as_str(),
            format!(
                "[Truncated: line {from} is too long to show whole here. Use run to read part of \
                 it, such as cut -c.{}]",
                after_line(from, total)
            ),
        ),
    };
    let kept = match stamp {
        Some(stamp) => format!("{stamp}\n{kept}"),
        None => kept.to_string(),
    };
    Some((kept, note))
}

/// The folder of the apps. The file tools go into it without following a link (FA-R125).
const APPS: &str = "apps";

const FOLDER_FLAGS: libc::c_int =
    libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;

/// The names that lead from the workspace to `rel`, when the first of them is `apps`. `None` for
/// every other path, also for one that is refused elsewhere (absolute, `..`, a null byte).
fn apps_names(rel: &Path) -> Option<Vec<OsString>> {
    if rel.as_os_str().as_bytes().contains(&0) {
        return None;
    }
    let mut names = Vec::new();
    for part in rel.components() {
        match part {
            Component::CurDir => {}
            Component::Normal(name) => names.push(name.to_os_string()),
            _ => return None,
        }
    }
    (names.first()? == APPS).then_some(names)
}

/// [`apps_names`] of where a resolved path lands: a link outside `apps/` can lead into it.
fn landed_in_apps(resolved: &Path) -> Option<Vec<OsString>> {
    let root = workspace_root();
    let root = root.canonicalize().unwrap_or(root);
    apps_names(resolved.strip_prefix(root).ok()?)
}

fn is_a_link(at: &Path) -> String {
    format!("{} is a link. Use the real path", at.display())
}

/// FA-R125: refuses a path in `apps/` that goes through a link, also at `apps` itself. vamd can't
/// see links, and what it judged is the path. Each part down to the first missing one is looked at.
fn no_link_in_apps(path: &str) -> Result<(), String> {
    let root = workspace_root();
    let Some(names) = apps_names(Path::new(path)) else {
        return Ok(());
    };
    let mut at = root;
    let mut so_far = PathBuf::new();
    for name in names {
        at.push(&name);
        so_far.push(&name);
        match fs::symlink_metadata(&at) {
            Ok(found) if found.file_type().is_symlink() => return Err(is_a_link(&so_far)),
            Ok(_) => {}
            Err(e) if matches!(e.raw_os_error(), Some(libc::ENOENT | libc::ENOTDIR)) => break,
            Err(e) => return Err(format!("failed to resolve path '{path}': {e}")),
        }
    }
    Ok(())
}

/// A name in `apps/`, reached from the workspace one folder after another without following a
/// link. What a tool then does, it does in this opened folder, so a folder that is swapped for a
/// link after [`no_link_in_apps`] looked at it is not followed either.
struct InApps {
    folder: OwnedFd,
    name: CString,
    /// Where it is: there is no link on the way.
    real: PathBuf,
}

/// `openat` in an opened folder.
fn open_at(
    folder: &OwnedFd,
    name: &CString,
    flags: libc::c_int,
    mode: libc::c_uint,
) -> std::io::Result<OwnedFd> {
    // SAFETY: a valid descriptor and C string; the result is checked.
    let raw = unsafe { libc::openat(folder.as_raw_fd(), name.as_ptr(), flags, mode) };
    if raw < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: a fresh descriptor that nothing else owns.
    Ok(unsafe { OwnedFd::from_raw_fd(raw) })
}

/// Whether `name` in `folder` is a link now.
fn link_at(folder: &OwnedFd, name: &CString) -> bool {
    // SAFETY: a zeroed `stat` is a valid value, which fstatat fills.
    let mut found: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: a valid descriptor, a C string and room for one `stat`.
    let looked = unsafe {
        libc::fstatat(
            folder.as_raw_fd(),
            name.as_ptr(),
            &mut found,
            libc::AT_SYMLINK_NOFOLLOW,
        )
    };
    looked == 0 && found.st_mode & libc::S_IFMT == libc::S_IFLNK
}

/// Leaves an opened file or folder to the agent's user, as [`hand_to_agent_user`] does by name.
fn give_opened_to_agent_user(opened: &impl AsRawFd) {
    // SAFETY: geteuid has no preconditions.
    if unsafe { libc::geteuid() } != 0 {
        return;
    }
    // SAFETY: a valid descriptor. As for the names, a failure is not an error of the write.
    let _ = unsafe { libc::fchown(opened.as_raw_fd(), AGENT_UID, AGENT_GID) };
}

/// Opens the way to `names`, which start with `apps`. `None` when a folder on the way is missing
/// and `make` is off.
fn open_in_apps(names: &[OsString], make: bool) -> Result<Option<InApps>, String> {
    let c_name = |name: &OsString| {
        CString::new(name.as_bytes()).map_err(|_| "path contains null byte".to_string())
    };
    let root = workspace_root();
    let mut real = root.canonicalize().unwrap_or(root);
    let mut folder: OwnedFd = fs::File::open(&real)
        .map_err(|e| format!("failed to open the workspace: {e}"))?
        .into();
    let Some((last, parents)) = names.split_last() else {
        return Ok(None);
    };
    let mut so_far = PathBuf::new();
    for name in parents {
        so_far.push(name);
        real.push(name);
        let name = c_name(name)?;
        let mut made = None;
        if make {
            // SAFETY: a valid descriptor and C string. mkdirat follows no link.
            let result = unsafe { libc::mkdirat(folder.as_raw_fd(), name.as_ptr(), 0o777) };
            made = Some((result == 0, std::io::Error::last_os_error()));
        }
        folder = match open_at(&folder, &name, FOLDER_FLAGS, 0) {
            Ok(next) => {
                if made.is_some_and(|(new, _)| new) {
                    give_opened_to_agent_user(&next);
                }
                next
            }
            Err(_) if link_at(&folder, &name) => return Err(is_a_link(&so_far)),
            Err(e) if e.raw_os_error() == Some(libc::ENOENT) => match made {
                Some((_, why)) => {
                    return Err(format!("failed to create parent directories: {why}"))
                }
                None => return Ok(None),
            },
            Err(e) => {
                return Err(format!(
                    "failed to resolve path '{}': {e}",
                    so_far.display()
                ))
            }
        };
    }
    real.push(last);
    Ok(Some(InApps {
        folder,
        name: c_name(last)?,
        real,
    }))
}

/// Opens the file itself, never through a link.
fn open_entry(entry: &InApps, flags: libc::c_int) -> std::io::Result<fs::File> {
    // Without a wait, so that a pipe put there does not hold the tool.
    let flags = flags | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC;
    let file = fs::File::from(open_at(&entry.folder, &entry.name, flags, 0o666)?);
    let meta = file.metadata()?;
    if !meta.is_file() && !meta.is_dir() {
        return Err(std::io::Error::other("not a regular file"));
    }
    Ok(file)
}

/// The content of a file in `apps/`, and where it is. The inner error is the system's.
fn read_in_apps(names: &[OsString]) -> Result<std::io::Result<(PathBuf, Vec<u8>)>, String> {
    let Some(entry) = open_in_apps(names, false)? else {
        return Ok(Err(std::io::Error::from_raw_os_error(libc::ENOENT)));
    };
    let mut bytes = Vec::new();
    let read = open_entry(&entry, libc::O_RDONLY).and_then(|mut f| f.read_to_end(&mut bytes));
    match read {
        Ok(_) => Ok(Ok((entry.real, bytes))),
        Err(_) if link_at(&entry.folder, &entry.name) => {
            Err(is_a_link(&names.iter().collect::<PathBuf>()))
        }
        Err(e) => Ok(Err(e)),
    }
}

/// Writes `bytes` to a file in `apps/`, or adds them with `append`, and gives its size. A file
/// with more than one name is not written to: its content goes to a new file of the same mode and
/// owner beside it, which then takes this name, so the other names keep what they had (FA-R124).
fn write_in_apps(
    path: &str,
    names: &[OsString],
    bytes: &[u8],
    append: bool,
) -> Result<u64, String> {
    let entry = open_in_apps(names, true)?
        .ok_or_else(|| format!("failed to resolve path '{path}': no file name"))?;
    let failed = |e: std::io::Error| {
        if link_at(&entry.folder, &entry.name) {
            is_a_link(Path::new(path))
        } else if append {
            format!("failed to append to '{path}': {e}")
        } else {
            format!("failed to write '{path}': {e}")
        }
    };
    let mut flags = libc::O_RDWR | libc::O_CREAT;
    if append {
        flags |= libc::O_APPEND;
    }
    let mut file = open_entry(&entry, flags).map_err(failed)?;
    let meta = file.metadata().map_err(failed)?;
    if meta.nlink() > 1 {
        file = replace_file(&entry, &meta, |new| {
            if append {
                std::io::copy(&mut file, new)?;
            }
            new.write_all(bytes)
        })
        .map_err(failed)?;
    } else {
        if !append {
            file.set_len(0).map_err(failed)?;
        }
        file.write_all(bytes).map_err(failed)?;
    }
    give_opened_to_agent_user(&file);
    Ok(file.metadata().map(|m| m.len()).unwrap_or(0))
}

/// Puts a new file in `entry`'s place: made beside it, filled by `fill`, given the mode and owner
/// of `old`, and renamed over the name. When a step fails, the new file is removed and the old
/// one is as it was.
fn replace_file(
    entry: &InApps,
    old: &fs::Metadata,
    fill: impl FnOnce(&mut fs::File) -> std::io::Result<()>,
) -> std::io::Result<fs::File> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let flags = libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC;
    let mut tries = 0;
    let (temp, mut new) = loop {
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let temp = CString::new(format!(".vam-copy-{}-{number}", std::process::id()))?;
        match open_at(&entry.folder, &temp, flags, 0o600) {
            Ok(opened) => break (temp, fs::File::from(opened)),
            // The agent can put a file of this name there.
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && tries < 100 => tries += 1,
            Err(e) => return Err(e),
        }
    };
    let at = entry.folder.as_raw_fd();
    let done = (|| {
        fill(&mut new)?;
        let now = new.metadata()?;
        if (now.uid(), now.gid()) != (old.uid(), old.gid()) {
            // SAFETY: a valid descriptor; the result is checked.
            if unsafe { libc::fchown(new.as_raw_fd(), old.uid(), old.gid()) } != 0 {
                return Err(std::io::Error::last_os_error());
            }
        }
        // After the writes and the owner, which both clear bits of a mode.
        new.set_permissions(fs::Permissions::from_mode(old.mode() & 0o7777))?;
        // SAFETY: a valid descriptor and C strings; the result is checked. A link at the name is
        // replaced, not followed.
        if unsafe { libc::renameat(at, temp.as_ptr(), at, entry.name.as_ptr()) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    })();
    if let Err(e) = done {
        // SAFETY: a valid descriptor and C string. The error to report is the one above.
        unsafe { libc::unlinkat(at, temp.as_ptr(), 0) };
        return Err(e);
    }
    Ok(new)
}

fn read_file(args: &Struct) -> Result<String, String> {
    let sent = path_arg(args).ok_or_else(|| "read_file requires 'path'".to_string())?;
    let path = tool_path(&sent)?;
    let folder = || is_a_folder(&sent, Path::new(&path).is_absolute());
    let offset = get_i64(args, "offset").unwrap_or(1).max(1) as usize;
    let limit = get_i64(args, "limit").map(|l| l.max(1) as usize);
    let pages = get_selector(args, "pages");
    let sheet = get_selector(args, "sheet");
    let range = get_selector(args, "range");
    let has_selector = pages.is_some() || sheet.is_some() || range.is_some();

    no_link_in_apps(&path)?;
    let (resolved, bytes) = match apps_names(Path::new(&path)) {
        Some(names) => read_in_apps(&names)?.map_err(|e| match e.kind() {
            std::io::ErrorKind::IsADirectory => folder(),
            std::io::ErrorKind::NotFound => {
                format!("failed to resolve path '{path}': file not found")
            }
            _ => format!("failed to read '{path}': {e}"),
        })?,
        None => {
            let resolved = resolve_read_path(&path)?;
            if resolved.is_dir() {
                return Err(folder());
            }
            let bytes =
                fs::read(&resolved).map_err(|e| format!("failed to read '{}': {}", path, e))?;
            (resolved, bytes)
        }
    };
    let guest_source = guest_visible_skills_path(&resolved);
    let content = match String::from_utf8(bytes) {
        Ok(text) => {
            if has_selector {
                return Err(vam_doc::DocError::BadSelector(
                    "pages, sheet and range are for PDF, Office and spreadsheet files; this is a text file, so use offset and limit".to_string(),
                )
                .for_path(&path));
            }
            text
        }
        Err(e) => {
            let bytes = e.into_bytes();
            return read_binary(&path, &resolved, &bytes, pages, sheet, range);
        }
    };

    let mut out = read_lines(&content, offset, limit);

    if let Some(guest) = guest_source {
        out = stamp_source(out, &guest);
    }

    Ok(out)
}

/// Whether this run's host-advertised tool list holds `view_page` (HH-R63). Set once at run start
/// from the list the guest already reads; an unreadable list leaves it off.
static VIEW_PAGE_OFFERED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Records whether this run is offered `view_page`, from the host-advertised tool list (HH-R63).
pub(crate) fn set_view_page_offered(offered: bool) {
    VIEW_PAGE_OFFERED.store(offered, std::sync::atomic::Ordering::Relaxed);
}

fn view_page_offered() -> bool {
    VIEW_PAGE_OFFERED.load(std::sync::atomic::Ordering::Relaxed)
}

/// `read_file` on a file that is not UTF-8: a document card or part (RA-R1 to RA-R7), an image's
/// binary line plus its size (RA-R14), or the binary line plus "not supported" (RA-R14).
fn read_binary(
    path: &str,
    resolved: &Path,
    bytes: &[u8],
    pages: Option<String>,
    sheet: Option<String>,
    range: Option<String>,
) -> Result<String, String> {
    let mime = binary_mime(bytes, path);
    let line = format!("[binary file: {}, {}, {} bytes]", path, mime, bytes.len());
    if let Some(kind) = vam_doc::Kind::from_mime(mime) {
        let sel = vam_doc::render::Selector::from_args(pages, sheet, range)
            .map_err(|e| e.for_path(path))?;
        let ws = workspace_root();
        // RA-R15, HH-R60: with no reader, the binary line is followed by the plain reason.
        return Ok(
            crate::docs::read_document(&ws, path, resolved, bytes, kind, &sel)?
                .unwrap_or_else(|| format!("{line}\n{}", vam_doc::reason::READER_MISSING)),
        );
    }
    if pages.is_some() || sheet.is_some() || range.is_some() {
        return Err(vam_doc::DocError::UnsupportedType(format!(
            "{mime} files are not read by pages, sheet or range; read_file reads PDF, DOCX, PPTX, XLSX, XLS and ODS"
        ))
        .for_path(path));
    }
    if mime.starts_with("image/") {
        let size = match image_dimensions(bytes) {
            Some((w, h)) => format!("Image size: {w}x{h} pixels"),
            None => "Image size: unknown (the image header could not be read)".to_string(),
        };
        // HH-R63: a run not offered view_page is told why only the size is shown.
        if view_page_offered() {
            return Ok(format!("{line}\n{size}"));
        }
        return Ok(format!(
            "{line}\n{size}\n{}",
            vam_doc::reason::NO_VISION_MODEL
        ));
    }
    Ok(format!("{line}\nReading this type is not supported."))
}

fn be16(b: &[u8], i: usize) -> Option<u32> {
    Some(u16::from_be_bytes([*b.get(i)?, *b.get(i + 1)?]) as u32)
}

fn le16(b: &[u8], i: usize) -> Option<u32> {
    Some(u16::from_le_bytes([*b.get(i)?, *b.get(i + 1)?]) as u32)
}

fn le24(b: &[u8], i: usize) -> Option<u32> {
    Some(u32::from_le_bytes([
        *b.get(i)?,
        *b.get(i + 1)?,
        *b.get(i + 2)?,
        0,
    ]))
}

/// Width and height of a PNG, JPEG, GIF or WebP, from its header.
fn image_dimensions(b: &[u8]) -> Option<(u32, u32)> {
    if b.starts_with(&[0x89, b'P', b'N', b'G']) && b.get(12..16) == Some(b"IHDR") {
        let w = u32::from_be_bytes(b.get(16..20)?.try_into().ok()?);
        let h = u32::from_be_bytes(b.get(20..24)?.try_into().ok()?);
        return Some((w, h));
    }
    if b.starts_with(b"GIF8") {
        return Some((le16(b, 6)?, le16(b, 8)?));
    }
    if b.len() >= 16 && &b[0..4] == b"RIFF" && &b[8..12] == b"WEBP" {
        return match &b[12..16] {
            b"VP8 " => Some((le16(b, 26)? & 0x3FFF, le16(b, 28)? & 0x3FFF)),
            b"VP8L" => {
                let (b1, b2, b3, b4) = (
                    *b.get(21)? as u32,
                    *b.get(22)? as u32,
                    *b.get(23)? as u32,
                    *b.get(24)? as u32,
                );
                Some((
                    1 + (b1 | ((b2 & 0x3F) << 8)),
                    1 + ((b2 >> 6) | (b3 << 2) | ((b4 & 0x0F) << 10)),
                ))
            }
            b"VP8X" => Some((1 + le24(b, 24)?, 1 + le24(b, 27)?)),
            _ => None,
        };
    }
    if b.starts_with(&[0xFF, 0xD8]) {
        let mut i = 2;
        while i + 3 < b.len() {
            if b[i] != 0xFF {
                i += 1;
                continue;
            }
            let m = b[i + 1];
            if m == 0xFF || m == 0x01 || (0xD0..=0xD8).contains(&m) {
                i += if m == 0xFF { 1 } else { 2 };
                continue;
            }
            if (0xC0..=0xCF).contains(&m) && m != 0xC4 && m != 0xC8 && m != 0xCC {
                return Some((be16(b, i + 7)?, be16(b, i + 5)?));
            }
            i += 2 + be16(b, i + 2)? as usize;
        }
    }
    None
}

fn write_file(args: &Struct) -> Result<String, String> {
    let path = path_arg(args).ok_or_else(|| "write_file requires 'path'".to_string())?;
    let path = tool_path(&path)?;
    let bytes = match (
        get_string(args, "content"),
        get_string(args, "content_base64"),
    ) {
        (Some(text), None) => text.into_bytes(),
        (None, Some(encoded)) => decode_content_base64(&encoded)?,
        _ => return Err("write_file needs exactly one of content or content_base64".to_string()),
    };
    // `append: true` adds the bytes to the end of the file (HH-R120).
    let append = match args.fields.get("append").and_then(|v| v.kind.as_ref()) {
        None | Some(prost_types::value::Kind::NullValue(_)) => false,
        Some(prost_types::value::Kind::BoolValue(b)) => *b,
        Some(_) => return Err("write_file 'append' must be true or false".to_string()),
    };

    no_link_in_apps(&path)?;
    if let Some(names) = apps_names(Path::new(&path)) {
        let total = write_in_apps(&path, &names, &bytes, append)?;
        return Ok(written(&path, bytes.len(), append.then_some(total)));
    }
    let created = missing_parent_dirs(&path);
    let resolved = resolve_jailed_path(&path, true)?;
    if let Some(parent) = resolved.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create parent directories: {}", e))?;
    }
    if let Some(names) = landed_in_apps(&resolved) {
        let total = write_in_apps(&path, &names, &bytes, append)?;
        hand_to_agent_user(&path, &resolved, &created);
        return Ok(written(&path, bytes.len(), append.then_some(total)));
    }
    if append {
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&resolved)
            .map_err(|e| format!("failed to open '{}': {}", path, e))?;
        file.write_all(&bytes)
            .map_err(|e| format!("failed to append to '{}': {}", path, e))?;
        let total = file.metadata().map(|m| m.len()).unwrap_or(0);
        drop(file);
        hand_to_agent_user(&path, &resolved, &created);
        return Ok(written(&path, bytes.len(), Some(total)));
    }
    fs::write(&resolved, &bytes).map_err(|e| format!("failed to write '{}': {}", path, e))?;
    hand_to_agent_user(&path, &resolved, &created);
    Ok(written(&path, bytes.len(), None))
}

/// The answer of `write_file`; `total` is the file's size after an append.
fn written(path: &str, bytes: usize, total: Option<u64>) -> String {
    match total {
        Some(total) => format!("Appended {bytes} bytes to {path} (now {total} bytes)"),
        None => format!("Wrote {bytes} bytes to {path}"),
    }
}

/// Largest decoded size `write_file` accepts through `content_base64`.
const MAX_BASE64_DECODED_BYTES: usize = 10 * 1024 * 1024;

/// Decodes standard base64, refusing an input whose decoded size would pass the cap before any
/// decoding happens, so memory stays bounded.
fn decode_content_base64(encoded: &str) -> Result<Vec<u8>, String> {
    use base64::Engine as _;
    let data_len = encoded.trim_end_matches('=').len();
    if data_len / 4 * 3 + (data_len % 4) * 3 / 4 > MAX_BASE64_DECODED_BYTES {
        return Err("content_base64 decodes to more than 10 MiB; write_file accepts at most 10 MiB per call".to_string());
    }
    base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .map_err(|e| format!("content_base64 is not valid standard base64: {e}"))
}

/// The agent user's ids in the guest (`/etc/passwd`), as guest init hands the workspace over.
#[cfg(unix)]
pub(crate) const AGENT_UID: u32 = 1000;
#[cfg(unix)]
pub(crate) const AGENT_GID: u32 = 100;

/// Workspace folders `path` needs that do not exist yet, outermost first.
fn missing_parent_dirs(path: &str) -> Vec<PathBuf> {
    let Ok(rel) = normalize_rel_path(path) else {
        return Vec::new();
    };
    let root = workspace_root();
    let mut missing = Vec::new();
    let mut dir = root.join(&rel);
    while dir.pop() && dir != root && dir.starts_with(&root) {
        if fs::symlink_metadata(&dir).is_ok() {
            break;
        }
        missing.push(dir.clone());
    }
    missing.reverse();
    missing
}

/// While the runtime is root (it is in the guest), leave a file the builtin tools wrote, and any
/// folder it created, owned by the agent user so a script can change it later. The top-level
/// `.vam/` tree stays root-owned, like the boot hand-over.
#[cfg(unix)]
fn hand_to_agent_user(path: &str, file: &Path, created_dirs: &[PathBuf]) {
    // SAFETY: geteuid has no preconditions.
    if unsafe { libc::geteuid() } != 0 {
        return;
    }
    if normalize_rel_path(path)
        .ok()
        .and_then(|rel| rel.components().next().map(|c| c.as_os_str() == ".vam"))
        .unwrap_or(false)
    {
        return;
    }
    use std::os::unix::ffi::OsStrExt;
    for target in created_dirs.iter().map(PathBuf::as_path).chain([file]) {
        if let Ok(c) = std::ffi::CString::new(target.as_os_str().as_bytes()) {
            // SAFETY: `c` is a valid NUL-terminated path; lchown never follows a link.
            let _ = unsafe { libc::lchown(c.as_ptr(), AGENT_UID, AGENT_GID) };
        }
    }
}

#[cfg(not(unix))]
fn hand_to_agent_user(_path: &str, _file: &Path, _created_dirs: &[PathBuf]) {}

const OFFICE_MIMES: [(&str, &str); 4] = [
    (
        "docx",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
    ),
    (
        "xlsx",
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
    ),
    (
        "pptx",
        "application/vnd.openxmlformats-officedocument.presentationml.presentation",
    ),
    ("ods", "application/vnd.oasis.opendocument.spreadsheet"),
];

/// Type of a non-text file: magic bytes first, then the extension, else octet-stream.
pub(crate) fn binary_mime(bytes: &[u8], path: &str) -> &'static str {
    let ext = Path::new(path)
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let office = OFFICE_MIMES
        .iter()
        .find(|(e, _)| *e == ext)
        .map(|(_, mime)| *mime);
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        "image/png"
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        "image/jpeg"
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        "image/gif"
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        "image/webp"
    } else if bytes.starts_with(b"%PDF-") {
        "application/pdf"
    } else if ext == "xls" && bytes.starts_with(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]) {
        "application/vnd.ms-excel"
    } else if bytes.starts_with(b"PK\x03\x04")
        || bytes.starts_with(b"PK\x05\x06")
        || bytes.starts_with(b"PK\x07\x08")
    {
        office.unwrap_or("application/zip")
    } else if let Some(mime) = office {
        mime
    } else {
        match ext.as_str() {
            "zip" => "application/zip",
            "png" => "image/png",
            "jpg" | "jpeg" => "image/jpeg",
            "gif" => "image/gif",
            "webp" => "image/webp",
            "pdf" => "application/pdf",
            _ => "application/octet-stream",
        }
    }
}

fn edit_file(args: &Struct) -> Result<String, String> {
    let path = path_arg(args).ok_or_else(|| "edit_file requires 'path'".to_string())?;
    let path = tool_path(&path)?;
    let old_string = get_string(args, "old_string")
        .ok_or_else(|| "edit_file requires 'old_string'".to_string())?;
    let new_string = get_string(args, "new_string").unwrap_or_default();
    let replace_all = get_bool(args, "replace_all");

    no_link_in_apps(&path)?;
    let unread = |e: std::io::Error| format!("failed to read '{}': {}", path, e);
    // A path in `apps/` is not resolved: it has no link, and nothing is made on the way.
    let (mut apps, mut resolved) = (apps_names(Path::new(&path)), PathBuf::new());
    let bytes = match &apps {
        Some(names) => read_in_apps(names)?.map_err(unread)?.1,
        None => {
            resolved = resolve_jailed_path(&path, true)?;
            apps = landed_in_apps(&resolved);
            fs::read(&resolved).map_err(unread)?
        }
    };
    let content = String::from_utf8(bytes).map_err(|_| {
        "edit_file only edits text; use write_file with content_base64 or a script".to_string()
    })?;

    let count = content.matches(&old_string).count();
    if count == 0 {
        return Err(format!(
            "old_string not found in '{}' (unique match required)",
            path
        ));
    }
    if !replace_all && count > 1 {
        return Err(format!(
            "old_string appears {} times in '{}'; set replace_all=true or provide a more unique old_string",
            count, path
        ));
    }

    let updated = if replace_all {
        content.replace(&old_string, &new_string)
    } else {
        content.replacen(&old_string, &new_string, 1)
    };

    match &apps {
        Some(names) => {
            write_in_apps(&path, names, updated.as_bytes(), false)?;
        }
        None => {
            fs::write(&resolved, &updated)
                .map_err(|e| format!("failed to write '{}': {}", path, e))?;
            hand_to_agent_user(&path, &resolved, &[]);
        }
    }

    let replaced = if replace_all { count } else { 1 };
    Ok(format!("Replaced {} occurrence(s) in {}", replaced, path))
}

fn delete_file(args: &Struct) -> Result<String, String> {
    let path = path_arg(args).ok_or_else(|| "delete_file requires 'path'".to_string())?;
    let path = tool_path(&path)?;

    no_link_in_apps(&path)?;
    let folder = || format!("'{path}' is a directory; delete_file only removes files");
    let failed = |e: std::io::Error| format!("failed to delete '{path}': {e}");
    if let Some(names) = apps_names(Path::new(&path)) {
        let entry = open_in_apps(&names, false)?
            .ok_or_else(|| failed(std::io::Error::from_raw_os_error(libc::ENOENT)))?;
        // SAFETY: a valid descriptor and C string; the result is checked. unlinkat removes a
        // name, also one that is a link by now, and follows nothing.
        if unsafe { libc::unlinkat(entry.folder.as_raw_fd(), entry.name.as_ptr(), 0) } != 0 {
            let e = std::io::Error::last_os_error();
            return Err(match e.raw_os_error() {
                Some(libc::EISDIR) => folder(),
                _ => failed(e),
            });
        }
    } else {
        let resolved = resolve_jailed_path(&path, true)?;
        if resolved.is_dir() {
            return Err(folder());
        }
        fs::remove_file(&resolved).map_err(failed)?;
    }
    // A parsed copy whose source is gone goes too (RA-R13).
    crate::docs::sweep(&workspace_root());
    Ok(format!("Deleted {}", path))
}

/// The folder `names` in `apps/`, opened for a search.
fn open_folder_in_apps(path: &str, names: &[OsString]) -> Result<OwnedFd, String> {
    let missing = || format!("failed to resolve path '{path}': file not found");
    let entry = open_in_apps(names, false)?.ok_or_else(missing)?;
    open_at(&entry.folder, &entry.name, FOLDER_FLAGS, 0).map_err(|e| {
        if link_at(&entry.folder, &entry.name) {
            is_a_link(Path::new(path))
        } else {
            match e.raw_os_error() {
                Some(libc::ENOENT) => missing(),
                Some(libc::ENOTDIR) => format!("path '{path}' is not a directory"),
                _ => format!("failed to resolve path '{path}': {e}"),
            }
        }
    })
}

fn glob_search(args: &Struct) -> Result<String, String> {
    let pattern_str = get_string(args, "pattern")
        .or_else(|| get_string(args, "glob_pattern"))
        .ok_or_else(|| "glob requires 'pattern'".to_string())?;

    let pattern = Pattern::new(&pattern_str)
        .map_err(|e| format!("invalid glob pattern '{}': {}", pattern_str, e))?;

    let path = path_arg(args).map(|p| tool_path(&p)).transpose()?;
    if let Some(path) = &path {
        no_link_in_apps(path)?;
    }
    let in_apps = path.as_deref().and_then(|p| apps_names(Path::new(p)));
    // In `apps/` the walk starts at the opened folder, which stays open until it is over.
    let (root_canonical, _opened) = match (path, in_apps) {
        (Some(path), Some(names)) => {
            let folder = open_folder_in_apps(&path, &names)?;
            // With `/.`, so that the walk goes into the folder and does not stop at this name.
            let at = PathBuf::from(format!("/proc/self/fd/{}/.", folder.as_raw_fd()));
            (at, Some(folder))
        }
        (path, _) => (search_root(path.as_deref())?, None),
    };

    let mut matches: Vec<(SystemTime, PathBuf)> = Vec::new();
    for entry in WalkDir::new(&root_canonical)
        .follow_links(false)
        .into_iter()
        .filter_map(|e| e.ok())
    {
        let path = entry.path();
        if path == root_canonical {
            continue;
        }
        if is_skills_mount_path(path) && !path.starts_with(&root_canonical) {
            continue;
        }
        let rel = path
            .strip_prefix(&root_canonical)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/");
        if pattern.matches(&rel)
            || pattern.matches(
                path.file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .as_ref(),
            )
        {
            let mtime = entry
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .unwrap_or(SystemTime::UNIX_EPOCH);
            matches.push((mtime, path.to_path_buf()));
        }
    }

    matches.sort_by_key(|m| std::cmp::Reverse(m.0));
    let more = matches.len() > MAX_GLOB_RESULTS;
    matches.truncate(MAX_GLOB_RESULTS);

    let lines: Vec<String> = matches
        .iter()
        .map(|(_, p)| {
            p.strip_prefix(&root_canonical)
                .unwrap_or(p)
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();

    let mut out = lines.join("\n");
    if more {
        out.push_str(&format!(
            "\n[Truncated: showing newest {} matches. {NARROW}]",
            MAX_GLOB_RESULTS
        ));
    }
    Ok(out)
}

fn grep_search(args: &Struct) -> Result<String, String> {
    let pattern_str =
        get_string(args, "pattern").ok_or_else(|| "grep requires 'pattern'".to_string())?;
    let re =
        Regex::new(&pattern_str).map_err(|e| format!("invalid regex '{}': {}", pattern_str, e))?;

    let path = path_arg(args).map(|p| tool_path(&p)).transpose()?;
    if let Some(path) = &path {
        no_link_in_apps(path)?;
    }
    let root_canonical = search_root(path.as_deref())?;

    let mut results: Vec<String> = Vec::new();
    'walk: for entry in WalkDir::new(&root_canonical)
        .follow_links(false)
        .into_iter()
        .filter_map(|e| e.ok())
    {
        let path = entry.path();
        // No file is read through a link: what was judged is the folder, and a link may lead
        // into a closed one or out of the workspace.
        if path == root_canonical || entry.file_type().is_symlink() || path.is_dir() {
            continue;
        }
        if is_skills_mount_path(path) && !path.starts_with(&root_canonical) {
            continue;
        }
        let rel = path
            .strip_prefix(&root_canonical)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/");
        if rel.starts_with(".vam/threads/") {
            continue;
        }

        let Ok(content) = fs::read_to_string(path) else {
            continue;
        };

        let display = display_search_path(path, &root_canonical);
        for (line_no, line) in content.lines().enumerate() {
            if re.is_match(line) {
                results.push(format!("{}:{}:{}", display, line_no + 1, line));
                if results.len() > MAX_GREP_RESULTS {
                    break 'walk;
                }
            }
        }
    }

    let more = results.len() > MAX_GREP_RESULTS;
    results.truncate(MAX_GREP_RESULTS);
    let mut out = results.join("\n");
    if more {
        out.push_str(&format!(
            "\n[Truncated: showing first {} matches. {NARROW}]",
            MAX_GREP_RESULTS
        ));
    }
    if let Some(guest_root) = guest_visible_skills_path(&root_canonical) {
        out = stamp_source(out, &guest_root);
    }
    Ok(out)
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
struct TodoItem {
    id: String,
    content: String,
    status: String,
    /// `self` when absent; a file written before the task board has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    assignee: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    note: Option<String>,
}

fn todo_write(args: &Struct) -> Result<String, String> {
    // The same check vamd runs before it mirrors the call onto the board (TB-R1 to R5): a bad
    // state, assignee or size refuses the whole call and nothing is written.
    let items = parse_todo_items(args).map_err(|e| e.message().to_string())?;
    let todo_path = resolve_jailed_path(TODO_FILE, true)?;
    if let Some(parent) = todo_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create todo directory: {}", e))?;
    }

    // In the order the steps were written (BA-R130): a known id is updated where it stands, a
    // new one goes after the steps already there.
    let mut merged: Vec<TodoItem> = Vec::new();
    if todo_path.is_file() {
        if let Ok(content) = fs::read_to_string(&todo_path) {
            if let Ok(parsed) = serde_json::from_str::<Vec<TodoItem>>(&content) {
                merged = parsed;
            }
        }
    }

    // The file is per workspace, so threads of one Space share it while the host board is per
    // thread (TB-R5). The cap applies to net growth only: a call that adds no new id is always
    // allowed, even when another thread (or an older build) left the file over the cap.
    let mut adds_new_id = false;
    for item in items {
        match merged.iter_mut().find(|known| known.id == item.id) {
            Some(known) => *known = item,
            None => {
                adds_new_id = true;
                merged.push(item);
            }
        }
    }
    if adds_new_id && merged.len() > vam_spec::call_check::TODO_STEPS_MAX {
        return Err(vam_spec::call_check::todo_board_full_error(merged.len())
            .message()
            .to_string());
    }

    let json = serde_json::to_string_pretty(&merged)
        .map_err(|e| format!("failed to serialize todos: {}", e))?;
    fs::write(&todo_path, json.as_bytes())
        .map_err(|e| format!("failed to write todos file: {}", e))?;

    Ok(format!(
        "{}{} todo item(s) into {}",
        vam_spec::call_check::TODO_WRITE_OK_PREFIX,
        merged.len(),
        TODO_FILE
    ))
}

fn parse_todo_items(args: &Struct) -> Result<Vec<TodoItem>, vam_spec::call_check::CallError> {
    let value = vam_spec::harness::struct_to_json(args);
    let steps = vam_spec::call_check::check_todo_items(&value)?;
    Ok(steps
        .into_iter()
        .map(|step| TodoItem {
            id: step.id,
            content: step.content,
            status: step.status.to_string(),
            assignee: (step.assignee != "self").then_some(step.assignee),
            note: step.note,
        })
        .collect())
}

/// Tool text for `todo_write` (TB-R6): when to plan and how to keep the list.
const TODO_WRITE_DESCRIPTION: &str = "Keep your task list in .vam/agent/todos.json, merged by id. \
Plan with it when the job has 3 or more steps, several asks or long work. Keep one step \
`in_progress` at a time and tick each step as it ends. `status` is pending, in_progress, blocked, \
completed or canceled. Set `assignee` (self, background, agent:<name> or person:<user id>) when \
someone else does a step. Use `blocked` with a `note` saying what it waits on. A step's `content` \
is at most 500 characters, its `note` at most 200, and the list holds at most 50 steps.";

/// The runtime's built-in tools. A tool with an empty text here has its words in
/// [`crate::tool_words`].
pub fn builtin_tool_specs() -> Vec<ToolSpec> {
    reserved_builtin_tool_names()
        .iter()
        .map(|name| {
            let (description, schema, side_effect) = match *name {
                "read_file" => (
                    "",
                    r#"{"type":"object","properties":{"path":{"type":"string"},"offset":{"type":"integer"},"limit":{"type":"integer"},"pages":{"type":"string","description":"Documents only: PDF pages, PPTX slides or DOCX parts, \"7\" or \"3-9\", at most 20"},"sheet":{"type":"string","description":"Spreadsheets only: sheet name from the card"},"range":{"type":"string","description":"Spreadsheets only, with sheet: A1 range such as \"A1:H40\"; default the first 50 rows"}},"required":["path"]}"#,
                    SideEffectClass::ReadOnly as i32,
                ),
                "write_file" => (
                    "Create or overwrite a file in the workspace. Creates parent directories. Give exactly one of content (text) or content_base64 (standard base64, up to 10 MiB decoded) for binary files. For long files, write about 150 lines per call: the first call creates the file, later calls add parts with append: true.",
                    r#"{"type":"object","properties":{"path":{"type":"string"},"content":{"type":"string"},"content_base64":{"type":"string"},"append":{"type":"boolean","description":"true adds the content to the end of the file (created if missing) instead of overwriting it"}},"required":["path"]}"#,
                    SideEffectClass::MutableLocal as i32,
                ),
                "edit_file" => (
                    "",
                    r#"{"type":"object","properties":{"path":{"type":"string"},"old_string":{"type":"string"},"new_string":{"type":"string"},"replace_all":{"type":"boolean"}},"required":["path","old_string","new_string"]}"#,
                    SideEffectClass::MutableLocal as i32,
                ),
                "delete_file" => (
                    "",
                    r#"{"type":"object","properties":{"path":{"type":"string"}},"required":["path"]}"#,
                    SideEffectClass::MutableLocal as i32,
                ),
                "glob" => (
                    "",
                    r#"{"type":"object","properties":{"pattern":{"type":"string"},"path":{"type":"string","description":"Optional directory: workspace-relative or absolute /mnt/drive9/skills/..."}},"required":["pattern"]}"#,
                    SideEffectClass::ReadOnly as i32,
                ),
                "grep" => (
                    "",
                    r#"{"type":"object","properties":{"pattern":{"type":"string"},"path":{"type":"string","description":"Optional directory: workspace-relative or absolute /mnt/drive9/skills/..."}},"required":["pattern"]}"#,
                    SideEffectClass::ReadOnly as i32,
                ),
                "load_skill" => (
                    "",
                    r#"{"type":"object","properties":{"skill":{"type":"string","description":"Skill directory name, e.g. assistant-tools"}},"required":["skill"]}"#,
                    SideEffectClass::ReadOnly as i32,
                ),
                "run" => (
                    "",
                    r#"{"type":"object","properties":{"command":{"type":"string"}},"required":["command"]}"#,
                    SideEffectClass::MutableLocal as i32,
                ),
                "todo_write" => (
                    TODO_WRITE_DESCRIPTION,
                    r#"{"type":"object","properties":{"todos":{"type":"array","items":{"type":"object","properties":{"id":{"type":"string"},"content":{"type":"string","maxLength":500},"status":{"type":"string","description":"pending, in_progress, blocked, completed or canceled"},"assignee":{"type":"string","description":"self, background, agent:<name> or person:<user id>"},"note":{"type":"string","maxLength":200}},"required":["id","content","status"]}}},"required":["todos"]}"#,
                    SideEffectClass::MutableLocal as i32,
                ),
                "view_page" => (
                    "Look at one page of a PDF, or at a PNG, JPEG, GIF or WebP image, as a picture (long edge at most 1568 px). Use it for charts, scans and pages read_file says have no text. At most 5 images are open at once.",
                    r#"{"type":"object","properties":{"path":{"type":"string"},"page":{"type":"integer","description":"PDF page number, default 1; ignored for images"}},"required":["path"]}"#,
                    SideEffectClass::ReadOnly as i32,
                ),
                "find_tools" => (
                    crate::tool_search::DESCRIPTION,
                    crate::tool_search::INPUT_SCHEMA,
                    SideEffectClass::ReadOnly as i32,
                ),
                crate::try_app::TOOL_NAME => (
                    crate::try_app::DESCRIPTION,
                    crate::try_app::INPUT_SCHEMA,
                    SideEffectClass::MutableLocal as i32,
                ),
                _ => unreachable!(),
            };
            let description = if description.is_empty() {
                crate::tool_words::full(name, &[], &[])
            } else {
                description.to_string()
            };

            ToolSpec {
                name: (*name).to_string(),
                description,
                input_schema_json: schema.to_string(),
                execution_provider: Some(vam_spec::v1::tool_spec::ExecutionProvider::Builtin(
                    vam_spec::v1::BuiltinExecSpec {
                        version: BUILTIN_ABI_VERSION.to_string(),
                    },
                )),
                required_secrets: vec![],
                side_effect,
                output_schema_json: String::new(),
                timeout: None,
                ..Default::default()
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use prost_types::Value;

    fn test_guard() -> std::sync::MutexGuard<'static, ()> {
        crate::skills::skills_mount_test_guard()
    }

    fn setup_workspace() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("workspace");
        fs::create_dir_all(&ws).unwrap();
        std::env::set_var("VAM_WORKSPACE_ROOT", &ws);
        (dir, ws)
    }

    fn string_field(key: &str, val: &str) -> (String, Value) {
        (
            key.to_string(),
            Value {
                kind: Some(prost_types::value::Kind::StringValue(val.to_string())),
            },
        )
    }

    /// `apps/todo` with a file, and `real/` outside `apps` with the same file.
    fn app_and_outside(ws: &Path) {
        for dir in ["apps/todo", "real"] {
            fs::create_dir_all(ws.join(dir)).unwrap();
            fs::write(ws.join(dir).join("actions.sql"), "one").unwrap();
        }
    }

    /// Every file and link under `dir`, with what it holds.
    fn tree(dir: &Path) -> Vec<(PathBuf, String)> {
        let mut found: Vec<_> = WalkDir::new(dir)
            .into_iter()
            .map(|e| e.unwrap())
            .map(|e| {
                let what = if e.file_type().is_symlink() {
                    format!("-> {}", fs::read_link(e.path()).unwrap().display())
                } else {
                    fs::read_to_string(e.path()).unwrap_or_default()
                };
                (e.path().to_path_buf(), what)
            })
            .collect();
        found.sort();
        found
    }

    /// Each of the five file tools on `path`.
    fn five_tools(path: &str) -> [(&'static str, Result<String, String>); 6] {
        [
            ("read_file", call("read_file", &[("path", path)])),
            (
                "write_file",
                call("write_file", &[("path", path), ("content", "two")]),
            ),
            (
                "write_file by filepath",
                call("write_file", &[("filepath", path), ("content", "two")]),
            ),
            (
                "edit_file",
                call(
                    "edit_file",
                    &[("path", path), ("old_string", "one"), ("new_string", "two")],
                ),
            ),
            ("delete_file", call("delete_file", &[("path", path)])),
            ("glob", call("glob", &[("path", path), ("pattern", "*")])),
        ]
    }

    #[test]
    fn the_file_tools_refuse_a_link_on_the_way_in_apps() {
        use std::os::unix::fs::symlink;
        let _guard = test_guard();
        // The link: a file, a folder, `apps` itself, and one that leads nowhere.
        for (link, to, paths) in [
            (
                "apps/todo/notes",
                "../../real/actions.sql",
                &[
                    "apps/todo/notes",
                    "./apps//todo/./notes",
                    "apps/todo/notes/x",
                ][..],
            ),
            (
                "apps/todo/dir",
                "../../real",
                &[
                    "apps/todo/dir",
                    "apps/todo/dir/actions.sql",
                    "apps/todo/dir/new/x",
                ][..],
            ),
            (
                "apps",
                "real",
                &["apps", "apps/actions.sql", "apps/new/x"][..],
            ),
            (
                "apps/todo/gone",
                "../../real/gone",
                &["apps/todo/gone", "apps/todo/gone/x"][..],
            ),
        ] {
            let (_dir, ws) = setup_workspace();
            if link == "apps" {
                fs::create_dir_all(ws.join("real")).unwrap();
                fs::write(ws.join("real/actions.sql"), "one").unwrap();
            } else {
                app_and_outside(&ws);
            }
            symlink(to, ws.join(link)).unwrap();
            let before = tree(&ws);
            for path in paths {
                for (tool, result) in five_tools(path) {
                    assert_eq!(
                        result,
                        Err(format!("{link} is a link. Use the real path")),
                        "{tool} {path}"
                    );
                }
            }
            assert_eq!(tree(&ws), before, "{link}");
        }
    }

    /// A search judged on its folder reads no file through a link, which may lead into a closed
    /// folder or out of the workspace.
    #[test]
    fn grep_reads_no_file_through_a_link() {
        use std::os::unix::fs::symlink;
        let _guard = test_guard();
        let (dir, ws) = setup_workspace();
        app_and_outside(&ws);
        fs::create_dir_all(ws.join("notes")).unwrap();
        fs::write(ws.join("notes/own.txt"), "one of mine").unwrap();
        fs::write(dir.path().join("outside.txt"), "one outside").unwrap();
        symlink("../real/actions.sql", ws.join("notes/closed")).unwrap();
        symlink("../../outside.txt", ws.join("notes/outside")).unwrap();
        for path in ["notes", "/mnt/drive9/workspace/notes"] {
            assert_eq!(
                call("grep", &[("pattern", "one"), ("path", path)]),
                Ok("own.txt:1:one of mine".to_string()),
                "{path}"
            );
        }
        let all = call("grep", &[("pattern", "one")]).unwrap();
        assert!(
            !all.contains("notes/closed") && !all.contains("outside"),
            "{all}"
        );
        // In `apps/`, a folder reached through a link is refused, as `glob` refuses it.
        symlink("../../real", ws.join("apps/todo/dir")).unwrap();
        for tool in ["glob", "grep"] {
            assert_eq!(
                call(tool, &[("pattern", "[o]ne"), ("path", "apps/todo/dir")]),
                Err("apps/todo/dir is a link. Use the real path".to_string()),
                "{tool}"
            );
        }
    }

    #[test]
    fn a_workspace_path_in_full_is_refused_through_a_link_too() {
        let _guard = test_guard();
        let (_dir, ws) = setup_workspace();
        app_and_outside(&ws);
        std::os::unix::fs::symlink("../../real", ws.join("apps/todo/dir")).unwrap();
        let full = "/mnt/drive9/workspace/apps/todo/dir/actions.sql";
        let err = call("read_file", &[("path", full)]).unwrap_err();
        assert_eq!(err, "apps/todo/dir is a link. Use the real path");
        // Where a test's workspace really is, is not an address of it.
        let real = ws.join("apps/todo/dir/actions.sql");
        assert!(call("read_file", &[("path", real.to_str().unwrap())]).is_err());
    }

    /// The look at the path can be overtaken; the way to the file follows no link by itself.
    #[test]
    fn the_way_into_apps_follows_no_link_after_the_look() {
        use std::os::unix::fs::symlink;
        let _guard = test_guard();
        let (_dir, ws) = setup_workspace();
        app_and_outside(&ws);
        symlink("../../real", ws.join("apps/todo/dir")).unwrap();
        symlink("../../real/actions.sql", ws.join("apps/todo/file")).unwrap();
        let before = tree(&ws.join("real"));
        let names = |p: &str| apps_names(Path::new(p)).unwrap();
        for (path, link) in [
            ("apps/todo/dir/actions.sql", "apps/todo/dir"),
            ("apps/todo/dir/new/x", "apps/todo/dir"),
            ("apps/todo/file", "apps/todo/file"),
        ] {
            let err = write_in_apps(path, &names(path), b"two", false).unwrap_err();
            assert!(err.ends_with("is a link. Use the real path"), "{err}");
            assert!(err.contains(link), "{err}");
        }
        let err = read_in_apps(&names("apps/todo/file")).unwrap_err();
        assert_eq!(err, "apps/todo/file is a link. Use the real path");
        let err = open_folder_in_apps("apps/todo/dir", &names("apps/todo/dir")).unwrap_err();
        assert_eq!(err, "apps/todo/dir is a link. Use the real path");
        assert_eq!(tree(&ws.join("real")), before);
    }

    #[test]
    fn a_new_file_is_handed_over_by_either_address() {
        let _guard = test_guard();
        for (long, short) in [
            ("/mnt/drive9/workspace/new/dir/a.txt", "new/dir/a.txt"),
            (
                "/mnt/drive9/workspace//.vam/agent/a.txt",
                ".vam/agent/a.txt",
            ),
            ("/mnt/drive9/workspace/apps/new/b/c", "apps/new/b/c"),
        ] {
            let (_dir, ws) = setup_workspace();
            let out = call("write_file", &[("path", long), ("content", "x")]).unwrap();
            assert_eq!(out, format!("Wrote 1 bytes to {short}"));
            assert_eq!(fs::read_to_string(ws.join(short)).unwrap(), "x");
            // SAFETY: geteuid has no preconditions.
            if unsafe { libc::geteuid() } == 0 {
                // The runtime's own folder stays root's.
                let owner = if short.starts_with(".vam/") {
                    (0, 0)
                } else {
                    (AGENT_UID, AGENT_GID)
                };
                let mut made = ws.clone();
                for part in Path::new(short).components() {
                    made.push(part);
                    let meta = fs::symlink_metadata(&made).unwrap();
                    assert_eq!((meta.uid(), meta.gid()), owner, "{}", made.display());
                }
            }
        }
    }

    /// Each file tool that runs here, on `path`, with `filepath` for the ones that take it.
    fn every_tool(path: &str) -> Vec<(String, Result<String, String>)> {
        let mut answers = Vec::new();
        for key in ["path", "filepath"] {
            for (tool, rest) in [
                ("read_file", &[][..]),
                ("view_page", &[]),
                ("write_file", &[("content", "two")]),
                ("edit_file", &[("old_string", "one"), ("new_string", "two")]),
                ("delete_file", &[]),
                ("glob", &[("pattern", "*")]),
                ("grep", &[("pattern", "one")]),
            ] {
                let mut fields = vec![(key, path)];
                fields.extend_from_slice(rest);
                answers.push((format!("{tool} by {key}"), call(tool, &fields)));
            }
        }
        answers
    }

    #[test]
    fn the_long_address_opens_nothing_protected() {
        use std::os::unix::fs::symlink;
        let _guard = test_guard();
        let skills = tempfile::tempdir().unwrap();
        std::env::set_var("VAM_SKILLS_MOUNT", skills.path());
        let (dir, ws) = setup_workspace();
        app_and_outside(&ws);
        fs::create_dir_all(dir.path().join("away")).unwrap();
        fs::write(dir.path().join("away/secret"), "one").unwrap();
        for folder in [".vam/threads", ".vam/docs/abc"] {
            fs::create_dir_all(ws.join(folder)).unwrap();
        }
        for file in [
            ".vam/workspace.json",
            ".vam/SYSTEM.md",
            ".vam/threads/t.jsonl",
            ".vam/docs/abc/card.md",
        ] {
            fs::write(ws.join(file), "one").unwrap();
        }
        symlink(dir.path().join("away"), ws.join("out")).unwrap();
        symlink("../../real", ws.join("apps/todo/dir")).unwrap();
        symlink("../../.vam", ws.join("apps/todo/vam")).unwrap();
        let before = tree(dir.path());
        let write = |path: &str| call("write_file", &[("path", path), ("content", "two")]);
        for short in [
            ".vam/workspace.json",
            ".vam/SYSTEM.md",
            ".vam/threads/t.jsonl",
            ".vam/docs/abc/card.md",
            ".vam/docs/abc/new.md",
            "apps/todo/vam/SYSTEM.md",
        ] {
            let long = format!("/mnt/drive9/workspace//./{short}");
            let refused = write(short).unwrap_err();
            assert_eq!(write(&long), Err(refused), "{short}");
        }
        for short in ["out/secret", "out/new", "apps/todo/dir/actions.sql"] {
            let long = format!("/mnt/drive9/workspace/{short}");
            for ((tool, on_short), (_, on_long)) in
                every_tool(short).into_iter().zip(every_tool(&long))
            {
                assert!(on_long.is_err(), "{tool} {long}: {on_long:?}");
                assert_eq!(on_long, on_short, "{tool} {long}");
            }
        }
        for path in [
            "/mnt/drive9",
            "/mnt/drive9/workspacefoo",
            "/mnt/drive9/workspace-old/a",
            "/mnt/drive9/workspace/../away/secret",
            ws.join("real/actions.sql").to_str().unwrap(),
        ] {
            for (tool, answer) in every_tool(path) {
                assert!(answer.is_err(), "{tool} {path}: {answer:?}");
            }
        }
        assert_eq!(tree(dir.path()), before);
        std::env::remove_var("VAM_SKILLS_MOUNT");
    }

    #[test]
    fn reading_a_folder_says_to_use_glob() {
        let _guard = test_guard();
        let skills = tempfile::tempdir().unwrap();
        fs::create_dir_all(skills.path().join("db")).unwrap();
        std::env::set_var("VAM_SKILLS_MOUNT", skills.path());
        let (_dir, ws) = setup_workspace();
        app_and_outside(&ws);
        for path in [
            ".",
            "./",
            "real",
            "real/",
            "apps",
            "apps/todo",
            "/mnt/drive9/workspace",
            "/mnt/drive9/workspace/",
            "/mnt/drive9/workspace/apps/todo",
        ] {
            assert_eq!(
                call("read_file", &[("path", path)]),
                Err(format!(
                    "'{path}' is a folder, not a file. Use glob to list its files."
                ))
            );
        }
        let mount = skills.path().display().to_string();
        for path in [mount.clone(), format!("{mount}/"), format!("{mount}/db")] {
            assert_eq!(
                call("read_file", &[("path", &path)]),
                Err(format!(
                    "'{path}' is a folder, not a file. Use glob with this path to list its files."
                ))
            );
        }
        std::env::remove_var("VAM_SKILLS_MOUNT");
    }

    #[test]
    fn a_search_takes_the_long_address_and_filepath() {
        let _guard = test_guard();
        let (_dir, ws) = setup_workspace();
        app_and_outside(&ws);
        for tool in ["glob", "grep"] {
            let search = |key: &str, folder: &str| {
                let pattern = if tool == "glob" { "actions.sql" } else { "one" };
                call(tool, &[(key, folder), ("pattern", pattern)])
            };
            for (short, long) in [
                (".", "/mnt/drive9/workspace"),
                ("real", "/mnt/drive9/workspace/real/"),
                ("apps/todo", "/mnt/drive9/workspace/apps/todo"),
            ] {
                let found = search("path", short).unwrap();
                assert_eq!(search("path", long), Ok(found.clone()), "{tool} {long}");
                assert_eq!(search("filepath", long), Ok(found), "{tool} {long}");
            }
        }
    }

    #[test]
    fn the_file_tools_work_in_apps_as_elsewhere() {
        let _guard = test_guard();
        let (_dir, ws) = setup_workspace();
        let path = "apps/todo/changes/001-a.sql";
        let out = call("write_file", &[("path", path), ("content", "one")]).unwrap();
        assert_eq!(out, format!("Wrote 3 bytes to {path}"));
        let out = call("write_file", &[("path", path), ("content", "x")]).unwrap();
        assert_eq!(out, format!("Wrote 1 bytes to {path}"));
        assert_eq!(fs::read_to_string(ws.join(path)).unwrap(), "x");
        assert_eq!(call("read_file", &[("path", path)]).unwrap(), "x");
        let glob = |p: &str| call("glob", &[("path", p), ("pattern", "**/*.sql")]);
        assert_eq!(glob("apps").unwrap(), "todo/changes/001-a.sql");
        assert_eq!(glob("./apps/todo/").unwrap(), "changes/001-a.sql");
        assert_eq!(
            glob(path).unwrap_err(),
            format!("path '{path}' is not a directory")
        );
        assert_eq!(
            glob("apps/no").unwrap_err(),
            "failed to resolve path 'apps/no': file not found"
        );

        // What is missing is said, and nothing is made on the way.
        for (tool, said) in [
            (
                "read_file",
                "failed to resolve path 'apps/no/a': file not found",
            ),
            ("edit_file", "failed to read 'apps/no/a': "),
            ("delete_file", "failed to delete 'apps/no/a': "),
        ] {
            let err = call(tool, &[("path", "apps/no/a"), ("old_string", "a")]).unwrap_err();
            assert!(err.starts_with(said), "{tool}: {err}");
        }
        assert!(!ws.join("apps/no").exists());
        let err = call("delete_file", &[("path", "apps/todo")]).unwrap_err();
        assert_eq!(
            err,
            "'apps/todo' is a directory; delete_file only removes files"
        );
        call("delete_file", &[("path", path)]).unwrap();
        assert!(!ws.join(path).exists());
        assert!(call("write_file", &[("path", "apps/../x"), ("content", "x")]).is_err());

        // SAFETY: geteuid has no preconditions.
        if unsafe { libc::geteuid() } == 0 {
            call("write_file", &[("path", "apps/new/b/c"), ("content", "x")]).unwrap();
            for made in ["apps/new", "apps/new/b", "apps/new/b/c"] {
                let meta = fs::symlink_metadata(ws.join(made)).unwrap();
                assert_eq!((meta.uid(), meta.gid()), (AGENT_UID, AGENT_GID), "{made}");
            }
        }
    }

    #[test]
    fn a_file_with_two_names_in_apps_gets_its_own_copy_before_a_write() {
        let _guard = test_guard();
        // The tool, its arguments, and what the file holds afterwards.
        type Write = (
            &'static str,
            &'static [(&'static str, &'static str)],
            &'static str,
        );
        let writes: [Write; 3] = [
            ("write_file", &[("content", "two")], "two"),
            (
                "edit_file",
                &[("old_string", "n"), ("new_string", "w")],
                "owe",
            ),
            ("write_file", &[("content", "+")], "one+"),
        ];
        // By its own path, and by one that a link leads into `apps`.
        for path in ["apps/todo/actions.sql", "way/actions.sql"] {
            for (at, (tool, args, after)) in writes.iter().enumerate() {
                let (_dir, ws) = setup_workspace();
                app_and_outside(&ws);
                std::os::unix::fs::symlink("apps/todo", ws.join("way")).unwrap();
                let file = ws.join("apps/todo/actions.sql");
                let other = ws.join("real/other");
                fs::hard_link(&file, &other).unwrap();
                fs::set_permissions(&file, fs::Permissions::from_mode(0o640)).unwrap();

                let mut fields = Struct::default();
                fields
                    .fields
                    .insert("path".into(), string_field("", path).1);
                for (key, value) in *args {
                    fields
                        .fields
                        .insert((*key).into(), string_field("", value).1);
                }
                if at == 2 {
                    let yes = prost_types::value::Kind::BoolValue(true);
                    fields
                        .fields
                        .insert("append".into(), Value { kind: Some(yes) });
                }
                execute_builtin(tool, Some(&fields)).unwrap();

                assert_eq!(fs::read_to_string(&file).unwrap(), *after, "{tool} {path}");
                assert_eq!(fs::read_to_string(&other).unwrap(), "one", "{tool} {path}");
                let meta = fs::metadata(&file).unwrap();
                assert_eq!(meta.nlink(), 1);
                assert_eq!(meta.mode() & 0o7777, 0o640);
                let owner = fs::metadata(&other).unwrap();
                // SAFETY: geteuid has no preconditions.
                if unsafe { libc::geteuid() } == 0 {
                    assert_eq!((meta.uid(), meta.gid()), (AGENT_UID, AGENT_GID));
                } else {
                    assert_eq!((meta.uid(), meta.gid()), (owner.uid(), owner.gid()));
                }
                let names: Vec<_> = fs::read_dir(ws.join("apps/todo"))
                    .unwrap()
                    .map(|e| e.unwrap().file_name())
                    .collect();
                assert_eq!(names, ["actions.sql"], "a copy was left");
            }
        }
    }

    #[test]
    fn a_copy_that_fails_leaves_the_file_and_nothing_else() {
        let _guard = test_guard();
        let (_dir, ws) = setup_workspace();
        app_and_outside(&ws);
        fs::hard_link(ws.join("apps/todo/actions.sql"), ws.join("real/other")).unwrap();
        let before = tree(&ws);
        let names = apps_names(Path::new("apps/todo/actions.sql")).unwrap();
        let entry = open_in_apps(&names, false).unwrap().unwrap();
        let old = fs::metadata(&entry.real).unwrap();
        let err = replace_file(&entry, &old, |new| {
            new.write_all(b"half")?;
            Err(std::io::Error::from_raw_os_error(libc::ENOSPC))
        })
        .unwrap_err();
        assert_eq!(err.raw_os_error(), Some(libc::ENOSPC));
        assert_eq!(tree(&ws), before);

        // The name can't be taken: a folder is there by now.
        fs::remove_file(&entry.real).unwrap();
        fs::create_dir(&entry.real).unwrap();
        let before = tree(&ws);
        assert!(replace_file(&entry, &old, |new| new.write_all(b"new")).is_err());
        assert_eq!(tree(&ws), before);
    }

    #[test]
    fn test_path_jail_rejects_traversal() {
        let _guard = test_guard();
        let (_dir, _ws) = setup_workspace();
        assert!(resolve_jailed_path("../etc/passwd", false).is_err());
        assert!(resolve_jailed_path("foo/../../secret", false).is_err());
        assert!(resolve_jailed_path("../escape.txt", true).is_err());
    }

    #[test]
    fn test_write_file_creates_new_file() {
        let _guard = test_guard();
        let (_dir, ws) = setup_workspace();

        let mut args = Struct::default();
        args.fields
            .insert("path".into(), string_field("path", "notes/hello.txt").1);
        args.fields
            .insert("content".into(), string_field("content", "hello world").1);

        let res = execute_builtin("write_file", Some(&args)).unwrap();
        let out = String::from_utf8_lossy(&res.stdout);
        assert!(out.contains("Wrote"));
        assert!(out.contains("notes/hello.txt"));

        let file_path = ws.join("notes/hello.txt");
        assert!(file_path.is_file());
        assert_eq!(fs::read_to_string(&file_path).unwrap(), "hello world");
    }

    #[test]
    fn test_todo_write_when_file_missing() {
        let _guard = test_guard();
        let (_dir, ws) = setup_workspace();

        let mut args = Struct::default();
        args.fields.insert(
            "todos".into(),
            Value {
                kind: Some(prost_types::value::Kind::ListValue(
                    prost_types::ListValue {
                        values: vec![Value {
                            kind: Some(prost_types::value::Kind::StructValue(Struct {
                                fields: [
                                    string_field("id", "1"),
                                    string_field("content", "first task"),
                                    string_field("status", "pending"),
                                ]
                                .into_iter()
                                .collect(),
                            })),
                        }],
                    },
                )),
            },
        );

        execute_builtin("todo_write", Some(&args)).unwrap();
        let todo_path = ws.join(".vam/agent/todos.json");
        assert!(todo_path.is_file());
        let stored: Vec<TodoItem> =
            serde_json::from_str(&fs::read_to_string(&todo_path).unwrap()).unwrap();
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].content, "first task");
    }

    #[test]
    fn test_path_jail_rejects_thread_writes() {
        let _guard = test_guard();
        let (_dir, _ws) = setup_workspace();
        assert!(resolve_jailed_path(".vam/threads/t1/timeline.jsonl", true).is_err());
        assert!(resolve_jailed_path(".vam/workspace.json", true).is_err());
        assert!(resolve_jailed_path(".vam/SYSTEM.md", true).is_err());
    }

    #[test]
    fn test_edit_file_unique_and_replace_all() {
        let _guard = test_guard();
        let (_dir, ws) = setup_workspace();
        let file = ws.join("sample.txt");
        fs::write(&file, "alpha beta alpha\n").unwrap();

        let mut args = Struct::default();
        args.fields
            .insert("path".into(), string_field("path", "sample.txt").1);
        args.fields
            .insert("old_string".into(), string_field("old_string", "alpha").1);
        args.fields
            .insert("new_string".into(), string_field("new_string", "gamma").1);
        assert!(execute_builtin("edit_file", Some(&args)).is_err());

        args.fields.insert(
            "replace_all".into(),
            Value {
                kind: Some(prost_types::value::Kind::BoolValue(true)),
            },
        );
        let res = execute_builtin("edit_file", Some(&args)).unwrap();
        assert!(String::from_utf8_lossy(&res.stdout).contains("Replaced 2"));
        assert_eq!(fs::read_to_string(&file).unwrap(), "gamma beta gamma\n");
    }

    #[test]
    fn test_glob_and_grep_workspace_only() {
        let _guard = test_guard();
        let (_dir, ws) = setup_workspace();
        fs::write(ws.join("a.rs"), "fn main() {}\n").unwrap();
        fs::write(ws.join("b.txt"), "hello world\n").unwrap();

        let mut glob_args = Struct::default();
        glob_args
            .fields
            .insert("pattern".into(), string_field("pattern", "*.rs").1);
        let glob_out = execute_builtin("glob", Some(&glob_args)).unwrap();
        assert!(String::from_utf8_lossy(&glob_out.stdout).contains("a.rs"));

        let mut grep_args = Struct::default();
        grep_args
            .fields
            .insert("pattern".into(), string_field("pattern", "fn main").1);
        let grep_out = execute_builtin("grep", Some(&grep_args)).unwrap();
        assert!(String::from_utf8_lossy(&grep_out.stdout).contains("a.rs:1:"));
    }

    #[test]
    fn test_todo_write_merge_by_id() {
        let _guard = test_guard();
        let (_dir, ws) = setup_workspace();
        let agent_dir = ws.join(".vam/agent");
        fs::create_dir_all(&agent_dir).unwrap();
        fs::write(
            agent_dir.join("todos.json"),
            r#"[{"id":"1","content":"old","status":"pending"}]"#,
        )
        .unwrap();

        let mut args = Struct::default();
        args.fields.insert(
            "todos".into(),
            Value {
                kind: Some(prost_types::value::Kind::ListValue(
                    prost_types::ListValue {
                        values: vec![Value {
                            kind: Some(prost_types::value::Kind::StructValue(Struct {
                                fields: [
                                    string_field("id", "1"),
                                    string_field("content", "updated"),
                                    string_field("status", "completed"),
                                ]
                                .into_iter()
                                .collect(),
                            })),
                        }],
                    },
                )),
            },
        );

        execute_builtin("todo_write", Some(&args)).unwrap();
        let stored: Vec<TodoItem> =
            serde_json::from_str(&fs::read_to_string(agent_dir.join("todos.json")).unwrap())
                .unwrap();
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].content, "updated");
        assert_eq!(stored[0].status, "completed");
    }

    #[test]
    fn test_read_file_allows_skills_mount() {
        let _guard = test_guard();
        let (_dir, ws) = setup_workspace();
        let skills_dir = tempfile::tempdir().unwrap();
        let skill_path = skills_dir.path().join("db-tools");
        std::fs::create_dir_all(&skill_path).unwrap();
        let schema = skill_path.join("SCHEMA.md");
        std::fs::write(&schema, "# Schema\n\ntable facts\n").unwrap();
        std::env::set_var("VAM_SKILLS_MOUNT", skills_dir.path());

        let abs = format!("{}/db-tools/SCHEMA.md", skills_dir.path().display());
        let mut args = Struct::default();
        args.fields
            .insert("path".into(), string_field("path", &abs).1);
        let res = execute_builtin("read_file", Some(&args)).unwrap();
        let out = String::from_utf8_lossy(&res.stdout);
        assert!(out.contains("table facts"));
        assert!(out.contains("Source: /mnt/drive9/skills/db-tools/SCHEMA.md"));
        assert!(
            !out.contains(&skills_dir.path().display().to_string()),
            "must not leak host skills-mount path"
        );
        let _ = ws;
    }

    #[test]
    fn test_read_file_line_limit_keeps_skills_stamp() {
        let _guard = test_guard();
        let (_dir, _ws) = setup_workspace();
        let skills_dir = tempfile::tempdir().unwrap();
        let skill_path = skills_dir.path().join("db-tools");
        std::fs::create_dir_all(&skill_path).unwrap();
        std::fs::write(skill_path.join("SCHEMA.md"), "l1\nl2\nl3\nl4\n").unwrap();
        std::env::set_var("VAM_SKILLS_MOUNT", skills_dir.path());

        let abs = format!("{}/db-tools/SCHEMA.md", skills_dir.path().display());
        let mut args = Struct::default();
        args.fields
            .insert("path".into(), string_field("path", &abs).1);
        args.fields.insert(
            "limit".into(),
            Value {
                kind: Some(prost_types::value::Kind::NumberValue(2.0)),
            },
        );
        let out =
            String::from_utf8_lossy(&execute_builtin("read_file", Some(&args)).unwrap().stdout)
                .into_owned();
        assert!(out.starts_with("Source: /mnt/drive9/skills/db-tools/SCHEMA.md"));
        assert!(out.contains("l1"));
        assert!(out.contains("[Truncated: showing lines 1-2 of 4 total. Read on with offset 3.]"));
        assert!(!out.contains("l3"));
    }

    #[test]
    fn test_read_file_byte_truncate_keeps_skills_stamp() {
        let _guard = test_guard();
        let (_dir, _ws) = setup_workspace();
        let skills_dir = tempfile::tempdir().unwrap();
        let skill_path = skills_dir.path().join("db-tools");
        std::fs::create_dir_all(&skill_path).unwrap();
        let huge = "x".repeat(MAX_READ_BYTES + 64);
        std::fs::write(skill_path.join("BIG.md"), &huge).unwrap();
        std::env::set_var("VAM_SKILLS_MOUNT", skills_dir.path());

        let abs = format!("{}/db-tools/BIG.md", skills_dir.path().display());
        let mut args = Struct::default();
        args.fields
            .insert("path".into(), string_field("path", &abs).1);
        let out =
            String::from_utf8_lossy(&execute_builtin("read_file", Some(&args)).unwrap().stdout)
                .into_owned();
        assert!(out.starts_with("Source: /mnt/drive9/skills/db-tools/BIG.md"));
        assert!(out.ends_with("[Truncated: line 1 is longer than 256 KB. Use run to read part of it, such as cut -c.]"));
        assert!(!out.contains(skills_dir.path().to_str().unwrap()));
    }

    fn read_text(fields: &[(&str, prost_types::value::Kind)]) -> String {
        let mut args = Struct::default();
        for (key, kind) in fields {
            args.fields.insert(
                (*key).to_string(),
                Value {
                    kind: Some(kind.clone()),
                },
            );
        }
        String::from_utf8(execute_builtin("read_file", Some(&args)).unwrap().stdout).unwrap()
    }

    fn text(s: &str) -> prost_types::value::Kind {
        prost_types::value::Kind::StringValue(s.to_string())
    }

    fn number(n: usize) -> prost_types::value::Kind {
        prost_types::value::Kind::NumberValue(n as f64)
    }

    /// TU-R322: the size cap can land inside a letter of two or three bytes.
    #[test]
    fn a_cut_inside_a_letter_does_not_panic() {
        let _guard = test_guard();
        let (_dir, ws) = setup_workspace();
        for letter in ["é", "अ"] {
            for lead in (0..letter.len()).rev() {
                let line = "x".repeat(lead) + &letter.repeat(MAX_READ_BYTES / letter.len() + 8);
                std::fs::write(ws.join("long.txt"), format!("{line}\nnext\n")).unwrap();
                let out = read_text(&[("path", text("long.txt"))]);
                let (kept, note) = out.rsplit_once('\n').unwrap();
                assert_eq!(
                    note,
                    "[Truncated: line 1 is longer than 256 KB. Use run to read part of it, such as cut -c. For the lines after it, use offset 2.]"
                );
                let kept = kept.trim_end();
                assert!(kept.len() <= MAX_READ_BYTES && line.starts_with(kept));
                assert!(kept.len() > MAX_READ_BYTES - 8);
            }
        }
    }

    /// TU-R320, TU-R321: following the notes reads every line once, whatever stops each read.
    #[test]
    fn the_next_offset_is_right_with_offset_limit_and_cap() {
        let _guard = test_guard();
        let (_dir, ws) = setup_workspace();
        // Lines of 0 to 999 bytes with letters of two bytes, about 1.2 MB in all, none at the end.
        let lines: Vec<String> = (0..2400)
            .map(|i| format!("{i}:{}", "é".repeat((i * 7) % 500)))
            .chain([String::new(), String::new(), "last".to_string()])
            .collect();
        std::fs::write(ws.join("big.txt"), lines.join("\n")).unwrap();
        for limit in [None, Some(1), Some(700), Some(100_000)] {
            let (mut offset, mut seen, mut reads) = (3, Vec::new(), 0);
            loop {
                let mut args = vec![("path", text("big.txt")), ("offset", number(offset))];
                if let Some(limit) = limit {
                    args.push(("limit", number(limit)));
                }
                let out = read_text(&args);
                reads += 1;
                let Some((body, note)) = out
                    .rsplit_once('\n')
                    .filter(|(_, note)| note.starts_with("[Truncated"))
                else {
                    seen.extend(out.split('\n').map(str::to_string));
                    break;
                };
                let (from, to, total) = parse_read_on_note(note).expect(note);
                assert_eq!((from, total), (offset, lines.len()), "{note}");
                assert!(body.len() <= MAX_READ_BYTES + 1);
                // An empty first line leaves no blank line above the note.
                let body = body.strip_suffix('\n').unwrap_or(body);
                let shown: Vec<String> = body.split('\n').map(str::to_string).collect();
                assert_eq!(shown.len(), to + 1 - from, "{note}");
                assert!(note.ends_with(&format!("Read on with offset {}.]", to + 1)));
                seen.extend(shown);
                offset = to + 1;
            }
            assert_eq!(seen, lines[2..], "limit {limit:?}");
            assert!(reads > 3 || limit.is_none());
        }
        // The size cap is never passed by a line that would just fit without its line break.
        std::fs::write(
            ws.join("edge.txt"),
            format!("{}\n{}\n", "a".repeat(MAX_READ_BYTES), "b"),
        )
        .unwrap();
        let out = read_text(&[("path", text("edge.txt"))]);
        assert!(out.ends_with("[Truncated: showing lines 1-1 of 2 total. Read on with offset 2.]"));
    }

    /// TU-R323: at 200 matches nothing was left out, so there is no note.
    #[test]
    fn two_hundred_and_one_matches_say_how_to_narrow() {
        let _guard = test_guard();
        let (_dir, ws) = setup_workspace();
        for i in 0..200 {
            std::fs::write(ws.join(format!("f{i}.txt")), "needle\n").unwrap();
        }
        let search = |tool: &str, pattern: &str| {
            let mut args = Struct::default();
            let (key, value) = string_field("pattern", pattern);
            args.fields.insert(key, value);
            String::from_utf8(execute_builtin(tool, Some(&args)).unwrap().stdout).unwrap()
        };
        for (tool, pattern) in [("glob", "*.txt"), ("grep", "needle")] {
            let out = search(tool, pattern);
            assert_eq!(out.lines().count(), 200, "{tool}");
            assert!(!out.contains("[Truncated"), "{tool}");
        }
        std::fs::write(ws.join("one-more.txt"), "needle\n").unwrap();
        for (tool, pattern, note) in [
            (
                "glob",
                "*.txt",
                "[Truncated: showing newest 200 matches. Narrow the pattern, or set path.]",
            ),
            (
                "grep",
                "needle",
                "[Truncated: showing first 200 matches. Narrow the pattern, or set path.]",
            ),
        ] {
            let out = search(tool, pattern);
            assert_eq!(out.lines().count(), 201, "{tool}");
            assert_eq!(out.lines().last(), Some(note));
        }
    }

    #[test]
    fn test_grep_skills_emits_guest_paths() {
        let _guard = test_guard();
        let (_dir, _ws) = setup_workspace();
        let skills_dir = tempfile::tempdir().unwrap();
        let skill_path = skills_dir.path().join("db-tools").join("docs");
        std::fs::create_dir_all(&skill_path).unwrap();
        std::fs::write(skill_path.join("SCHEMA.md"), "table facts live here\n").unwrap();
        std::env::set_var("VAM_SKILLS_MOUNT", skills_dir.path());

        let mut grep_args = Struct::default();
        grep_args
            .fields
            .insert("pattern".into(), string_field("pattern", "table facts").1);
        let abs = format!("{}/db-tools", skills_dir.path().display());
        grep_args
            .fields
            .insert("path".into(), string_field("path", &abs).1);
        let out =
            String::from_utf8_lossy(&execute_builtin("grep", Some(&grep_args)).unwrap().stdout)
                .into_owned();
        assert!(out.contains("Source: /mnt/drive9/skills/db-tools"));
        assert!(out.contains("/mnt/drive9/skills/db-tools/docs/SCHEMA.md:1:table facts live here"));
        assert!(!out.contains(skills_dir.path().to_str().unwrap()));
    }

    #[test]
    fn test_read_file_rejects_paths_outside_jail_and_skills() {
        let _guard = test_guard();
        let (_dir, _ws) = setup_workspace();
        let skills_dir = tempfile::tempdir().unwrap();
        std::env::set_var("VAM_SKILLS_MOUNT", skills_dir.path());

        let mut args = Struct::default();
        args.fields
            .insert("path".into(), string_field("path", "/etc/passwd").1);
        assert!(execute_builtin("read_file", Some(&args)).is_err());

        args.fields.insert(
            "path".into(),
            string_field("path", "/tmp/vam-not-a-skill.txt").1,
        );
        assert!(execute_builtin("read_file", Some(&args)).is_err());
    }

    #[test]
    fn test_grep_rejects_path_outside_skills_mount() {
        let _guard = test_guard();
        let (_dir, _ws) = setup_workspace();
        let skills_dir = tempfile::tempdir().unwrap();
        std::env::set_var("VAM_SKILLS_MOUNT", skills_dir.path());

        let mut grep_args = Struct::default();
        grep_args
            .fields
            .insert("pattern".into(), string_field("pattern", "root").1);
        grep_args
            .fields
            .insert("path".into(), string_field("path", "/etc").1);
        assert!(execute_builtin("grep", Some(&grep_args)).is_err());
    }

    #[test]
    fn test_index_md_readable_and_grep_resolves_guest_path() {
        let _guard = test_guard();
        let (_dir, _ws) = setup_workspace();
        let skills_dir = tempfile::tempdir().unwrap();
        let skill = skills_dir.path().join("oracle-sql");
        fs::create_dir_all(skill.join("docs/tables")).unwrap();
        let index = crate::skill_index::generate_index((0..250).map(|i| {
            (
                format!("table_{i:04}"),
                format!("docs/tables/table_{i:04}.md"),
            )
        }));
        fs::write(skill.join("INDEX.md"), &index).unwrap();
        fs::write(
            skill.join("docs/tables/table_0042.md"),
            "# table_0042\n\ncolumns\n",
        )
        .unwrap();
        std::env::set_var("VAM_SKILLS_MOUNT", skills_dir.path());

        let index_abs = format!("{}/oracle-sql/INDEX.md", skills_dir.path().display());
        let mut read_args = Struct::default();
        read_args
            .fields
            .insert("path".into(), string_field("path", &index_abs).1);
        let read_out = String::from_utf8_lossy(
            &execute_builtin("read_file", Some(&read_args))
                .unwrap()
                .stdout,
        )
        .into_owned();
        assert!(read_out.contains("Source: /mnt/drive9/skills/oracle-sql/INDEX.md"));
        assert!(read_out.contains("table_0042"));

        let mut grep_args = Struct::default();
        grep_args.fields.insert(
            "pattern".into(),
            string_field("pattern", "^table_0042\\t").1,
        );
        grep_args.fields.insert(
            "path".into(),
            string_field(
                "path",
                &format!("{}/oracle-sql", skills_dir.path().display()),
            )
            .1,
        );
        let grep_out =
            String::from_utf8_lossy(&execute_builtin("grep", Some(&grep_args)).unwrap().stdout)
                .into_owned();
        assert!(grep_out.contains("/mnt/drive9/skills/oracle-sql/INDEX.md"));
        assert!(grep_out.contains("docs/tables/table_0042.md"));

        let parsed = crate::skill_index::parse_index(&index).unwrap();
        let hit = crate::skill_index::lookup(&parsed, "table_0042").unwrap();
        assert_eq!(
            crate::skill_index::guest_doc_path("oracle-sql", &hit.relative_path),
            "/mnt/drive9/skills/oracle-sql/docs/tables/table_0042.md"
        );
    }

    #[test]
    fn test_write_file_forbidden_under_skills_mount() {
        let _guard = test_guard();
        let (_dir, _ws) = setup_workspace();
        let skills_dir = tempfile::tempdir().unwrap();
        std::env::set_var("VAM_SKILLS_MOUNT", skills_dir.path());
        let abs = format!("{}/evil.txt", skills_dir.path().display());
        let mut args = Struct::default();
        args.fields
            .insert("path".into(), string_field("path", &abs).1);
        args.fields
            .insert("content".into(), string_field("content", "nope").1);
        assert!(execute_builtin("write_file", Some(&args)).is_err());
    }

    #[test]
    fn test_glob_scoped_to_skills_path() {
        let _guard = test_guard();
        let (_dir, _ws) = setup_workspace();
        let skills_dir = tempfile::tempdir().unwrap();
        let skill_path = skills_dir.path().join("db-tools");
        std::fs::create_dir_all(&skill_path).unwrap();
        std::fs::write(skill_path.join("SCHEMA.md"), "schema\n").unwrap();
        std::env::set_var("VAM_SKILLS_MOUNT", skills_dir.path());

        let mut glob_args = Struct::default();
        glob_args
            .fields
            .insert("pattern".into(), string_field("pattern", "*.md").1);
        let abs = format!("{}/db-tools", skills_dir.path().display());
        glob_args
            .fields
            .insert("path".into(), string_field("path", &abs).1);
        let glob_out = execute_builtin("glob", Some(&glob_args)).unwrap();
        assert!(String::from_utf8_lossy(&glob_out.stdout).contains("SCHEMA.md"));
    }

    fn call(tool: &str, fields: &[(&str, &str)]) -> Result<String, String> {
        let mut args = Struct::default();
        for (k, v) in fields {
            args.fields.insert((*k).into(), string_field(k, v).1);
        }
        execute_builtin(tool, Some(&args)).map(|r| String::from_utf8_lossy(&r.stdout).into_owned())
    }

    // 1x1 PNG, 70 bytes.
    const PNG_B64: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";

    #[test]
    fn test_write_file_content_base64_writes_decoded_bytes() {
        let _guard = test_guard();
        let (_dir, ws) = setup_workspace();
        let out = call(
            "write_file",
            &[("path", "img/pic.png"), ("content_base64", PNG_B64)],
        )
        .unwrap();
        assert_eq!(out, "Wrote 70 bytes to img/pic.png");
        let bytes = fs::read(ws.join("img/pic.png")).unwrap();
        assert_eq!(bytes.len(), 70);
        assert_eq!(&bytes[..4], &[0x89, b'P', b'N', b'G']);
        // Empty content_base64 is a valid empty file.
        let out = call(
            "write_file",
            &[("path", "empty.bin"), ("content_base64", "")],
        )
        .unwrap();
        assert_eq!(out, "Wrote 0 bytes to empty.bin");
    }

    #[test]
    fn test_write_file_needs_exactly_one_content_field() {
        let _guard = test_guard();
        let (_dir, ws) = setup_workspace();
        fs::write(ws.join("keep.txt"), "original").unwrap();
        let want = "write_file needs exactly one of content or content_base64";
        let both = call(
            "write_file",
            &[
                ("path", "keep.txt"),
                ("content", "x"),
                ("content_base64", "eA=="),
            ],
        );
        assert_eq!(both.unwrap_err(), want);
        let neither = call("write_file", &[("path", "keep.txt")]);
        assert_eq!(neither.unwrap_err(), want);
        assert_eq!(fs::read_to_string(ws.join("keep.txt")).unwrap(), "original");
        assert!(!ws.join("new/dir").exists());
    }

    #[test]
    fn test_write_file_rejects_invalid_base64_and_leaves_file() {
        let _guard = test_guard();
        let (_dir, ws) = setup_workspace();
        fs::write(ws.join("keep.bin"), "original").unwrap();
        let err = call(
            "write_file",
            &[("path", "keep.bin"), ("content_base64", "not*base64")],
        )
        .unwrap_err();
        assert!(err.contains("base64"), "{err}");
        let err = call(
            "write_file",
            &[("path", "sub/x.bin"), ("content_base64", "abc")],
        )
        .unwrap_err();
        assert!(err.contains("base64"), "{err}");
        assert_eq!(fs::read_to_string(ws.join("keep.bin")).unwrap(), "original");
        assert!(!ws.join("sub").exists());
    }

    #[test]
    fn test_write_file_base64_cap_is_checked_before_decoding() {
        let _guard = test_guard();
        let (_dir, ws) = setup_workspace();
        fs::write(ws.join("keep.bin"), "original").unwrap();
        // 10 MiB + 1 byte decoded. The characters are not even valid base64 ('*'), so the
        // size error proves the cap runs before any decoding.
        let over = "*".repeat((10usize * 1024 * 1024 + 1).div_ceil(3) * 4);
        let err = call(
            "write_file",
            &[("path", "keep.bin"), ("content_base64", &over)],
        )
        .unwrap_err();
        assert!(err.contains("10 MiB"), "{err}");
        assert_eq!(fs::read_to_string(ws.join("keep.bin")).unwrap(), "original");
        // Exactly 10 MiB decoded is accepted.
        use base64::Engine as _;
        let exact = base64::engine::general_purpose::STANDARD.encode(vec![7u8; 10 * 1024 * 1024]);
        let out = call(
            "write_file",
            &[("path", "big.bin"), ("content_base64", &exact)],
        )
        .unwrap();
        assert_eq!(out, format!("Wrote {} bytes to big.bin", 10 * 1024 * 1024));
    }

    #[test]
    fn test_write_file_protected_and_outside_paths_still_refused_with_base64() {
        let _guard = test_guard();
        let (_dir, _ws) = setup_workspace();
        assert!(call(
            "write_file",
            &[("path", ".vam/workspace.json"), ("content_base64", "eA==")]
        )
        .is_err());
        assert!(call(
            "write_file",
            &[("path", "../escape.bin"), ("content_base64", "eA==")]
        )
        .is_err());
    }

    fn call_with(
        tool: &str,
        fields: &[(&str, &str)],
        extra: (&str, prost_types::Value),
    ) -> Result<String, String> {
        let mut args = Struct::default();
        for (k, v) in fields {
            args.fields.insert((*k).into(), string_field(k, v).1);
        }
        args.fields.insert(extra.0.into(), extra.1);
        execute_builtin(tool, Some(&args)).map(|r| String::from_utf8_lossy(&r.stdout).into_owned())
    }

    fn bool_value(b: bool) -> prost_types::Value {
        prost_types::Value {
            kind: Some(prost_types::value::Kind::BoolValue(b)),
        }
    }

    /// HH-R120: append adds to the end of an existing file and says so.
    #[test]
    fn test_write_file_append_adds_to_an_existing_file() {
        let _guard = test_guard();
        let (_dir, ws) = setup_workspace();
        let out = call("write_file", &[("path", "r.md"), ("content", "one\n")]).unwrap();
        assert_eq!(out, "Wrote 4 bytes to r.md");
        let out = call_with(
            "write_file",
            &[("path", "r.md"), ("content", "two\n")],
            ("append", bool_value(true)),
        )
        .unwrap();
        assert_eq!(out, "Appended 4 bytes to r.md (now 8 bytes)");
        assert_eq!(fs::read_to_string(ws.join("r.md")).unwrap(), "one\ntwo\n");
        // append: false writes over the file as before.
        let out = call_with(
            "write_file",
            &[("path", "r.md"), ("content", "new")],
            ("append", bool_value(false)),
        )
        .unwrap();
        assert_eq!(out, "Wrote 3 bytes to r.md");
        assert_eq!(fs::read_to_string(ws.join("r.md")).unwrap(), "new");
    }

    /// HH-R120: append creates a missing file and its parent folders.
    #[test]
    fn test_write_file_append_creates_a_missing_file() {
        let _guard = test_guard();
        let (_dir, ws) = setup_workspace();
        let out = call_with(
            "write_file",
            &[("path", "parts/a.txt"), ("content", "first")],
            ("append", bool_value(true)),
        )
        .unwrap();
        assert_eq!(out, "Appended 5 bytes to parts/a.txt (now 5 bytes)");
        assert_eq!(fs::read_to_string(ws.join("parts/a.txt")).unwrap(), "first");
    }

    /// HH-R120: append takes content_base64 too.
    #[test]
    fn test_write_file_append_with_content_base64() {
        let _guard = test_guard();
        let (_dir, ws) = setup_workspace();
        call("write_file", &[("path", "b.bin"), ("content", "ab")]).unwrap();
        let out = call_with(
            "write_file",
            &[("path", "b.bin"), ("content_base64", "Y2Q=")],
            ("append", bool_value(true)),
        )
        .unwrap();
        assert_eq!(out, "Appended 2 bytes to b.bin (now 4 bytes)");
        assert_eq!(fs::read(ws.join("b.bin")).unwrap(), b"abcd");
    }

    /// HH-R120: the jail and protected paths still hold with append.
    #[test]
    fn test_write_file_append_outside_the_workspace_is_refused() {
        let _guard = test_guard();
        let (_dir, _ws) = setup_workspace();
        for path in ["../escape.txt", ".vam/workspace.json"] {
            assert!(
                call_with(
                    "write_file",
                    &[("path", path), ("content", "x")],
                    ("append", bool_value(true)),
                )
                .is_err(),
                "{path}"
            );
        }
    }

    /// HH-R120: a non-boolean append is an invalid argument and writes nothing.
    #[test]
    fn test_write_file_append_must_be_a_boolean() {
        let _guard = test_guard();
        let (_dir, ws) = setup_workspace();
        let err = call(
            "write_file",
            &[("path", "c.txt"), ("content", "x"), ("append", "yes")],
        )
        .unwrap_err();
        assert_eq!(err, "write_file 'append' must be true or false");
        assert!(!ws.join("c.txt").exists());
    }

    #[test]
    fn test_read_file_binary_returns_one_line() {
        let _guard = test_guard();
        let (_dir, ws) = setup_workspace();
        call(
            "write_file",
            &[("path", "pic.png"), ("content_base64", PNG_B64)],
        )
        .unwrap();
        // RA-R14: images keep the FU line unchanged, then their size (run offered view_page).
        set_view_page_offered(true);
        assert_eq!(
            call("read_file", &[("path", "pic.png")]).unwrap(),
            "[binary file: pic.png, image/png, 70 bytes]\nImage size: 1x1 pixels"
        );
        // Magic bytes win over the extension.
        fs::write(ws.join("real.pdf"), b"\x89PNG\r\n\x1a\n\xff\xfe").unwrap();
        assert_eq!(
            call("read_file", &[("path", "real.pdf")]).unwrap(),
            "[binary file: real.pdf, image/png, 10 bytes]\nImage size: unknown (the image header could not be read)"
        );
        // HH-R63: a run not offered view_page gets the no-vision line after the size.
        set_view_page_offered(false);
        assert_eq!(
            call("read_file", &[("path", "pic.png")]).unwrap(),
            "[binary file: pic.png, image/png, 70 bytes]\nImage size: 1x1 pixels\nNo vision model is enabled for this run, so only the image size is shown. An admin can run vam node check."
        );
        fs::write(ws.join("noext"), [0xff, 0xfe, 0x00]).unwrap();
        assert_eq!(
            call("read_file", &[("path", "noext")]).unwrap(),
            "[binary file: noext, application/octet-stream, 3 bytes]\nReading this type is not supported."
        );
    }

    #[test]
    fn test_binary_mime_table() {
        let docx = "application/vnd.openxmlformats-officedocument.wordprocessingml.document";
        let xlsx = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";
        let pptx = "application/vnd.openxmlformats-officedocument.presentationml.presentation";
        let zip = b"PK\x03\x04\xff\xff";
        assert_eq!(binary_mime(zip, "a.docx"), docx);
        assert_eq!(binary_mime(zip, "a.XLSX"), xlsx);
        assert_eq!(binary_mime(zip, "a.pptx"), pptx);
        assert_eq!(binary_mime(zip, "a.zip"), "application/zip");
        assert_eq!(binary_mime(zip, "a"), "application/zip");
        assert_eq!(binary_mime(b"\xff\xfe", "a.docx"), docx);
        assert_eq!(binary_mime(b"\xff\xd8\xff\xe0", "a.bin"), "image/jpeg");
        assert_eq!(binary_mime(b"GIF89a\xff", "a.bin"), "image/gif");
        assert_eq!(
            binary_mime(b"RIFF\x00\x00\x00\x00WEBPVP8 ", "a.bin"),
            "image/webp"
        );
        assert_eq!(binary_mime(b"%PDF-1.7\xff", "a.bin"), "application/pdf");
        for (ext, mime) in [
            ("zip", "application/zip"),
            ("png", "image/png"),
            ("jpg", "image/jpeg"),
            ("jpeg", "image/jpeg"),
            ("gif", "image/gif"),
            ("webp", "image/webp"),
            ("pdf", "application/pdf"),
            ("dat", "application/octet-stream"),
        ] {
            assert_eq!(binary_mime(b"\xff\xfe", &format!("x.{ext}")), mime, "{ext}");
        }
    }

    #[test]
    fn test_edit_file_refuses_binary_and_leaves_it() {
        let _guard = test_guard();
        let (_dir, ws) = setup_workspace();
        call(
            "write_file",
            &[("path", "pic.png"), ("content_base64", PNG_B64)],
        )
        .unwrap();
        let before = fs::read(ws.join("pic.png")).unwrap();
        let err = call(
            "edit_file",
            &[
                ("path", "pic.png"),
                ("old_string", "PNG"),
                ("new_string", "JPG"),
            ],
        )
        .unwrap_err();
        assert_eq!(
            err,
            "edit_file only edits text; use write_file with content_base64 or a script"
        );
        assert_eq!(fs::read(ws.join("pic.png")).unwrap(), before);
    }

    #[cfg(unix)]
    #[test]
    fn test_builtin_writes_are_handed_to_agent_user_when_root() {
        use std::os::unix::fs::MetadataExt;
        if unsafe { libc::geteuid() } != 0 {
            eprintln!("skip: needs root");
            return;
        }
        let _guard = test_guard();
        let (_dir, ws) = setup_workspace();
        let owner = |p: &str| {
            let m = fs::symlink_metadata(ws.join(p)).unwrap();
            (m.uid(), m.gid())
        };
        call("write_file", &[("path", "a/b/c.txt"), ("content", "hi")]).unwrap();
        assert_eq!(owner("a"), (1000, 100));
        assert_eq!(owner("a/b"), (1000, 100));
        assert_eq!(owner("a/b/c.txt"), (1000, 100));
        // An existing root-owned folder and file: the folder keeps its owner, the edited file is handed over.
        fs::create_dir_all(ws.join("old")).unwrap();
        fs::write(ws.join("old/f.txt"), "one").unwrap();
        call("write_file", &[("path", "old/new/g.txt"), ("content", "g")]).unwrap();
        assert_eq!(owner("old"), (0, 0));
        assert_eq!(owner("old/new"), (1000, 100));
        call(
            "edit_file",
            &[
                ("path", "old/f.txt"),
                ("old_string", "one"),
                ("new_string", "two"),
            ],
        )
        .unwrap();
        assert_eq!(owner("old/f.txt"), (1000, 100));
        // The top-level .vam tree stays root.
        call(
            "write_file",
            &[("path", ".vam/agent/x.txt"), ("content", "x")],
        )
        .unwrap();
        assert_eq!(owner(".vam"), (0, 0));
        assert_eq!(owner(".vam/agent/x.txt"), (0, 0));
    }

    #[test]
    fn test_write_file_schema_lists_content_base64() {
        let spec = builtin_tool_specs()
            .into_iter()
            .find(|t| t.name == "write_file")
            .unwrap();
        let schema: serde_json::Value = serde_json::from_str(&spec.input_schema_json).unwrap();
        assert_eq!(schema["required"], serde_json::json!(["path"]));
        assert_eq!(schema["properties"]["content"]["type"], "string");
        assert_eq!(schema["properties"]["content_base64"]["type"], "string");
        assert!(spec.description.contains("content_base64"));
        // HH-R121: append and the write-in-parts advice.
        assert_eq!(schema["properties"]["append"]["type"], "boolean");
        assert!(spec.description.contains(
            "For long files, write about 150 lines per call: the first call creates the file, later calls add parts with append: true."
        ));
        let run = builtin_tool_specs()
            .into_iter()
            .find(|t| t.name == "run")
            .unwrap();
        assert!(run
            .description
            .contains("To write a file use write_file, not a heredoc or echo."));
    }

    /// RA-R17: read_file's schema has the new optional selectors and keeps path, offset and
    /// limit; the builtin digest is unchanged.
    #[test]
    fn test_read_file_schema_lists_document_selectors() {
        let spec = builtin_tool_specs()
            .into_iter()
            .find(|t| t.name == "read_file")
            .unwrap();
        let schema: serde_json::Value = serde_json::from_str(&spec.input_schema_json).unwrap();
        assert_eq!(schema["required"], serde_json::json!(["path"]));
        assert_eq!(schema["properties"]["path"]["type"], "string");
        assert_eq!(schema["properties"]["offset"]["type"], "integer");
        assert_eq!(schema["properties"]["limit"]["type"], "integer");
        for key in ["pages", "sheet", "range"] {
            assert_eq!(schema["properties"][key]["type"], "string", "{key}");
            assert!(spec.description.contains(key), "{key}");
        }
        assert_eq!(
            builtin_digest("read_file"),
            vam_spec::validation::builtin_tool_digest("read_file")
        );
    }

    #[test]
    fn test_image_dimensions() {
        use base64::Engine as _;
        let png = base64::engine::general_purpose::STANDARD
            .decode(PNG_B64)
            .unwrap();
        assert_eq!(image_dimensions(&png), Some((1, 1)));
        let gif = b"GIF89a\x0a\x00\x14\x00rest";
        assert_eq!(image_dimensions(gif), Some((10, 20)));
        let jpeg = [
            0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x04, 0x00, 0x00, 0xFF, 0xC0, 0x00, 0x11, 0x08, 0x00,
            0x30, 0x00, 0x40, 0x03,
        ];
        assert_eq!(image_dimensions(&jpeg), Some((64, 48)));
        let mut webp = b"RIFF\x00\x00\x00\x00WEBPVP8X".to_vec();
        webp.extend_from_slice(&[0; 8]);
        webp.extend_from_slice(&[99, 0, 0, 49, 0, 0]);
        assert_eq!(image_dimensions(&webp), Some((100, 50)));
    }

    #[test]
    fn test_builtin_digest_constant() {
        assert_eq!(
            builtin_digest("read_file"),
            vam_spec::validation::builtin_tool_digest("read_file")
        );
    }

    fn todo_call(items: Vec<Vec<(&str, &str)>>) -> Struct {
        let values = items
            .into_iter()
            .map(|fields| Value {
                kind: Some(prost_types::value::Kind::StructValue(Struct {
                    fields: fields
                        .into_iter()
                        .map(|(k, v)| string_field(k, v))
                        .collect(),
                })),
            })
            .collect();
        let mut args = Struct::default();
        args.fields.insert(
            "todos".into(),
            Value {
                kind: Some(prost_types::value::Kind::ListValue(
                    prost_types::ListValue { values },
                )),
            },
        );
        args
    }

    fn stored_todos(ws: &std::path::Path) -> Vec<TodoItem> {
        serde_json::from_str(&fs::read_to_string(ws.join(".vam/agent/todos.json")).unwrap())
            .unwrap()
    }

    #[test]
    fn todo_write_accepts_assignee_and_note() {
        let _guard = test_guard();
        let (_dir, ws) = setup_workspace();
        let args = todo_call(vec![
            vec![("id", "1"), ("content", "first"), ("status", "pending")],
            vec![
                ("id", "2"),
                ("content", "second"),
                ("status", "blocked"),
                ("assignee", "agent:finance"),
                ("note", "waits on the export"),
            ],
        ]);
        execute_builtin("todo_write", Some(&args)).unwrap();
        let stored = stored_todos(&ws);
        assert_eq!(stored[0].assignee, None);
        assert_eq!(stored[1].assignee.as_deref(), Some("agent:finance"));
        assert_eq!(stored[1].note.as_deref(), Some("waits on the export"));
        assert_eq!(stored[1].status, "blocked");
    }

    #[test]
    fn todo_write_stores_the_canonical_state_and_refuses_a_bad_call_whole() {
        let _guard = test_guard();
        let (_dir, ws) = setup_workspace();
        let args = todo_call(vec![
            vec![("id", "1"), ("content", "a"), ("status", "done")],
            vec![("id", "2"), ("content", "b"), ("status", "cancelled")],
            vec![("id", "3"), ("content", "c"), ("status", "todo")],
        ]);
        execute_builtin("todo_write", Some(&args)).unwrap();
        let states: Vec<String> = stored_todos(&ws).into_iter().map(|t| t.status).collect();
        assert_eq!(states, ["completed", "canceled", "pending"]);

        // One bad item: nothing of the call is written.
        let before = fs::read_to_string(ws.join(".vam/agent/todos.json")).unwrap();
        let bad = todo_call(vec![
            vec![("id", "1"), ("content", "changed"), ("status", "pending")],
            vec![("id", "9"), ("content", "x"), ("status", "failed")],
        ]);
        let err = execute_builtin("todo_write", Some(&bad)).unwrap_err();
        assert!(err
            .to_string()
            .contains("in_progress, blocked, completed, canceled"));
        assert_eq!(
            fs::read_to_string(ws.join(".vam/agent/todos.json")).unwrap(),
            before
        );
    }

    #[test]
    fn todo_write_caps_the_merged_file_at_50_steps() {
        let _guard = test_guard();
        let (_dir, ws) = setup_workspace();
        let ids: Vec<String> = (0..50).map(|n| n.to_string()).collect();
        let args = todo_call(
            ids.iter()
                .map(|id| vec![("id", id.as_str()), ("content", "c"), ("status", "pending")])
                .collect(),
        );
        execute_builtin("todo_write", Some(&args)).unwrap();
        // Updating an existing step stays inside the cap; a 51st step does not.
        let update = todo_call(vec![vec![
            ("id", "7"),
            ("content", "d"),
            ("status", "completed"),
        ]]);
        execute_builtin("todo_write", Some(&update)).unwrap();
        let extra = todo_call(vec![vec![
            ("id", "x"),
            ("content", "c"),
            ("status", "pending"),
        ]]);
        let err = execute_builtin("todo_write", Some(&extra)).unwrap_err();
        assert!(err.to_string().contains("limited to 50 steps"), "{err}");
        assert_eq!(stored_todos(&ws).len(), 50);
    }

    #[test]
    fn todo_write_over_cap_file_allows_updates_of_existing_ids_only() {
        let _guard = test_guard();
        let (_dir, ws) = setup_workspace();
        // A file another thread (or an older build) left with 52 steps.
        let seeded: Vec<TodoItem> = (0..52)
            .map(|n| TodoItem {
                id: format!("{n:02}"),
                content: "c".into(),
                status: "pending".into(),
                assignee: None,
                note: None,
            })
            .collect();
        fs::create_dir_all(ws.join(".vam/agent")).unwrap();
        fs::write(
            ws.join(".vam/agent/todos.json"),
            serde_json::to_string_pretty(&seeded).unwrap(),
        )
        .unwrap();
        // Completing or canceling an id already in the file is allowed, and keeps every other step.
        let update = todo_call(vec![
            vec![("id", "03"), ("content", "d"), ("status", "completed")],
            vec![("id", "04"), ("content", "d"), ("status", "canceled")],
        ]);
        execute_builtin("todo_write", Some(&update)).unwrap();
        let stored = stored_todos(&ws);
        assert_eq!(stored.len(), 52);
        assert_eq!(stored[3].status, "completed");
        assert_eq!(stored[4].status, "canceled");
        // A call that adds a new id is refused, even beside an update of an existing id.
        let grow = todo_call(vec![
            vec![("id", "05"), ("content", "d"), ("status", "completed")],
            vec![("id", "new"), ("content", "c"), ("status", "pending")],
        ]);
        let err = execute_builtin("todo_write", Some(&grow)).unwrap_err();
        assert!(err.to_string().contains("limited to 50 steps"), "{err}");
        let stored = stored_todos(&ws);
        assert_eq!(stored.len(), 52, "a refused call writes nothing");
        assert_eq!(stored[5].status, "pending");
    }

    #[test]
    fn todo_write_description_has_plan_rules() {
        let spec = builtin_tool_specs()
            .into_iter()
            .find(|s| s.name == "todo_write")
            .unwrap();
        for phrase in [
            "3 or more steps",
            "several asks",
            "long work",
            "one step",
            "in_progress",
            "tick each step",
            "assignee",
            "blocked",
            "note",
        ] {
            assert!(spec.description.contains(phrase), "missing '{phrase}'");
        }
        let schema: serde_json::Value = serde_json::from_str(&spec.input_schema_json).unwrap();
        let props = &schema["properties"]["todos"]["items"]["properties"];
        assert!(props.get("assignee").is_some() && props.get("note").is_some());
        let required = schema["properties"]["todos"]["items"]["required"]
            .as_array()
            .unwrap();
        assert_eq!(required.len(), 3, "assignee and note stay optional");
    }
}
