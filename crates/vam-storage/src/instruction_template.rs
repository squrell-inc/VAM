//! Host-side seeding of the guest system instruction template onto Drive9.

use std::fs;
use std::io::Write;
use std::path::Path;

use crate::error::Drive9Error;

pub const SHIPPED_TEMPLATE: &str = include_str!("../../vam-runtime/templates/SYSTEM.md");
pub const SHIPPED_TEMPLATE_VERSION: u32 = 12;
pub const SYSTEM_MD_REL_PATH: &str = "workspace/.vam/SYSTEM.md";
pub const PLAN_MD_REL_PATH: &str = "workspace/PLAN.md";
pub const PLAN_MD_STUB: &str = "# Plan\n\nUpdate this file as you work.\n";

/// Parses `template_version` from YAML frontmatter (`---` delimited).
pub fn parse_template_version(content: &str) -> Option<u32> {
    let trimmed = content.trim_start();
    if !trimmed.starts_with("---") {
        return None;
    }
    let rest = trimmed.strip_prefix("---")?;
    let end = rest.find("\n---")?;
    let frontmatter = &rest[..end];
    for line in frontmatter.lines() {
        let line = line.trim();
        if let Some(val) = line.strip_prefix("template_version:") {
            return val.trim().parse().ok();
        }
    }
    None
}

/// Copies or refreshes `workspace/.vam/SYSTEM.md` when missing or template version is stale.
///
/// A stale file is replaced, never written into: it can be a hard link to the shared cache copy
/// that every workspace with the same content starts from (TU-R117).
pub fn seed_system_instruction_template(materialized_dir: &Path) -> Result<(), Drive9Error> {
    let dest = materialized_dir.join(SYSTEM_MD_REL_PATH);
    let should_write = if !dest.exists() {
        true
    } else {
        match fs::read_to_string(&dest) {
            Ok(existing) => {
                parse_template_version(&existing).unwrap_or(0) < SHIPPED_TEMPLATE_VERSION
            }
            Err(_) => true,
        }
    };

    if should_write {
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        match fs::remove_file(&dest) {
            Err(err) if err.kind() != std::io::ErrorKind::NotFound => return Err(err.into()),
            _ => {}
        }
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&dest)?
            .write_all(SHIPPED_TEMPLATE.as_bytes())?;
    }
    Ok(())
}

/// Writes a short `PLAN.md` stub when missing. Never overwrites an existing file.
pub fn seed_plan_md_stub(materialized_dir: &Path) -> Result<(), Drive9Error> {
    let dest = materialized_dir.join(PLAN_MD_REL_PATH);
    if dest.exists() {
        return Ok(());
    }
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(&dest, PLAN_MD_STUB)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn seed_creates_workspace_system_md() {
        let dir = tempdir().unwrap();
        seed_system_instruction_template(dir.path()).unwrap();
        let path = dir.path().join(SYSTEM_MD_REL_PATH);
        assert!(path.is_file());
        let content = fs::read_to_string(&path).unwrap();
        assert_eq!(
            parse_template_version(&content),
            Some(SHIPPED_TEMPLATE_VERSION)
        );
        assert!(content.contains("{{tools.inventory}}"));
    }

    #[test]
    fn seed_skips_when_version_current() {
        let dir = tempdir().unwrap();
        seed_system_instruction_template(dir.path()).unwrap();
        let path = dir.path().join(SYSTEM_MD_REL_PATH);
        let original = fs::read_to_string(&path).unwrap();
        let customized = original.replace("autonomous agent", "customized agent");
        fs::write(&path, &customized).unwrap();
        seed_system_instruction_template(dir.path()).unwrap();
        let after = fs::read_to_string(&path).unwrap();
        assert!(after.contains("customized agent"));
    }

    #[test]
    fn seed_refreshes_stale_version() {
        let dir = tempdir().unwrap();
        let path = dir.path().join(SYSTEM_MD_REL_PATH);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&path, "---\ntemplate_version: 0\n---\n\n# Old template\n").unwrap();
        seed_system_instruction_template(dir.path()).unwrap();
        let after = fs::read_to_string(&path).unwrap();
        assert_eq!(
            parse_template_version(&after),
            Some(SHIPPED_TEMPLATE_VERSION)
        );
    }

    #[test]
    fn seed_refreshes_previous_shipped_version() {
        let dir = tempdir().unwrap();
        let path = dir.path().join(SYSTEM_MD_REL_PATH);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(
            &path,
            "---\ntemplate_version: 8\n---\n\n# Old template\n\nNo working habits.\n",
        )
        .unwrap();
        seed_system_instruction_template(dir.path()).unwrap();
        let after = fs::read_to_string(&path).unwrap();
        assert_eq!(
            parse_template_version(&after),
            Some(SHIPPED_TEMPLATE_VERSION)
        );
        assert_eq!(SHIPPED_TEMPLATE_VERSION, 12);
        assert!(after.contains("{{environment.guidance}}"));
        assert!(after.contains("{{playbook.procedure}}"));
        assert!(!after.contains("/mnt/drive9/workspace"));
        assert!(!after.contains("No working habits"));
    }

    /// The slots a v11 image fills. A slot outside this set would show raw on an old image.
    const V11_SLOTS: &[&str] = &[
        "agent.display_name",
        "agent.role",
        "agent.system_instructions",
        "tools.inventory",
        "skill.extensions",
        "skills.catalog",
        "machine.facts",
        "environment.guidance",
        "playbook.procedure",
    ];

    #[test]
    fn the_v12_file_uses_only_slots_v11_knows() {
        assert_eq!(parse_template_version(SHIPPED_TEMPLATE), Some(12));
        let slots: Vec<&str> = SHIPPED_TEMPLATE
            .split("{{")
            .skip(1)
            .map(|rest| rest.split("}}").next().unwrap())
            .collect();
        assert!(slots.iter().all(|s| V11_SLOTS.contains(s)), "{slots:?}");
        assert_eq!(
            slots[..3],
            ["agent.display_name", "agent.role", "environment.guidance"]
        );
        for kept in ["tools.inventory", "skills.catalog", "playbook.procedure"] {
            assert_eq!(slots.iter().filter(|s| **s == kept).count(), 1, "{kept}");
        }
        // Between the role and the guidance there is only the line that says what this is.
        assert!(SHIPPED_TEMPLATE.contains(
            "{{agent.role}}\n\nAn autonomous agent running inside a VAM microVM.\n\n{{environment.guidance}}\n"
        ));
        // The fixed text names no tool: every tool-dependent line comes from the guest.
        for gone in [
            "`",
            "_file",
            "load_skill",
            "tool_error",
            "## Error handling",
            "## Available tools",
            "/mnt/drive9",
        ] {
            assert!(!SHIPPED_TEMPLATE.contains(gone), "{gone}");
        }
    }

    fn write_old(dir: &Path, text: &[u8]) -> std::path::PathBuf {
        let path = dir.join(SYSTEM_MD_REL_PATH);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        path
    }

    #[test]
    fn seed_refreshes_v11_to_v12() {
        for old in [
            &b"---\ntemplate_version: 11\n---\n\n# Old\n\nEdited by hand.\n"[..],
            b"no version here\n",
            b"---\ntemplate_version: eleven\n---\n\nx\n",
            &[0xff, 0xfe, 0x00],
        ] {
            let dir = tempdir().unwrap();
            let path = write_old(dir.path(), old);
            seed_system_instruction_template(dir.path()).unwrap();
            assert_eq!(fs::read_to_string(&path).unwrap(), SHIPPED_TEMPLATE);
        }
        // A newer file is left alone.
        let dir = tempdir().unwrap();
        let newer = "---\ntemplate_version: 13\n---\n\n# Newer\n";
        let path = write_old(dir.path(), newer.as_bytes());
        seed_system_instruction_template(dir.path()).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), newer);
    }

    #[test]
    fn a_refresh_leaves_the_cached_copy_alone() {
        // The workspace file is a hard link to the shared cache copy.
        let dir = tempdir().unwrap();
        let old = "---\ntemplate_version: 11\n---\n\n# Old\n";
        let cached = dir.path().join("cached");
        fs::write(&cached, old).unwrap();
        let path = dir.path().join(SYSTEM_MD_REL_PATH);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::hard_link(&cached, &path).unwrap();
        seed_system_instruction_template(dir.path()).unwrap();
        assert_eq!(fs::read_to_string(&cached).unwrap(), old);
        assert_eq!(fs::read_to_string(&path).unwrap(), SHIPPED_TEMPLATE);
    }

    #[cfg(unix)]
    #[test]
    fn a_refresh_does_not_follow_a_link_out_of_the_workspace() {
        let dir = tempdir().unwrap();
        let outside = dir.path().join("outside");
        let path = dir.path().join(SYSTEM_MD_REL_PATH);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&outside, &path).unwrap();
        seed_system_instruction_template(dir.path()).unwrap();
        assert!(!outside.exists());
        assert_eq!(fs::read_to_string(&path).unwrap(), SHIPPED_TEMPLATE);
    }

    #[test]
    fn seed_plan_md_stub_only_when_missing() {
        let dir = tempdir().unwrap();
        seed_plan_md_stub(dir.path()).unwrap();
        let path = dir.path().join(PLAN_MD_REL_PATH);
        assert!(path.is_file());
        let first = fs::read_to_string(&path).unwrap();
        assert!(first.contains("# Plan"));

        fs::write(&path, "# Custom plan\n\nAgent edits preserved.\n").unwrap();
        seed_plan_md_stub(dir.path()).unwrap();
        let second = fs::read_to_string(&path).unwrap();
        assert!(second.contains("Agent edits preserved"));
        assert!(!second.contains("Update this file as you work"));
    }
}
