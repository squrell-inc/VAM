//! The offline half of `vam image lock` for apt: read a Debian `Packages` index and work out the
//! closure of packages a recipe needs. Fetching the signed `InRelease`, checking the index's hash
//! against it and downloading the index are done by the caller (they need the network); what this
//! module does is pure, so it is tested against small fixtures.
//!
//! A snapshot holds exactly one version of each package in one suite, so a version constraint on
//! a dependency (`libc6 (>= 2.36)`) is satisfied by whatever the snapshot has; the closure only
//! has to choose between alternatives (`a | b`) and virtual packages (`Provides`).

use std::collections::{BTreeMap, BTreeSet};

use crate::image_lock::AptPackage;

/// One stanza of a `Packages` file, reduced to what resolution needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexEntry {
    pub name: String,
    pub version: String,
    pub arch: String,
    pub filename: String,
    pub sha256: String,
    pub size: u64,
    /// Each element is one dependency; each inner `Vec` the alternatives (`a | b`) of it.
    pub depends: Vec<Vec<String>>,
    pub provides: Vec<String>,
    /// `Essential: yes` or `Priority: required`: every VAM base image already holds these.
    pub essential: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AptError {
    #[error("Packages index: a stanza has no Package line")]
    NoName,
    #[error("Packages index: '{0}' has no {1}")]
    Missing(String, &'static str),
    #[error("apt package '{0}' is not in the snapshot's Debian main")]
    Unknown(String),
    #[error(
        "apt package '{package}' needs one of [{alternatives}], none of which is in the snapshot"
    )]
    Unsatisfied {
        package: String,
        alternatives: String,
    },
}

/// Parses the text of a `Packages` file (already decompressed).
pub fn parse_packages(text: &str) -> Result<Vec<IndexEntry>, AptError> {
    let mut out = Vec::new();
    for stanza in text.split("\n\n").filter(|s| !s.trim().is_empty()) {
        let mut fields: BTreeMap<&str, String> = BTreeMap::new();
        let mut last: Option<&str> = None;
        for line in stanza.lines() {
            if line.starts_with(' ') || line.starts_with('\t') {
                if let Some(k) = last {
                    if let Some(v) = fields.get_mut(k) {
                        v.push(' ');
                        v.push_str(line.trim());
                    }
                }
            } else if let Some((k, v)) = line.split_once(':') {
                fields.insert(k, v.trim().to_string());
                last = Some(k);
            }
        }
        let name = fields.get("Package").cloned().ok_or(AptError::NoName)?;
        let need = |k: &'static str| {
            fields
                .get(k)
                .cloned()
                .ok_or_else(|| AptError::Missing(name.clone(), k))
        };
        let size = need("Size")?
            .parse::<u64>()
            .map_err(|_| AptError::Missing(name.clone(), "numeric Size"))?;
        out.push(IndexEntry {
            version: need("Version")?,
            arch: need("Architecture")?,
            filename: need("Filename")?,
            sha256: need("SHA256")?,
            size,
            depends: relation(fields.get("Pre-Depends"))
                .into_iter()
                .chain(relation(fields.get("Depends")))
                .collect(),
            provides: fields
                .get("Provides")
                .map(|p| p.split(',').map(package_name).collect())
                .unwrap_or_default(),
            essential: fields.get("Essential").is_some_and(|v| v == "yes")
                || fields.get("Priority").is_some_and(|v| v == "required"),
            name,
        });
    }
    Ok(out)
}

/// `libc6 (>= 2.36), a | b:any` as a list of alternatives lists, names only.
fn relation(field: Option<&String>) -> Vec<Vec<String>> {
    field
        .map(|f| {
            f.split(',')
                .map(|dep| dep.split('|').map(package_name).collect::<Vec<_>>())
                .filter(|alts| alts.iter().all(|a| !a.is_empty()))
                .collect()
        })
        .unwrap_or_default()
}

/// Strips a version constraint, an architecture qualifier and spaces: `foo:any (>= 1)` is `foo`.
fn package_name(item: &str) -> String {
    let base = item.split('(').next().unwrap_or("").trim();
    base.split(':').next().unwrap_or("").trim().to_string()
}

/// The packages `roots` need, beyond `installed` (the names the base image already holds, from
/// its package list). Sorted by name, so the same inputs give the same lock.
pub fn closure(
    index: &[IndexEntry],
    roots: &[String],
    installed: &BTreeSet<String>,
) -> Result<Vec<AptPackage>, AptError> {
    let by_name: BTreeMap<&str, &IndexEntry> = index.iter().map(|e| (e.name.as_str(), e)).collect();
    // The first provider by name keeps the choice stable.
    let mut providers: BTreeMap<&str, &IndexEntry> = BTreeMap::new();
    for e in index {
        for virt in &e.provides {
            let slot = providers.entry(virt.as_str()).or_insert(e);
            if e.name < slot.name {
                *slot = e;
            }
        }
    }
    let find = |name: &str| by_name.get(name).or_else(|| providers.get(name)).copied();

    let mut chosen: BTreeMap<String, &IndexEntry> = BTreeMap::new();
    let mut queue: Vec<String> = roots.to_vec();
    while let Some(name) = queue.pop() {
        // A root the recipe names must be a real package, not a virtual one.
        let entry = if roots.contains(&name) {
            by_name.get(name.as_str()).copied()
        } else {
            find(&name)
        };
        let Some(entry) = entry else {
            return Err(AptError::Unknown(name));
        };
        if installed.contains(&entry.name) || entry.essential || chosen.contains_key(&entry.name) {
            continue;
        }
        chosen.insert(entry.name.clone(), entry);
        for alts in &entry.depends {
            let satisfied = alts.iter().any(|a| {
                installed.contains(a)
                    || find(a).is_some_and(|e| e.essential || installed.contains(&e.name))
            });
            if satisfied {
                continue;
            }
            match alts.iter().find(|a| find(a).is_some()) {
                Some(a) => queue.push(a.clone()),
                None => {
                    return Err(AptError::Unsatisfied {
                        package: entry.name.clone(),
                        alternatives: alts.join(", "),
                    })
                }
            }
        }
    }
    Ok(chosen
        .values()
        .map(|e| AptPackage {
            name: e.name.clone(),
            version: e.version.clone(),
            arch: e.arch.clone(),
            filename: e.filename.clone(),
            sha256: e.sha256.clone(),
            size: e.size,
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stanza(name: &str, depends: &str, provides: &str) -> String {
        let mut s = format!(
            "Package: {name}\nVersion: 1.0\nArchitecture: amd64\nFilename: pool/main/x/{name}.deb\nSize: 5\nSHA256: {}\n",
            "b".repeat(64)
        );
        if !depends.is_empty() {
            s.push_str(&format!("Depends: {depends}\n"));
        }
        if !provides.is_empty() {
            s.push_str(&format!("Provides: {provides}\n"));
        }
        s
    }

    fn index() -> Vec<IndexEntry> {
        let text = [
            stanza("jq", "libjq1 (= 1.0), libc6 (>= 2.36)", ""),
            stanza("libjq1", "libonig5, libc6", ""),
            stanza("libonig5", "libc6", ""),
            stanza("libc6", "", "") + "Priority: required\n",
            stanza("mawk", "", "awk"),
            stanza("gawk", "", "awk"),
            stanza("tool", "awk | mawk, jq", ""),
            stanza("broken", "ghost | phantom", ""),
        ]
        .join("\n");
        parse_packages(&text).expect("parse")
    }

    #[test]
    fn the_closure_is_the_roots_plus_what_they_need_minus_the_base() {
        let base: BTreeSet<String> = BTreeSet::new();
        let got = closure(&index(), &["jq".into()], &base).expect("closure");
        let names: Vec<&str> = got.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["jq", "libjq1", "libonig5"]);
    }

    #[test]
    fn a_virtual_dependency_takes_the_first_provider_by_name() {
        let got = closure(&index(), &["tool".into()], &BTreeSet::new()).expect("closure");
        let names: Vec<&str> = got.iter().map(|p| p.name.as_str()).collect();
        assert!(names.contains(&"gawk"), "{names:?}");
        assert!(!names.contains(&"mawk"), "{names:?}");
    }

    #[test]
    fn an_unknown_root_or_unsatisfiable_alternative_is_named() {
        let none = BTreeSet::new();
        let e = closure(&index(), &["nope".into()], &none).expect_err("unknown");
        assert_eq!(e, AptError::Unknown("nope".into()));
        let e = closure(&index(), &["broken".into()], &none).expect_err("unsatisfied");
        assert!(matches!(e, AptError::Unsatisfied { .. }), "{e:?}");
        let e = closure(&index(), &["awk".into()], &none).expect_err("virtual root");
        assert_eq!(e, AptError::Unknown("awk".into()));
    }

    #[test]
    fn a_stanza_without_a_hash_is_refused() {
        let e = parse_packages(
            "Package: x\nVersion: 1\nArchitecture: amd64\nFilename: pool/x.deb\nSize: 1\n",
        )
        .expect_err("no sha");
        assert_eq!(e, AptError::Missing("x".into(), "SHA256"));
    }
}
