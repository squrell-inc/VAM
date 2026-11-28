//! Glue between the skill upload and staging paths and `skill_deps` (VAM image I1, VI-1.6 and
//! VI-1.7): resolve a skill's lockfile into the node's package cache, record what came back on
//! the package, and link the cached tree into a staged skill.
//!
//! `skill_deps::Resolver::resolve` is blocking. Upload calls this module from `spawn_blocking`;
//! the run-start re-fetch runs on a plain thread so it never meets an async context.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};

use rusqlite::{params, OptionalExtension};
use vam_spec::v1::{SkillPackageRecord, SkillPackageSet};

use crate::error::OrchestratorError;
use crate::skill_deps::{
    self, DepsError, Ecosystem, Limits, Mirrors, Resolved, Resolver, SkillFiles, Target,
};
use crate::workflow::SqliteWorkflowStore;

/// Unpacked package bytes one agent's skills may bring together (decision Q5).
pub const MAX_AGENT_PACKAGE_BYTES: u64 = 512 * 1024 * 1024;

/// Where the guest finds a python skill's packages, relative to the skill directory.
pub const PYTHON_TREE: &str = ".vam/python";
/// Where bun and node find a skill's packages, relative to the skill directory.
pub const JS_TREE: &str = "node_modules";
/// The marker the storage digest reads instead of the derived trees.
pub const DEPS_KEY_FILE: &str = ".vam/deps.key";

type ResolverKey = (PathBuf, String);

static RESOLVERS: LazyLock<Mutex<HashMap<ResolverKey, Arc<Resolver>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn mirrors_value() -> Option<String> {
    std::env::var(skill_deps::ENV_PACKAGE_MIRRORS).ok()
}

/// The node's resolver for the current drive9 root and mirror setting. A mirror value that does
/// not parse is an error, never a fallback to the public registries.
pub fn node_resolver() -> Result<Arc<Resolver>, OrchestratorError> {
    let value = mirrors_value();
    let root = crate::manager::drive9_root();
    let key = (root.clone(), value.clone().unwrap_or_default());
    let mut map = RESOLVERS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(r) = map.get(&key) {
        return Ok(r.clone());
    }
    let mirrors = Mirrors::parse(value.as_deref()).map_err(map_deps_error)?;
    let resolver = Arc::new(Resolver::new(mirrors, &root, Limits::default()));
    map.insert(key, resolver.clone());
    Ok(resolver)
}

/// What packages are fetched for: the node's default image.
pub fn node_target() -> Target {
    let runtimes = crate::node_base::report()
        .map(|b| {
            b.runtimes
                .into_iter()
                .map(|r| (r.name, r.version))
                .collect()
        })
        .unwrap_or_default();
    Target::from_runtimes(&runtimes)
}

pub fn map_deps_error(e: DepsError) -> OrchestratorError {
    match e {
        DepsError::Refused(text) => OrchestratorError::InvalidContract(text),
        DepsError::Unavailable(text) => OrchestratorError::DependenciesUnavailable(text),
        DepsError::Io(e) => OrchestratorError::Io(e),
    }
}

/// Upload and import: plan the skill's lockfiles, serve each from the cache or fetch it. A skill
/// with no lockfile returns empty without touching the network or the cache directory.
pub fn resolve_skill_dir(skill_dir: &Path) -> Result<Vec<Resolved>, OrchestratorError> {
    let files = SkillFiles::from_dir(skill_dir).map_err(map_deps_error)?;
    let target = node_target();
    if skill_deps::plan(&files, &target)
        .map_err(map_deps_error)?
        .is_empty()
    {
        return Ok(Vec::new());
    }
    node_resolver()?
        .resolve(&files, &target)
        .map_err(map_deps_error)
}

/// Run start: the cache first; a miss fetches again (Q11). Runs on its own thread because the
/// blocking HTTP client cannot live in an async context.
pub fn lookup_or_fetch_skill_dir(skill_dir: &Path) -> Result<Vec<Resolved>, OrchestratorError> {
    let files = SkillFiles::from_dir(skill_dir).map_err(map_deps_error)?;
    let target = node_target();
    if skill_deps::plan(&files, &target)
        .map_err(map_deps_error)?
        .is_empty()
    {
        return Ok(Vec::new());
    }
    let resolver = node_resolver()?;
    let looked = resolver.lookup(&files, &target).map_err(map_deps_error)?;
    if looked.iter().all(|(_, hit)| hit.is_some()) {
        return Ok(looked.into_iter().filter_map(|(_, hit)| hit).collect());
    }
    std::thread::scope(|scope| {
        scope
            .spawn(|| resolver.resolve(&files, &target))
            .join()
            .map_err(|_| {
                OrchestratorError::Core("skill package fetch thread panicked".to_string())
            })?
            .map_err(map_deps_error)
    })
}

/// Refuse an agent whose skills bring more than the per-agent cap.
pub fn check_agent_total(total_bytes: u64) -> Result<(), OrchestratorError> {
    if total_bytes > MAX_AGENT_PACKAGE_BYTES {
        return Err(OrchestratorError::InvalidContract(format!(
            "skill dependencies: the agent's skills bring {} MiB of packages, over the {} MiB limit per agent; drop a skill or trim a lockfile",
            total_bytes / (1024 * 1024),
            MAX_AGENT_PACKAGE_BYTES / (1024 * 1024)
        )));
    }
    Ok(())
}

pub fn package_sets(resolved: &[Resolved]) -> Vec<SkillPackageSet> {
    resolved
        .iter()
        .map(|r| SkillPackageSet {
            ecosystem: r.ecosystem.as_str().to_string(),
            count: r.package_count,
            bytes: i64::try_from(r.bytes).unwrap_or(i64::MAX),
            cache_key: r.key.clone(),
            source: r.source.as_str().to_string(),
        })
        .collect()
}

/// Hard-link each resolved tree into the staged skill (a copy where links are not possible) and
/// write `.vam/deps.key`.
pub fn link_into_skill(skill_dir: &Path, resolved: &[Resolved]) -> Result<(), OrchestratorError> {
    if resolved.is_empty() {
        return Ok(());
    }
    let mut marker = String::new();
    for r in resolved {
        let dest = match r.ecosystem {
            Ecosystem::Python => skill_dir.join(PYTHON_TREE),
            Ecosystem::Js => skill_dir.join(JS_TREE),
        };
        link_tree(&r.tree, &dest)?;
        marker.push_str(&format!("{}:{}\n", r.ecosystem.as_str(), r.key));
    }
    let key_path = skill_dir.join(DEPS_KEY_FILE);
    if let Some(parent) = key_path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(key_path, marker)?;
    Ok(())
}

fn link_tree(src: &Path, dst: &Path) -> Result<(), OrchestratorError> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        let to = dst.join(entry.file_name());
        if ty.is_dir() {
            link_tree(&entry.path(), &to)?;
        } else if ty.is_file() && fs::hard_link(entry.path(), &to).is_err() {
            fs::copy(entry.path(), &to)?;
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// The record: what a skill package's lockfile resolved to, kept beside the package row.
// ---------------------------------------------------------------------------------------------

fn ensure_table(c: &rusqlite::Connection) -> Result<(), OrchestratorError> {
    c.execute_batch(
        "CREATE TABLE IF NOT EXISTS skill_package_deps (
            digest TEXT PRIMARY KEY,
            packages TEXT NOT NULL
        );",
    )?;
    Ok(())
}

impl SqliteWorkflowStore {
    /// Keep what a skill package's lockfile resolved to, keyed by the package digest.
    pub fn put_skill_package_deps(
        &self,
        digest: &str,
        sets: &[SkillPackageSet],
    ) -> Result<(), OrchestratorError> {
        if sets.is_empty() {
            return Ok(());
        }
        let json: Vec<serde_json::Value> = sets
            .iter()
            .map(|s| {
                serde_json::json!({
                    "ecosystem": s.ecosystem, "count": s.count, "bytes": s.bytes,
                    "cacheKey": s.cache_key, "source": s.source,
                })
            })
            .collect();
        let text =
            serde_json::to_string(&json).map_err(|e| OrchestratorError::Core(e.to_string()))?;
        let c = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        ensure_table(&c)?;
        c.execute(
            "INSERT INTO skill_package_deps (digest, packages) VALUES (?1, ?2)
             ON CONFLICT(digest) DO UPDATE SET packages = excluded.packages",
            params![digest, text],
        )?;
        Ok(())
    }

    /// Fills `packages` on the records from the stored resolution.
    pub fn attach_skill_package_deps(
        &self,
        records: &mut [SkillPackageRecord],
    ) -> Result<(), OrchestratorError> {
        let c = self
            .connection
            .lock()
            .map_err(|_| OrchestratorError::StorageUnavailable)?;
        ensure_table(&c)?;
        for r in records.iter_mut() {
            let text: Option<String> = c
                .query_row(
                    "SELECT packages FROM skill_package_deps WHERE digest = ?1",
                    params![r.digest],
                    |row| row.get(0),
                )
                .optional()?;
            let Some(text) = text else { continue };
            let Ok(values) = serde_json::from_str::<Vec<serde_json::Value>>(&text) else {
                continue;
            };
            r.packages = values
                .iter()
                .map(|v| SkillPackageSet {
                    ecosystem: v["ecosystem"].as_str().unwrap_or_default().to_string(),
                    count: v["count"].as_u64().unwrap_or(0) as u32,
                    bytes: v["bytes"].as_i64().unwrap_or(0),
                    cache_key: v["cacheKey"].as_str().unwrap_or_default().to_string(),
                    source: v["source"].as_str().unwrap_or_default().to_string(),
                })
                .collect();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::skill_deps::Source;

    #[test]
    fn agent_cap_is_512_mib() {
        assert!(check_agent_total(MAX_AGENT_PACKAGE_BYTES).is_ok());
        let err = check_agent_total(MAX_AGENT_PACKAGE_BYTES + 1).unwrap_err();
        assert!(err.to_string().contains("512 MiB"), "{err}");
    }

    #[test]
    fn link_tree_links_files_and_writes_the_marker() {
        let dir = tempfile::tempdir().unwrap();
        let tree = dir.path().join("cache/python");
        fs::create_dir_all(tree.join("pkg")).unwrap();
        fs::write(tree.join("pkg/a.py"), "x = 1").unwrap();
        let skill = dir.path().join("skill");
        fs::create_dir_all(&skill).unwrap();
        let resolved = Resolved {
            ecosystem: Ecosystem::Python,
            key: "k".repeat(64),
            source: Source::Mirror,
            dir: dir.path().join("cache"),
            tree,
            package_count: 1,
            file_count: 1,
            bytes: 5,
        };
        link_into_skill(&skill, std::slice::from_ref(&resolved)).unwrap();
        assert_eq!(
            fs::read_to_string(skill.join(".vam/python/pkg/a.py")).unwrap(),
            "x = 1"
        );
        let marker = fs::read_to_string(skill.join(DEPS_KEY_FILE)).unwrap();
        assert_eq!(marker, format!("python:{}\n", "k".repeat(64)));
        let sets = package_sets(&[resolved]);
        assert_eq!(sets[0].source, "mirror");
        assert_eq!(sets[0].count, 1);
    }

    #[test]
    fn a_skill_without_a_lockfile_resolves_to_nothing() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("SKILLS.md"), "x").unwrap();
        assert!(resolve_skill_dir(dir.path()).unwrap().is_empty());
        assert!(lookup_or_fetch_skill_dir(dir.path()).unwrap().is_empty());
    }
}
