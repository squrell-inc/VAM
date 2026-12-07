//! The bench stays out of every shipped crate and uses no vamd crate (MBM-R6). Offline: reads
//! `Cargo.lock` and the two manifests only (`cargo metadata` would fetch platform-only crates).

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

const BENCH: &str = "vam-memory-bench";

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

struct Lock {
    /// package name -> dependency names (normal, build and dev; versions dropped).
    deps: BTreeMap<String, BTreeSet<String>>,
    /// packages without a registry or git source: the workspace crates (and path-only ones).
    local: BTreeSet<String>,
}

fn lock() -> Lock {
    let text = std::fs::read_to_string(root().join("Cargo.lock")).expect("Cargo.lock");
    let (mut deps, mut local) = (BTreeMap::new(), BTreeSet::new());
    for block in text.split("[[package]]").skip(1) {
        let mut name = String::new();
        let (mut has_source, mut in_deps) = (false, false);
        let mut d = BTreeSet::new();
        for line in block.lines() {
            let line = line.trim();
            if let Some(v) = line.strip_prefix("name = ") {
                name = v.trim_matches('"').to_string();
            } else if line.starts_with("source = ") {
                has_source = true;
            } else if line.starts_with("dependencies = [") {
                in_deps = true;
            } else if in_deps && line.starts_with(']') {
                in_deps = false;
            } else if in_deps {
                let dep = line.trim_matches(|c| c == '"' || c == ',');
                d.insert(dep.split(' ').next().unwrap().to_string());
            }
        }
        if !has_source {
            local.insert(name.clone());
        }
        deps.insert(name, d);
    }
    Lock { deps, local }
}

fn reachable(l: &Lock, from: &str) -> BTreeSet<String> {
    let mut seen = BTreeSet::new();
    let mut todo = vec![from.to_string()];
    while let Some(n) = todo.pop() {
        for d in l.deps.get(&n).into_iter().flatten() {
            if seen.insert(d.clone()) {
                todo.push(d.clone());
            }
        }
    }
    seen
}

#[test]
fn no_workspace_crate_depends_on_the_bench() {
    let l = lock();
    assert!(l.deps.contains_key(BENCH), "the bench is in Cargo.lock");
    for m in l.local.iter().filter(|m| m.as_str() != BENCH) {
        assert!(!reachable(&l, m).contains(BENCH), "{m} depends on {BENCH}");
    }
    let manifest = std::fs::read_to_string(root().join("bench/memory/Cargo.toml")).unwrap();
    assert!(
        manifest.lines().any(|x| x.trim() == "publish = false"),
        "the bench is publish = false"
    );
    let members = std::fs::read_to_string(root().join("Cargo.toml")).unwrap();
    assert!(
        members.contains("\"bench/memory\""),
        "the bench is a workspace member"
    );
}

#[test]
fn the_bench_uses_no_vamd_crate() {
    let l = lock();
    let all = reachable(&l, BENCH);
    for banned in ["vam-orchestrator", "vam-runtime"] {
        assert!(!all.contains(banned), "{BENCH} depends on {banned}");
    }
    assert!(
        l.deps[BENCH].contains("vam-memory"),
        "the bench reads the broker through the library"
    );
    let manifest = std::fs::read_to_string(root().join("bench/memory/Cargo.toml")).unwrap();
    assert!(
        manifest.contains("features = [\"bench\"]"),
        "the bench turns the bench feature on"
    );
    let broker = std::fs::read_to_string(root().join("brokers/vam-memory/Cargo.toml")).unwrap();
    assert!(
        broker.lines().any(|x| x.trim() == "bench = []"),
        "vam-memory declares an empty bench feature"
    );
}
