//! `fetch` (MBM-R7): download each pinned dataset into the cache, check its SHA-256, and delete the
//! file on a mismatch. Every other command reads only the cache.

use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

/// One `[section]` of `datasets.toml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dataset {
    pub name: String,
    pub url: String,
    pub sha256: String,
}

impl Dataset {
    /// The cache file name: the last path segment of the URL.
    pub fn file_name(&self) -> String {
        self.url
            .rsplit('/')
            .next()
            .unwrap_or(&self.name)
            .to_string()
    }
}

/// Reads the `[name]` / `url = "..."` / `sha256 = "..."` subset of TOML the pin file uses.
pub fn parse_datasets(text: &str) -> Result<Vec<Dataset>, String> {
    let mut out: Vec<Dataset> = Vec::new();
    for (n, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            out.push(Dataset {
                name: name.trim().to_string(),
                url: String::new(),
                sha256: String::new(),
            });
        } else if let Some((k, v)) = line.split_once('=') {
            let v = v.trim().trim_matches('"').to_string();
            let cur = out
                .last_mut()
                .ok_or_else(|| format!("datasets.toml line {}: key before a section", n + 1))?;
            match k.trim() {
                "url" => cur.url = v,
                "sha256" => cur.sha256 = v,
                _ => {}
            }
        } else {
            return Err(format!("datasets.toml line {}: not understood", n + 1));
        }
    }
    Ok(out)
}

/// Where the cache lives: `$VAM_BENCH_DATA`, else `target/bench-data`.
pub fn cache_dir() -> PathBuf {
    std::env::var_os("VAM_BENCH_DATA")
        .map_or_else(|| PathBuf::from("target/bench-data"), PathBuf::from)
}

fn is_pinned(sha: &str) -> bool {
    sha.len() == 64 && sha.bytes().all(|b| b.is_ascii_hexdigit()) && sha.bytes().any(|b| b != b'0')
}

pub fn hex_sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Reads a `file://` URL directly; any other URL goes to `remote`.
pub fn get(url: &str, remote: &dyn Fn(&str) -> Result<Vec<u8>, String>) -> Result<Vec<u8>, String> {
    match url.strip_prefix("file://") {
        Some(path) => std::fs::read(path).map_err(|e| format!("read {path}: {e}")),
        None => remote(url),
    }
}

/// Fetches one dataset into `cache`, returning the cached path. Refuses an unpinned dataset (missing
/// or all-zero hash) before any download; on a hash mismatch nothing is kept.
pub fn fetch_one(
    d: &Dataset,
    cache: &Path,
    remote: &dyn Fn(&str) -> Result<Vec<u8>, String>,
) -> Result<PathBuf, String> {
    if !is_pinned(&d.sha256) {
        return Err(format!(
            "dataset `{}` has no pinned SHA-256 in datasets.toml (missing or all zeros). Download it once \
             yourself, run `sha256sum` on the file, pin that value for `{}`, and fetch again.",
            d.name, d.name
        ));
    }
    if d.url.is_empty() {
        return Err(format!("dataset `{}` has no url in datasets.toml", d.name));
    }
    let bytes = get(&d.url, remote)?;
    let got = hex_sha256(&bytes);
    let path = cache.join(d.file_name());
    if !got.eq_ignore_ascii_case(&d.sha256) {
        let _ = std::fs::remove_file(&path);
        return Err(format!(
            "dataset `{}`: SHA-256 mismatch (pinned {}, got {got}); nothing kept",
            d.name, d.sha256
        ));
    }
    std::fs::create_dir_all(cache).map_err(|e| format!("create {}: {e}", cache.display()))?;
    let tmp = path.with_extension("part");
    std::fs::write(&tmp, &bytes).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, &path).map_err(|e| format!("rename {}: {e}", path.display()))?;
    Ok(path)
}

/// `https://` through reqwest with the bundled rustls roots (`vam_security::tls_roots`, OQ6).
pub fn https_get(url: &str) -> Result<Vec<u8>, String> {
    use vam_security::tls_roots::BundledRoots;
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    rt.block_on(async {
        let client = reqwest::Client::builder()
            .bundled_roots()
            .build()
            .map_err(|e| e.to_string())?;
        let resp = client
            .get(url)
            .send()
            .await
            .map_err(|e| format!("GET {url}: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("GET {url}: HTTP {}", resp.status()));
        }
        resp.bytes()
            .await
            .map(|b| b.to_vec())
            .map_err(|e| format!("GET {url}: {e}"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn no_network(_: &str) -> Result<Vec<u8>, String> {
        panic!("a test reached the network")
    }

    fn fixture() -> (PathBuf, String) {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fetch");
        let sha = std::fs::read_to_string(dir.join("small.txt.sha256"))
            .unwrap()
            .trim()
            .to_string();
        (dir.join("small.txt"), sha)
    }

    fn ds(url: String, sha256: String) -> Dataset {
        Dataset {
            name: "small".into(),
            url,
            sha256,
        }
    }

    #[test]
    fn a_matching_hash_is_kept() {
        let (file, sha) = fixture();
        let cache = tempfile::tempdir().unwrap();
        let p = fetch_one(
            &ds(format!("file://{}", file.display()), sha),
            cache.path(),
            &no_network,
        )
        .unwrap();
        assert_eq!(p, cache.path().join("small.txt"));
        assert_eq!(std::fs::read(&p).unwrap(), std::fs::read(&file).unwrap());
    }

    #[test]
    fn a_hash_mismatch_is_refused_and_nothing_is_kept() {
        let (file, _) = fixture();
        let cache = tempfile::tempdir().unwrap();
        // A stale copy from an earlier run is deleted too.
        std::fs::write(cache.path().join("small.txt"), "stale").unwrap();
        let wrong = "ab".repeat(32);
        let err = fetch_one(
            &ds(format!("file://{}", file.display()), wrong),
            cache.path(),
            &no_network,
        )
        .unwrap_err();
        assert!(err.contains("mismatch"), "{err}");
        assert_eq!(std::fs::read_dir(cache.path()).unwrap().count(), 0);
    }

    #[test]
    fn an_unpinned_dataset_is_refused_before_any_download() {
        let cache = tempfile::tempdir().unwrap();
        for sha in ["0".repeat(64), String::new(), "xyz".into()] {
            let err = fetch_one(
                &ds("https://example.invalid/a.json".into(), sha),
                cache.path(),
                &no_network,
            )
            .unwrap_err();
            assert!(
                err.contains("pinned SHA-256") && err.contains("sha256sum"),
                "{err}"
            );
        }
        assert_eq!(std::fs::read_dir(cache.path()).unwrap().count(), 0);
    }

    #[test]
    fn https_goes_through_the_remote_and_is_hash_checked() {
        let bytes = b"hello".to_vec();
        let d = ds(
            "https://example.invalid/hello.json".into(),
            hex_sha256(&bytes),
        );
        let cache = tempfile::tempdir().unwrap();
        let p = fetch_one(&d, cache.path(), &|_| Ok(bytes.clone())).unwrap();
        assert!(p.ends_with("hello.json"));
        assert!(fetch_one(&d, cache.path(), &|_| Ok(b"other".to_vec())).is_err());
        assert!(!p.exists());
    }

    #[test]
    fn the_pin_file_parses_and_ships_unpinned() {
        let text = include_str!("../datasets.toml");
        let ds = parse_datasets(text).unwrap();
        assert_eq!(
            ds.iter().map(|d| d.name.as_str()).collect::<Vec<_>>(),
            vec!["locomo", "longmemeval_s"]
        );
        assert!(ds.iter().all(|d| d.url.starts_with("https://")));
        assert_eq!(ds[0].file_name(), "locomo10.json");
    }
}
