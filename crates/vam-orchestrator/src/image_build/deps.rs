//! pip and npm packages of an image. They are not installed in the builder VM: the host unpacks
//! them with the same hash-checked, script-free fetcher skill packages use, from lockfiles
//! derived from `Vamfile.lock`, and the unpacked trees are written into the image. No install
//! script ever runs.

use vam_spec::image_lock::{ImageLock, NpmLock};

use super::build::ExtraTree;
use crate::skill_deps::{DepsError, Ecosystem, Resolver, SkillFiles, Target};

/// Where the trees go in the image. The builder sets `PYTHONPATH` and `NODE_PATH` to them.
pub const PYTHON_DIR: &str = "opt/vam/site-packages";
pub const NODE_DIR: &str = "opt/vam/node_modules";

/// The `requirements.txt` the lock's pip entries make: every line pinned and hashed.
pub fn requirements_txt(lock: &ImageLock) -> String {
    let mut out = String::new();
    for p in &lock.pip {
        out.push_str(&format!("{}=={}", p.name, p.version));
        for h in &p.hashes {
            out.push_str(&format!(" --hash={h}"));
        }
        out.push('\n');
    }
    out
}

/// `package.json` and a version 3 `package-lock.json` for the lock's npm entries.
pub fn npm_files(lock: &ImageLock) -> (String, String) {
    let deps: serde_json::Map<String, serde_json::Value> = lock
        .npm
        .iter()
        .map(|p| (p.name.clone(), serde_json::Value::String(p.version.clone())))
        .collect();
    let package_json = serde_json::json!({
        "name": "vam-image",
        "version": "0.0.0",
        "private": true,
        "dependencies": deps,
    });
    let mut packages = serde_json::Map::new();
    packages.insert(
        String::new(),
        serde_json::json!({"name": "vam-image", "version": "0.0.0", "dependencies": deps}),
    );
    for p in &lock.npm {
        packages.insert(
            format!("node_modules/{}", p.name),
            serde_json::json!({
                "version": p.version,
                "resolved": registry_url(p),
                "integrity": p.integrity,
            }),
        );
    }
    let package_lock = serde_json::json!({
        "name": "vam-image",
        "version": "0.0.0",
        "lockfileVersion": 3,
        "requires": true,
        "packages": packages,
    });
    (package_json.to_string(), package_lock.to_string())
}

/// `https://registry.npmjs.org/@s/p/-/p-1.0.0.tgz`: the registry's tarball URL shape. The
/// fetcher reads it only to check the shape; the mirror is the operator's.
fn registry_url(p: &NpmLock) -> String {
    let base = p.name.rsplit('/').next().unwrap_or(&p.name);
    format!(
        "https://registry.npmjs.org/{}/-/{base}-{}.tgz",
        p.name, p.version
    )
}

/// The lockfiles of `lock` as the fetcher reads them.
pub fn skill_files(lock: &ImageLock) -> SkillFiles {
    let req = requirements_txt(lock);
    let (pkg, pkg_lock) = npm_files(lock);
    let mut entries: Vec<(&str, &[u8])> = Vec::new();
    if !lock.pip.is_empty() {
        entries.push(("requirements.txt", req.as_bytes()));
    }
    if !lock.npm.is_empty() {
        entries.push(("package.json", pkg.as_bytes()));
        entries.push(("package-lock.json", pkg_lock.as_bytes()));
    }
    SkillFiles::from_entries(&entries, false)
}

/// Fetches and unpacks the pip and npm packages and returns the trees to write into the image.
/// `target` is the base image's python and glibc, so only compatible wheels are chosen.
pub fn resolve(
    resolver: &Resolver,
    lock: &ImageLock,
    target: &Target,
) -> Result<Vec<ExtraTree>, DepsError> {
    if lock.pip.is_empty() && lock.npm.is_empty() {
        return Ok(Vec::new());
    }
    let resolved = resolver.resolve(&skill_files(lock), target)?;
    Ok(resolved
        .into_iter()
        .map(|r| ExtraTree {
            host_dir: r.tree,
            guest_prefix: match r.ecosystem {
                Ecosystem::Python => PYTHON_DIR,
                Ecosystem::Js => NODE_DIR,
            }
            .to_string(),
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use vam_spec::image_lock::{PipLock, SCHEMA};

    fn lock() -> ImageLock {
        ImageLock {
            schema: SCHEMA.into(),
            recipe_hash: "x".into(),
            apt: None,
            pip: vec![PipLock {
                name: "requests".into(),
                version: "2.32.3".into(),
                hashes: vec![format!("sha256:{}", "a".repeat(64))],
            }],
            npm: vec![NpmLock {
                name: "@scope/left-pad".into(),
                version: "1.3.0".into(),
                integrity: format!("sha512-{}", "A".repeat(86) + "=="),
            }],
        }
    }

    #[test]
    fn the_lock_makes_lockfiles_the_fetcher_accepts() {
        let files = skill_files(&lock());
        let planned = crate::skill_deps::plan(&files, &Target::new(13, 41)).expect("plan");
        let ecos: Vec<_> = planned.iter().map(|p| p.ecosystem).collect();
        assert_eq!(ecos.len(), 2, "{planned:?}");
        assert!(ecos.contains(&Ecosystem::Python) && ecos.contains(&Ecosystem::Js));
        assert!(planned.iter().all(|p| p.package_count == 1));
    }

    #[test]
    fn requirements_are_pinned_and_hashed_and_npm_urls_follow_the_registry_shape() {
        let l = lock();
        assert_eq!(
            requirements_txt(&l),
            format!("requests==2.32.3 --hash=sha256:{}\n", "a".repeat(64))
        );
        assert_eq!(
            registry_url(&l.npm[0]),
            "https://registry.npmjs.org/@scope/left-pad/-/left-pad-1.3.0.tgz"
        );
    }

    #[test]
    fn a_lock_with_no_pip_or_npm_plans_nothing() {
        let mut l = lock();
        l.pip.clear();
        l.npm.clear();
        let planned =
            crate::skill_deps::plan(&skill_files(&l), &Target::new(13, 41)).expect("plan");
        assert!(planned.is_empty());
    }
}
