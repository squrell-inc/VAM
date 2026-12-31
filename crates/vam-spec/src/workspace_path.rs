//! Where the path of a file tool leads. The node that decides a call and the machine that runs it
//! both read the path here (BA-R100), so what a rule decides is what the tool then does.

/// Where the workspace is mounted in an agent's machine: the long address.
pub const WORKSPACE_MOUNT: &str = "/mnt/drive9/workspace";
/// Where the skills folder is mounted in an agent's machine.
pub const SKILLS_MOUNT: &str = "/mnt/drive9/skills";

/// What a path names: its parts below a folder, joined by `/`, empty for the folder itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Place {
    Workspace(String),
    Skills(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Refused {
    #[error("path cannot be empty")]
    Empty,
    #[error("path contains null byte")]
    NullByte,
    #[error("path traversal ('..') is not allowed")]
    Traversal,
    #[error("absolute paths outside the workspace jail are not allowed")]
    Outside,
}

/// Reads `raw`: a relative path and the long address are in the workspace, and `.` parts, doubled
/// slashes and a trailing slash are dropped. `skills` is where the skills folder is for the
/// caller. A `..`, a null byte and any other absolute path are refused.
pub fn place(raw: &str, skills: &str) -> Result<Place, Refused> {
    if raw.is_empty() {
        return Err(Refused::Empty);
    }
    if raw.contains('\0') {
        return Err(Refused::NullByte);
    }
    let parts = parts(raw);
    if parts.contains(&"..") {
        return Err(Refused::Traversal);
    }
    if !raw.starts_with('/') {
        return Ok(Place::Workspace(parts.join("/")));
    }
    let below = |mount: &str| {
        let mount = self::parts(mount);
        let rest = parts.strip_prefix(mount.as_slice())?;
        (!mount.is_empty()).then(|| rest.join("/"))
    };
    below(skills)
        .map(Place::Skills)
        .or_else(|| below(WORKSPACE_MOUNT).map(Place::Workspace))
        .ok_or(Refused::Outside)
}

fn parts(path: &str) -> Vec<&str> {
    path.split('/')
        .filter(|part| !matches!(*part, "" | "."))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(raw: &str) -> Result<Place, Refused> {
        place(raw, SKILLS_MOUNT)
    }

    #[test]
    fn one_rule_for_every_spelling() {
        for raw in [
            "a/b.txt",
            "./a/b.txt",
            "a/./b.txt",
            "a//b.txt",
            "a/b.txt/",
            "a/b.txt/.",
            "/mnt/drive9/workspace/a/b.txt",
            "/mnt/drive9/workspace//a/./b.txt/",
            "//mnt/drive9/./workspace/a/b.txt",
        ] {
            assert_eq!(read(raw), Ok(Place::Workspace("a/b.txt".into())), "{raw}");
        }
        for raw in [
            ".",
            "./",
            "/mnt/drive9/workspace",
            "/mnt/drive9/workspace/",
            "/mnt/drive9/workspace//.",
        ] {
            assert_eq!(read(raw), Ok(Place::Workspace(String::new())), "{raw}");
        }
        for raw in ["/mnt/drive9/skills", "/mnt/drive9/skills/"] {
            assert_eq!(read(raw), Ok(Place::Skills(String::new())), "{raw}");
        }
        assert_eq!(
            read("/mnt/drive9/skills//db/./A.md"),
            Ok(Place::Skills("db/A.md".into()))
        );
        // A machine that was given another skills folder: the long address stays the workspace.
        assert_eq!(
            place("/tmp/s/db/A.md", "/tmp/s/"),
            Ok(Place::Skills("db/A.md".into()))
        );
        assert_eq!(
            place("/mnt/drive9/workspace/a", "/tmp/s"),
            Ok(Place::Workspace("a".into()))
        );
    }

    #[test]
    fn everything_else_stays_refused() {
        for raw in [
            "/mnt/drive9",
            "/mnt/drive9/workspace-old/a",
            "/mnt/drive9/workspacefoo",
            "/mnt/drive9/skillsfoo/a",
            "/etc/passwd",
            "/",
            "/workspace/a",
        ] {
            assert_eq!(read(raw), Err(Refused::Outside), "{raw}");
        }
        for raw in [
            "..",
            "a/../b",
            "/mnt/drive9/workspace/..",
            "/mnt/drive9/workspace/../workspace/a",
            "/mnt/drive9/skills/../workspace/a",
        ] {
            assert_eq!(read(raw), Err(Refused::Traversal), "{raw}");
        }
        assert_eq!(read(""), Err(Refused::Empty));
        assert_eq!(read("a\0b"), Err(Refused::NullByte));
        // Without a skills folder, nothing is in it.
        assert_eq!(place("/etc/passwd", ""), Err(Refused::Outside));
        assert_eq!(
            place("/mnt/drive9/skills/a", "/tmp/s"),
            Err(Refused::Outside)
        );
    }
}
