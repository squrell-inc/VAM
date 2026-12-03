//! `Vamfile.lock`: the exact packages an image listing builds from, written by `vam image lock`
//! and never by hand. The builder installs only what the lock names and refuses any download
//! whose hash differs, so a tag means the same bytes on every node.
//!
//! This module is the format and the offline checks (the lock still matches its recipe, and
//! `packages.txt` is what the lock implies). Resolving packages and fetching their hashes is the
//! job of `vam image lock`.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::vamfile_lite::{Manager, Recipe};

pub const SCHEMA: &str = "vamfile-lock/1";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ImageLock {
    pub schema: String,
    /// [`recipe_hash`] of the recipe the lock was made for.
    pub recipe_hash: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub apt: Option<AptLock>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pip: Vec<PipLock>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub npm: Vec<NpmLock>,
}

/// Debian `main` of one suite, read from one `snapshot.debian.org` timestamp whose `InRelease`
/// signature was verified when the lock was made.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AptLock {
    pub suite: String,
    /// `20261101T000000Z`.
    pub snapshot: String,
    /// SHA-256 of the signed `InRelease` file the package hashes came from.
    pub in_release_sha256: String,
    /// The whole closure, sorted by name: the recipe's packages and everything they depend on.
    pub packages: Vec<AptPackage>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AptPackage {
    pub name: String,
    pub version: String,
    pub arch: String,
    /// Path of the `.deb` under the snapshot archive root, as the `Packages` index gives it.
    pub filename: String,
    pub sha256: String,
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PipLock {
    pub name: String,
    pub version: String,
    /// `sha256:<hex>` of each acceptable file.
    pub hashes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NpmLock {
    pub name: String,
    pub version: String,
    /// `sha512-<base64>`, as in an npm lockfile.
    pub integrity: String,
}

/// Hash of what the lock depends on: the base image, the runtimes and the package lines. The
/// other directives (`ENV`, `COPY`, `TEST`...) do not change what gets downloaded.
pub fn recipe_hash(recipe: &Recipe) -> String {
    let mut lines = vec![format!("from {}", recipe.from)];
    let mut runtimes: Vec<String> = recipe
        .runtimes
        .iter()
        .map(|r| format!("runtime {}@{}", r.name, r.major))
        .collect();
    runtimes.sort();
    lines.extend(runtimes);
    let mut packages: Vec<String> = recipe
        .packages
        .iter()
        .map(|p| {
            format!(
                "package {} {}={}",
                p.manager.as_str(),
                p.name,
                p.version.as_deref().unwrap_or("")
            )
        })
        .collect();
    packages.sort();
    lines.extend(packages);
    let mut h = Sha256::new();
    h.update(lines.join("\n").as_bytes());
    format!("sha256:{}", hex(&h.finalize()))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

impl ImageLock {
    pub fn parse(text: &str) -> Result<ImageLock, String> {
        let lock: ImageLock =
            serde_json::from_str(text).map_err(|e| format!("Vamfile.lock: {e}"))?;
        if lock.schema != SCHEMA {
            return Err(format!(
                "Vamfile.lock schema '{}' is not {SCHEMA}",
                lock.schema
            ));
        }
        Ok(lock)
    }

    /// Canonical text of the lock (stable key order, trailing newline) so a re-lock of the same
    /// inputs is byte-identical.
    pub fn to_text(&self) -> String {
        let mut s = serde_json::to_string_pretty(self).unwrap_or_default();
        s.push('\n');
        s
    }

    /// The expected resolved package list, the content of `packages.txt`: one
    /// `<name> <version>` line per package, apt first (bare name), then `pip:` and `npm:`.
    pub fn packages_txt(&self) -> String {
        let mut out = String::new();
        if let Some(apt) = &self.apt {
            for p in &apt.packages {
                let _ = writeln!(out, "{} {}", p.name, p.version);
            }
        }
        for p in &self.pip {
            let _ = writeln!(out, "pip:{} {}", p.name, p.version);
        }
        for p in &self.npm {
            let _ = writeln!(out, "npm:{} {}", p.name, p.version);
        }
        out
    }

    /// Every way the lock disagrees with its recipe, or with `packages.txt` when given.
    pub fn check(&self, recipe: &Recipe, packages_txt: Option<&str>) -> Vec<String> {
        let mut errors = Vec::new();
        if self.recipe_hash != recipe_hash(recipe) {
            errors.push(
                "Vamfile.lock is out of date: the Vamfile's FROM, RUNTIME or PACKAGES changed since `vam image lock` ran"
                    .into(),
            );
        }
        self.check_covers(recipe, &mut errors);
        self.check_hashes(&mut errors);
        if let Some(text) = packages_txt {
            if text != self.packages_txt() {
                errors.push(
                    "packages.txt differs from the package list the lock resolves: re-run `vam image lock`"
                        .into(),
                );
            }
        }
        errors
    }

    fn check_covers(&self, recipe: &Recipe, errors: &mut Vec<String>) {
        let apt: BTreeSet<&str> = self
            .apt
            .iter()
            .flat_map(|a| a.packages.iter().map(|p| p.name.as_str()))
            .collect();
        let pip: BTreeSet<&str> = self.pip.iter().map(|p| p.name.as_str()).collect();
        let npm: BTreeSet<&str> = self.npm.iter().map(|p| p.name.as_str()).collect();
        for p in &recipe.packages {
            let (set, locked) = match p.manager {
                Manager::Apt => (&apt, "apt"),
                Manager::Pip => (&pip, "pip"),
                Manager::Npm => (&npm, "npm"),
            };
            if !set.contains(p.name.as_str()) {
                errors.push(format!(
                    "Vamfile.lock has no {locked} entry for '{}'",
                    p.name
                ));
            }
        }
        for p in &self.pip {
            let wanted = recipe
                .packages
                .iter()
                .find(|r| r.manager == Manager::Pip && r.name == p.name);
            if let Some(v) = wanted.and_then(|r| r.version.as_deref()) {
                if v != p.version {
                    errors.push(format!(
                        "Vamfile.lock pins pip '{}' at {} but the Vamfile says {v}",
                        p.name, p.version
                    ));
                }
            }
        }
    }

    fn check_hashes(&self, errors: &mut Vec<String>) {
        let sha = |s: &str| s.len() == 64 && s.chars().all(|c| c.is_ascii_hexdigit());
        if let Some(apt) = &self.apt {
            if !sha(&apt.in_release_sha256) {
                errors.push("Vamfile.lock apt inReleaseSha256 is not a SHA-256".into());
            }
            for p in &apt.packages {
                let f = &p.filename;
                let plain = f.starts_with("pool/main/")
                    && f.ends_with(".deb")
                    && !f.contains("..")
                    && f.chars()
                        .all(|c| c.is_ascii_alphanumeric() || "/._+-~:".contains(c));
                if !plain {
                    errors.push(format!(
                        "Vamfile.lock apt '{}' has a filename outside pool/main/",
                        p.name
                    ));
                }
                if !sha(&p.sha256) {
                    errors.push(format!("Vamfile.lock apt '{}' has no valid sha256", p.name));
                }
            }
        }
        for p in &self.pip {
            let ok = !p.hashes.is_empty()
                && p.hashes
                    .iter()
                    .all(|h| h.strip_prefix("sha256:").is_some_and(sha));
            if !ok {
                errors.push(format!(
                    "Vamfile.lock pip '{}' needs at least one sha256:<hex> hash",
                    p.name
                ));
            }
        }
        for p in &self.npm {
            if !p.integrity.starts_with("sha512-") {
                errors.push(format!(
                    "Vamfile.lock npm '{}' needs an sha512- integrity",
                    p.name
                ));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vamfile_lite;

    const RECIPE: &str = "# syntax=vamfile-lite/1\nFROM vam/base:2\nPACKAGES apt jq\nPACKAGES pip requests==2.32.3\nVM min-memory=1024\nTEST jq --version\n";

    fn sha() -> String {
        "a".repeat(64)
    }

    fn lock_for(recipe: &Recipe) -> ImageLock {
        ImageLock {
            schema: SCHEMA.into(),
            recipe_hash: recipe_hash(recipe),
            apt: Some(AptLock {
                suite: "trixie".into(),
                snapshot: "20261101T000000Z".into(),
                in_release_sha256: sha(),
                packages: vec![
                    AptPackage {
                        name: "jq".into(),
                        version: "1.7.1-6".into(),
                        arch: "amd64".into(),
                        filename: "pool/main/j/jq/jq.deb".into(),
                        sha256: sha(),
                        size: 10,
                    },
                    AptPackage {
                        name: "libjq1".into(),
                        version: "1.7.1-6".into(),
                        arch: "amd64".into(),
                        filename: "pool/main/j/jq/jq.deb".into(),
                        sha256: sha(),
                        size: 20,
                    },
                ],
            }),
            pip: vec![PipLock {
                name: "requests".into(),
                version: "2.32.3".into(),
                hashes: vec![format!("sha256:{}", sha())],
            }],
            npm: vec![],
        }
    }

    #[test]
    fn a_matching_lock_passes_and_round_trips() {
        let r = vamfile_lite::parse(RECIPE).expect("recipe");
        let lock = lock_for(&r);
        let txt = lock.packages_txt();
        assert_eq!(txt, "jq 1.7.1-6\nlibjq1 1.7.1-6\npip:requests 2.32.3\n");
        assert!(lock.check(&r, Some(&txt)).is_empty());
        assert_eq!(ImageLock::parse(&lock.to_text()).expect("parse"), lock);
    }

    #[test]
    fn a_changed_recipe_makes_the_lock_stale() {
        let r = vamfile_lite::parse(RECIPE).expect("recipe");
        let lock = lock_for(&r);
        let other =
            vamfile_lite::parse(&RECIPE.replace("apt jq", "apt jq poppler-utils")).expect("recipe");
        let e = lock.check(&other, None);
        assert!(e.iter().any(|m| m.contains("out of date")), "{e:?}");
        assert!(e.iter().any(|m| m.contains("'poppler-utils'")), "{e:?}");
    }

    #[test]
    fn a_drifted_packages_txt_and_a_bad_hash_are_named() {
        let r = vamfile_lite::parse(RECIPE).expect("recipe");
        let mut lock = lock_for(&r);
        lock.pip[0].hashes = vec!["md5:abc".into()];
        let e = lock.check(&r, Some("jq 1.7.1-5\n"));
        assert!(
            e.iter().any(|m| m.contains("packages.txt differs")),
            "{e:?}"
        );
        assert!(e.iter().any(|m| m.contains("pip 'requests'")), "{e:?}");
    }

    #[test]
    fn an_apt_filename_that_leaves_the_pool_is_refused() {
        let r = vamfile_lite::parse(RECIPE).expect("recipe");
        let mut lock = lock_for(&r);
        if let Some(apt) = lock.apt.as_mut() {
            apt.packages[0].filename = "pool/main/../../evil.deb".into();
            apt.packages[1].filename = "https://evil.example/x.deb".into();
        }
        let e = lock.check(&r, None);
        assert_eq!(
            e.iter()
                .filter(|m| m.contains("outside pool/main/"))
                .count(),
            2,
            "{e:?}"
        );
    }

    #[test]
    fn an_unknown_schema_or_field_is_refused() {
        assert!(ImageLock::parse("{}").is_err());
        let bad = r#"{"schema":"vamfile-lock/2","recipeHash":"x"}"#;
        assert!(ImageLock::parse(bad).is_err());
        let extra = r#"{"schema":"vamfile-lock/1","recipeHash":"x","surprise":1}"#;
        assert!(ImageLock::parse(extra).is_err());
    }
}
