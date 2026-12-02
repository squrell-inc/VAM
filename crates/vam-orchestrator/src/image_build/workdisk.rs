//! The disk the builder VM boots: a copy of the `FROM` image's root filesystem, grown to the
//! work quota, with the verified inputs written into it. All with the e2fsprogs tools; nothing is
//! mounted, so no root is needed.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Debug, thiserror::Error)]
pub enum DiskError {
    #[error("{tool} failed: {detail}")]
    Tool { tool: &'static str, detail: String },
    #[error("preparing the work disk: {0}")]
    Io(#[from] std::io::Error),
    #[error("the tree cannot be written safely: {0}")]
    Unsafe(String),
    #[error("the work disk has {free} free inodes and the build needs {need}: the FROM image was built with too few spare inodes")]
    NoInodes { free: u64, need: u64 },
    #[error("the FROM image is {have} bytes, over the {limit} byte work quota")]
    TooBig { have: u64, limit: u64 },
}

fn run(tool: &'static str, args: &[&str]) -> Result<(), DiskError> {
    let out = Command::new(tool)
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()?;
    if out.status.success() {
        Ok(())
    } else {
        Err(DiskError::Tool {
            tool,
            detail: String::from_utf8_lossy(&out.stderr).trim().to_string(),
        })
    }
}

/// Copies `base` to `work` (sparse), then grows the filesystem to `quota_bytes`.
pub fn create(base: &Path, work: &Path, quota_bytes: u64) -> Result<(), DiskError> {
    let have = std::fs::metadata(base)?.len();
    if have > quota_bytes {
        return Err(DiskError::TooBig {
            have,
            limit: quota_bytes,
        });
    }
    run(
        "cp",
        &[
            "--sparse=always",
            &base.to_string_lossy(),
            &work.to_string_lossy(),
        ],
    )?;
    let w = work.to_string_lossy().to_string();
    // resize2fs insists on a freshly checked filesystem; e2fsck exits 1 when it only optimised.
    let _ = Command::new("e2fsck")
        .args(["-fy", &w])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    std::fs::OpenOptions::new()
        .write(true)
        .open(work)?
        .set_len(quota_bytes)?;
    run("resize2fs", &[&w, &format!("{}K", quota_bytes / 1024)])
}

/// Shrinks the filesystem to its smallest size and cuts the file to match, so the image's size
/// is what the build holds, not the quota it ran under. Returns the new size in bytes.
pub fn shrink(work: &Path) -> Result<u64, DiskError> {
    let w = work.to_string_lossy().to_string();
    let _ = Command::new("e2fsck")
        .args(["-fy", &w])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    run("resize2fs", &["-M", &w])?;
    let out = Command::new("dumpe2fs").args(["-h", &w]).output()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let field = |name: &str| -> Option<u64> {
        text.lines()
            .find_map(|l| l.strip_prefix(name))
            .and_then(|v| v.trim().parse().ok())
    };
    let (Some(blocks), Some(size)) = (field("Block count:"), field("Block size:")) else {
        return Err(DiskError::Tool {
            tool: "dumpe2fs",
            detail: "no block count in the filesystem header".into(),
        });
    };
    let bytes = blocks * size;
    std::fs::OpenOptions::new()
        .write(true)
        .open(work)?
        .set_len(bytes)?;
    Ok(bytes)
}

/// Inodes still free in the filesystem at `image`.
pub fn free_inodes(image: &Path) -> Result<u64, DiskError> {
    let out = Command::new("dumpe2fs")
        .args(["-h", &image.to_string_lossy()])
        .stderr(Stdio::null())
        .output()?;
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .find_map(|l| l.strip_prefix("Free inodes:"))
        .and_then(|v| v.trim().parse().ok())
        .ok_or(DiskError::Tool {
            tool: "dumpe2fs",
            detail: "no 'Free inodes' line".into(),
        })
}

/// One entry of a tree to write.
enum Entry {
    Dir(String),
    File(PathBuf, String),
    Link(String, String),
}

fn collect(base: &Path, dir: &Path, out: &mut Vec<Entry>) -> Result<(), DiskError> {
    let mut names: Vec<_> = std::fs::read_dir(dir)?.collect::<Result<_, _>>()?;
    names.sort_by_key(|e| e.file_name());
    for e in names {
        let path = e.path();
        let rel = path
            .strip_prefix(base)
            .map_err(|_| DiskError::Unsafe("path outside the tree".into()))?
            .to_string_lossy()
            .to_string();
        if rel.contains('"') || rel.contains('\n') {
            return Err(DiskError::Unsafe(format!("file name '{rel}'")));
        }
        let kind = e.file_type()?;
        if kind.is_symlink() {
            let target = std::fs::read_link(&path)?.to_string_lossy().to_string();
            if target.contains('"') || target.contains('\n') {
                return Err(DiskError::Unsafe(format!("link target '{target}'")));
            }
            out.push(Entry::Link(rel, target));
        } else if kind.is_dir() {
            out.push(Entry::Dir(rel));
            collect(base, &path, out)?;
        } else if kind.is_file() {
            out.push(Entry::File(path, rel));
        } else {
            return Err(DiskError::Unsafe(format!("special file '{rel}'")));
        }
    }
    Ok(())
}

/// Writes the files of `host_dir` under `guest_prefix` in the work disk, as one debugfs batch.
/// Regular files, directories and symlinks only. debugfs reports success even when the disk is
/// out of inodes, so the room is checked first, with margin for the directories on the way.
pub fn put_tree(work: &Path, host_dir: &Path, guest_prefix: &str) -> Result<(), DiskError> {
    let mut entries = Vec::new();
    collect(host_dir, host_dir, &mut entries)?;
    let prefix = guest_prefix.trim_matches('/');
    let need = entries.len() as u64 + prefix.matches('/').count() as u64 + 16;
    let free = free_inodes(work)?;
    if free < need {
        return Err(DiskError::NoInodes { free, need });
    }
    let join = |rel: &str| {
        if prefix.is_empty() {
            format!("/{rel}")
        } else {
            format!("/{prefix}/{rel}")
        }
    };
    let mut script = String::new();
    let mut made = String::new();
    for seg in prefix.split('/').filter(|s| !s.is_empty()) {
        made.push('/');
        made.push_str(seg);
        script.push_str(&format!("mkdir \"{made}\"\n"));
    }
    for e in &entries {
        match e {
            Entry::Dir(rel) => script.push_str(&format!("mkdir \"{}\"\n", join(rel))),
            Entry::File(host, rel) => script.push_str(&format!(
                "write \"{}\" \"{}\"\n",
                host.to_string_lossy(),
                join(rel)
            )),
            Entry::Link(rel, target) => {
                script.push_str(&format!("symlink \"{}\" \"{target}\"\n", join(rel)))
            }
        }
    }
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("cmds");
    std::fs::write(&file, script)?;
    let out = Command::new("debugfs")
        .args(["-w", "-f", &file.to_string_lossy(), &work.to_string_lossy()])
        .output()?;
    // debugfs exits 0 on a failed command; its messages are the only signal. An existing
    // directory is not a failure (the prefix may already be there).
    let errors: Vec<String> = String::from_utf8_lossy(&out.stderr)
        .lines()
        .filter(|l| !l.starts_with("debugfs ") && !l.contains("already exists"))
        .map(str::to_string)
        .collect();
    if !out.status.success() || !errors.is_empty() {
        return Err(DiskError::Tool {
            tool: "debugfs",
            detail: errors.join("; "),
        });
    }
    Ok(())
}

/// Where a build keeps its files: one directory the caller removes when the build ends.
pub struct Staging {
    pub root: PathBuf,
}

impl Staging {
    pub fn debs(&self) -> PathBuf {
        self.root.join("debs")
    }
    pub fn work_image(&self) -> PathBuf {
        self.root.join("work.ext4")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tools() -> bool {
        ["mke2fs", "debugfs", "resize2fs", "e2fsck", "dumpe2fs"]
            .iter()
            .all(|t| Command::new(t).arg("-V").output().is_ok())
    }

    #[test]
    fn a_copied_base_grows_and_takes_files() {
        if !tools() {
            eprintln!("e2fsprogs missing: skipped");
            return;
        }
        let d = tempfile::tempdir().expect("tmp");
        let tree = d.path().join("tree");
        std::fs::create_dir_all(tree.join("etc")).expect("mkdir");
        std::fs::write(tree.join("etc/hello"), "hi").expect("write");
        let base = d.path().join("base.ext4");
        std::fs::File::create(&base)
            .expect("base")
            .set_len(8 * 1024 * 1024)
            .expect("len");
        run(
            "mke2fs",
            &[
                "-q",
                "-F",
                "-O",
                "^has_journal",
                "-N",
                "512",
                "-d",
                &tree.to_string_lossy(),
                &base.to_string_lossy(),
            ],
        )
        .expect("mke2fs");
        let work = d.path().join("work.ext4");
        create(&base, &work, 32 * 1024 * 1024).expect("create");
        assert_eq!(
            std::fs::metadata(&work).expect("meta").len(),
            32 * 1024 * 1024
        );

        let extra = d.path().join("extra");
        std::fs::create_dir_all(&extra).expect("mkdir");
        std::fs::write(extra.join("a.deb"), "deb").expect("write");
        put_tree(&work, &extra, "var/cache/vam-build").expect("put");
        let out = Command::new("debugfs")
            .args([
                "-R",
                "cat /var/cache/vam-build/a.deb",
                &work.to_string_lossy(),
            ])
            .output()
            .expect("debugfs");
        assert_eq!(
            out.stdout,
            b"deb",
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[test]
    fn a_disk_out_of_inodes_is_refused_before_writing() {
        if !tools() {
            return;
        }
        let d = tempfile::tempdir().expect("tmp");
        let tree = d.path().join("tree");
        std::fs::create_dir_all(&tree).expect("mkdir");
        let disk = d.path().join("d.ext4");
        std::fs::File::create(&disk)
            .expect("f")
            .set_len(4 << 20)
            .expect("len");
        run("mke2fs", &["-q", "-F", "-N", "16", &disk.to_string_lossy()]).expect("mke2fs");
        let extra = d.path().join("extra");
        std::fs::create_dir_all(&extra).expect("mkdir");
        std::fs::write(extra.join("a"), "x").expect("write");
        let e = put_tree(&disk, &extra, "opt").expect_err("no room");
        assert!(matches!(e, DiskError::NoInodes { .. }), "{e}");
    }

    #[test]
    fn a_base_over_the_quota_is_refused() {
        let d = tempfile::tempdir().expect("tmp");
        let base = d.path().join("base.ext4");
        std::fs::write(&base, vec![0u8; 4096]).expect("write");
        let e = create(&base, &d.path().join("w"), 1024).expect_err("too big");
        assert!(matches!(e, DiskError::TooBig { .. }), "{e}");
    }
}
