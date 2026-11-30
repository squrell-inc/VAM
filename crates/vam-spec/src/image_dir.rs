//! The files of one image listing (`images/<name>/`): `image.json`, `Vamfile`, `Vamfile.lock`,
//! `packages.txt` and the `COPY` sources. [`check_dir`] is what `vam image check`, the node's
//! import and marketplace CI all run, so they agree on what a listing is.
//!
//! It checks shape and agreement, not the lock's contents: the lock format and its hashes are
//! checked by the code that resolves them (`vam image lock`, the builder).

use std::path::Path;

use serde::Deserialize;

use crate::vamfile_lite::{self, ImageName, Recipe};

/// Total size of the `COPY` sources, the marketplace's per-artifact export cap.
pub const COPY_TOTAL_MAX_BYTES: u64 = 16 * 1024 * 1024;

/// A listing that passed [`check_dir`].
#[derive(Debug, Clone, PartialEq)]
pub struct CheckedImage {
    /// `urn:vam:image:<domain>/<namespace>/<name>`.
    pub urn: String,
    /// `<namespace>/<name>`, the part of the URN after the domain.
    pub name: String,
    /// `major.minor.patch`.
    pub version: String,
    pub description: String,
    pub recipe: Recipe,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ImageJson {
    urn: String,
    version: String,
    #[serde(default)]
    description: String,
    from: Option<String>,
    #[serde(default)]
    runtimes: Vec<String>,
    vm: Option<VmJson>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct VmJson {
    min_vcpu: Option<u32>,
    min_memory: Option<u32>,
}

/// Checks one image directory. Every problem is returned.
pub fn check_dir(dir: &Path) -> Result<CheckedImage, Vec<String>> {
    let mut errors = Vec::new();

    let image_json = read(dir, "image.json", &mut errors);
    let vamfile = read(dir, "Vamfile", &mut errors);
    if !dir.join("Vamfile.lock").is_file() {
        errors.push("Vamfile.lock is missing: run `vam image lock` to generate it (hashes are never hand-typed)".into());
    }
    if !dir.join("packages.txt").is_file() {
        errors.push("packages.txt is missing: it holds the expected resolved package list".into());
    }

    let recipe = vamfile.and_then(|text| match vamfile_lite::parse(&text) {
        Ok(r) => Some(r),
        Err(list) => {
            errors.extend(list.into_iter().map(|e| e.to_string()));
            None
        }
    });

    let meta = image_json.and_then(|text| match serde_json::from_str::<ImageJson>(&text) {
        Ok(m) => Some(m),
        Err(e) => {
            errors.push(format!("image.json: {e}"));
            None
        }
    });

    if let Some(m) = &meta {
        check_meta(m, recipe.as_ref(), &mut errors);
    }
    if let Some(r) = &recipe {
        check_copies(dir, r, &mut errors);
    }

    match (errors.is_empty(), meta, recipe) {
        (true, Some(m), Some(recipe)) => Ok(CheckedImage {
            name: name_of(&m.urn).unwrap_or_default().to_string(),
            urn: m.urn,
            version: m.version,
            description: m.description,
            recipe,
        }),
        _ => Err(errors),
    }
}

fn read(dir: &Path, file: &str, errors: &mut Vec<String>) -> Option<String> {
    match std::fs::read_to_string(dir.join(file)) {
        Ok(t) => Some(t),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            errors.push(format!("{file} is missing"));
            None
        }
        Err(e) => {
            errors.push(format!("{file}: {e}"));
            None
        }
    }
}

fn check_meta(m: &ImageJson, recipe: Option<&Recipe>, errors: &mut Vec<String>) {
    let slug = |s: &str| {
        !s.is_empty()
            && s.chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
    };
    match name_of(&m.urn).and_then(|n| n.split_once('/')) {
        Some((ns, leaf)) if slug(ns) && slug(leaf) => {}
        _ => errors.push(format!(
            "image.json urn '{}' must look like urn:vam:image:<domain>/<namespace>/<name>",
            m.urn
        )),
    }
    let parts: Vec<&str> = m.version.split('.').collect();
    if parts.len() != 3 || parts.iter().any(|p| p.parse::<u32>().is_err()) {
        errors.push(format!(
            "image.json version '{}' must be major.minor.patch",
            m.version
        ));
    }
    if m.description.trim().is_empty() {
        errors.push("image.json needs a description".into());
    }
    let Some(r) = recipe else { return };
    if let Some(from) = &m.from {
        if *from != r.from.to_string() {
            errors.push(format!(
                "image.json from '{from}' differs from the Vamfile's FROM {}",
                r.from
            ));
        }
    }
    let mut declared: Vec<String> = r
        .runtimes
        .iter()
        .map(|x| format!("{}@{}", x.name, x.major))
        .collect();
    let mut listed = m.runtimes.clone();
    declared.sort();
    listed.sort();
    if declared != listed {
        errors.push(format!(
            "image.json runtimes {listed:?} differ from the Vamfile's RUNTIME lines {declared:?}"
        ));
    }
    if let Some(vm) = &m.vm {
        if vm.min_vcpu != r.vm.min_vcpu || vm.min_memory != r.vm.min_memory_mib {
            errors.push(
                "image.json vm differs from the Vamfile's VM line (the Vamfile is the source)"
                    .into(),
            );
        }
    }
}

fn check_copies(dir: &Path, r: &Recipe, errors: &mut Vec<String>) {
    let root = match dir.canonicalize() {
        Ok(p) => p,
        Err(e) => {
            errors.push(format!("{}: {e}", dir.display()));
            return;
        }
    };
    let mut total = 0u64;
    for c in &r.copies {
        let path = dir.join(&c.src);
        let meta = match std::fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(_) => {
                errors.push(format!(
                    "COPY source '{}' does not exist in the recipe directory",
                    c.src
                ));
                continue;
            }
        };
        let inside = path
            .canonicalize()
            .map(|p| p.starts_with(&root))
            .unwrap_or(false);
        if !meta.is_file() || !inside {
            errors.push(format!(
                "COPY source '{}' must be a regular file inside the recipe directory",
                c.src
            ));
            continue;
        }
        total += meta.len();
    }
    if total > COPY_TOTAL_MAX_BYTES {
        errors.push(format!(
            "COPY sources total {total} bytes; the limit is {COPY_TOTAL_MAX_BYTES}"
        ));
    }
}

/// `<namespace>/<name>` of an image URN: what follows the domain.
pub fn name_of(urn: &str) -> Option<&str> {
    let rest = urn.strip_prefix("urn:vam:image:")?;
    let (domain, name) = rest.split_once('/')?;
    (!domain.is_empty() && !name.is_empty()).then_some(name)
}

/// The `ImageName` a listing's recipe builds from, for a caller that needs it without the rest.
pub fn from_of(checked: &CheckedImage) -> &ImageName {
    &checked.recipe.from
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(dir: &Path, name: &str, body: &str) {
        let p = dir.join(name);
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent).expect("mkdir");
        }
        std::fs::write(p, body).expect("write");
    }

    fn good(dir: &Path) {
        write(dir, "Vamfile", "# syntax=vamfile-lite/1\nFROM vam/base:2\nPACKAGES apt jq\nVM min-memory=1024\nTEST jq --version\n");
        write(dir, "Vamfile.lock", "{}");
        write(dir, "packages.txt", "jq 1.7.1\n");
        write(
            dir,
            "image.json",
            r#"{"urn":"urn:vam:image:acme.example/acme/jq-box","version":"1.0.0","description":"jq","from":"vam/base:2","runtimes":[],"vm":{"minMemory":1024}}"#,
        );
    }

    #[test]
    fn a_complete_listing_passes() {
        let d = tempfile::tempdir().expect("tmp");
        good(d.path());
        let c = check_dir(d.path()).expect("passes");
        assert_eq!(c.name, "acme/jq-box");
        assert_eq!(from_of(&c).to_string(), "vam/base:2");
    }

    #[test]
    fn a_missing_lock_is_named() {
        let d = tempfile::tempdir().expect("tmp");
        good(d.path());
        std::fs::remove_file(d.path().join("Vamfile.lock")).expect("rm");
        let e = check_dir(d.path()).expect_err("refused");
        assert!(
            e.iter().any(|m| m.contains("Vamfile.lock is missing")),
            "{e:?}"
        );
    }

    #[test]
    fn a_run_step_is_refused_with_the_directive_named() {
        let d = tempfile::tempdir().expect("tmp");
        good(d.path());
        write(
            d.path(),
            "Vamfile",
            "# syntax=vamfile-lite/1\nFROM vam/base:2\nRUN apt-get install jq\nTEST true\n",
        );
        let e = check_dir(d.path()).expect_err("refused");
        assert!(
            e.iter().any(|m| m.contains("`RUN` is not allowed")),
            "{e:?}"
        );
    }

    #[test]
    fn image_json_must_agree_with_the_vamfile() {
        let d = tempfile::tempdir().expect("tmp");
        good(d.path());
        write(
            d.path(),
            "image.json",
            r#"{"urn":"urn:vam:image:acme.example/acme/jq-box","version":"1.0.0","description":"jq","from":"vam/node:1","runtimes":["java@21"],"vm":{"minMemory":512}}"#,
        );
        let e = check_dir(d.path()).expect_err("refused");
        assert_eq!(e.len(), 3, "{e:?}");
    }

    #[test]
    fn copy_sources_must_exist_and_stay_inside() {
        let d = tempfile::tempdir().expect("tmp");
        good(d.path());
        write(d.path(), "Vamfile", "# syntax=vamfile-lite/1\nFROM vam/base:2\nCOPY files/a.pem /opt/a.pem\nCOPY files/missing /opt/m\nVM min-memory=1024\nTEST true\n");
        write(d.path(), "files/a.pem", "x");
        let e = check_dir(d.path()).expect_err("refused");
        assert!(
            e.iter()
                .any(|m| m.contains("'files/missing' does not exist")),
            "{e:?}"
        );
        assert_eq!(e.len(), 1, "{e:?}");
    }

    #[test]
    fn a_name_and_version_are_checked() {
        let d = tempfile::tempdir().expect("tmp");
        good(d.path());
        write(
            d.path(),
            "image.json",
            r#"{"urn":"urn:vam:image:acme.example/JqBox","version":"1","description":""}"#,
        );
        let e = check_dir(d.path()).expect_err("refused");
        assert!(e.iter().any(|m| m.contains("urn:vam:image:<domain>")));
        assert!(e.iter().any(|m| m.contains("major.minor.patch")));
        assert!(e.iter().any(|m| m.contains("needs a description")));
    }
}
